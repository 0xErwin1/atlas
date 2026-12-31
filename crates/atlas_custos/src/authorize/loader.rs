//! Fact loading for the authorization service: one provider query per
//! product for the targets, and one store load for the stored facts.

use std::collections::{BTreeMap, BTreeSet};

use super::timeout::{BoxFuture, within};
use super::{ActorContext, AuthorizationService};
use crate::entities::authorization::GrantAuthority;
use crate::eval::{
    ActionSet, DenyRule, EvalError, EvaluationFacts, Existence, FactFailure, Grant, GrantTarget,
    LimitingPrincipal, LimitingSide, Membership, MembershipFacts, Subject, grant_spec,
    is_sharing_role,
};
use crate::ids::{GroupId, PrincipalId};
use crate::ports::authorize::{
    AuthorizationFactsStore, DeclaredSet, GroupMembershipSource, ProductScope,
};
use atlas_core::capabilities::{CapabilityError, ResourceExistence};
use atlas_core::ids::{
    PrincipalId as CorePrincipalId, PrincipalSetId, ResourcePath, ResourceRef, ResourceSelector,
};

/// What the provider reported for one target.
pub(super) struct TargetFacts {
    pub(super) existence: Existence,
    pub(super) path: Option<ResourcePath>,
}

impl TargetFacts {
    pub(super) fn unavailable(cause: FactFailure) -> Self {
        Self {
            existence: Existence::Unavailable(cause),
            path: None,
        }
    }
}

/// The evaluation facts resolved from one store load, bound to the actor.
#[derive(Clone)]
pub(super) struct LoadedFacts {
    grants: Vec<Grant>,
    denies: Vec<DenyRule>,
    membership: MembershipFacts,
}

/// The limiting principal's facts for one request.
pub(super) enum LimitFacts {
    Inactive,
    Active {
        principal: PrincipalId,
        is_root: bool,
        facts: LoadedFacts,
    },
}

impl LimitFacts {
    pub(super) fn side(&self) -> LimitingSide<'_> {
        match self {
            Self::Inactive => LimitingSide::Inactive,
            Self::Active {
                principal,
                is_root,
                facts,
            } => LimitingSide::Active {
                principal: *principal,
                is_root: *is_root,
                facts: facts.facts(),
            },
        }
    }
}

impl LoadedFacts {
    /// No stored facts: what root and requests on absent targets evaluate
    /// against, since neither consults grants.
    pub(super) fn empty(actor: PrincipalId) -> Self {
        Self {
            grants: Vec::new(),
            denies: Vec::new(),
            membership: MembershipFacts::new(actor),
        }
    }

    pub(super) fn facts(&self) -> EvaluationFacts<'_> {
        EvaluationFacts {
            grants: &self.grants,
            denies: &self.denies,
            membership: &self.membership,
        }
    }
}

impl<S: AuthorizationFactsStore, M: GroupMembershipSource> AuthorizationService<S, M> {
    /// Loads the limiting principal's facts once: no load for an inactive
    /// or root creator, the actor's own facts when the limiting principal is
    /// the actor, and no load when no target exists to evaluate.
    pub(super) async fn load_limit_facts(
        &self,
        actor: &ActorContext,
        scope: ProductScope,
        actor_facts: Option<&LoadedFacts>,
        targets_exist: bool,
    ) -> Result<Option<LimitFacts>, EvalError> {
        let Some(limit) = &actor.limit else {
            return Ok(None);
        };

        match limit {
            LimitingPrincipal::Inactive => Ok(Some(LimitFacts::Inactive)),
            LimitingPrincipal::Active { principal, is_root } => {
                let facts = if !targets_exist || *is_root {
                    LoadedFacts::empty(*principal)
                } else if *principal == actor.principal {
                    match actor_facts {
                        Some(facts) => facts.clone(),
                        None => self.load_facts(*principal, scope, false).await?,
                    }
                } else {
                    self.load_facts(*principal, scope, false).await?
                };

                Ok(Some(LimitFacts::Active {
                    principal: *principal,
                    is_root: *is_root,
                    facts,
                }))
            }
        }
    }

    /// Runs one provider call under the configured timeout, mapping a
    /// provider error and a timeout to their typed causes.
    async fn provider_call<'a, T>(
        &'a self,
        work: BoxFuture<'a, Result<T, CapabilityError>>,
    ) -> Result<T, FactFailure> {
        let timer = self.sleeper.sleep(self.settings.provider_timeout);

        match within(work, timer).await {
            Some(Ok(answer)) => Ok(answer),
            Some(Err(_)) => Err(FactFailure::Provider),
            None => Err(FactFailure::Timeout),
        }
    }

    /// Asks each product's provider once for the facts of its targets, in
    /// input order. A failed, timed-out or incomplete answer makes that
    /// product's affected targets unavailable with the typed cause; a
    /// product without a registered provider is an internal fault.
    pub(super) async fn target_facts(&self, targets: &[ResourceRef]) -> Vec<TargetFacts> {
        let mut by_product: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (index, target) in targets.iter().enumerate() {
            by_product.entry(target.product()).or_default().push(index);
        }

        let mut answers: Vec<TargetFacts> = targets
            .iter()
            .map(|_| TargetFacts::unavailable(FactFailure::Internal))
            .collect();

        for (product, indices) in by_product {
            let Some(provider) = self.providers.get(product) else {
                continue;
            };

            let refs: Vec<ResourceRef> = indices
                .iter()
                .filter_map(|index| targets.get(*index).cloned())
                .collect();
            let reported = self.provider_call(provider.resource_facts(&refs)).await;

            for (index, target) in indices.iter().zip(&refs) {
                let fact = match &reported {
                    Err(cause) => TargetFacts::unavailable(*cause),
                    Ok(reported) => match reported.iter().find(|fact| fact.resource == *target) {
                        Some(fact) if fact.existence == ResourceExistence::Exists => TargetFacts {
                            existence: Existence::Exists,
                            path: fact.path.clone(),
                        },
                        Some(_) => TargetFacts {
                            existence: Existence::Missing,
                            path: None,
                        },
                        None => TargetFacts::unavailable(FactFailure::Provider),
                    },
                };

                if let Some(slot) = answers.get_mut(*index) {
                    *slot = fact;
                }
            }
        }

        answers
    }

    /// Loads the actor's stored facts for `scope` once and resolves them
    /// into evaluator facts bound to the actor.
    ///
    /// Group memberships come from the membership source; groups the rows
    /// name that the actor is not in are confirmed nonmembers. Principal
    /// sets are resolved only for sets the rows name, in one batch call per
    /// product under the provider timeout; an unknown set stays nonmember
    /// (GRANT-7), while a provider failure or timeout fails closed with
    /// `FactsUnavailable`. A membership source or store failure fails
    /// closed, and a stored row that no longer resolves against the catalog
    /// is inconsistent.
    pub(super) async fn load_facts(
        &self,
        actor: PrincipalId,
        scope: ProductScope,
        full_authority: bool,
    ) -> Result<LoadedFacts, EvalError> {
        let internal = |_| EvalError::FactsUnavailable {
            cause: FactFailure::Internal,
        };

        let groups = self.membership.groups_of(actor).await.map_err(internal)?;
        let stored = self
            .store
            .load(&scope, actor, &groups, &self.declared_sets())
            .await
            .map_err(internal)?;

        let mut grants = stored
            .grants
            .iter()
            .map(|record| {
                let grant = grant_spec(record, &self.settings.catalog, &stored.custom_roles)
                    .and_then(|spec| self.settings.catalog.resolve_grant(spec))
                    .map_err(|error| EvalError::InconsistentFacts {
                        detail: format!("stored grant {} does not resolve: {error}", record.id),
                    })?;
                let membership_override = match &record.authority {
                    GrantAuthority::CustomRole(id) => stored
                        .custom_roles
                        .iter()
                        .any(|role| role.id == *id && is_sharing_role(&role.product, &role.name)),
                    GrantAuthority::Builtin { .. } | GrantAuthority::Actions(_) => false,
                };
                Ok::<_, EvalError>(if membership_override {
                    grant.with_membership_override()
                } else {
                    grant
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let denies = stored
            .denies
            .iter()
            .map(DenyRule::try_from)
            .collect::<Result<Vec<_>, _>>()?;
        if full_authority {
            grants = full_authority_grants(&self.settings.catalog, actor, &scope)?;
        }

        let subjects: Vec<&Subject> = grants
            .iter()
            .map(Grant::subject)
            .chain(denies.iter().map(DenyRule::subject))
            .collect();
        let mut membership = MembershipFacts::new(actor);

        for group in referenced_groups(&subjects) {
            let state = if groups.contains(&group) {
                Membership::Member
            } else {
                Membership::NotMember
            };
            membership.set_group(group, state);
        }

        let sets = referenced_sets(&subjects);
        for (set, state) in self.resolve_set_memberships(actor, sets).await? {
            membership.set_principal_set(set, state);
        }

        Ok(LoadedFacts {
            grants,
            denies,
            membership,
        })
    }

    /// Every principal set the catalog declares. The load takes all of them,
    /// not only those of the products in scope: a grant or deny may name a
    /// set declared by another product than its target's, and leaving such a
    /// deny unloaded would stop it from applying.
    fn declared_sets(&self) -> Vec<DeclaredSet> {
        self.settings
            .catalog
            .declared_principal_sets()
            .into_iter()
            .map(|(product, name)| DeclaredSet {
                product: product.to_string(),
                name: name.to_string(),
            })
            .collect()
    }

    /// The actor's membership in every set of each product, resolving all
    /// of a product's sets in one provider call. Provider identities are
    /// compared with the actor's id as canonical lowercase hyphenated UUID
    /// text; any other spelling leaves the actor a nonmember, so a deny
    /// addressed to the set would not reach it. An unknown set answers
    /// nonmember, while a provider failure, timeout, wrong-length answer or
    /// unregistered product provider fails the evaluation as unavailable.
    async fn resolve_set_memberships(
        &self,
        actor: PrincipalId,
        sets: Vec<PrincipalSetId>,
    ) -> Result<Vec<(PrincipalSetId, Membership)>, EvalError> {
        if sets.is_empty() {
            return Ok(Vec::new());
        }

        let Ok(core_actor) = CorePrincipalId::new(&actor.0.to_string()) else {
            return Ok(sets
                .into_iter()
                .map(|set| (set, Membership::NotMember))
                .collect());
        };
        let mut by_product: BTreeMap<String, Vec<PrincipalSetId>> = BTreeMap::new();
        for set in sets {
            by_product
                .entry(set.scope().product().to_string())
                .or_default()
                .push(set);
        }

        let mut answers = Vec::new();
        for (product, product_sets) in by_product {
            let Some(provider) = self.providers.get(&product) else {
                return Err(EvalError::FactsUnavailable {
                    cause: FactFailure::Internal,
                });
            };

            let reported = self
                .provider_call(provider.member_of_sets(&core_actor, &product_sets))
                .await
                .map_err(|cause| EvalError::FactsUnavailable { cause })?;

            if reported.len() != product_sets.len() {
                return Err(EvalError::FactsUnavailable {
                    cause: FactFailure::Provider,
                });
            }

            for (set, is_member) in product_sets.into_iter().zip(reported) {
                let state = if is_member {
                    Membership::Member
                } else {
                    Membership::NotMember
                };
                answers.push((set, state));
            }
        }

        Ok(answers)
    }
}

fn full_authority_grants(
    catalog: &crate::eval::Catalog,
    actor: PrincipalId,
    scope: &ProductScope,
) -> Result<Vec<Grant>, EvalError> {
    let unavailable = || EvalError::FactsUnavailable {
        cause: FactFailure::Internal,
    };
    let by_product = catalog.actions_by_product();
    let in_scope = |product: &str| match scope {
        ProductScope::All => true,
        ProductScope::Products(products) => products.iter().any(|listed| listed == product),
    };
    let mut grants = Vec::new();
    for (product, actions) in by_product.into_iter().filter(|(p, _)| in_scope(p)) {
        let selector: ResourceSelector = format!("{product}::**")
            .parse()
            .map_err(|_| unavailable())?;
        let action_set = ActionSet::new(actions).map_err(|_| unavailable())?;
        let grant = Grant::new(
            Subject::Principal(actor),
            GrantTarget::Selector(selector),
            action_set,
        )
        .map_err(|_| unavailable())?;
        grants.push(grant);
    }
    Ok(grants)
}

fn referenced_groups(subjects: &[&Subject]) -> BTreeSet<GroupId> {
    subjects
        .iter()
        .filter_map(|subject| match subject {
            Subject::Group(group) => Some(*group),
            Subject::Principal(_) | Subject::PrincipalSet(_) => None,
        })
        .collect()
}

fn referenced_sets(subjects: &[&Subject]) -> Vec<PrincipalSetId> {
    let mut sets: Vec<PrincipalSetId> = Vec::new();

    for subject in subjects {
        if let Subject::PrincipalSet(set) = subject
            && !sets.contains(set)
        {
            sets.push(set.clone());
        }
    }

    sets
}

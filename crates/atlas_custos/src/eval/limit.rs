//! The creator limit: an API key never exceeds the V2 authority of its
//! creator, evaluated as a user on the same request.

use atlas_core::ids::{ActionId, ResourcePath, ResourceRef};

use crate::eval::EvalError;
use crate::eval::batch::{BatchRequest, evaluate_batch};
use crate::eval::delegation::{EffectiveActions, EffectiveRequest, effective_actions};
use crate::eval::evaluator::{
    Decision, DenyMode, EvalRequest, Evaluated, EvaluationFacts, evaluate,
};
use crate::eval::model::{Ceiling, Existence};
use crate::ids::PrincipalId;

/// The principal an actor is bounded by, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LimitingPrincipal {
    /// An active user principal; root does not limit.
    Active {
        principal: PrincipalId,
        is_root: bool,
    },
    /// Missing or deactivated: the credential holds nothing.
    Inactive,
}

/// One limiting principal together with its facts.
pub enum LimitingSide<'a> {
    Active {
        principal: PrincipalId,
        is_root: bool,
        facts: EvaluationFacts<'a>,
    },
    Inactive,
}

fn nothing() -> Evaluated {
    Evaluated {
        decision: Decision::NotFound,
        would_block: Vec::new(),
    }
}

/// Intersects two decisions of the same request: an allow needs both sides,
/// a `NotFound` on either side hides the target, and a deny on either side
/// denies it.
pub fn intersect_evaluated(primary: Evaluated, limiting: Evaluated) -> Evaluated {
    let decision = match (&primary.decision, &limiting.decision) {
        (Decision::Allowed, Decision::Allowed) => Decision::Allowed,
        (Decision::NotFound, _) | (_, Decision::NotFound) => Decision::NotFound,
        (Decision::Denied { because }, _) | (_, Decision::Denied { because }) => {
            Decision::Denied { because: *because }
        }
    };
    let would_block = if decision == Decision::NotFound {
        Vec::new()
    } else {
        let mut evidence = primary.would_block;
        for item in limiting.would_block {
            if !evidence.contains(&item) {
                evidence.push(item);
            }
        }
        evidence
    };

    Evaluated {
        decision,
        would_block,
    }
}

/// Evaluates `request` and intersects its decision with the limiting
/// principal's, when one is present.
pub fn evaluate_limited(
    request: &EvalRequest,
    facts: &EvaluationFacts<'_>,
    limit: Option<&LimitingSide<'_>>,
) -> Result<Evaluated, EvalError> {
    let primary = evaluate(request, facts)?;
    let Some(limit) = limit else {
        return Ok(primary);
    };

    match limit {
        LimitingSide::Inactive => Ok(intersect_evaluated(primary, nothing())),
        LimitingSide::Active {
            principal,
            is_root,
            facts: limit_facts,
        } => {
            let limit_request = EvalRequest {
                actor: *principal,
                is_root: *is_root,
                action: request.action.clone(),
                target: request.target.clone(),
                path: request.path.clone(),
                existence: request.existence,
                ceiling: Ceiling::Unrestricted,
                deny_mode: request.deny_mode,
            };
            let limited = evaluate(&limit_request, limit_facts)?;
            let combined = intersect_evaluated(primary, limited);
            if combined.decision == Decision::NotFound {
                return Ok(combined);
            }

            let shared = shares_action_on_kind(
                ActorSide {
                    actor: request.actor,
                    is_root: request.is_root,
                    ceiling: request.ceiling.clone(),
                },
                facts,
                ActorSide {
                    actor: *principal,
                    is_root: *is_root,
                    ceiling: Ceiling::Unrestricted,
                },
                limit_facts,
                &request.action,
                &request.target,
                request.path.as_ref(),
                request.existence,
                request.deny_mode,
            )?;

            Ok(collapse_disjoint(combined, shared))
        }
    }
}

struct ActorSide {
    actor: PrincipalId,
    is_root: bool,
    ceiling: Ceiling,
}

#[allow(clippy::too_many_arguments)]
fn shares_action_on_kind(
    primary: ActorSide,
    primary_facts: &EvaluationFacts<'_>,
    limiting: ActorSide,
    limiting_facts: &EvaluationFacts<'_>,
    requested: &ActionId,
    target: &ResourceRef,
    path: Option<&ResourcePath>,
    existence: Existence,
    deny_mode: DenyMode,
) -> Result<bool, EvalError> {
    let primary_actions = side_actions(primary, primary_facts, target, path, existence, deny_mode)?;
    let limiting_actions =
        side_actions(limiting, limiting_facts, target, path, existence, deny_mode)?;

    Ok(jointly_holds_kind_action(
        &primary_actions,
        &limiting_actions,
        requested,
        target.kind(),
    ))
}

fn side_actions(
    side: ActorSide,
    facts: &EvaluationFacts<'_>,
    target: &ResourceRef,
    path: Option<&ResourcePath>,
    existence: Existence,
    deny_mode: DenyMode,
) -> Result<EffectiveActions, EvalError> {
    effective_actions(
        &EffectiveRequest {
            actor: side.actor,
            is_root: side.is_root,
            target: target.clone(),
            path: path.cloned(),
            existence,
            ceiling: side.ceiling,
            deny_mode,
        },
        facts,
    )
}

fn discloses(action: &ActionId, requested: &ActionId, kind: &str) -> bool {
    action == requested || action.kind() == kind
}

fn collapse_disjoint(combined: Evaluated, shared: bool) -> Evaluated {
    if !shared && matches!(combined.decision, Decision::Denied { .. }) {
        Evaluated {
            decision: Decision::NotFound,
            would_block: Vec::new(),
        }
    } else {
        combined
    }
}

fn jointly_holds_kind_action(
    primary: &EffectiveActions,
    limiting: &EffectiveActions,
    requested: &ActionId,
    kind: &str,
) -> bool {
    match (primary.is_all(), limiting.is_all()) {
        (true, true) => true,
        (true, false) => limiting
            .iter()
            .any(|action| discloses(action, requested, kind)),
        (false, true) => primary
            .iter()
            .any(|action| discloses(action, requested, kind)),
        (false, false) => primary
            .iter()
            .any(|action| discloses(action, requested, kind) && limiting.contains(action)),
    }
}

/// Evaluates each target of `request`, intersecting every decision with the
/// limiting principal's when one is present.
pub fn evaluate_batch_limited(
    request: &BatchRequest,
    facts: &EvaluationFacts<'_>,
    limit: Option<&LimitingSide<'_>>,
) -> Result<Vec<Result<Evaluated, EvalError>>, EvalError> {
    let primary = evaluate_batch(request, facts)?;
    let Some(limit) = limit else {
        return Ok(primary);
    };

    match limit {
        LimitingSide::Inactive => Ok(primary
            .into_iter()
            .map(|result| result.map(|evaluated| intersect_evaluated(evaluated, nothing())))
            .collect()),
        LimitingSide::Active {
            principal,
            is_root,
            facts: limit_facts,
        } => {
            let limit_request = BatchRequest {
                actor: *principal,
                is_root: *is_root,
                action: request.action.clone(),
                ceiling: Ceiling::Unrestricted,
                deny_mode: request.deny_mode,
                targets: request.targets.clone(),
            };
            let limited = evaluate_batch(&limit_request, limit_facts)?;
            let mut results = Vec::with_capacity(request.targets.len());

            for ((primary, limited), entry) in
                primary.into_iter().zip(limited).zip(request.targets.iter())
            {
                let result = match (primary, limited) {
                    (Ok(primary), Ok(limited)) => {
                        let combined = intersect_evaluated(primary, limited);
                        if combined.decision == Decision::NotFound {
                            Ok(combined)
                        } else {
                            let shared = shares_action_on_kind(
                                ActorSide {
                                    actor: request.actor,
                                    is_root: request.is_root,
                                    ceiling: request.ceiling.clone(),
                                },
                                facts,
                                ActorSide {
                                    actor: *principal,
                                    is_root: *is_root,
                                    ceiling: Ceiling::Unrestricted,
                                },
                                limit_facts,
                                &request.action,
                                &entry.target,
                                entry.path.as_ref(),
                                entry.existence,
                                request.deny_mode,
                            )?;
                            Ok(collapse_disjoint(combined, shared))
                        }
                    }
                    (Err(error), _) | (Ok(_), Err(error)) => Err(error),
                };
                results.push(result);
            }

            Ok(results)
        }
    }
}

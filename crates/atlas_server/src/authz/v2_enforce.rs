//! V2 enforcement (`v2-e7-s5e`): when `ATLAS_CUSTOS_ENFORCE_AUTHORIZE` is
//! on, the extractors decide from the V2 answer to the route's declared
//! question instead of the V1 role resolution. The route lookup, target
//! resolution and authorization call are the same ones the shadow path
//! uses, so the question asked under enforcement is the one the shadow
//! compared.

use std::collections::HashMap;

use axum::extract::MatchedPath;
use axum::http::request::Parts;
use uuid::Uuid;

use atlas_acta_postgres::repos::identity::Workspace;
use atlas_core::ids::{ActionId, ResourceRef};
use atlas_core::registry::{TargetSource, V2Target};
use atlas_custos::eval::Decision;

use crate::{
    auth::middleware::Principal as AuthPrincipal,
    authz::v2_caller::{caller, question_actor, secondary_actor, unavailable},
    authz::v2_shadow::acta_ref,
    error::ApiError,
    observability::route_index::RouteTag,
    state::AppState,
};

/// The V2 question a route declares: the route tag for logs and the
/// declared target/action pair.
#[derive(Debug, Clone)]
pub struct RouteQuestion {
    pub tag: RouteTag,
    pub declared: V2Target,
}

/// Looks up the route's declared question from the request's `MatchedPath`.
/// `None` when the request has no matched route or the route declares no V2
/// target (public routes, platform-scoped administration).
pub fn question_for_parts(state: &AppState, parts: &Parts) -> Option<RouteQuestion> {
    let template = parts.extensions.get::<MatchedPath>()?;
    question_for_route(state, &parts.method, template.as_str())
}

/// `(method, mounted template)` lookup shared by the shadow probe and
/// enforcement.
pub fn question_for_route(
    state: &AppState,
    method: &axum::http::Method,
    template: &str,
) -> Option<RouteQuestion> {
    let tag = state.route_index.get(method, template)?;
    let declared = state.shadow_index.get(&tag.operation)?;

    Some(RouteQuestion {
        tag: tag.clone(),
        declared: declared.clone(),
    })
}

/// The route's declared question for a route that reached an extractor.
/// Refuses with 503 when the registry does not declare a usable question for
/// it: an extractor never falls back to V1.
pub fn required_question(state: &AppState, parts: &Parts) -> Result<RouteQuestion, ApiError> {
    let question = question_for_parts(state, parts).ok_or_else(|| {
        tracing::error!(
            target: "authz.v2_enforce",
            method = %parts.method,
            uri = %parts.uri,
            "route reached an authorization extractor without a declared V2 question"
        );
        ApiError::AuthorizationUnavailable
    })?;

    Ok(question)
}

/// Resolves the declared target from the path parameters, the workspace row
/// and the resource the extractor resolved (for the sources that name one).
pub fn resolve_target(
    declared: &V2Target,
    params: &HashMap<String, String>,
    workspace: &Workspace,
    resolved: impl FnOnce() -> Option<ResourceRef>,
) -> Option<ResourceRef> {
    match &declared.target {
        TargetSource::Workspace => acta_ref("workspace", workspace.id.0),
        TargetSource::Comment => param_ref("comment", params.get("comment_id")),
        TargetSource::Attachment => param_ref("attachment", params.get("attachment_id")),
        TargetSource::WorkspaceChild { kind, param } => param_ref(kind, params.get(*param)),
        TargetSource::Project
        | TargetSource::Folder
        | TargetSource::Document
        | TargetSource::Board
        | TargetSource::Task => resolved(),
    }
}

fn param_ref(kind: &str, raw: Option<&String>) -> Option<ResourceRef> {
    let id = Uuid::parse_str(raw?).ok()?;
    acta_ref(kind, id)
}

/// What a successful enforcement evaluation carries forward: the actor and
/// target the V2 answer was computed for, reused by S6 derivations.
pub struct EnforcedQuestion {
    pub question: RouteQuestion,
    pub target: ResourceRef,
    pub actor: atlas_custos::authorize::ActorContext,
}

/// Asks the one V2 decision function: resolve the caller and its question
/// actor, then authorize `action` on `target`. Every failure is a 503
/// (AVAIL-1); a disabled user or missing key is 401 from [`caller`].
pub async fn evaluate(
    state: &AppState,
    principal: AuthPrincipal,
    action: &ActionId,
    target: &ResourceRef,
) -> Result<(Decision, atlas_custos::authorize::ActorContext), ApiError> {
    let caller = caller(state, principal).await?;
    let actor = question_actor(state, caller).await?;
    let evaluated = state
        .authorization
        .authorize(&actor, action, target)
        .await
        .map_err(unavailable)?;

    Ok((evaluated.decision, actor))
}

/// Evaluates a secondary resource or batch item: the actor keeps its creator
/// limit, editor cap and denies, but an API key's route scopes are not
/// consulted (V1 checks them only for the route).
pub async fn evaluate_secondary(
    state: &AppState,
    principal: AuthPrincipal,
    action: &ActionId,
    target: &ResourceRef,
) -> Result<(Decision, atlas_custos::authorize::ActorContext), ApiError> {
    let actor = secondary_actor(state, principal).await?;
    let evaluated = state
        .authorization
        .authorize(&actor, action, target)
        .await
        .map_err(unavailable)?;

    Ok((evaluated.decision, actor))
}

/// Resolves the declared question and target and asks V2. `Allowed` returns
/// the actor/target; `Denied` answers 403, `NotFound` answers 404, an
/// unavailable evaluator 503, and an unresolvable declared target 404.
pub async fn enforce(
    state: &AppState,
    principal: AuthPrincipal,
    question: RouteQuestion,
    target: ResourceRef,
) -> Result<EnforcedQuestion, ApiError> {
    let (decision, actor) = evaluate(state, principal, &question.declared.action, &target).await?;

    match decision {
        Decision::Allowed => Ok(EnforcedQuestion {
            question,
            target,
            actor,
        }),
        Decision::Denied { .. } => Err(ApiError::Forbidden {
            message: "insufficient permissions for this resource".into(),
        }),
        Decision::NotFound => Err(ApiError::NotFound),
    }
}

/// The V1 role derived from the actor's V2 effective actions on `target`,
/// plus whether the actor holds the two owner-only workspace actions.
///
/// Highest V1 role whose complete versioned action set is held; when no
/// complete role set is held the lowest role (`Viewer`) is returned so a
/// handler can never be widened by the field. The creator limit bounds the
/// actions the same way the V2 decision does.
pub async fn effective_authority(
    state: &AppState,
    actor: &atlas_custos::authorize::ActorContext,
    target: &ResourceRef,
) -> Result<(crate::authz::ResourceRole, bool), ApiError> {
    let (admin_sets, editor_sets) = acta_role_actions(state);
    let primary = state
        .authorization
        .effective_actions(actor, target)
        .await
        .map_err(unavailable)?;
    let credential_scoped = matches!(actor.ceiling, atlas_custos::eval::Ceiling::Restricted(_));
    let role_actor = atlas_custos::authorize::ActorContext {
        ceiling: atlas_custos::eval::Ceiling::Unrestricted,
        ..actor.clone()
    };
    let role_primary = state
        .authorization
        .effective_actions(&role_actor, target)
        .await
        .map_err(unavailable)?;

    let limiting = match &actor.limit {
        None => None,
        Some(atlas_custos::eval::LimitingPrincipal::Inactive) => {
            return Ok((crate::authz::ResourceRole::Viewer, false));
        }
        Some(atlas_custos::eval::LimitingPrincipal::Active {
            principal,
            is_root: true,
        }) => {
            let _ = principal;
            None
        }
        Some(atlas_custos::eval::LimitingPrincipal::Active {
            principal,
            is_root: false,
        }) => {
            let creator = atlas_custos::authorize::ActorContext {
                principal: *principal,
                is_root: false,
                ceiling: atlas_custos::eval::Ceiling::Unrestricted,
                limit: None,
                full_authority: false,
            };
            Some(
                state
                    .authorization
                    .effective_actions(&creator, target)
                    .await
                    .map_err(unavailable)?,
            )
        }
    };

    let holds = |action: &ActionId| {
        primary.contains(action)
            && limiting
                .as_ref()
                .is_none_or(|creator| creator.contains(action))
    };
    let role_holds = |action: &ActionId| {
        role_primary.contains(action)
            && limiting
                .as_ref()
                .is_none_or(|creator| creator.contains(action))
    };
    let all = |actions: &[ActionId], predicate: &dyn Fn(&ActionId) -> bool| {
        !actions.is_empty() && actions.iter().all(predicate)
    };

    let holds_any_version =
        |sets: &[Vec<ActionId>]| sets.iter().any(|actions| all(actions, &role_holds));
    let mut role = if holds_any_version(&admin_sets) {
        crate::authz::ResourceRole::Admin
    } else if holds_any_version(&editor_sets) {
        crate::authz::ResourceRole::Editor
    } else {
        crate::authz::ResourceRole::Viewer
    };
    if credential_scoped {
        role = role.min(crate::authz::ResourceRole::Editor);
    }
    let owner = ["transfer", "delete"].iter().all(|verb| {
        ActionId::new("acta", "workspace", verb)
            .map(|action| holds(&action))
            .unwrap_or(false)
    });

    Ok((role, owner))
}

/// The built-in Acta roles' complete action sets from the registry, every
/// declared version per role name. A stored version 1 admin or editor grant
/// therefore keeps its role wherever a handler reads the effective role.
fn acta_role_actions(state: &AppState) -> (Vec<Vec<ActionId>>, Vec<Vec<ActionId>>) {
    let Ok(component) = atlas_core::registry::ComponentId::new("acta") else {
        return (Vec::new(), Vec::new());
    };
    let Some(entry) = state.registry.get(&component) else {
        return (Vec::new(), Vec::new());
    };
    let versions = |name: &str| {
        let mut sets: Vec<Vec<ActionId>> = entry
            .authorization
            .role_definitions_v2
            .iter()
            .filter(|role| role.name == name)
            .map(|role| role.actions.clone())
            .collect();
        sets.sort();
        sets.dedup();
        sets
    };

    (versions("admin"), versions("editor"))
}

/// The workspace membership role a handler reads under enforcement: the
/// caller's real V1 workspace membership, never synthesized from a role on a
/// single resource (a project admin is not a workspace admin elsewhere).
pub fn enforced_member_role(
    _role: crate::authz::ResourceRole,
    v1_membership: Option<atlas_acta::entities::identity::MemberRole>,
) -> Option<atlas_acta::entities::identity::MemberRole> {
    v1_membership
}

/// The synthetic membership record [`WorkspaceMember`] handlers expect, built
/// from [`enforced_member_role`].
pub fn enforced_membership(
    workspace: &Workspace,
    principal: &atlas_core::principal::Principal,
    role: crate::authz::ResourceRole,
    v1_membership: Option<atlas_acta::entities::identity::MemberRole>,
) -> Option<atlas_acta::entities::identity::WorkspaceMembership> {
    let atlas_core::principal::Principal::User(user_id) = principal else {
        return None;
    };
    let synthetic_role = enforced_member_role(role, v1_membership)?;
    let now = chrono::Utc::now();

    Some(atlas_acta::entities::identity::WorkspaceMembership {
        id: atlas_acta::ids::MembershipId::new(),
        workspace_id: workspace.id,
        user_id: *user_id,
        role: synthetic_role,
        created_at: now,
        updated_at: now,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use std::collections::{HashMap, HashSet};

    use atlas_core::ids::ActionId;
    use atlas_core::registry::build;
    use atlas_custos::eval::is_delegation_action;

    use crate::authz::v2_service::product_specs;
    use crate::reg5::{StorageBackend, reg5_component_entries};
    use crate::router_audit::V2_PLATFORM_SCOPED_PATHS;

    #[test]
    fn every_workspace_route_behind_the_extractors_declares_an_evaluable_question() {
        let registry =
            build(reg5_component_entries(StorageBackend::Filesystem)).expect("REG-5 entries build");
        let catalog: HashMap<String, HashSet<ActionId>> = product_specs(&registry)
            .into_iter()
            .map(|spec| (spec.product, spec.actions.into_iter().collect()))
            .collect();
        let mut checked = 0usize;

        for entry in registry.entries() {
            for route in &entry.api.routes {
                let path = route.path.as_str();
                if route.is_public
                    || !path.contains("{ws}")
                    || V2_PLATFORM_SCOPED_PATHS.contains(&path)
                {
                    continue;
                }
                let target = route.v2.as_ref().unwrap_or_else(|| {
                    panic!(
                        "{} {:?} {} reaches a workspace extractor with no V2 declaration",
                        entry.identity.stable_id, route.method, path
                    )
                });
                assert_eq!(
                    target.kind,
                    target.target.kind(),
                    "{}: declared kind must be the target source's kind",
                    route.operation_id
                );
                let actions = catalog.get(target.action.product()).unwrap_or_else(|| {
                    panic!(
                        "{}: unknown product `{}`",
                        route.operation_id,
                        target.action.product()
                    )
                });
                assert!(
                    actions.contains(&target.action),
                    "{}: `{}` is not a catalog action enforcement can evaluate",
                    route.operation_id,
                    target.action
                );
                let cross_product = target.action.product() != "acta";
                if cross_product {
                    assert!(
                        is_delegation_action(&target.action) || target.action.kind() == target.kind,
                        "{}: `{}` evaluated on a `{}` target would be a cross-product request",
                        route.operation_id,
                        target.action,
                        target.kind
                    );
                }
                checked += 1;
            }
        }

        assert_eq!(
            checked, 168,
            "every workspace route behind an authorization extractor must be covered"
        );
    }
}

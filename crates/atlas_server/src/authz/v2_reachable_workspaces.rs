//! The workspaces a caller reaches under the V2 evaluator (E7-S5 slice C).
//!
//! Membership comes from `acta.workspace_memberships` (the source of the
//! `members` principal set); grants come from the compiled visibility
//! predicate of every readable Acta kind, resolved to its workspace through
//! live rows, one statement per kind. The actor's creator limit is conjoined per
//! kind by `visibility_filters`; an inactive creator reaches nothing,
//! including membership.

use atlas_acta::entities::identity::Workspace;
use atlas_acta_postgres::repos::identity::{PgWorkspaceRepo, WorkspaceRepo};
use atlas_acta_postgres::repos::visible_lists::PgVisibleListRepo;
use atlas_acta_postgres::visibility_sql::VisibleKind;
use atlas_core::ids::{ActionId, ResourceSelector};
use atlas_custos::authorize::ActorContext;
use atlas_custos::eval::{
    GrantTarget, LimitingPrincipal, RuleEffect, VisibilityPredicate, VisibilityRule,
};

use crate::{
    auth::middleware::Principal,
    authz::v2_caller::{caller, question_actor},
    error::ApiError,
    state::AppState,
};

/// The live workspaces `principal` reaches in V2.
pub async fn reachable_workspaces(
    state: &AppState,
    principal: Principal,
) -> Result<Vec<Workspace>, ApiError> {
    let resolved = caller(state, principal).await?;
    let actor = question_actor(state, resolved).await?;

    reach_for_actor(state, &actor).await
}

async fn reach_for_actor(
    state: &AppState,
    actor: &ActorContext,
) -> Result<Vec<Workspace>, ApiError> {
    if actor.is_root {
        return PgWorkspaceRepo {
            conn: (*state.db).clone(),
        }
        .list_all()
        .await
        .map_err(|error| ApiError::Internal {
            message: error.to_string(),
        });
    }

    let mut queries: Vec<(&str, ActionId)> = Vec::with_capacity(VisibleKind::READABLE_KINDS.len());
    for kind in VisibleKind::READABLE_KINDS {
        let action =
            ActionId::new("acta", kind.kind(), "read").map_err(|error| ApiError::Internal {
                message: format!("`{}` is not a valid read action: {error}", kind.kind()),
            })?;
        queries.push((kind.kind(), action));
    }
    let query_refs: Vec<(&str, &ActionId)> = queries
        .iter()
        .map(|(kind, action)| (*kind, action))
        .collect();
    let answers = state
        .authorization
        .visibility_filters(actor, &query_refs)
        .await
        .map_err(crate::authz::v2_caller::unavailable)?;

    let mut kinds: Vec<(VisibleKind, atlas_core::visibility::ListVisibility)> = Vec::new();
    let mut workspace_denies: Vec<GrantTarget> = Vec::new();
    for (kind, (predicate, kind_denies)) in VisibleKind::READABLE_KINDS.into_iter().zip(answers) {
        if kind == VisibleKind::Workspace {
            for target in kind_denies {
                if !workspace_denies.contains(&target) {
                    workspace_denies.push(target);
                }
            }
        }
        let visibility = atlas_core::visibility::ListVisibility::from(&predicate);
        if !matches!(visibility, atlas_core::visibility::ListVisibility::Nothing) {
            kinds.push((kind, visibility));
        }
    }

    let membership_visibility = workspace_membership_visibility(workspace_denies)?;
    let member_principal = if matches!(actor.limit, Some(LimitingPrincipal::Inactive)) {
        None
    } else {
        Some(actor.principal.0)
    };
    PgVisibleListRepo {
        conn: (*state.db).clone(),
    }
    .reachable_workspaces_v2(member_principal, &membership_visibility, &kinds)
    .await
    .map_err(|error| ApiError::Internal {
        message: error.to_string(),
    })
}

fn workspace_membership_visibility(
    denies: Vec<GrantTarget>,
) -> Result<atlas_core::visibility::ListVisibility, ApiError> {
    if denies.is_empty() {
        return Ok(atlas_core::visibility::ListVisibility::All);
    }
    let selector: ResourceSelector = "acta::**".parse().map_err(|error| ApiError::Internal {
        message: format!("the workspace coverage selector is invalid: {error}"),
    })?;
    let predicate = VisibilityPredicate::Rules {
        grants: vec![VisibilityRule {
            target: GrantTarget::Selector(selector),
            effect: RuleEffect::Allow,
        }],
        denies,
    };

    Ok(atlas_core::visibility::ListVisibility::from(&predicate))
}

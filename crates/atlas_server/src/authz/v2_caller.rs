//! Who is calling a V2 authorization route, resolved once per request, and
//! the 503 every V2 route maps an evaluation failure to.
//!
//! A platform admin or root session keeps the administration path; any
//! other session acts as itself with an unrestricted credential ceiling; an
//! API key is bounded by the ceiling its scopes translate to
//! (`authz::v2_ceiling`) and by its creator evaluated as a user on the
//! current request.

use std::collections::HashSet;

use atlas_core::Attribution;
use atlas_core::attribution::{ApiKeyAttributionId, UserAttributionId};
use atlas_core::ids::ActionId;
use atlas_core::principal::{ApiKeyId, UserId};
use atlas_core::registry::ComponentId;
use atlas_custos::authorize::ActorContext;
use atlas_custos::entities::identity::User;
use atlas_custos::eval::{Ceiling, EvalError, LimitingPrincipal};
use atlas_custos::ids::PrincipalId;
use atlas_custos_postgres::repos::identity::{ApiKeyRepo, PgApiKeyRepo, PgUserRepo, UserRepo};

use crate::{
    auth::middleware::Principal as AuthPrincipal,
    authz::v2_ceiling::{capped_api_key_ceiling, session_ceiling},
    error::ApiError,
    persistence::repos::api_key_principal,
    routes::agents::{caller_user_record, is_platform_admin},
    state::AppState,
};

/// Who is calling, resolved once per request. A platform admin or root
/// session keeps the S4 administration path; any other session is a
/// delegate whose authority is computed on the exact target it acts on; an
/// API key is bounded by the ceiling its scopes translate to (`v2_ceiling`)
/// and by its creator.
pub(crate) enum Caller {
    Session {
        user: User,
        admin: bool,
        actor: ActorContext,
    },
    ApiKey {
        key_id: ApiKeyId,
        ceiling: Ceiling,
        creator_user_id: UserId,
        is_global: bool,
    },
}

impl Caller {
    pub(crate) fn attribution(&self) -> Attribution {
        match self {
            Caller::Session { user, .. } => actor_of(user),
            Caller::ApiKey { key_id, .. } => Attribution::ApiKey(ApiKeyAttributionId(key_id.0)),
        }
    }
}

pub(crate) async fn caller(state: &AppState, principal: AuthPrincipal) -> Result<Caller, ApiError> {
    match principal {
        AuthPrincipal::User(user_id) => {
            let user = caller_user_record(state, user_id).await?;
            let actor = ActorContext {
                principal: PrincipalId::from(user.id),
                is_root: user.is_root,
                ceiling: session_ceiling(),
                limit: None,
                full_authority: false,
            };

            Ok(Caller::Session {
                admin: is_platform_admin(&user),
                user,
                actor,
            })
        }
        AuthPrincipal::ApiKey(key_id) => {
            let key = PgApiKeyRepo {
                conn: (*state.db).clone(),
            }
            .get_by_id(key_id)
            .await
            .map_err(ApiError::Domain)?
            .ok_or(ApiError::Unauthorized)?;

            let editor_cap = editor_cap_actions(state);
            Ok(Caller::ApiKey {
                key_id,
                ceiling: capped_api_key_ceiling(&key.scopes, &editor_cap),
                creator_user_id: key.created_by_user_id,
                is_global: key.is_global,
            })
        }
    }
}

/// The actor an authorization question is asked for: a session's own user
/// with its unrestricted ceiling, or the principal an API key acts as,
/// bounded by the key's ceiling and its creator (missing or disabled leaves
/// the key with nothing). A key is never root.
pub(crate) async fn question_actor(
    state: &AppState,
    caller: Caller,
) -> Result<ActorContext, ApiError> {
    match caller {
        Caller::Session { actor, .. } => Ok(actor),
        Caller::ApiKey {
            key_id,
            ceiling,
            creator_user_id,
            is_global,
        } => {
            let principal = api_key_principal(&state.db, key_id)
                .await
                .map_err(ApiError::Domain)?
                .ok_or(ApiError::Unauthorized)?;
            let creator = PgUserRepo {
                conn: (*state.db).clone(),
            }
            .find_by_id(creator_user_id)
            .await
            .map_err(|error| {
                tracing::error!(%error, "the creator of an api key could not be loaded");
                ApiError::AuthorizationUnavailable
            })?;

            if is_global {
                return Ok(match creator {
                    Some(user) if user.disabled_at.is_none() => ActorContext {
                        principal: PrincipalId::from(user.id),
                        is_root: false,
                        ceiling,
                        limit: None,
                        full_authority: user.is_root,
                    },
                    Some(_) | None => ActorContext {
                        principal,
                        is_root: false,
                        ceiling,
                        limit: Some(LimitingPrincipal::Inactive),
                        full_authority: false,
                    },
                });
            }

            let limit = match creator {
                // A personal key acts as its creator, who cannot narrow it.
                Some(user)
                    if user.disabled_at.is_none() && PrincipalId::from(user.id) == principal =>
                {
                    None
                }
                Some(user) if user.disabled_at.is_none() => Some(LimitingPrincipal::Active {
                    principal: PrincipalId::from(user.id),
                    is_root: user.is_root,
                }),
                Some(_) | None => Some(LimitingPrincipal::Inactive),
            };

            Ok(ActorContext {
                principal,
                is_root: false,
                ceiling,
                limit,
                full_authority: false,
            })
        }
    }
}

/// The actions an API key capped at the built-in editor role may exercise:
/// the latest `editor` role of `acta`, plus the actions of the routes whose
/// agent floor is editor while the human floor is admin (webhooks).
fn editor_cap_actions(state: &AppState) -> HashSet<ActionId> {
    let mut cap: HashSet<ActionId> = ComponentId::new("acta")
        .ok()
        .and_then(|component| state.registry.get(&component))
        .and_then(|entry| {
            entry
                .authorization
                .role_definitions_v2
                .iter()
                .filter(|role| role.name == "editor")
                .max_by_key(|role| role.version)
                .map(|role| role.actions.iter().cloned().collect())
        })
        .unwrap_or_default();

    for raw in [
        "acta::webhook::create",
        "acta::webhook::update",
        "acta::webhook::delete",
    ] {
        if let Ok(action) = raw.parse::<ActionId>() {
            cap.insert(action);
        }
    }

    cap
}

/// The attribution of a human session's user.
pub(crate) fn actor_of(user: &User) -> Attribution {
    Attribution::User(UserAttributionId(user.id.0))
}

/// Every evaluation failure is a 503 with the cause logged, never returned
/// (AVAIL-1).
pub(crate) fn unavailable(error: EvalError) -> ApiError {
    tracing::error!(error = %error, "V2 authorization facts unavailable");
    ApiError::AuthorizationUnavailable
}

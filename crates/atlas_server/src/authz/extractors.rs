use axum::{
    extract::{FromRequestParts, Path},
    http::request::Parts,
};
use std::collections::HashMap;

use atlas_acta::entities::identity::MemberRole;
use atlas_acta::entities::identity::WorkspaceMembership;
use atlas_core::principal::ApiKeyId;
use atlas_core::principal::UserId;
use atlas_custos::entities::identity::User;

use crate::authz::v2_enforce::{
    effective_authority, enforce, enforced_member_role, required_question, resolve_target,
};
use crate::authz::v2_shadow::{ShadowProbe, V1Outcome, observe};
use crate::config::EnforcementMode;
use crate::{
    auth::middleware::Principal,
    authz::authorized::{
        EntryGate, ReadScopeSet, UserEntry, api_key_can_access_workspace, user_entry,
    },
    error::ApiError,
    persistence::repos::{ApiKeyRepo, UserRepo},
    state::AppState,
};
use atlas_acta_postgres::repos::identity::{
    MembershipRepo, PgMembershipRepo, PgWorkspaceRepo, Workspace, WorkspaceRepo,
};
use atlas_custos_postgres::repos::identity::{PgApiKeyRepo, PgUserRepo};

/// Proof that the request's principal is an authenticated, non-disabled workspace member.
///
/// Extracts the workspace from the `{ws}` path segment and verifies the principal
/// belongs to it. Resolves to the workspace row, the associated user (if a user
/// principal), and the api key id (if an api key principal).
pub struct WorkspaceMember {
    pub workspace: Workspace,
    pub user: Option<User>,
    pub api_key_id: Option<ApiKeyId>,
    pub membership: Option<WorkspaceMembership>,
}

impl FromRequestParts<AppState> for WorkspaceMember {
    type Rejection = ApiError;

    /// The V1 decision, shadowed by the V2 question the route declares
    /// (`v2-e7-s2`) once it is known. The decision is returned unchanged.
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if state.enforce_authorize == EnforcementMode::On {
            return Self::decide_enforced(parts, state).await;
        }

        let mut probe = ShadowProbe::new(state, parts);
        let outcome = Self::decide(parts, state, &mut probe).await;
        observe(state, &probe, V1Outcome::of(&outcome)).await;
        outcome
    }
}

impl WorkspaceMember {
    async fn decide_enforced(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let principal = parts
            .extensions
            .get::<Principal>()
            .cloned()
            .ok_or(ApiError::Unauthorized)?;
        let Path(params): Path<HashMap<String, String>> = Path::from_request_parts(parts, state)
            .await
            .map_err(|_| ApiError::NotFound)?;
        let ws_slug = params.get("ws").ok_or(ApiError::NotFound)?.clone();
        let workspace = PgWorkspaceRepo {
            conn: (*state.db).clone(),
        }
        .find_by_slug(&ws_slug)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?
        .ok_or(ApiError::NotFound)?;

        let user = match &principal {
            Principal::User(user_id) => {
                let user = PgUserRepo {
                    conn: (*state.db).clone(),
                }
                .find_by_id(*user_id)
                .await
                .map_err(|e| ApiError::Internal {
                    message: e.to_string(),
                })?
                .ok_or(ApiError::Unauthorized)?;
                if user.disabled_at.is_some() {
                    return Err(ApiError::Unauthorized);
                }
                Some(user)
            }
            Principal::ApiKey(_) => None,
        };

        let v1_membership = match &principal {
            Principal::User(user_id) => {
                let ctx = atlas_acta::actor::WorkspaceCtx::new(
                    workspace.id,
                    atlas_acta::actor::Actor::User(atlas_acta::actor::UserAttributionId(user_id.0)),
                );
                PgMembershipRepo {
                    conn: (*state.db).clone(),
                }
                .find(&ctx, *user_id)
                .await
                .map_err(|e| ApiError::Internal {
                    message: e.to_string(),
                })?
                .map(|membership| membership.role)
            }
            Principal::ApiKey(_) => None,
        };
        let question = required_question(state, parts)?;
        let target = resolve_target(&question.declared, &params, &workspace, || None)
            .ok_or(ApiError::NotFound)?;
        let enforced = enforce(state, principal.clone(), question, target).await?;
        let (role, _) = effective_authority(state, &enforced.actor, &enforced.target).await?;
        let domain_principal = match &principal {
            Principal::User(uid) => atlas_core::principal::Principal::User(*uid),
            Principal::ApiKey(kid) => atlas_core::principal::Principal::ApiKey(*kid),
        };
        let membership = match &domain_principal {
            atlas_core::principal::Principal::User(user_id) => {
                enforced_member_role(role, v1_membership).map(|role| {
                    let now = chrono::Utc::now();
                    atlas_acta::entities::identity::WorkspaceMembership {
                        id: atlas_acta::ids::MembershipId::new(),
                        workspace_id: workspace.id,
                        user_id: *user_id,
                        role,
                        created_at: now,
                        updated_at: now,
                    }
                })
            }
            atlas_core::principal::Principal::ApiKey(_)
            | atlas_core::principal::Principal::Group(_) => None,
        };

        match principal {
            Principal::User(_) => Ok(WorkspaceMember {
                workspace,
                user,
                api_key_id: None,
                membership,
            }),
            Principal::ApiKey(key_id) => Ok(WorkspaceMember {
                workspace,
                user: None,
                api_key_id: Some(key_id),
                membership: None,
            }),
        }
    }
}

impl WorkspaceMember {
    async fn decide(
        parts: &mut Parts,
        state: &AppState,
        probe: &mut ShadowProbe,
    ) -> Result<Self, ApiError> {
        let principal = parts
            .extensions
            .get::<Principal>()
            .cloned()
            .ok_or(ApiError::Unauthorized)?;
        probe.set_principal(principal.clone());

        let Path(params): Path<HashMap<String, String>> = Path::from_request_parts(parts, state)
            .await
            .map_err(|_| ApiError::NotFound)?;

        let ws_slug = params.get("ws").ok_or(ApiError::NotFound)?.clone();

        let ws_repo = PgWorkspaceRepo {
            conn: (*state.db).clone(),
        };
        let workspace = ws_repo
            .find_by_slug(&ws_slug)
            .await
            .map_err(|e| ApiError::Internal {
                message: e.to_string(),
            })?
            .ok_or(ApiError::NotFound)?;
        probe.set_target(&params, &workspace, || None);

        match principal {
            Principal::User(user_id) => {
                let user_repo = PgUserRepo {
                    conn: (*state.db).clone(),
                };
                let user = user_repo
                    .find_by_id(user_id)
                    .await
                    .map_err(|e| ApiError::Internal {
                        message: e.to_string(),
                    })?
                    .ok_or(ApiError::Unauthorized)?;

                if user.disabled_at.is_some() {
                    return Err(ApiError::Unauthorized);
                }

                let membership =
                    match user_entry(&state.db, &user, &workspace, EntryGate::Membership)
                        .await?
                        .ok_or(ApiError::NotFound)?
                    {
                        UserEntry::Member(membership) => Some(membership),
                        UserEntry::Superadmin | UserEntry::GrantOnly => None,
                    };

                Ok(WorkspaceMember {
                    workspace,
                    user: Some(user),
                    api_key_id: None,
                    membership,
                })
            }
            Principal::ApiKey(key_id) => {
                if !api_key_can_access_workspace(
                    &state.db,
                    key_id,
                    &workspace,
                    EntryGate::Membership,
                )
                .await?
                {
                    return Err(ApiError::NotFound);
                }

                Ok(WorkspaceMember {
                    workspace,
                    user: None,
                    api_key_id: Some(key_id),
                    membership: None,
                })
            }
        }
    }
}

/// Proof that the request's principal has access to the workspace named in the
/// `{ws}` path segment, without imposing a resource role gate.
///
/// Access is granted to any principal that is either a workspace member (any
/// `MemberRole`) or holds at least one grant anywhere in the workspace
/// (workspace-scope, project, folder, document, or board). A principal with no
/// membership and no grant — or a cross-tenant principal — surfaces as
/// `ApiError::NotFound` (concealment; never 403).
///
/// This is the entry gate for the unified search route: per-row visibility is
/// enforced by the SQL permission filter (mirroring `resolve()`), so the gate
/// only needs to confirm the principal belongs to the workspace at all.
pub struct WorkspaceAccess {
    pub principal: atlas_core::principal::Principal,
    pub workspace: Workspace,
    pub membership: Option<atlas_acta::entities::identity::MemberRole>,
    /// True only when a `is_root || is_system_admin` user bypasses the normal
    /// membership/grant gate. Never true for an ApiKey principal.
    /// Consumed by the search route to short-circuit the SQL permission predicate.
    pub bypass: bool,
    /// The API key's read-capability set, present ONLY for an `ApiKey` principal.
    /// `None` for users (and groups): humans have no scope axis and read every
    /// family. The search route uses this to gate cross-family read feeds so an
    /// agent only sees families it holds `{family}:read` on.
    pub read_scopes: Option<ReadScopeSet>,
}

impl FromRequestParts<AppState> for WorkspaceAccess {
    type Rejection = ApiError;

    /// The V1 decision, shadowed by the V2 question the route declares
    /// (`v2-e7-s2`) once it is known. The decision is returned unchanged.
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if state.enforce_authorize == EnforcementMode::On {
            return Self::decide_enforced(parts, state).await;
        }

        let mut probe = ShadowProbe::new(state, parts);
        let outcome = Self::decide(parts, state, &mut probe).await;
        observe(state, &probe, V1Outcome::of(&outcome)).await;
        outcome
    }
}

impl WorkspaceAccess {
    async fn decide_enforced(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let principal = parts
            .extensions
            .get::<Principal>()
            .cloned()
            .ok_or(ApiError::Unauthorized)?;
        let Path(params): Path<HashMap<String, String>> = Path::from_request_parts(parts, state)
            .await
            .map_err(|_| ApiError::NotFound)?;
        let ws_slug = params.get("ws").ok_or(ApiError::NotFound)?.clone();
        let workspace = PgWorkspaceRepo {
            conn: (*state.db).clone(),
        }
        .find_by_slug(&ws_slug)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?
        .ok_or(ApiError::NotFound)?;

        let question = required_question(state, parts)?;
        let target = resolve_target(&question.declared, &params, &workspace, || None)
            .ok_or(ApiError::NotFound)?;
        let enforced = enforce(state, principal.clone(), question, target).await?;
        let (role, _) = effective_authority(state, &enforced.actor, &enforced.target).await?;
        let domain_principal = match &principal {
            Principal::User(uid) => atlas_core::principal::Principal::User(*uid),
            Principal::ApiKey(kid) => atlas_core::principal::Principal::ApiKey(*kid),
        };
        let v1_membership = match &principal {
            Principal::User(user_id) => {
                let ctx = atlas_acta::actor::WorkspaceCtx::new(
                    workspace.id,
                    atlas_acta::actor::Actor::User(atlas_acta::actor::UserAttributionId(user_id.0)),
                );
                PgMembershipRepo {
                    conn: (*state.db).clone(),
                }
                .find(&ctx, *user_id)
                .await
                .map_err(|e| ApiError::Internal {
                    message: e.to_string(),
                })?
                .map(|membership| membership.role)
            }
            Principal::ApiKey(_) => None,
        };
        let membership = enforced_member_role(role, v1_membership);
        let bypass = enforced.actor.is_root;
        let read_scopes = match &principal {
            Principal::User(_) => None,
            Principal::ApiKey(key_id) => {
                let key = PgApiKeyRepo {
                    conn: (*state.db).clone(),
                }
                .get_by_id(*key_id)
                .await
                .map_err(|e| ApiError::Internal {
                    message: e.to_string(),
                })?
                .ok_or(ApiError::NotFound)?;
                Some(ReadScopeSet::from_scopes(&key.scopes))
            }
        };

        Ok(WorkspaceAccess {
            principal: domain_principal,
            workspace,
            membership,
            bypass,
            read_scopes,
        })
    }
}

impl WorkspaceAccess {
    async fn decide(
        parts: &mut Parts,
        state: &AppState,
        probe: &mut ShadowProbe,
    ) -> Result<Self, ApiError> {
        let principal = parts
            .extensions
            .get::<Principal>()
            .cloned()
            .ok_or(ApiError::Unauthorized)?;
        probe.set_principal(principal.clone());

        let Path(params): Path<HashMap<String, String>> = Path::from_request_parts(parts, state)
            .await
            .map_err(|_| ApiError::NotFound)?;

        let ws_slug = params.get("ws").ok_or(ApiError::NotFound)?.clone();

        let ws_repo = PgWorkspaceRepo {
            conn: (*state.db).clone(),
        };
        let workspace = ws_repo
            .find_by_slug(&ws_slug)
            .await
            .map_err(|e| ApiError::Internal {
                message: e.to_string(),
            })?
            .ok_or(ApiError::NotFound)?;
        probe.set_target(&params, &workspace, || None);

        match principal {
            Principal::User(user_id) => {
                let user_repo = PgUserRepo {
                    conn: (*state.db).clone(),
                };
                let user = user_repo
                    .find_by_id(user_id)
                    .await
                    .map_err(|e| ApiError::Internal {
                        message: e.to_string(),
                    })?
                    .ok_or(ApiError::Unauthorized)?;

                if user.disabled_at.is_some() {
                    return Err(ApiError::Unauthorized);
                }

                // bypass = true signals the search SQL to short-circuit the permission predicate.
                let (membership, bypass) =
                    match user_entry(&state.db, &user, &workspace, EntryGate::MembershipOrGrant)
                        .await?
                        .ok_or(ApiError::NotFound)?
                    {
                        UserEntry::Superadmin => (
                            Some(atlas_acta::entities::identity::MemberRole::Admin),
                            true,
                        ),
                        UserEntry::Member(membership) => (Some(membership.role), false),
                        UserEntry::GrantOnly => (None, false),
                    };

                Ok(WorkspaceAccess {
                    principal: atlas_core::principal::Principal::User(user_id),
                    workspace,
                    membership,
                    bypass,
                    read_scopes: None,
                })
            }
            Principal::ApiKey(key_id) => {
                if !api_key_can_access_workspace(
                    &state.db,
                    key_id,
                    &workspace,
                    EntryGate::MembershipOrGrant,
                )
                .await?
                {
                    return Err(ApiError::NotFound);
                }

                // Load the key once to derive its read-capability set; the search
                // route gates cross-family read feeds on this so an agent only sees
                // families it holds `{family}:read` on.
                let key_repo = PgApiKeyRepo {
                    conn: (*state.db).clone(),
                };
                let key = key_repo
                    .get_by_id(key_id)
                    .await
                    .map_err(|e| ApiError::Internal {
                        message: e.to_string(),
                    })?
                    .ok_or(ApiError::NotFound)?;

                Ok(WorkspaceAccess {
                    principal: atlas_core::principal::Principal::ApiKey(key_id),
                    workspace,
                    membership: None,
                    bypass: false,
                    read_scopes: Some(ReadScopeSet::from_scopes(&key.scopes)),
                })
            }
        }
    }
}

/// Proof that the request's principal is an authenticated user with `is_root = true`.
pub struct RequireUserAdmin {
    pub user: User,
}

impl FromRequestParts<AppState> for RequireUserAdmin {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let principal = parts
            .extensions
            .get::<Principal>()
            .cloned()
            .ok_or(ApiError::Unauthorized)?;

        let user_id = match principal {
            Principal::User(uid) => uid,
            Principal::ApiKey(_) => {
                return Err(ApiError::Forbidden {
                    message: "API keys cannot perform admin actions".into(),
                });
            }
        };

        let user_repo = PgUserRepo {
            conn: (*state.db).clone(),
        };
        let user = user_repo
            .find_by_id(user_id)
            .await
            .map_err(|e| ApiError::Internal {
                message: e.to_string(),
            })?
            .ok_or(ApiError::Unauthorized)?;

        if user.disabled_at.is_some() {
            return Err(ApiError::Unauthorized);
        }

        if !(user.is_root || user.is_system_admin) {
            return Err(ApiError::Forbidden {
                message: "Admin access required".into(),
            });
        }

        Ok(RequireUserAdmin { user })
    }
}

/// Proof that the request's principal is an authenticated user with `is_root = true`.
///
/// This is the break-glass guard for operations that only the single root account
/// may perform — specifically, promoting and demoting system-admins. A system-admin
/// cannot satisfy this extractor; only `is_root` passes.
pub struct RequireRoot {
    pub user: User,
}

impl FromRequestParts<AppState> for RequireRoot {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let principal = parts
            .extensions
            .get::<Principal>()
            .cloned()
            .ok_or(ApiError::Unauthorized)?;

        let user_id = match principal {
            Principal::User(uid) => uid,
            Principal::ApiKey(_) => {
                return Err(ApiError::Forbidden {
                    message: "API keys cannot perform root-only actions".into(),
                });
            }
        };

        let user_repo = PgUserRepo {
            conn: (*state.db).clone(),
        };
        let user = user_repo
            .find_by_id(user_id)
            .await
            .map_err(|e| ApiError::Internal {
                message: e.to_string(),
            })?
            .ok_or(ApiError::Unauthorized)?;

        if user.disabled_at.is_some() {
            return Err(ApiError::Unauthorized);
        }

        if !user.is_root {
            return Err(ApiError::Forbidden {
                message: "Root access required".into(),
            });
        }

        Ok(RequireRoot { user })
    }
}

/// Which class of caller the `WorkspaceOwnerOrAdmin` extractor resolved.
///
/// Break-glass (`is_root || is_system_admin`) can manage any workspace regardless of
/// membership. Owner and Admin are workspace-role–bound. The handler uses this to enforce
/// the per-action permission matrix without re-loading the caller's membership.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallerClass {
    BreakGlass,
    Owner,
    Admin,
}

/// Proof that the caller may perform member-management actions in the workspace.
///
/// Structural gate for `PATCH` and `DELETE` on `/api/workspaces/{ws}/members/{user_id}`.
/// It resolves one of three caller classes:
/// - `BreakGlass`: `user.is_root || user.is_system_admin` — no membership required in
///   this workspace; can act on any workspace.
/// - `Owner`: caller has `MemberRole::Owner` in this workspace.
/// - `Admin`: caller has `MemberRole::Admin` in this workspace.
///
/// Rejected cases:
/// - No `Principal` extension → 401 Unauthorized.
/// - `Principal::ApiKey` → 403 (api keys cannot manage members).
/// - User with `MemberRole::Member` or no membership (and not break-glass) → 403.
pub struct WorkspaceOwnerOrAdmin {
    pub workspace: Workspace,
    pub caller_user_id: UserId,
    pub caller_class: CallerClass,
    /// Whether the caller is the root user. `CallerClass::BreakGlass` covers both
    /// root and system-admins, so this is the only way to distinguish the two;
    /// member-management routes use it to protect the root user from a non-root
    /// caller. A workspace-role caller (`Owner`/`Admin`) is never root.
    pub caller_is_root: bool,
}

impl FromRequestParts<AppState> for WorkspaceOwnerOrAdmin {
    type Rejection = ApiError;

    /// The V1 decision, shadowed by the V2 question the route declares
    /// (`v2-e7-s2`) once it is known. The decision is returned unchanged.
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if state.enforce_authorize == EnforcementMode::On {
            return Self::decide_enforced(parts, state).await;
        }

        let mut probe = ShadowProbe::new(state, parts);
        let outcome = Self::decide(parts, state, &mut probe).await;
        observe(state, &probe, V1Outcome::of(&outcome)).await;
        outcome
    }
}

impl WorkspaceOwnerOrAdmin {
    async fn decide_enforced(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let principal = parts
            .extensions
            .get::<Principal>()
            .cloned()
            .ok_or(ApiError::Unauthorized)?;
        let user_id = match principal {
            Principal::User(uid) => uid,
            Principal::ApiKey(_) => {
                return Err(ApiError::Forbidden {
                    message: "API keys cannot manage workspace members".into(),
                });
            }
        };
        let Path(params): Path<HashMap<String, String>> = Path::from_request_parts(parts, state)
            .await
            .map_err(|_| ApiError::NotFound)?;
        let ws_slug = params.get("ws").ok_or(ApiError::NotFound)?.clone();
        let workspace = PgWorkspaceRepo {
            conn: (*state.db).clone(),
        }
        .find_by_slug(&ws_slug)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?
        .ok_or(ApiError::NotFound)?;

        let question = required_question(state, parts)?;
        let target = resolve_target(&question.declared, &params, &workspace, || None)
            .ok_or(ApiError::NotFound)?;
        let enforced = enforce(state, Principal::User(user_id), question, target).await?;
        let (_, owner) = effective_authority(state, &enforced.actor, &enforced.target).await?;
        let caller_is_root = enforced.actor.is_root;
        let caller_class = if caller_is_root {
            CallerClass::BreakGlass
        } else if owner {
            CallerClass::Owner
        } else {
            CallerClass::Admin
        };

        Ok(WorkspaceOwnerOrAdmin {
            workspace,
            caller_user_id: user_id,
            caller_class,
            caller_is_root,
        })
    }
}

impl WorkspaceOwnerOrAdmin {
    async fn decide(
        parts: &mut Parts,
        state: &AppState,
        probe: &mut ShadowProbe,
    ) -> Result<Self, ApiError> {
        let principal = parts
            .extensions
            .get::<Principal>()
            .cloned()
            .ok_or(ApiError::Unauthorized)?;
        probe.set_principal(principal.clone());

        let user_id = match principal {
            Principal::User(uid) => uid,
            Principal::ApiKey(_) => {
                return Err(ApiError::Forbidden {
                    message: "API keys cannot manage workspace members".into(),
                });
            }
        };

        let Path(params): Path<HashMap<String, String>> = Path::from_request_parts(parts, state)
            .await
            .map_err(|_| ApiError::NotFound)?;

        let ws_slug = params.get("ws").ok_or(ApiError::NotFound)?.clone();

        let user_repo = PgUserRepo {
            conn: (*state.db).clone(),
        };
        let user = user_repo
            .find_by_id(user_id)
            .await
            .map_err(|e| ApiError::Internal {
                message: e.to_string(),
            })?
            .ok_or(ApiError::Unauthorized)?;

        if user.disabled_at.is_some() {
            return Err(ApiError::Unauthorized);
        }

        let ws_repo = PgWorkspaceRepo {
            conn: (*state.db).clone(),
        };
        let workspace = ws_repo
            .find_by_slug(&ws_slug)
            .await
            .map_err(|e| ApiError::Internal {
                message: e.to_string(),
            })?
            .ok_or(ApiError::NotFound)?;
        probe.set_target(&params, &workspace, || None);

        if user.is_root || user.is_system_admin {
            return Ok(WorkspaceOwnerOrAdmin {
                workspace,
                caller_user_id: user_id,
                caller_class: CallerClass::BreakGlass,
                caller_is_root: user.is_root,
            });
        }

        let membership_repo = PgMembershipRepo {
            conn: (*state.db).clone(),
        };
        let ctx = atlas_acta::actor::WorkspaceCtx::new(
            workspace.id,
            atlas_acta::actor::Actor::User(atlas_acta::actor::UserAttributionId(user_id.0)),
        );
        let membership =
            membership_repo
                .find(&ctx, user_id)
                .await
                .map_err(|e| ApiError::Internal {
                    message: e.to_string(),
                })?;

        let caller_class = match membership.map(|m| m.role) {
            Some(MemberRole::Owner) => CallerClass::Owner,
            Some(MemberRole::Admin) => CallerClass::Admin,
            Some(MemberRole::Member) | None => {
                return Err(ApiError::Forbidden {
                    message: "Only workspace owners and admins can manage members".into(),
                });
            }
        };

        Ok(WorkspaceOwnerOrAdmin {
            workspace,
            caller_user_id: user_id,
            caller_class,
            caller_is_root: false,
        })
    }
}

#[allow(dead_code)]
fn user_id_unused(_: UserId) {}

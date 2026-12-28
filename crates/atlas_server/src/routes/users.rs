use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
};
use chrono::{Duration, Utc};
use sea_orm::TransactionTrait;

use atlas_acta::actor::Actor;
use atlas_acta::entities::identity::MemberRole;
use atlas_api::dtos::{
    ActivationLinkResponse, CreateUserRequest, CreateUserResponse, ResetPasswordRequest,
    SetSystemAdminRequest, UserDto, UserMembershipDto,
};
use atlas_core::principal::UserId;
use atlas_custos::entities::authorization::GrantRecord;
use atlas_custos::entities::identity::NewUser;
use atlas_custos::entities::security_audit::NewSecurityAuditEvent;
use atlas_custos::entities::security_audit::SecurityAction;
use atlas_custos::ids::PrincipalId;

use crate::{
    auth::tokens::{generate_session_token, hash_token},
    authz::{RequireRoot, RequireUserAdmin, v2_access},
    error::ApiError,
    persistence::repos::{ActivationTokenRepo, SessionRepo, UserRepo},
    state::AppState,
};
use atlas_acta_postgres::repos::identity::{PgWorkspaceRepo, WorkspaceRepo};
use atlas_custos_postgres::repos::identity::{PgActivationTokenRepo, PgSessionRepo, PgUserRepo};
use atlas_custos_postgres::repos::security_audit::PgSecurityAuditRepo;

/// How long an activation token remains valid.
const ACTIVATION_TOKEN_TTL_DAYS: i64 = 7;

#[utoipa::path(
    get,
    path = "/users",
    tag = "users",
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "All users (active and disabled)", body = [UserDto]),
        (status = 401, description = "Unauthenticated"),
        (status = 403, description = "Not a root/admin user"),
    )
)]
pub(crate) async fn list_users(
    _admin: RequireUserAdmin,
    State(state): State<AppState>,
) -> Result<Json<Vec<UserDto>>, ApiError> {
    let user_repo = PgUserRepo {
        conn: (*state.db).clone(),
    };

    let users = user_repo.list().await.map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    let dtos = users.iter().map(user_to_dto).collect();
    Ok(Json(dtos))
}

#[utoipa::path(
    post,
    path = "/users",
    tag = "users",
    security(("bearer_auth" = [])),
    request_body = CreateUserRequest,
    responses(
        (status = 201, description = "Pending user created with activation link", body = CreateUserResponse),
        (status = 401, description = "Unauthenticated"),
        (status = 403, description = "Not a root/admin user"),
        (status = 422, description = "Workspace not found, or role=owner"),
    )
)]
pub(crate) async fn create_user(
    admin: RequireUserAdmin,
    State(state): State<AppState>,
    Json(body): Json<CreateUserRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let role = parse_member_role(&body.role)?;

    let ws_repo = PgWorkspaceRepo {
        conn: (*state.db).clone(),
    };

    let workspace = ws_repo
        .find_by_slug(&body.workspace)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?
        .ok_or_else(|| ApiError::InvalidInput {
            message: format!("workspace '{}' not found", body.workspace),
        })?;

    let plaintext = generate_session_token();
    let token_hash = hash_token(&plaintext);
    let expires_at = Utc::now() + Duration::days(ACTIVATION_TOKEN_TTL_DAYS);

    // The user, membership, and activation-token writes are one atomic unit: a
    // partial failure would otherwise leave an orphaned pending user with no
    // membership or no usable activation link.
    let (user, v2_grant) = create_pending_user_txn(
        &state,
        NewUser {
            username: body.username,
            display_name: body.display_name,
            email: body.email,
            password_hash: None,
            is_root: false,
            is_system_admin: false,
        },
        workspace.id,
        admin.user.id,
        role,
        &token_hash,
        expires_at,
    )
    .await?;

    if let Some(grant) = &v2_grant {
        let actor = atlas_core::principal::Principal::User(admin.user.id);
        v2_access::audit_delegation(&state, "create_user", &actor, grant);
    }

    let activation_link = build_activation_link(state.server_url.as_deref(), &plaintext);

    let response = CreateUserResponse {
        user: user_to_dto(&user),
        activation_link,
    };

    Ok((StatusCode::CREATED, Json(response)))
}

#[utoipa::path(
    post,
    path = "/users/{user_id}/activation-link",
    tag = "users",
    security(("bearer_auth" = [])),
    params(("user_id" = uuid::Uuid, Path, description = "User ID")),
    responses(
        (status = 200, description = "Fresh activation link issued", body = ActivationLinkResponse),
        (status = 401, description = "Unauthenticated"),
        (status = 403, description = "Not a root/admin user"),
        (status = 409, description = "User is already activated"),
    )
)]
pub(crate) async fn regenerate_activation_link(
    admin: RequireUserAdmin,
    State(state): State<AppState>,
    Path(user_id): Path<uuid::Uuid>,
) -> Result<Json<ActivationLinkResponse>, ApiError> {
    let user_id = UserId(user_id);

    let user_repo = PgUserRepo {
        conn: (*state.db).clone(),
    };
    let token_repo = PgActivationTokenRepo {
        conn: (*state.db).clone(),
    };

    let user = user_repo
        .find_by_id(user_id)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?
        .ok_or(ApiError::NotFound)?;

    if user.activated_at.is_some() {
        return Err(ApiError::Conflict);
    }

    token_repo
        .invalidate_unconsumed_for_user(user_id)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?;

    let plaintext = generate_session_token();
    let token_hash = hash_token(&plaintext);
    let expires_at = Utc::now() + Duration::days(ACTIVATION_TOKEN_TTL_DAYS);

    let txn = (*state.db).begin().await.map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    {
        use sea_orm::ConnectionTrait;
        txn.execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "INSERT INTO custos.user_activation_tokens \
                (id, user_id, token_hash, expires_at, consumed_at, created_at) \
             VALUES ($1, $2, $3, $4, NULL, $5)",
            [
                atlas_custos::ids::ActivationTokenId::new().0.into(),
                user_id.0.into(),
                token_hash.into(),
                expires_at.into(),
                Utc::now().into(),
            ],
        ))
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?;
    }

    PgSecurityAuditRepo::append_in(
        &txn,
        NewSecurityAuditEvent {
            workspace_id: None,
            actor: Actor::User(atlas_acta::actor::UserAttributionId(admin.user.id.0)),
            action: SecurityAction::UserActivationRegenerated,
            target_type: "user".to_string(),
            target_id: Some(user_id.0),
            metadata: serde_json::json!({}),
        },
    )
    .await
    .map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    txn.commit().await.map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    let activation_link = build_activation_link(state.server_url.as_deref(), &plaintext);

    Ok(Json(ActivationLinkResponse { activation_link }))
}

#[utoipa::path(
    post,
    path = "/users/{user_id}/disable",
    tag = "users",
    security(("bearer_auth" = [])),
    params(("user_id" = uuid::Uuid, Path, description = "User ID")),
    responses(
        (status = 204, description = "User disabled"),
        (status = 401, description = "Unauthenticated"),
        (status = 403, description = "Not a root/admin user, or target is protected"),
    )
)]
pub(crate) async fn disable_user(
    admin: RequireUserAdmin,
    State(state): State<AppState>,
    Path(user_id): Path<uuid::Uuid>,
) -> Result<StatusCode, ApiError> {
    let user_id = UserId(user_id);

    // Self-protection wins unconditionally — even a root/global-admin cannot
    // disable themselves. Another admin must do it.
    if admin.user.id == user_id {
        return Err(ApiError::Forbidden {
            message: "you cannot disable your own account; ask another admin".into(),
        });
    }

    let user_repo = PgUserRepo {
        conn: (*state.db).clone(),
    };
    let session_repo = PgSessionRepo {
        conn: (*state.db).clone(),
    };

    // A non-root system-admin may not disable a root or another system-admin.
    // Root bypasses this check and can disable any non-self target.
    if !admin.user.is_root {
        let target = user_repo
            .find_by_id(user_id)
            .await
            .map_err(|e| ApiError::Internal {
                message: e.to_string(),
            })?
            .ok_or(ApiError::NotFound)?;

        if target.is_root || target.is_system_admin {
            return Err(ApiError::Forbidden {
                message: "Cannot disable a root or system-admin user".into(),
            });
        }
    }

    let txn = (*state.db).begin().await.map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    PgUserRepo::disable_in(&txn, user_id)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?;

    PgSecurityAuditRepo::append_in(
        &txn,
        NewSecurityAuditEvent {
            workspace_id: None,
            actor: Actor::User(atlas_acta::actor::UserAttributionId(admin.user.id.0)),
            action: SecurityAction::UserDisabled,
            target_type: "user".to_string(),
            target_id: Some(user_id.0),
            metadata: serde_json::json!({}),
        },
    )
    .await
    .map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    txn.commit().await.map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    session_repo
        .revoke_all_for_user(user_id)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?;

    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/users/{user_id}/enable",
    tag = "users",
    security(("bearer_auth" = [])),
    params(("user_id" = uuid::Uuid, Path, description = "User ID")),
    responses(
        (status = 204, description = "User enabled"),
        (status = 401, description = "Unauthenticated"),
        (status = 403, description = "Not a root/admin user, or target is protected"),
    )
)]
pub(crate) async fn enable_user(
    admin: RequireUserAdmin,
    State(state): State<AppState>,
    Path(user_id): Path<uuid::Uuid>,
) -> Result<StatusCode, ApiError> {
    let user_id = UserId(user_id);

    // Self-protection wins unconditionally — even a root/global-admin cannot
    // enable themselves. Another admin must do it.
    if admin.user.id == user_id {
        return Err(ApiError::Forbidden {
            message: "you cannot enable your own account; ask another admin".into(),
        });
    }

    // A non-root system-admin may not enable a root or another system-admin,
    // mirroring the disable/reset-password target protection. Root bypasses
    // this check and can enable any non-self target.
    if !admin.user.is_root {
        let user_repo = PgUserRepo {
            conn: (*state.db).clone(),
        };

        let target = user_repo
            .find_by_id(user_id)
            .await
            .map_err(|e| ApiError::Internal {
                message: e.to_string(),
            })?
            .ok_or(ApiError::NotFound)?;

        if target.is_root || target.is_system_admin {
            return Err(ApiError::Forbidden {
                message: "Cannot enable a root or system-admin user".into(),
            });
        }
    }

    let txn = (*state.db).begin().await.map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    PgUserRepo::enable_in(&txn, user_id)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?;

    PgSecurityAuditRepo::append_in(
        &txn,
        NewSecurityAuditEvent {
            workspace_id: None,
            actor: Actor::User(atlas_acta::actor::UserAttributionId(admin.user.id.0)),
            action: SecurityAction::UserEnabled,
            target_type: "user".to_string(),
            target_id: Some(user_id.0),
            metadata: serde_json::json!({}),
        },
    )
    .await
    .map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    txn.commit().await.map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/users/{user_id}/reset-password",
    tag = "users",
    security(("bearer_auth" = [])),
    params(("user_id" = uuid::Uuid, Path, description = "User ID")),
    request_body = ResetPasswordRequest,
    responses(
        (status = 204, description = "Password reset and all sessions revoked"),
        (status = 401, description = "Unauthenticated"),
        (status = 403, description = "Not a root/admin user, or target is protected"),
        (status = 422, description = "New password too short"),
    )
)]
pub(crate) async fn reset_password(
    admin: RequireUserAdmin,
    State(state): State<AppState>,
    Path(user_id): Path<uuid::Uuid>,
    Json(body): Json<ResetPasswordRequest>,
) -> Result<StatusCode, ApiError> {
    let user_id = UserId(user_id);

    use crate::auth::password;

    crate::routes::validation::validate_password_strength(&body.new_password)?;

    let new_hash = password::hash(body.new_password)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?;

    let user_repo = PgUserRepo {
        conn: (*state.db).clone(),
    };
    let session_repo = PgSessionRepo {
        conn: (*state.db).clone(),
    };

    // A non-root system-admin may not reset the password of a root or another system-admin.
    if !admin.user.is_root {
        let target = user_repo
            .find_by_id(user_id)
            .await
            .map_err(|e| ApiError::Internal {
                message: e.to_string(),
            })?
            .ok_or(ApiError::NotFound)?;

        if target.is_root || target.is_system_admin {
            return Err(ApiError::Forbidden {
                message: "Cannot reset the password of a root or system-admin user".into(),
            });
        }
    }

    let txn = (*state.db).begin().await.map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    PgUserRepo::set_password_hash_in(&txn, user_id, new_hash)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?;

    PgSecurityAuditRepo::append_in(
        &txn,
        NewSecurityAuditEvent {
            workspace_id: None,
            actor: Actor::User(atlas_acta::actor::UserAttributionId(admin.user.id.0)),
            action: SecurityAction::UserPasswordReset,
            target_type: "user".to_string(),
            target_id: Some(user_id.0),
            metadata: serde_json::json!({}),
        },
    )
    .await
    .map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    txn.commit().await.map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    session_repo
        .revoke_all_for_user(user_id)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?;

    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/users/{user_id}/system-admin",
    tag = "users",
    security(("bearer_auth" = [])),
    params(("user_id" = uuid::Uuid, Path, description = "User ID")),
    request_body = SetSystemAdminRequest,
    responses(
        (status = 200, description = "User system-admin status updated", body = UserDto),
        (status = 400, description = "Cannot target self or a root user"),
        (status = 401, description = "Unauthenticated"),
        (status = 403, description = "Root access required"),
    )
)]
pub(crate) async fn set_system_admin(
    root: RequireRoot,
    State(state): State<AppState>,
    Path(user_id): Path<uuid::Uuid>,
    Json(body): Json<SetSystemAdminRequest>,
) -> Result<Json<UserDto>, ApiError> {
    let target_id = UserId(user_id);

    if target_id == root.user.id {
        return Err(ApiError::BadRequest {
            message: "Cannot change system-admin status of yourself".into(),
        });
    }

    let user_repo = PgUserRepo {
        conn: (*state.db).clone(),
    };

    let target = user_repo
        .find_by_id(target_id)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?
        .ok_or(ApiError::NotFound)?;

    if target.is_root {
        return Err(ApiError::BadRequest {
            message: "Cannot change system-admin status of a root user".into(),
        });
    }

    let txn = (*state.db).begin().await.map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    let updated = PgUserRepo::set_system_admin_in(&txn, target_id, body.is_system_admin)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?;

    PgSecurityAuditRepo::append_in(
        &txn,
        NewSecurityAuditEvent {
            workspace_id: None,
            actor: Actor::User(atlas_acta::actor::UserAttributionId(root.user.id.0)),
            action: SecurityAction::UserSystemAdminSet,
            target_type: "user".to_string(),
            target_id: Some(target_id.0),
            metadata: serde_json::json!({ "is_system_admin": body.is_system_admin }),
        },
    )
    .await
    .map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    txn.commit().await.map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    Ok(Json(user_to_dto(&updated)))
}

#[utoipa::path(
    get,
    path = "/users/{user_id}/memberships",
    tag = "users",
    security(("bearer_auth" = [])),
    params(("user_id" = uuid::Uuid, Path, description = "User ID")),
    responses(
        (status = 200, description = "Workspaces the user belongs to, with role", body = [UserMembershipDto]),
        (status = 401, description = "Unauthenticated"),
        (status = 403, description = "Not a root/admin user"),
        (status = 404, description = "User not found"),
    )
)]
pub(crate) async fn list_user_memberships(
    _admin: RequireUserAdmin,
    State(state): State<AppState>,
    Path(user_id): Path<uuid::Uuid>,
) -> Result<Json<Vec<UserMembershipDto>>, ApiError> {
    let user_id = UserId(user_id);

    let user_repo = PgUserRepo {
        conn: (*state.db).clone(),
    };
    let ws_repo = PgWorkspaceRepo {
        conn: (*state.db).clone(),
    };

    user_repo
        .find_by_id(user_id)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?
        .ok_or(ApiError::NotFound)?;

    let memberships = ws_repo
        .list_memberships_for_user(user_id)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?;

    let dtos = memberships
        .into_iter()
        .map(|(workspace, role)| UserMembershipDto {
            workspace_slug: workspace.slug,
            workspace_name: workspace.name,
            role: role.as_str().to_string(),
        })
        .collect();

    Ok(Json(dtos))
}

/// Parses a membership role string. Only "admin" and "member" are accepted;
/// "owner" is explicitly rejected with 422 to prevent privilege escalation.
fn parse_member_role(role: &str) -> Result<MemberRole, ApiError> {
    match role {
        "admin" => Ok(MemberRole::Admin),
        "member" => Ok(MemberRole::Member),
        "owner" => Err(ApiError::InvalidInput {
            message: "role 'owner' is not permitted when inviting a user; use 'admin' or 'member'"
                .into(),
        }),
        other => Err(ApiError::InvalidInput {
            message: format!("unknown role '{other}'; use 'admin' or 'member'"),
        }),
    }
}

/// Creates a pending user, its workspace membership, and its activation token
/// in a single database transaction.
///
/// Atomicity invariant: all three writes commit together or not at all. A
/// failure after the user INSERT must never leave an orphaned pending user
/// without a membership or a usable activation link, so they share one txn.
///
/// A unique-constraint violation on the username (`users_username_lower_uq`) is
/// mapped to a 409 Conflict rather than a 500. The DB constraint is the only
/// gate: a `find_by_username` pre-check is deliberately avoided because it would
/// create a username-enumeration oracle.
#[allow(clippy::too_many_arguments)]
async fn create_pending_user_txn(
    state: &AppState,
    new: NewUser,
    workspace_id: atlas_acta::ids::WorkspaceId,
    actor_user_id: UserId,
    role: MemberRole,
    token_hash: &str,
    token_expires_at: chrono::DateTime<Utc>,
) -> Result<(atlas_custos::entities::identity::User, Option<GrantRecord>), ApiError> {
    use atlas_acta::ids::MembershipId;
    use atlas_custos::ids::ActivationTokenId;
    use sea_orm::{ConnectionTrait, Statement, TransactionTrait};

    let user_id = UserId::new();
    let now = Utc::now();

    let txn = (*state.db).begin().await.map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    // The user principal is the user row itself (`principal_id = users.id`),
    // created in this same transaction per the E4-S1 sync discipline.
    let user_insert = async {
        txn.execute_raw(Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "INSERT INTO custos.principals \
                (id, kind, display_name, deactivated_at) \
             VALUES ($1, 'user', $2, NULL)",
            [user_id.0.into(), new.display_name.clone().into()],
        ))
        .await?;
        txn.execute_raw(Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "INSERT INTO custos.users \
                (id, username, display_name, email, password_hash, is_root, is_system_admin, \
                 disabled_at, activated_at, created_at, updated_at, principal_id) \
             VALUES ($1, $2, $3, $4, NULL, $5, $6, NULL, NULL, $7, $8, $1)",
            [
                user_id.0.into(),
                new.username.into(),
                new.display_name.into(),
                new.email.into(),
                new.is_root.into(),
                new.is_system_admin.into(),
                now.into(),
                now.into(),
            ],
        ))
        .await
    }
    .await;

    if let Err(err) = user_insert {
        if let Err(rollback_err) = txn.rollback().await {
            tracing::warn!(error = %rollback_err, "create_pending_user: rollback failed");
        }

        if is_unique_violation(&err) {
            return Err(ApiError::Domain(
                atlas_core::error::DomainError::AlreadyExists {
                    message: "a user with this username already exists".into(),
                },
            ));
        }

        return Err(ApiError::Internal {
            message: err.to_string(),
        });
    }

    let membership_id = MembershipId::new();
    txn.execute_raw(Statement::from_sql_and_values(
        sea_orm::DatabaseBackend::Postgres,
        "INSERT INTO acta.workspace_memberships \
            (id, workspace_id, user_id, role, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6)",
        [
            membership_id.0.into(),
            workspace_id.0.into(),
            user_id.0.into(),
            role.as_str().into(),
            now.into(),
            now.into(),
        ],
    ))
    .await
    .map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    let v2_grant = v2_access::membership_written(
        &txn,
        &state.registry,
        workspace_id,
        user_id,
        role.clone(),
        PrincipalId::from(actor_user_id),
    )
    .await?;

    let token_id = ActivationTokenId::new();
    txn.execute_raw(Statement::from_sql_and_values(
        sea_orm::DatabaseBackend::Postgres,
        "INSERT INTO custos.user_activation_tokens \
            (id, user_id, token_hash, expires_at, consumed_at, created_at) \
         VALUES ($1, $2, $3, $4, NULL, $5)",
        [
            token_id.0.into(),
            user_id.0.into(),
            token_hash.into(),
            token_expires_at.into(),
            now.into(),
        ],
    ))
    .await
    .map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    PgSecurityAuditRepo::append_in(
        &txn,
        NewSecurityAuditEvent {
            workspace_id: None,
            actor: Actor::User(atlas_acta::actor::UserAttributionId(actor_user_id.0)),
            action: SecurityAction::UserCreated,
            target_type: "user".to_string(),
            target_id: Some(user_id.0),
            metadata: serde_json::json!({
                "workspace_id": workspace_id.0.to_string(),
                "initial_role": role.as_str(),
            }),
        },
    )
    .await
    .map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    txn.commit().await.map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    let user_repo = PgUserRepo {
        conn: (*state.db).clone(),
    };

    let user = user_repo
        .find_by_id(user_id)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?
        .ok_or(ApiError::Internal {
            message: "user not found after create commit".into(),
        })?;

    Ok((user, v2_grant))
}

/// Detects a Postgres unique-constraint violation (SQLSTATE 23505) from a
/// sea-orm error, including the case sea-orm has already classified.
fn is_unique_violation(err: &sea_orm::DbErr) -> bool {
    use sea_orm::{RuntimeErr, SqlErr};

    if matches!(err.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) {
        return true;
    }

    matches!(
        err,
        sea_orm::DbErr::Query(RuntimeErr::SqlxError(e))
            if e.as_database_error()
                .and_then(|db| db.code())
                .as_deref()
                == Some("23505")
    )
}

/// Builds the activation link path from a plaintext token.
///
/// `server_url` comes from `PlatformConfig`'s `ATLAS_SERVER_URL`, threaded
/// through `AppState`, when set; otherwise the link is a bare path so the
/// web layer can prefix it.
fn build_activation_link(server_url: Option<&str>, plaintext: &str) -> String {
    let base = server_url.unwrap_or_default();
    format!("{base}/activate/{plaintext}")
}

pub(crate) fn user_to_dto(user: &atlas_custos::entities::identity::User) -> UserDto {
    UserDto {
        id: user.id.0,
        username: user.username.clone(),
        display_name: user.display_name.clone(),
        email: user.email.clone(),
        is_root: user.is_root,
        is_system_admin: user.is_system_admin,
        disabled_at: user.disabled_at,
        activated_at: user.activated_at,
        created_at: user.created_at,
        updated_at: user.updated_at,
    }
}

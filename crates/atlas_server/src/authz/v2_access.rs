//! Dual-write of Acta's V1 access management to V2 rows (`v2-e7-s4`,
//! ACTA-WS-2..4).
//!
//! Every V1 write that changes who may do what in a workspace (a membership
//! added, re-roled or removed; a permission grant created or revoked; a
//! project's visibility set) also writes the V2 rows the cutover will read,
//! inside the same transaction as the V1 row:
//!
//! - `owner` membership: `workspaces.owner_principal_id`, a grant of the
//!   custom role `acta:workspace-owner` on the workspace, and a projection
//!   row; `admin`: a grant of the custom role `acta:workspace-admin` on the
//!   workspace and a projection row; `member`: a projection row only (the
//!   `members` principal set is derived from `workspace_memberships`, so
//!   membership needs no grant). Membership grants are custom roles and
//!   shares are built-in roles, so the two never collide on the workspace.
//! - A V1 permission grant `(subject, resource, role)`: a V2 grant of
//!   `role@1` on the same `ResourceRef`, the subject being the user's
//!   principal, an agent key's principal, or the group. A grant to a
//!   personal key has no V2 twin: its principal is the owner's, whose own
//!   grants it would replace.
//! - Project visibility `workspace(role)`: a grant of `role@1` on the
//!   project to the workspace's `members` set; `private` (and `public`,
//!   MIG-4) revokes it.
//!
//! V1 keeps deciding every request. The V2 delegation check (GRANT-3
//! through `can_delegate`) runs in audit mode only, detached after the
//! commit: a would-be refusal is logged and counted, never returned,
//! because the actor's V2 authority lags V1's until the backfill
//! (D-E7S4-5).

use std::collections::BTreeSet;
use std::time::Duration;

use metrics::counter;
use sea_orm::{ConnectionTrait, DatabaseConnection, TransactionTrait};
use uuid::Uuid;

use atlas_acta::entities::identity::MemberRole;
use atlas_acta::ids::WorkspaceId;
use atlas_acta::permissions::{Visibility, VisibilityRole};
use atlas_acta_postgres::repos::identity::{PgWorkspaceMemberProjection, PgWorkspaceRepo};
use atlas_core::ids::{ActionId, PrincipalSetId, ResourceRef};
use atlas_core::principal::{ApiKeyId, GroupId, Principal, UserId};
use atlas_core::registry::{ComponentId, Registry};
use atlas_custos::entities::authorization::{
    CustomRole, GrantAuthority, GrantId, GrantRecord, NewCustomRole, NewGrantRecord, RoleId,
    SubjectRecord, TargetRecord,
};
use atlas_custos::entities::permissions::ResourceRole;
use atlas_custos::entities::principals::PrincipalKind;
use atlas_custos::eval::{DelegationRefused, SHARING_CUSTOS_ACTIONS, can_delegate};
use atlas_custos::ids::PrincipalId;
use atlas_custos::ports::principals::PrincipalRepo;
use atlas_custos_postgres::repos::authorization::{PgGrantV2Repo, PgRoleRepo};
use atlas_custos_postgres::repos::principals::PgPrincipalRepo;
use atlas_postgres::db_err;
use sea_orm::DbErr;

use crate::{
    auth::middleware::Principal as AuthPrincipal,
    authz::v2_caller::{Caller, caller, question_actor},
    authz::v2_service::{resolve_grant_actions, validation_catalog},
    error::ApiError,
    persistence::repos::api_key_principal,
    state::AppState,
};

/// The prefix of the membership role names. The Custos role routes reserve
/// it, so no admin can create, rename into or rename out of a membership
/// role the dual-write finds by name.
pub const MEMBERSHIP_ROLE_PREFIX: &str = "acta:workspace-";

/// The custom role every workspace owner is granted on the workspace
/// (Custos D1): admin@1's Acta actions, the seven sharing Custos actions,
/// transfer and delete.
pub use atlas_custos::eval::{
    WORKSPACE_ADMIN_ROLE as ADMIN_ROLE_NAME, WORKSPACE_MEMBER_ROLE as MEMBER_ROLE_NAME,
    WORKSPACE_OWNER_ROLE as OWNER_ROLE_NAME,
};

/// The owner-only Acta actions of `acta:workspace-owner`.
const OWNER_ONLY_ACTIONS: [&str; 2] = ["acta::workspace::transfer", "acta::workspace::delete"];

/// Counter of V2 delegation checks that would have refused a V1-valid
/// write, labelled `operation` and `reason`.
pub const WOULD_REFUSE_TOTAL: &str = "atlas_v2_access_would_refuse_total";

/// How long the detached audit-mode delegation check may run before it is
/// counted as `unavailable`.
const AUDIT_TIMEOUT: Duration = Duration::from_millis(100);

const PRODUCT: &str = "acta";
const SOURCE_MEMBERSHIP: &str = "membership";

/// `acta::workspace::<id>`.
pub fn workspace_ref(workspace: WorkspaceId) -> Result<ResourceRef, ApiError> {
    ResourceRef::new(PRODUCT, "workspace", &workspace.0.to_string()).map_err(|e| {
        ApiError::Internal {
            message: format!("workspace {} has no valid resource ref: {e}", workspace.0),
        }
    })
}

/// `acta::workspace::<id>::members`, the set every workspace member
/// belongs to (D-E7-4).
pub fn members_set(workspace: WorkspaceId) -> Result<PrincipalSetId, ApiError> {
    PrincipalSetId::new(workspace_ref(workspace)?, "members").map_err(|e| ApiError::Internal {
        message: format!("workspace {} has no valid members set: {e}", workspace.0),
    })
}

/// The workspace-level actions a plain workspace member keeps in V2: every
/// V1 `WorkspaceMember` workspace-level route a member can call (read the
/// workspace and its members, read workspace activity, rename the workspace,
/// stream live events, manage their own saved searches and task views). It
/// carries no action on any resource inside the workspace, so a private
/// project stays NotFound.
pub const MEMBERS_GRANT_ACTIONS: [&str; 12] = [
    "acta::workspace::read",
    "acta::workspace::read_activity",
    "acta::workspace::update",
    "acta::workspace::subscribe_events",
    "acta::saved_search::read",
    "acta::saved_search::create",
    "acta::saved_search::update",
    "acta::saved_search::delete",
    "acta::task_view::read",
    "acta::task_view::create",
    "acta::task_view::update",
    "acta::task_view::delete",
];

/// The sorted action list of the workspace `members` grant.
pub fn members_grant_actions() -> Result<Vec<ActionId>, ApiError> {
    let actions: BTreeSet<ActionId> = MEMBERS_GRANT_ACTIONS
        .iter()
        .map(|raw| {
            raw.parse::<ActionId>().map_err(|_| ApiError::Internal {
                message: format!("`{raw}` is not a valid action id"),
            })
        })
        .collect::<Result<_, _>>()?;

    Ok(actions.into_iter().collect())
}

/// The built-in role a V1 resource role stands for.
pub fn builtin_authority(role: ResourceRole) -> GrantAuthority {
    let (name, version) = match role {
        ResourceRole::Viewer => ("viewer", 2),
        ResourceRole::Editor => ("editor", 2),
        ResourceRole::Admin => ("admin", 2),
    };

    GrantAuthority::Builtin {
        name: name.to_string(),
        version,
    }
}

/// The grant a project's visibility stands for, `None` when it grants
/// nothing (`private`, and `public` until MIG-4 lands).
pub fn visibility_authority(visibility: &Visibility) -> Option<GrantAuthority> {
    match visibility {
        Visibility::Workspace(role) => Some(builtin_authority(match role {
            VisibilityRole::Viewer => ResourceRole::Viewer,
            VisibilityRole::Editor => ResourceRole::Editor,
        })),
        Visibility::Private | Visibility::Public(_) => None,
    }
}

/// The Acta actions of `admin@1` as every release up to main wrote them.
/// Frozen: never derive this from the current registry.
const RELEASED_ADMIN_V1_ACTA_ACTIONS: [&str; 88] = [
    "acta::workspace::read",
    "acta::workspace::read_activity",
    "acta::project::read",
    "acta::folder::read",
    "acta::document::read",
    "acta::document::read_history",
    "acta::document::presence",
    "acta::board::read",
    "acta::board::presence",
    "acta::task::read",
    "acta::task::read_activity",
    "acta::attachment::read",
    "acta::saved_search::read",
    "acta::task_view::read",
    "acta::share_link::read",
    "acta::webhook::read",
    "acta::webhook::read_deliveries",
    "acta::automation_rule::read",
    "acta::integration_config::read",
    "acta::workspace::update",
    "acta::project::create",
    "acta::project::update",
    "acta::project::delete",
    "acta::folder::create",
    "acta::folder::update",
    "acta::folder::move",
    "acta::folder::copy",
    "acta::folder::delete",
    "acta::document::create",
    "acta::document::update",
    "acta::document::update_content",
    "acta::document::move",
    "acta::document::copy",
    "acta::document::delete",
    "acta::document::comment",
    "acta::document::attach",
    "acta::board::create",
    "acta::board::update",
    "acta::board::move",
    "acta::board::archive",
    "acta::board::delete",
    "acta::board::manage_columns",
    "acta::task::create",
    "acta::task::update",
    "acta::task::move",
    "acta::task::delete",
    "acta::task::assign",
    "acta::task::reference",
    "acta::task::comment",
    "acta::task::attach",
    "acta::task::manage_checklist",
    "acta::attachment::delete",
    "acta::saved_search::create",
    "acta::saved_search::update",
    "acta::saved_search::delete",
    "acta::task_view::create",
    "acta::task_view::update",
    "acta::task_view::delete",
    "acta::share_link::create",
    "acta::comment::update_own",
    "acta::comment::delete_own",
    "acta::workspace::manage_access",
    "acta::workspace::manage_members",
    "acta::workspace::manage_config",
    "acta::workspace::subscribe_events",
    "acta::workspace::export",
    "acta::workspace::import",
    "acta::project::restore",
    "acta::project::purge",
    "acta::project::manage_access",
    "acta::folder::restore",
    "acta::folder::purge",
    "acta::document::restore",
    "acta::document::purge",
    "acta::document::share_link",
    "acta::comment::moderate",
    "acta::attachment::rename",
    "acta::attachment::share_link",
    "acta::share_link::revoke",
    "acta::webhook::create",
    "acta::webhook::update",
    "acta::webhook::delete",
    "acta::automation_rule::create",
    "acta::automation_rule::update",
    "acta::automation_rule::delete",
    "acta::integration_config::create",
    "acta::integration_config::update",
    "acta::integration_config::delete",
];

fn released_admin_actions(extra: &[&str], with_sharing: bool) -> Result<Vec<ActionId>, ApiError> {
    let mut actions: BTreeSet<ActionId> = RELEASED_ADMIN_V1_ACTA_ACTIONS
        .iter()
        .map(|raw| {
            raw.parse().map_err(|_| ApiError::Internal {
                message: format!("`{raw}` is not a valid action id"),
            })
        })
        .collect::<Result<_, _>>()?;
    if with_sharing {
        insert_actions(&mut actions, &SHARING_CUSTOS_ACTIONS)?;
    }
    insert_actions(&mut actions, extra)?;

    Ok(actions.into_iter().collect())
}

/// The legacy pre-current actions of `acta:workspace-admin`: the frozen
/// released admin row, with and without the seven sharing actions main wrote
/// since #169, sorted and deduplicated.
fn legacy_admin_role_actions() -> Result<Vec<Vec<ActionId>>, ApiError> {
    Ok(vec![
        released_admin_actions(&[], false)?,
        released_admin_actions(&[], true)?,
    ])
}

/// The actions of `acta:workspace-admin`: admin@1's Acta actions plus the
/// seven sharing Custos actions, sorted and deduplicated.
pub fn admin_role_actions(registry: &Registry) -> Result<Vec<ActionId>, ApiError> {
    let mut actions = admin_acta_actions(registry)?;
    insert_actions(&mut actions, &SHARING_CUSTOS_ACTIONS)?;

    Ok(actions.into_iter().collect())
}

/// The legacy pre-current actions of `acta:workspace-owner`: the frozen
/// released admin row with the owner-only actions, with and without the
/// seven sharing actions, sorted and deduplicated.
fn legacy_owner_role_actions() -> Result<Vec<Vec<ActionId>>, ApiError> {
    Ok(vec![
        released_admin_actions(&OWNER_ONLY_ACTIONS, false)?,
        released_admin_actions(&OWNER_ONLY_ACTIONS, true)?,
    ])
}

/// The actions of `acta:workspace-owner`: admin@1's Acta actions plus the
/// seven sharing Custos actions, `workspace::transfer` and
/// `workspace::delete`, sorted and deduplicated.
pub fn owner_role_actions(registry: &Registry) -> Result<Vec<ActionId>, ApiError> {
    let mut actions = admin_acta_actions(registry)?;
    insert_actions(&mut actions, &OWNER_ONLY_ACTIONS)?;
    insert_actions(&mut actions, &SHARING_CUSTOS_ACTIONS)?;

    Ok(actions.into_iter().collect())
}

fn insert_actions(actions: &mut BTreeSet<ActionId>, extras: &[&str]) -> Result<(), ApiError> {
    for extra in extras {
        actions.insert(extra.parse().map_err(|_| ApiError::Internal {
            message: format!("`{extra}` is not a valid action id"),
        })?);
    }

    Ok(())
}

async fn upgrade_role_if_legacy<C: ConnectionTrait>(
    conn: &C,
    name: &str,
    legacy: &[Vec<ActionId>],
    upgraded: Vec<ActionId>,
) -> Result<(), ApiError> {
    let Some(role) = PgRoleRepo::find_by_name_for_update_in(conn, PRODUCT, name)
        .await
        .map_err(ApiError::Domain)?
    else {
        return Ok(());
    };

    if role.actions == upgraded {
        return Ok(());
    }
    if legacy.iter().any(|set| role.actions.as_slice() == set) {
        PgRoleRepo::update_in(conn, role.id, None, Some(upgraded))
            .await
            .map_err(ApiError::Domain)?;
    } else if role.actions != upgraded {
        tracing::warn!(
            role_id = %role.id.0,
            role_name = %role.name,
            product = %role.product,
            "reserved membership role row matches neither the legacy nor the current action set; leaving it unchanged"
        );
    }

    Ok(())
}

/// Brings the membership role rows up to date at startup, in one transaction.
/// They are locked `FOR UPDATE`, so concurrent server starts settle on
/// the same result, and a row whose actions are exactly the pre-exception set
/// is upgraded once; any other reserved-name row is left as it is and logged.
pub async fn upgrade_membership_roles(
    conn: &DatabaseConnection,
    registry: &Registry,
) -> Result<(), ApiError> {
    let txn = conn
        .begin()
        .await
        .map_err(|e| ApiError::Domain(db_err(e)))?;
    for (name, legacy, upgraded) in [
        (
            ADMIN_ROLE_NAME,
            legacy_admin_role_actions()?,
            admin_role_actions(registry)?,
        ),
        (
            OWNER_ROLE_NAME,
            legacy_owner_role_actions()?,
            owner_role_actions(registry)?,
        ),
        (
            MEMBER_ROLE_NAME,
            vec![members_grant_actions()?],
            members_grant_actions()?,
        ),
    ] {
        upgrade_role_if_legacy(&txn, name, &legacy, upgraded).await?;
    }
    txn.commit().await.map_err(|e| ApiError::Domain(db_err(e)))
}

/// Runs the membership-role upgrade at server startup. A failure is logged
/// and never prevents startup while V1 still decides access.
pub async fn upgrade_membership_roles_at_startup(conn: &DatabaseConnection, registry: &Registry) {
    if let Err(error) = upgrade_membership_roles(conn, registry).await {
        tracing::error!(
            error = ?error,
            "membership role upgrade failed; continuing with stored rows"
        );
    }
}

fn admin_acta_actions(registry: &Registry) -> Result<BTreeSet<ActionId>, ApiError> {
    builtin_acta_actions(registry, "admin", None)
}

fn builtin_acta_actions(
    registry: &Registry,
    role_name: &str,
    version: Option<u32>,
) -> Result<BTreeSet<ActionId>, ApiError> {
    let acta = ComponentId::new(PRODUCT)
        .ok()
        .and_then(|id| registry.get(&id))
        .ok_or_else(|| ApiError::Internal {
            message: "the registry declares no acta component".into(),
        })?;
    let role = acta
        .authorization
        .role_definitions_v2
        .iter()
        .filter(|role| role.name == role_name && version.is_none_or(|v| role.version == v))
        .max_by_key(|role| role.version)
        .ok_or_else(|| ApiError::Internal {
            message: format!("acta declares no versioned {role_name} role"),
        })?;

    Ok(role
        .actions
        .iter()
        .filter(|action| action.product() == PRODUCT)
        .cloned()
        .collect())
}

/// The V2 subject of a V1 grantee: the user's principal, an agent key's
/// principal, or the group. `None` for a personal key, whose principal is
/// its owner's: writing or revoking for it would change the owner's own
/// grants.
pub async fn subject_of(
    state: &AppState,
    user_id: Option<UserId>,
    api_key_id: Option<ApiKeyId>,
    group_id: Option<GroupId>,
) -> Result<Option<SubjectRecord>, ApiError> {
    match (user_id, api_key_id, group_id) {
        (Some(user), _, _) => Ok(Some(SubjectRecord::Principal(PrincipalId::from(user)))),
        (_, Some(key), _) => agent_subject_of(state, key).await,
        (_, _, Some(group)) => Ok(Some(SubjectRecord::Group(group))),
        (None, None, None) => Err(ApiError::Internal {
            message: "a grant needs a grantee".into(),
        }),
    }
}

async fn agent_subject_of(
    state: &AppState,
    key: ApiKeyId,
) -> Result<Option<SubjectRecord>, ApiError> {
    let no_principal = || ApiError::Internal {
        message: "the api key names no principal".into(),
    };
    let id = api_key_principal(&state.db, key)
        .await
        .map_err(ApiError::Domain)?
        .ok_or_else(no_principal)?;
    let principals = PgPrincipalRepo {
        conn: (*state.db).clone(),
    };
    let principal = principals
        .find_by_id(id)
        .await
        .map_err(ApiError::Domain)?
        .ok_or_else(no_principal)?;

    Ok((principal.kind == PrincipalKind::Agent).then_some(SubjectRecord::Principal(id)))
}

/// The principal a V1 actor writes V2 rows as (`created_by`).
pub async fn created_by(state: &AppState, actor: &Principal) -> Result<PrincipalId, ApiError> {
    match actor {
        Principal::User(user) => Ok(PrincipalId::from(*user)),
        Principal::ApiKey(key) => api_key_principal(&state.db, *key)
            .await
            .map_err(ApiError::Domain)?
            .ok_or_else(|| ApiError::Internal {
                message: "the api key names no principal".into(),
            }),
        Principal::Group(_) => Err(ApiError::Forbidden {
            message: "groups cannot be grant actors".into(),
        }),
    }
}

fn internal(error: DbErr) -> ApiError {
    ApiError::Domain(db_err(error))
}

/// The membership role `name` of the product, created on first use. The
/// creation tolerates a concurrent one without aborting the caller's
/// transaction (`find_or_create_in`).
async fn membership_role<C: ConnectionTrait>(
    conn: &C,
    name: &str,
    actions: Vec<ActionId>,
    created_by: PrincipalId,
) -> Result<CustomRole, ApiError> {
    PgRoleRepo::find_or_create_in(
        conn,
        NewCustomRole {
            id: RoleId::new(),
            product: PRODUCT.to_string(),
            name: name.to_string(),
            actions,
            created_by,
        },
    )
    .await
    .map_err(ApiError::Domain)
}

/// The workspace-level authority a membership role maps to, `None` for a
/// plain member.
async fn membership_authority<C: ConnectionTrait>(
    conn: &C,
    registry: &Registry,
    role: MemberRole,
    created_by: PrincipalId,
) -> Result<Option<GrantAuthority>, ApiError> {
    let role = match role {
        MemberRole::Owner => {
            let actions = owner_role_actions(registry)?;
            membership_role(conn, OWNER_ROLE_NAME, actions, created_by).await?
        }
        MemberRole::Admin => {
            let actions = admin_role_actions(registry)?;
            membership_role(conn, ADMIN_ROLE_NAME, actions, created_by).await?
        }
        MemberRole::Member => return Ok(None),
    };

    Ok(Some(GrantAuthority::CustomRole(role.id)))
}

/// The ids of the membership roles that exist so far. A role not created
/// yet has no grant to revoke.
async fn membership_role_ids<C: ConnectionTrait>(conn: &C) -> Result<Vec<RoleId>, ApiError> {
    let mut ids = Vec::new();
    for name in [OWNER_ROLE_NAME, ADMIN_ROLE_NAME, MEMBER_ROLE_NAME] {
        if let Some(role) = PgRoleRepo::find_by_name_in(conn, PRODUCT, name)
            .await
            .map_err(ApiError::Domain)?
        {
            ids.push(role.id);
        }
    }

    Ok(ids)
}

async fn create_grant<C: ConnectionTrait>(
    conn: &C,
    subject: SubjectRecord,
    target: ResourceRef,
    authority: GrantAuthority,
    created_by: PrincipalId,
) -> Result<GrantRecord, ApiError> {
    PgGrantV2Repo::create_in(
        conn,
        NewGrantRecord {
            id: GrantId::new(),
            subject,
            target: TargetRecord::Ref(target),
            authority,
            created_by,
        },
    )
    .await
    .map_err(ApiError::Domain)
}

/// Revokes every grant of `subject` on `target` whose authority satisfies
/// `keep_out`, returning how many rows went.
async fn revoke_grants<C: ConnectionTrait>(
    conn: &C,
    subject: &SubjectRecord,
    target: &ResourceRef,
    keep_out: impl Fn(&GrantAuthority) -> bool,
) -> Result<usize, ApiError> {
    let existing =
        PgGrantV2Repo::find_matching_in(conn, subject, &TargetRecord::Ref(target.clone()))
            .await
            .map_err(ApiError::Domain)?;

    let mut revoked = 0;
    for grant in existing.iter().filter(|grant| keep_out(&grant.authority)) {
        PgGrantV2Repo::delete_in(conn, grant.id)
            .await
            .map_err(ApiError::Domain)?;
        revoked += 1;
    }

    Ok(revoked)
}

/// Whether `authority` is one of the membership roles (`membership_roles`,
/// the ids of `acta:workspace-owner`, `acta:workspace-admin` and
/// `acta:workspace-member`). Only those
/// are touched by membership writes; built-in grants made through the share
/// routes on the workspace stay.
fn is_membership_authority(authority: &GrantAuthority, membership_roles: &[RoleId]) -> bool {
    match authority {
        GrantAuthority::CustomRole(id) => membership_roles.contains(id),
        GrantAuthority::Builtin { .. } | GrantAuthority::Actions(_) => false,
    }
}

/// After a membership row for `user` in `workspace` was written with
/// `role`: replaces the principal's workspace role grant, refreshes the
/// owner metadata and the projection. Returns the role grant it created,
/// if the role maps to one.
pub async fn membership_written<C: ConnectionTrait>(
    conn: &C,
    registry: &Registry,
    workspace: WorkspaceId,
    user: UserId,
    role: MemberRole,
    created_by: PrincipalId,
) -> Result<Option<GrantRecord>, ApiError> {
    let principal = PrincipalId::from(user);
    let subject = SubjectRecord::Principal(principal);
    let target = workspace_ref(workspace)?;

    let membership_roles = membership_role_ids(conn).await?;
    revoke_grants(conn, &subject, &target, |authority| {
        is_membership_authority(authority, &membership_roles)
    })
    .await?;
    let mut created = None;
    if let Some(authority) = membership_authority(conn, registry, role.clone(), created_by).await? {
        created = Some(create_grant(conn, subject, target, authority, created_by).await?);
    }

    PgWorkspaceMemberProjection::upsert_in(
        conn,
        workspace,
        principal.0,
        role.clone(),
        SOURCE_MEMBERSHIP,
    )
    .await
    .map_err(ApiError::Domain)?;

    refresh_owner(conn, workspace, principal.0, role).await?;

    Ok(created)
}

/// After the membership row for `user` in `workspace` was removed: revokes
/// the principal's workspace role grant, the projection row, and the owner
/// metadata when it named them.
pub async fn membership_removed<C: ConnectionTrait>(
    conn: &C,
    workspace: WorkspaceId,
    user: UserId,
) -> Result<(), ApiError> {
    let principal = PrincipalId::from(user);
    let subject = SubjectRecord::Principal(principal);

    let membership_roles = membership_role_ids(conn).await?;
    revoke_grants(conn, &subject, &workspace_ref(workspace)?, |authority| {
        is_membership_authority(authority, &membership_roles)
    })
    .await?;
    PgWorkspaceMemberProjection::remove_in(conn, workspace, principal.0)
        .await
        .map_err(ApiError::Domain)?;

    refresh_owner(conn, workspace, principal.0, MemberRole::Member).await
}

/// Keeps `owner_principal_id` pointing at an owner: a principal that just
/// became owner takes it; a principal that stopped being owner releases it
/// to the oldest remaining owner membership, or to nothing.
async fn refresh_owner<C: ConnectionTrait>(
    conn: &C,
    workspace: WorkspaceId,
    principal: Uuid,
    role: MemberRole,
) -> Result<(), ApiError> {
    if role == MemberRole::Owner {
        return PgWorkspaceRepo::set_owner_principal_in(conn, workspace, Some(principal))
            .await
            .map_err(ApiError::Domain);
    }

    let current = PgWorkspaceRepo::owner_principal_in(conn, workspace)
        .await
        .map_err(ApiError::Domain)?;
    if current != Some(principal) {
        return Ok(());
    }

    let successor = oldest_owner(conn, workspace).await?;
    PgWorkspaceRepo::set_owner_principal_in(conn, workspace, successor)
        .await
        .map_err(ApiError::Domain)
}

async fn oldest_owner<C: ConnectionTrait>(
    conn: &C,
    workspace: WorkspaceId,
) -> Result<Option<Uuid>, ApiError> {
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

    use atlas_acta_postgres::entities::identity::membership;

    membership::Entity::find()
        .select_only()
        .column(membership::Column::UserId)
        .filter(membership::Column::WorkspaceId.eq(workspace.0))
        .filter(membership::Column::Role.eq(MemberRole::Owner.as_str()))
        .order_by_asc(membership::Column::CreatedAt)
        .into_tuple::<Uuid>()
        .one(conn)
        .await
        .map_err(internal)
}

/// After a V1 permission grant `(subject, resource, role)` was written:
/// the same grant as `role@1` on the same reference. A repeated V1 upsert
/// replaces the previous built-in twin (same subject and target) rather
/// than adding one; membership grants are custom roles and stay.
pub async fn grant_written<C: ConnectionTrait>(
    conn: &C,
    subject: SubjectRecord,
    resource: ResourceRef,
    role: ResourceRole,
    created_by: PrincipalId,
) -> Result<GrantRecord, ApiError> {
    revoke_grants(conn, &subject, &resource, is_builtin).await?;

    create_grant(conn, subject, resource, builtin_authority(role), created_by).await
}

/// After a V1 permission grant was deleted: revokes its built-in V2 twin
/// (same subject and target).
pub async fn grant_revoked<C: ConnectionTrait>(
    conn: &C,
    subject: SubjectRecord,
    resource: ResourceRef,
) -> Result<usize, ApiError> {
    revoke_grants(conn, &subject, &resource, is_builtin).await
}

fn is_builtin(authority: &GrantAuthority) -> bool {
    matches!(authority, GrantAuthority::Builtin { .. })
}

/// Writes the workspace's own `members` set grant on the workspace when the
/// workspace is created, in the caller's transaction. Idempotent: an existing
/// identical grant is left in place rather than duplicated.
pub async fn workspace_members_grant_written<C: ConnectionTrait>(
    conn: &C,
    workspace: WorkspaceId,
    created_by: PrincipalId,
) -> Result<GrantRecord, ApiError> {
    let subject = SubjectRecord::PrincipalSet(members_set(workspace)?);
    let target = workspace_ref(workspace)?;
    let role =
        membership_role(conn, MEMBER_ROLE_NAME, members_grant_actions()?, created_by).await?;
    let authority = GrantAuthority::CustomRole(role.id);

    if let Some(existing) =
        PgGrantV2Repo::find_matching_in(conn, &subject, &TargetRecord::Ref(target.clone()))
            .await
            .map_err(ApiError::Domain)?
            .into_iter()
            .find(|grant| grant.authority == authority)
    {
        return Ok(existing);
    }

    create_grant(conn, subject, target, authority, created_by).await
}

/// After a project's visibility was written: the `members` set of the
/// workspace holds `role@1` on the project for `workspace(role)`, and
/// nothing otherwise.
pub async fn visibility_written<C: ConnectionTrait>(
    conn: &C,
    workspace: WorkspaceId,
    resource: ResourceRef,
    visibility: &Visibility,
    created_by: PrincipalId,
) -> Result<Option<GrantRecord>, ApiError> {
    let subject = SubjectRecord::PrincipalSet(members_set(workspace)?);

    revoke_grants(conn, &subject, &resource, is_builtin).await?;
    match visibility_authority(visibility) {
        Some(authority) => create_grant(conn, subject, resource, authority, created_by)
            .await
            .map(Some),
        None => Ok(None),
    }
}

/// The V2 delegation check in audit mode (D-E7S4-5): would GRANT-3 have
/// refused `actor` creating `candidate`? Runs detached, after the write
/// committed, so it never delays the response; an evaluation that does not
/// finish within [`AUDIT_TIMEOUT`] counts as `unavailable`. A refusal or an
/// unavailable evaluator is logged under `authz.v2_access` and counted,
/// never returned. Platform admins and root skip the check as they do on
/// the admin route.
pub fn audit_delegation(
    state: &AppState,
    operation: &'static str,
    actor: &Principal,
    candidate: &GrantRecord,
) {
    let actor = match actor {
        Principal::User(user) => AuthPrincipal::User(*user),
        Principal::ApiKey(key) => AuthPrincipal::ApiKey(*key),
        Principal::Group(_) => return,
    };

    let state = state.clone();
    let candidate = candidate.clone();
    tokio::spawn(async move {
        let outcome = tokio::time::timeout(AUDIT_TIMEOUT, would_refuse(&state, actor, &candidate))
            .await
            .unwrap_or_else(|_| {
                Err(ApiError::Internal {
                    message: format!("the delegation check exceeded {AUDIT_TIMEOUT:?}"),
                })
            });
        record_would_refuse(operation, &candidate, outcome);
    });
}

fn record_would_refuse(
    operation: &'static str,
    candidate: &GrantRecord,
    outcome: Result<Option<&'static str>, ApiError>,
) {
    let reason = match outcome {
        Ok(None) => return,
        Ok(Some(reason)) => reason,
        Err(error) => {
            tracing::warn!(
                target: "authz.v2_access",
                operation,
                target = %candidate.target.canonical(),
                error = ?error,
                "v2_access.would_refuse: delegation check unavailable"
            );
            "unavailable"
        }
    };

    tracing::info!(
        target: "authz.v2_access",
        operation,
        target = %candidate.target.canonical(),
        reason,
        "v2_access.would_refuse"
    );
    counter!(WOULD_REFUSE_TOTAL, "operation" => operation, "reason" => reason).increment(1);
}

async fn would_refuse(
    state: &AppState,
    actor: AuthPrincipal,
    candidate: &GrantRecord,
) -> Result<Option<&'static str>, ApiError> {
    let caller = caller(state, actor).await?;
    if let Caller::Session { admin: true, .. } = &caller {
        return Ok(None);
    }
    let actor = question_actor(state, caller).await?;
    if actor.is_root {
        return Ok(None);
    }

    let TargetRecord::Ref(target) = &candidate.target else {
        return Ok(Some("not_exact_target"));
    };

    let catalog = validation_catalog(&state.registry).map_err(|e| ApiError::Internal {
        message: format!("registry authorization declarations do not form a catalog: {e}"),
    })?;
    let granted = resolve_grant_actions(&*state.db, &catalog, candidate, |e| ApiError::Internal {
        message: format!("the dual-written grant does not resolve in the catalog: {e}"),
    })
    .await?;

    let effective = state
        .authorization
        .effective_actions(&actor, target)
        .await
        .map_err(crate::authz::v2_caller::unavailable)?;

    Ok(match can_delegate(&effective, &granted) {
        Ok(()) => None,
        Err(DelegationRefused::MissingGrantCreate) => Some("missing_grant_create"),
        Err(DelegationRefused::BeyondAuthority { .. }) => Some("beyond_authority"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_refs_and_member_sets_are_canonical() {
        let id = Uuid::now_v7();
        let workspace = WorkspaceId(id);

        assert_eq!(
            workspace_ref(workspace).unwrap().to_string(),
            format!("acta::workspace::{id}")
        );
        assert_eq!(
            members_set(workspace).unwrap().to_string(),
            format!("acta::workspace::{id}::members")
        );
    }

    #[test]
    fn membership_role_names_share_the_reserved_prefix() {
        assert!(OWNER_ROLE_NAME.starts_with(MEMBERSHIP_ROLE_PREFIX));
        assert!(ADMIN_ROLE_NAME.starts_with(MEMBERSHIP_ROLE_PREFIX));
        assert!(MEMBER_ROLE_NAME.starts_with(MEMBERSHIP_ROLE_PREFIX));
    }

    #[test]
    fn resource_roles_map_to_the_current_builtin_versions() {
        for (role, name, version) in [
            (ResourceRole::Viewer, "viewer", 2),
            (ResourceRole::Editor, "editor", 2),
            (ResourceRole::Admin, "admin", 2),
        ] {
            assert_eq!(
                builtin_authority(role),
                GrantAuthority::Builtin {
                    name: name.to_string(),
                    version
                }
            );
        }
    }

    #[test]
    fn visibility_grants_the_members_set_only_for_workspace_visibility() {
        assert_eq!(
            visibility_authority(&Visibility::Workspace(VisibilityRole::Viewer)),
            Some(builtin_authority(ResourceRole::Viewer))
        );
        assert_eq!(
            visibility_authority(&Visibility::Workspace(VisibilityRole::Editor)),
            Some(builtin_authority(ResourceRole::Editor))
        );
        assert_eq!(visibility_authority(&Visibility::Private), None);
        assert_eq!(
            visibility_authority(&Visibility::Public(VisibilityRole::Editor)),
            None,
            "public is treated as private until MIG-4"
        );
    }

    #[test]
    fn membership_authorities_are_the_membership_roles_only() {
        let owner = RoleId::new();
        let admin = RoleId::new();
        let roles = [owner, admin];

        assert!(is_membership_authority(
            &GrantAuthority::CustomRole(owner),
            &roles
        ));
        assert!(is_membership_authority(
            &GrantAuthority::CustomRole(admin),
            &roles
        ));
        assert!(
            !is_membership_authority(&GrantAuthority::CustomRole(RoleId::new()), &roles),
            "another custom role granted on the workspace is not a membership grant"
        );
        for role in [
            ResourceRole::Viewer,
            ResourceRole::Editor,
            ResourceRole::Admin,
        ] {
            assert!(
                !is_membership_authority(&builtin_authority(role), &roles),
                "a built-in share on the workspace is not a membership grant"
            );
        }
        assert!(!is_membership_authority(
            &GrantAuthority::Actions(vec![]),
            &roles
        ));
    }

    const SHARING_ACTIONS: [&str; 7] = [
        "custos::grant::create",
        "custos::grant::delete",
        "custos::group::create",
        "custos::group::update",
        "custos::group::delete",
        "custos::group::add_member",
        "custos::group::remove_member",
    ];

    fn expected_sharing_actions() -> BTreeSet<ActionId> {
        SHARING_ACTIONS
            .iter()
            .map(|raw| raw.parse().expect("valid sharing action"))
            .collect()
    }

    fn custos_actions(actions: &[ActionId]) -> BTreeSet<ActionId> {
        actions
            .iter()
            .filter(|action| action.product() == "custos")
            .cloned()
            .collect()
    }

    fn registry() -> Registry {
        atlas_core::registry::build(crate::reg5::reg5_component_entries(
            crate::reg5::StorageBackend::Filesystem,
        ))
        .expect("REG-5 entries build")
    }

    const RELEASED_VIEWER_V1: [&str; 19] = [
        "acta::workspace::read",
        "acta::workspace::read_activity",
        "acta::project::read",
        "acta::folder::read",
        "acta::document::read",
        "acta::document::read_history",
        "acta::document::presence",
        "acta::board::read",
        "acta::board::presence",
        "acta::task::read",
        "acta::task::read_activity",
        "acta::attachment::read",
        "acta::saved_search::read",
        "acta::task_view::read",
        "acta::share_link::read",
        "acta::webhook::read",
        "acta::webhook::read_deliveries",
        "acta::automation_rule::read",
        "acta::integration_config::read",
    ];

    const RELEASED_EDITOR_V1: [&str; 59] = [
        "acta::workspace::read",
        "acta::workspace::read_activity",
        "acta::project::read",
        "acta::folder::read",
        "acta::document::read",
        "acta::document::read_history",
        "acta::document::presence",
        "acta::board::read",
        "acta::board::presence",
        "acta::task::read",
        "acta::task::read_activity",
        "acta::attachment::read",
        "acta::saved_search::read",
        "acta::task_view::read",
        "acta::share_link::read",
        "acta::webhook::read",
        "acta::webhook::read_deliveries",
        "acta::automation_rule::read",
        "acta::integration_config::read",
        "acta::folder::create",
        "acta::folder::update",
        "acta::folder::move",
        "acta::folder::copy",
        "acta::folder::delete",
        "acta::document::create",
        "acta::document::update",
        "acta::document::update_content",
        "acta::document::move",
        "acta::document::copy",
        "acta::document::delete",
        "acta::document::comment",
        "acta::document::attach",
        "acta::board::create",
        "acta::board::update",
        "acta::board::move",
        "acta::board::archive",
        "acta::board::delete",
        "acta::board::manage_columns",
        "acta::task::create",
        "acta::task::update",
        "acta::task::move",
        "acta::task::delete",
        "acta::task::assign",
        "acta::task::reference",
        "acta::task::comment",
        "acta::task::attach",
        "acta::task::manage_checklist",
        "acta::attachment::delete",
        "acta::saved_search::create",
        "acta::saved_search::update",
        "acta::saved_search::delete",
        "acta::task_view::create",
        "acta::task_view::update",
        "acta::task_view::delete",
        "acta::share_link::create",
        "acta::comment::update_own",
        "acta::comment::delete_own",
        "acta::attachment::rename",
        "custos::grant::create",
    ];

    fn role_actions(registry: &Registry, name: &str, version: u32) -> Vec<ActionId> {
        let acta = ComponentId::new("acta")
            .ok()
            .and_then(|id| registry.get(&id))
            .expect("acta component");
        let role = acta
            .authorization
            .role_definitions_v2
            .iter()
            .find(|role| role.name == name && role.version == version)
            .unwrap_or_else(|| panic!("acta declares {name}@{version}"));
        let mut actions = role.actions.clone();
        actions.sort();
        actions
    }

    fn parsed(raw: &[&str]) -> Vec<ActionId> {
        let mut actions: Vec<ActionId> = raw
            .iter()
            .map(|action| action.parse().expect("valid action"))
            .collect();
        actions.sort();
        actions
    }

    #[test]
    fn released_builtin_versions_and_legacy_sets_are_frozen() {
        let registry = registry();

        assert_eq!(
            role_actions(&registry, "viewer", 1),
            parsed(&RELEASED_VIEWER_V1)
        );
        assert_eq!(
            role_actions(&registry, "editor", 1),
            parsed(&RELEASED_EDITOR_V1)
        );
        let released_admin: Vec<&str> = RELEASED_ADMIN_V1_ACTA_ACTIONS
            .iter()
            .copied()
            .chain(SHARING_ACTIONS)
            .collect();
        assert_eq!(role_actions(&registry, "admin", 1), parsed(&released_admin));
        assert!(
            role_actions(&registry, "viewer", 2)
                .iter()
                .any(|action| action.to_string() == "acta::comment::update_own")
        );

        let legacy_admin = legacy_admin_role_actions().expect("legacy admin sets");
        assert_eq!(legacy_admin.len(), 2);
        assert_eq!(
            legacy_admin.first(),
            Some(&parsed(&RELEASED_ADMIN_V1_ACTA_ACTIONS))
        );
        assert_eq!(legacy_admin.get(1), Some(&parsed(&released_admin)));
        let legacy_owner = legacy_owner_role_actions().expect("legacy owner sets");
        assert_eq!(legacy_owner.len(), 2);
        for set in &legacy_admin {
            assert!(
                !set.iter()
                    .any(|action| action.to_string() == "acta::workspace::read_config")
            );
        }
    }

    #[test]
    fn the_owner_role_is_admin_plus_transfer_delete_and_the_sharing_actions() {
        let actions = owner_role_actions(&registry()).expect("owner role actions");

        assert_eq!(custos_actions(&actions), expected_sharing_actions());
        for expected in [
            "acta::workspace::transfer",
            "acta::workspace::delete",
            "acta::workspace::manage_members",
            "acta::document::read",
        ] {
            assert!(
                actions.iter().any(|action| action.to_string() == expected),
                "missing {expected}"
            );
        }
        let mut sorted = actions.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(actions, sorted, "sorted and deduplicated");
    }

    #[test]
    fn the_admin_role_is_admin_acta_actions_and_the_sharing_actions_without_transfer_or_delete() {
        let registry = registry();
        let admin = admin_role_actions(&registry).expect("admin role actions");
        let owner = owner_role_actions(&registry).expect("owner role actions");

        assert_eq!(custos_actions(&admin), expected_sharing_actions());
        assert!(
            admin
                .iter()
                .any(|action| action.to_string() == "acta::workspace::manage_members")
        );
        for owner_only in ["acta::workspace::transfer", "acta::workspace::delete"] {
            assert!(
                !admin.iter().any(|action| action.to_string() == owner_only),
                "{owner_only} is owner-only"
            );
        }
        assert!(admin.iter().all(|action| owner.contains(action)));
    }

    #[test]
    fn the_membership_roles_mirror_admin_at_ones_custos_actions() {
        let registry = registry();
        let acta = ComponentId::new("acta")
            .ok()
            .and_then(|id| registry.get(&id))
            .expect("acta component");
        let admin_at_one_custos: BTreeSet<ActionId> = acta
            .authorization
            .role_definitions_v2
            .iter()
            .find(|role| role.name == "admin" && role.version == 1)
            .expect("acta declares admin@1")
            .actions
            .iter()
            .filter(|action| action.product() == "custos")
            .cloned()
            .collect();

        assert_eq!(
            admin_at_one_custos,
            expected_sharing_actions(),
            "update the membership sharing exception when admin@1 changes"
        );
        assert_eq!(
            custos_actions(&admin_role_actions(&registry).expect("admin role actions")),
            admin_at_one_custos
        );
        assert_eq!(
            custos_actions(&owner_role_actions(&registry).expect("owner role actions")),
            admin_at_one_custos
        );
    }
}

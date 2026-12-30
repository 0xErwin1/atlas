//! Access dual-write (`v2-e7-s4`): every V1 access change (workspace
//! creation, membership add/update/remove, permission grant create/delete,
//! project visibility) leaves the equivalent V2 rows behind (`custos.roles`,
//! `custos.grants_v2`, `acta.workspaces.owner_principal_id`,
//! `acta.workspace_members`) while the V1 responses keep their shape.
//!
//! The V2 rows are read straight from the tables: no route reads them yet.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod support;

use atlas_api::dtos::authorization::{
    AuthorityDto, CreateGrantV2Request, CreateRoleRequest, SubjectDto, TargetDto,
};
use atlas_api::dtos::folders::CreateFolderRequest;
use atlas_api::dtos::groups::CreateGroupRequest;
use atlas_api::dtos::{
    ApiKeyScope, CreateAgentApiKeyRequest, CreateAgentRequest, CreateGrantRequest,
    CreatePersonalApiKeyRequest, CreateProjectRequest, CreateUserRequest, GrantPrincipal,
    UpdateProjectRequest, boards_tasks::CreateBoardRequest, documents::CreateDocumentRequest,
};
use atlas_server::authz::v2_access::{
    ADMIN_ROLE_NAME, OWNER_ROLE_NAME, WOULD_REFUSE_TOTAL, upgrade_membership_roles,
};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use atlas_core::capabilities::{CapabilityError, ProviderCatalog, ResourceFacts, ResourceProvider};
use atlas_core::ids::{ActionId, PrincipalSetId, ResourceRef};
use atlas_custos::authorize::{AuthorizationService, AuthorizationSettings, ProviderSet};
use atlas_custos::capability::Capability;
use atlas_custos::eval::DenyMode;
use atlas_custos_postgres::repos::authorize::{PgAuthorizationFactsStore, PgGroupMembershipSource};
use atlas_server::authz::v2_service::{TokioSleeper, validation_catalog};
use atlas_server::state::AppState;
use metrics_exporter_prometheus::PrometheusBuilder;
use sea_orm::{ConnectionTrait, DatabaseBackend, FromQueryResult, Statement};
use support::{TestDb, TestServer, login_user, login_user_with_workspace};

#[derive(Debug, FromQueryResult, PartialEq)]
struct GrantRow {
    id: uuid::Uuid,
    subject_kind: String,
    subject_principal_id: Option<uuid::Uuid>,
    subject_group_id: Option<uuid::Uuid>,
    subject_principal_set: Option<String>,
    authority_kind: String,
    role_name: Option<String>,
    role_version: Option<i32>,
    role_id: Option<uuid::Uuid>,
    created_by: uuid::Uuid,
}

#[derive(Debug, FromQueryResult, PartialEq)]
struct MemberRow {
    principal_id: uuid::Uuid,
    role: String,
    source: String,
}

#[derive(Debug, FromQueryResult, PartialEq)]
struct RoleRow {
    id: uuid::Uuid,
    actions: Vec<String>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, FromQueryResult)]
struct OwnerRow {
    owner_principal_id: Option<uuid::Uuid>,
}

/// Every V2 grant on `target`, oldest first.
async fn all_grants_on(db: &TestDb, target: &str) -> Vec<GrantRow> {
    GrantRow::find_by_statement(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT id, subject_kind, subject_principal_id, subject_group_id, subject_principal_set, \
         authority_kind, role_name, role_version, role_id, created_by \
         FROM custos.grants_v2 WHERE target = $1 ORDER BY created_at ASC, id ASC",
        [target.into()],
    ))
    .all(db.conn())
    .await
    .expect("query grants")
}

/// Ordinary V2 grants on `target`: everything except the workspace's own
/// internal `members` base grant and the baseline owner-role membership grant
/// seeded with a test workspace, which tests that need assert separately
/// through [`all_grants_on`].
async fn grants_on(db: &TestDb, target: &str) -> Vec<GrantRow> {
    let rows = all_grants_on(db, target).await;
    let members_set = format!("{target}::members");
    let owner_role_id = owner_role(db).await.map(|role| role.id);
    rows.into_iter()
        .filter(|row| {
            if row.subject_kind == "principal_set"
                && row.subject_principal_set.as_deref() == Some(members_set.as_str())
            {
                return false;
            }
            if target.starts_with("acta::workspace::")
                && row.authority_kind == "custom"
                && owner_role_id.is_some()
                && row.role_id == owner_role_id
            {
                return false;
            }
            true
        })
        .collect()
}

async fn members_of(db: &TestDb, workspace_id: uuid::Uuid) -> Vec<MemberRow> {
    MemberRow::find_by_statement(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT principal_id, role, source FROM acta.workspace_members \
         WHERE workspace_id = $1 ORDER BY updated_at ASC, principal_id ASC",
        [workspace_id.into()],
    ))
    .all(db.conn())
    .await
    .expect("query projection")
}

#[derive(Debug, FromQueryResult)]
struct CountRow {
    count: i64,
}

async fn v1_member_count(db: &TestDb, workspace_id: uuid::Uuid) -> i64 {
    CountRow::find_by_statement(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT COUNT(*)::bigint AS count FROM acta.workspace_memberships \
         WHERE workspace_id = $1",
        [workspace_id.into()],
    ))
    .one(db.conn())
    .await
    .expect("query v1 memberships")
    .expect("count row")
    .count
}

async fn v1_memberships_for_username(db: &TestDb, username: &str) -> i64 {
    CountRow::find_by_statement(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT COUNT(*)::bigint AS count FROM acta.workspace_memberships m \
         JOIN custos.users u ON u.id = m.user_id WHERE u.username = $1",
        [username.into()],
    ))
    .one(db.conn())
    .await
    .expect("query v1 memberships by username")
    .expect("count row")
    .count
}

async fn role_named(db: &TestDb, name: &str) -> Option<RoleRow> {
    RoleRow::find_by_statement(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT id, actions, updated_at FROM custos.roles WHERE product = 'acta' AND name = $1",
        [name.into()],
    ))
    .one(db.conn())
    .await
    .expect("query role")
}

async fn owner_role(db: &TestDb) -> Option<RoleRow> {
    role_named(db, OWNER_ROLE_NAME).await
}

async fn admin_role(db: &TestDb) -> Option<RoleRow> {
    role_named(db, ADMIN_ROLE_NAME).await
}

async fn owner_of(db: &TestDb, workspace_id: uuid::Uuid) -> Option<uuid::Uuid> {
    OwnerRow::find_by_statement(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT owner_principal_id FROM acta.workspaces WHERE id = $1",
        [workspace_id.into()],
    ))
    .one(db.conn())
    .await
    .expect("query workspace")
    .expect("workspace row")
    .owner_principal_id
}

#[derive(Debug, FromQueryResult)]
struct ProjectRow {
    id: uuid::Uuid,
}

async fn project_named(db: &TestDb, workspace_id: uuid::Uuid, slug: &str) -> uuid::Uuid {
    ProjectRow::find_by_statement(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT id FROM acta.projects WHERE workspace_id = $1 AND slug = $2",
        [workspace_id.into(), slug.into()],
    ))
    .one(db.conn())
    .await
    .expect("query project")
    .expect("project row")
    .id
}

fn workspace_target(workspace_id: uuid::Uuid) -> String {
    format!("acta::workspace::{workspace_id}")
}

fn project_target(project_id: uuid::Uuid) -> String {
    format!("acta::project::{project_id}")
}

fn builtin(row: &GrantRow) -> (&str, Option<&str>, Option<i32>) {
    (
        row.authority_kind.as_str(),
        row.role_name.as_deref(),
        row.role_version,
    )
}

fn user_grant_req(user_id: uuid::Uuid, role: &str) -> CreateGrantRequest {
    CreateGrantRequest {
        principal: GrantPrincipal {
            r#type: "user".to_string(),
            id: user_id,
        },
        role: role.to_string(),
    }
}

/// Creating a workspace names its owner, creates the owner role on first
/// use (admin's Acta actions plus transfer and delete, no Custos action),
/// grants it on the workspace and projects the membership.
#[tokio::test]
async fn creating_a_workspace_writes_owner_metadata_role_grant_and_projection() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (client, user) = login_user(&server, &db, "dual-creator").await;

    assert!(
        owner_role(&db).await.is_none(),
        "no owner role before first use"
    );

    let workspace = client
        .acta()
        .create_workspace("Dual Write")
        .await
        .expect("create workspace");
    assert_eq!(workspace.slug, "dual-write", "V1 response unchanged");

    assert_eq!(owner_of(&db, workspace.id).await, Some(user.id.0));

    let role = owner_role(&db)
        .await
        .expect("owner role created on first use");
    let mut custos_actions: Vec<&str> = role
        .actions
        .iter()
        .filter(|action| action.starts_with("custos::"))
        .map(String::as_str)
        .collect();
    custos_actions.sort();
    assert_eq!(
        custos_actions,
        expected_sharing_actions(),
        "the owner role holds exactly the seven sharing actions"
    );
    for expected in ["acta::workspace::transfer", "acta::workspace::delete"] {
        assert!(
            role.actions.iter().any(|a| a == expected),
            "missing {expected}"
        );
    }

    let grants = all_grants_on(&db, &workspace_target(workspace.id)).await;
    assert_eq!(grants.len(), 2, "owner grant and members base grant");
    assert_eq!(grants[0].subject_kind, "principal");
    assert_eq!(grants[0].subject_principal_id, Some(user.id.0));
    assert_eq!(grants[0].authority_kind, "custom");
    assert_eq!(grants[0].role_id, Some(role.id));
    assert_eq!(grants[0].created_by, user.id.0);
    assert_eq!(grants[1].subject_kind, "principal_set");
    assert_eq!(
        grants[1].subject_principal_set,
        Some(format!("acta::workspace::{}::members", workspace.id))
    );
    assert_eq!(grants[1].authority_kind, "custom");
    let member_role = role_named(&db, "acta:workspace-member")
        .await
        .expect("member role");
    assert_eq!(grants[1].role_id, Some(member_role.id));
    assert_eq!(grants[1].created_by, user.id.0);

    let general = project_named(&db, workspace.id, "general").await;
    let grants = grants_on(&db, &project_target(general)).await;
    assert_eq!(
        grants.len(),
        1,
        "the seeded General project carries its members visibility grant: {grants:?}"
    );
    assert_eq!(grants[0].subject_kind, "principal_set");
    assert_eq!(
        grants[0].subject_principal_set,
        Some(format!("acta::workspace::{}::members", workspace.id))
    );
    assert_eq!(builtin(&grants[0]), ("builtin", Some("editor"), Some(2)));
    assert_eq!(grants[0].created_by, user.id.0);

    assert_eq!(
        members_of(&db, workspace.id).await,
        vec![MemberRow {
            principal_id: user.id.0,
            role: "owner".to_string(),
            source: "membership".to_string(),
        }]
    );

    let second = client
        .acta()
        .create_workspace("Dual Write Two")
        .await
        .expect("second workspace");
    let again = owner_role(&db).await.expect("owner role");
    assert_eq!(
        again.id, role.id,
        "the owner role is created once per product"
    );
    assert_eq!(
        all_grants_on(&db, &workspace_target(second.id)).await.len(),
        2
    );

    db.teardown().await;
}

/// Adding, re-roling and removing a member replaces the principal's
/// workspace role grant, keeps the projection in step and moves the owner
/// metadata to a remaining owner when the named owner leaves.
#[tokio::test]
async fn membership_writes_replace_the_role_grant_and_the_projection() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner_client, ws, owner) = login_user_with_workspace(&server, &db, "dual-owner").await;
    let (_, member) = login_user(&server, &db, "dual-member").await;
    let target = workspace_target(ws.id.0);

    if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On {
        assert_eq!(
            owner_of(&db, ws.id.0).await,
            Some(owner.id.0),
            "the enforced test seed dual-writes the owner membership"
        );
    } else {
        assert_eq!(
            owner_of(&db, ws.id.0).await,
            None,
            "a workspace seeded through the repository carries no owner metadata"
        );
    }

    let added = owner_client
        .acta()
        .add_member(&ws.slug, member.id.0, "admin")
        .await
        .expect("add admin");
    assert_eq!(
        added.role.as_deref(),
        Some("admin"),
        "V1 response unchanged"
    );

    let admin = admin_role(&db)
        .await
        .expect("admin role created on first use");
    let mut custos_actions: Vec<&str> = admin
        .actions
        .iter()
        .filter(|action| action.starts_with("custos::"))
        .map(String::as_str)
        .collect();
    custos_actions.sort();
    assert_eq!(
        custos_actions,
        expected_sharing_actions(),
        "the admin membership role holds exactly the seven sharing actions"
    );
    assert!(
        !admin
            .actions
            .iter()
            .any(|action| action == "acta::workspace::transfer"
                || action == "acta::workspace::delete"),
        "transfer and delete stay owner-only"
    );
    let grants = grants_on(&db, &target).await;
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].subject_principal_id, Some(member.id.0));
    assert_eq!(grants[0].authority_kind, "custom");
    assert_eq!(grants[0].role_id, Some(admin.id));
    assert_eq!(grants[0].created_by, owner.id.0);
    let projections: Vec<MemberRow> = members_of(&db, ws.id.0)
        .await
        .into_iter()
        .filter(|row| row.principal_id == member.id.0)
        .collect();
    assert_eq!(
        projections,
        vec![MemberRow {
            principal_id: member.id.0,
            role: "admin".to_string(),
            source: "membership".to_string(),
        }]
    );

    owner_client
        .acta()
        .update_member_role(&ws.slug, member.id.0, "member")
        .await
        .expect("demote to member");
    assert!(
        grants_on(&db, &target).await.is_empty(),
        "a plain member holds no workspace role grant"
    );
    assert_eq!(
        members_of(&db, ws.id.0)
            .await
            .into_iter()
            .filter(|row| row.principal_id == member.id.0)
            .collect::<Vec<_>>()[0]
            .role,
        "member"
    );

    owner_client
        .acta()
        .update_member_role(&ws.slug, member.id.0, "owner")
        .await
        .expect("promote to owner");
    let grants: Vec<GrantRow> = all_grants_on(&db, &target)
        .await
        .into_iter()
        .filter(|grant| grant.subject_principal_id == Some(member.id.0))
        .collect();
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].authority_kind, "custom");
    assert_eq!(
        grants[0].role_id,
        Some(owner_role(&db).await.expect("owner role").id)
    );
    assert_eq!(owner_of(&db, ws.id.0).await, Some(member.id.0));
    assert_eq!(
        members_of(&db, ws.id.0)
            .await
            .into_iter()
            .find(|row| row.principal_id == member.id.0)
            .expect("member projection")
            .role,
        "owner"
    );

    owner_client
        .acta()
        .remove_member(&ws.slug, member.id.0)
        .await
        .expect("remove member");
    assert!(grants_on(&db, &target).await.is_empty());
    if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On {
        assert_eq!(
            members_of(&db, ws.id.0).await,
            vec![MemberRow {
                principal_id: owner.id.0,
                role: "owner".to_string(),
                source: "membership".to_string(),
            }],
            "only the seeded owner projection remains"
        );
    } else {
        assert!(members_of(&db, ws.id.0).await.is_empty());
    }
    assert_eq!(
        owner_of(&db, ws.id.0).await,
        Some(owner.id.0),
        "the owner metadata falls back to the oldest remaining owner membership"
    );

    db.teardown().await;
}

/// Inviting a user as `admin` through `POST /users` writes the same V2 rows
/// the members route writes when it adds an existing user as `admin`.
#[tokio::test]
async fn inviting_an_admin_writes_the_same_v2_rows_as_the_members_route() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (sysadmin, sysadmin_user) = support::login_system_admin(&server, &db).await;
    let (_, invited_ws, invited_owner) =
        login_user_with_workspace(&server, &db, "invite-admin-ws").await;
    let added_ws = sysadmin
        .acta()
        .create_workspace("Added Admin Ws")
        .await
        .expect("create added workspace as sysadmin");
    let (_, added_user) = login_user(&server, &db, "added-admin").await;

    let invited = sysadmin
        .custos()
        .create_user(CreateUserRequest {
            username: "invited-admin".to_string(),
            display_name: "Invited Admin".to_string(),
            email: None,
            workspace: invited_ws.slug.clone(),
            role: "admin".to_string(),
        })
        .await
        .expect("create_user as admin");
    let invited_id = invited.user.id;

    sysadmin
        .acta()
        .add_member(&added_ws.slug, added_user.id.0, "admin")
        .await
        .expect("add_member as admin");

    let role = admin_role(&db).await.expect("admin role");
    let invited_grants = grants_on(&db, &workspace_target(invited_ws.id.0)).await;
    let added_grants = grants_on(&db, &workspace_target(added_ws.id)).await;
    assert_eq!(invited_grants.len(), 1, "{invited_grants:?}");
    assert_eq!(added_grants.len(), 1, "{added_grants:?}");
    assert_eq!(invited_grants[0].subject_kind, added_grants[0].subject_kind);
    assert_eq!(invited_grants[0].subject_principal_id, Some(invited_id));
    assert_eq!(added_grants[0].subject_principal_id, Some(added_user.id.0));
    assert_eq!(
        invited_grants[0].subject_principal_set,
        added_grants[0].subject_principal_set
    );
    assert_eq!(
        invited_grants[0].authority_kind,
        added_grants[0].authority_kind
    );
    assert_eq!(invited_grants[0].role_name, added_grants[0].role_name);
    assert_eq!(invited_grants[0].role_version, added_grants[0].role_version);
    assert_eq!(invited_grants[0].role_id, Some(role.id));
    assert_eq!(added_grants[0].role_id, Some(role.id));
    assert_eq!(invited_grants[0].created_by, added_grants[0].created_by);
    assert_eq!(invited_grants[0].created_by, sysadmin_user.id.0);

    let invited_projections: Vec<MemberRow> = members_of(&db, invited_ws.id.0)
        .await
        .into_iter()
        .filter(|row| row.role == "admin")
        .collect();
    assert_eq!(
        invited_projections,
        vec![MemberRow {
            principal_id: invited_id,
            role: "admin".to_string(),
            source: "membership".to_string(),
        }]
    );
    let added_projections: Vec<MemberRow> = members_of(&db, added_ws.id)
        .await
        .into_iter()
        .filter(|row| row.role == "admin")
        .collect();
    assert_eq!(
        added_projections,
        vec![MemberRow {
            principal_id: added_user.id.0,
            role: "admin".to_string(),
            source: "membership".to_string(),
        }]
    );
    let expected_invited_owner =
        if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On {
            Some(invited_owner.id.0)
        } else {
            None
        };
    assert_eq!(owner_of(&db, invited_ws.id.0).await, expected_invited_owner);

    db.teardown().await;
}

/// Inviting a user as `member` writes the projection row and no workspace
/// grant, identical to adding the same role through the members route.
#[tokio::test]
async fn inviting_a_member_writes_the_same_v2_projection_as_the_members_route() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (sysadmin, _sysadmin_user) = support::login_system_admin(&server, &db).await;
    let (_, invited_ws, invited_owner) =
        login_user_with_workspace(&server, &db, "invite-member-ws").await;
    let added_ws = sysadmin
        .acta()
        .create_workspace("Added Member Ws")
        .await
        .expect("create added workspace as sysadmin");
    let (_, added_user) = login_user(&server, &db, "added-member").await;

    let invited = sysadmin
        .custos()
        .create_user(CreateUserRequest {
            username: "invited-member".to_string(),
            display_name: "Invited Member".to_string(),
            email: None,
            workspace: invited_ws.slug.clone(),
            role: "member".to_string(),
        })
        .await
        .expect("create_user as member");
    let invited_id = invited.user.id;

    sysadmin
        .acta()
        .add_member(&added_ws.slug, added_user.id.0, "member")
        .await
        .expect("add_member as member");

    assert!(
        grants_on(&db, &workspace_target(invited_ws.id.0))
            .await
            .is_empty(),
        "a plain member holds no workspace role grant"
    );
    assert!(
        grants_on(&db, &workspace_target(added_ws.id))
            .await
            .is_empty(),
        "the members route also leaves no grant for a plain member"
    );
    assert_eq!(
        members_of(&db, invited_ws.id.0)
            .await
            .into_iter()
            .filter(|row| row.role == "member")
            .collect::<Vec<_>>(),
        vec![MemberRow {
            principal_id: invited_id,
            role: "member".to_string(),
            source: "membership".to_string(),
        }]
    );
    assert_eq!(
        members_of(&db, added_ws.id)
            .await
            .into_iter()
            .filter(|row| row.role == "member")
            .collect::<Vec<_>>(),
        vec![MemberRow {
            principal_id: added_user.id.0,
            role: "member".to_string(),
            source: "membership".to_string(),
        }]
    );
    let expected_invited_owner =
        if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On {
            Some(invited_owner.id.0)
        } else {
            None
        };
    assert_eq!(owner_of(&db, invited_ws.id.0).await, expected_invited_owner);

    db.teardown().await;
}

/// The invite route refuses `owner` with 422 and writes no V2 rows.
#[tokio::test]
async fn inviting_an_owner_is_refused_without_v2_rows() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (sysadmin, _) = support::login_system_admin(&server, &db).await;
    let (_owner_client, ws, owner_user) =
        login_user_with_workspace(&server, &db, "invite-owner-ws").await;

    let result = sysadmin
        .custos()
        .create_user(CreateUserRequest {
            username: "invited-owner".to_string(),
            display_name: "Invited Owner".to_string(),
            email: None,
            workspace: ws.slug.clone(),
            role: "owner".to_string(),
        })
        .await;

    assert!(
        matches!(result, Err(atlas_client::ClientError::Api(ref p)) if p.status == 422),
        "role=owner must return 422, got {result:?}"
    );
    assert!(
        grants_on(&db, &workspace_target(ws.id.0)).await.is_empty(),
        "no role or share grant was created for the refused owner invite"
    );
    if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On {
        assert_eq!(
            members_of(&db, ws.id.0).await,
            vec![MemberRow {
                principal_id: owner_user.id.0,
                role: "owner".to_string(),
                source: "membership".to_string(),
            }],
            "only the seeded owner projection is present"
        );
        assert_eq!(
            owner_of(&db, ws.id.0).await,
            Some(owner_user.id.0),
            "the seeded owner metadata is unchanged"
        );
    } else {
        assert!(members_of(&db, ws.id.0).await.is_empty());
        assert_eq!(owner_of(&db, ws.id.0).await, None);
    }
    assert_eq!(v1_memberships_for_username(&db, "invited-owner").await, 0);

    db.teardown().await;
}

/// A V2 projection insert failure rolls the whole invite back: no V1
/// membership row, grant or projection row stays behind.
#[tokio::test]
async fn a_failed_v2_write_leaves_no_v1_membership_from_an_invite() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (sysadmin, _) = support::login_system_admin(&server, &db).await;
    let (_, ws, _) = login_user_with_workspace(&server, &db, "invite-fail-ws").await;
    let before = v1_member_count(&db, ws.id.0).await;
    let before_projection = members_of(&db, ws.id.0).await;

    db.conn()
        .execute_unprepared(
            "CREATE OR REPLACE FUNCTION platform.fail_workspace_member_insert() \
             RETURNS trigger LANGUAGE plpgsql AS $$ \
             BEGIN RAISE EXCEPTION 'forced V2 write failure'; END; $$",
        )
        .await
        .expect("create trigger function");
    db.conn()
        .execute_unprepared(
            "CREATE TRIGGER fail_workspace_member_insert \
             BEFORE INSERT ON acta.workspace_members \
             FOR EACH ROW EXECUTE FUNCTION platform.fail_workspace_member_insert()",
        )
        .await
        .expect("create trigger");

    let result = sysadmin
        .custos()
        .create_user(CreateUserRequest {
            username: "invite-fail-user".to_string(),
            display_name: "Invite Fail".to_string(),
            email: None,
            workspace: ws.slug.clone(),
            role: "admin".to_string(),
        })
        .await;

    match result {
        Err(atlas_client::ClientError::Api(ref problem)) => {
            assert_eq!(problem.status, 500, "forced V2 failure: {problem:?}")
        }
        other => panic!("expected the invite to fail with 500, got {other:?}"),
    }
    assert_eq!(
        v1_memberships_for_username(&db, "invite-fail-user").await,
        0,
        "no V1 membership row for the invited user may stay behind"
    );
    assert_eq!(
        v1_member_count(&db, ws.id.0).await,
        before,
        "the workspace memberships are unchanged"
    );
    assert!(
        grants_on(&db, &workspace_target(ws.id.0)).await.is_empty(),
        "no V2 grant may stay behind"
    );
    assert_eq!(
        members_of(&db, ws.id.0).await,
        before_projection,
        "no projection row may stay behind"
    );

    db.teardown().await;
}

/// A project's creator grant, its visibility and every share made on it
/// are mirrored as V2 grants on the project reference and revoked with
/// their V1 twin.
#[tokio::test]
async fn project_grants_and_visibility_are_mirrored_and_revoked() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner_client, ws, owner) = login_user_with_workspace(&server, &db, "dual-sharer").await;
    let (_, viewer) = login_user(&server, &db, "dual-viewer").await;
    let members_set = format!("acta::workspace::{}::members", ws.id.0);
    owner_client
        .acta()
        .add_member(&ws.slug, viewer.id.0, "member")
        .await
        .expect("a grantee must be a workspace member");

    let project = owner_client
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "Dual Project".to_string(),
                slug: "dual-project".to_string(),
                task_prefix: "DUAL".to_string(),
                visibility: None,
                visibility_role: None,
            },
        )
        .await
        .expect("create project");
    assert_eq!(project.visibility, "workspace", "V1 response unchanged");
    let target = project_target(project.id);

    let grants = grants_on(&db, &target).await;
    assert_eq!(
        grants.len(),
        2,
        "creator grant and members visibility grant"
    );
    assert_eq!(grants[0].subject_principal_id, Some(owner.id.0));
    assert_eq!(builtin(&grants[0]), ("builtin", Some("admin"), Some(2)));
    assert_eq!(grants[1].subject_kind, "principal_set");
    assert_eq!(
        grants[1].subject_principal_set.as_deref(),
        Some(members_set.as_str())
    );
    assert_eq!(builtin(&grants[1]), ("builtin", Some("editor"), Some(2)));

    let shared = owner_client
        .custos()
        .create_project_grant(
            &ws.slug,
            &project.slug,
            user_grant_req(viewer.id.0, "viewer"),
        )
        .await
        .expect("share with viewer");
    assert_eq!(shared.role, "viewer", "V1 response unchanged");
    let grants = grants_on(&db, &target).await;
    assert_eq!(grants.len(), 3);
    assert_eq!(grants[2].subject_principal_id, Some(viewer.id.0));
    assert_eq!(builtin(&grants[2]), ("builtin", Some("viewer"), Some(2)));
    assert_eq!(grants[2].created_by, owner.id.0);

    owner_client
        .custos()
        .create_project_grant(
            &ws.slug,
            &project.slug,
            user_grant_req(viewer.id.0, "editor"),
        )
        .await
        .expect("re-share as editor");
    let grants = grants_on(&db, &target).await;
    assert_eq!(grants.len(), 3, "a repeated V1 upsert replaces the V2 row");
    assert_eq!(builtin(&grants[2]), ("builtin", Some("editor"), Some(2)));

    owner_client
        .acta()
        .update_project(
            &ws.slug,
            &project.slug,
            UpdateProjectRequest {
                name: None,
                visibility: Some("private".to_string()),
                visibility_role: None,
                task_prefix: None,
            },
        )
        .await
        .expect("make private");
    let grants = grants_on(&db, &target).await;
    assert_eq!(grants.len(), 2, "private revokes the members set grant");
    assert!(grants.iter().all(|g| g.subject_kind == "principal"));

    owner_client
        .acta()
        .update_project(
            &ws.slug,
            &project.slug,
            UpdateProjectRequest {
                name: None,
                visibility: Some("workspace".to_string()),
                visibility_role: Some("viewer".to_string()),
                task_prefix: None,
            },
        )
        .await
        .expect("workspace viewer visibility");
    let grants = grants_on(&db, &target).await;
    assert_eq!(grants.len(), 3);
    let set_grant = grants
        .iter()
        .find(|g| g.subject_kind == "principal_set")
        .expect("members set grant");
    assert_eq!(builtin(set_grant), ("builtin", Some("viewer"), Some(2)));

    owner_client
        .custos()
        .delete_project_grant(&ws.slug, &project.slug, shared.id)
        .await
        .expect("revoke share");
    let grants = grants_on(&db, &target).await;
    assert_eq!(grants.len(), 2);
    assert!(
        grants
            .iter()
            .all(|g| g.subject_principal_id != Some(viewer.id.0))
    );

    db.teardown().await;
}

/// An admin membership and a share of the workspace to the same principal
/// are disjoint V2 rows: the membership is the custom role
/// `acta:workspace-admin`, the share is a built-in role, so creating and
/// deleting the share never touches the membership grant.
#[tokio::test]
async fn a_workspace_share_never_touches_the_admin_membership_grant() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner_client, ws, _owner) =
        login_user_with_workspace(&server, &db, "disjoint-owner").await;
    let (_, user) = login_user(&server, &db, "disjoint-admin").await;
    let target = workspace_target(ws.id.0);

    owner_client
        .acta()
        .add_member(&ws.slug, user.id.0, "admin")
        .await
        .expect("add admin");
    let admin = admin_role(&db).await.expect("admin role");
    let membership_grant = |rows: &[GrantRow]| {
        rows.iter()
            .filter(|row| row.subject_principal_id == Some(user.id.0))
            .filter(|row| row.authority_kind == "custom" && row.role_id == Some(admin.id))
            .count()
    };
    assert_eq!(membership_grant(&grants_on(&db, &target).await), 1);

    let share = owner_client
        .custos()
        .create_workspace_grant(&ws.slug, user_grant_req(user.id.0, "viewer"))
        .await
        .expect("share the workspace as viewer");
    let grants = grants_on(&db, &target).await;
    assert_eq!(grants.len(), 2, "membership grant and share: {grants:?}");
    assert_eq!(
        membership_grant(&grants),
        1,
        "the share left the membership"
    );
    let shared = grants
        .iter()
        .find(|row| row.authority_kind == "builtin")
        .expect("the share is a built-in grant");
    assert_eq!(shared.subject_principal_id, Some(user.id.0));
    assert_eq!(builtin(shared), ("builtin", Some("viewer"), Some(2)));

    owner_client
        .custos()
        .delete_workspace_grant(&ws.slug, share.id)
        .await
        .expect("delete the share");
    let grants = grants_on(&db, &target).await;
    assert_eq!(
        grants.len(),
        1,
        "only the membership grant is left: {grants:?}"
    );
    assert_eq!(membership_grant(&grants), 1);

    db.teardown().await;
}

fn key_grant_req(api_key_id: uuid::Uuid, role: &str) -> CreateGrantRequest {
    CreateGrantRequest {
        principal: GrantPrincipal {
            r#type: "api_key".to_string(),
            id: api_key_id,
        },
        role: role.to_string(),
    }
}

async fn personal_key(client: &atlas_client::AtlasClient, name: &str) -> uuid::Uuid {
    client
        .custos()
        .create_personal_api_key(CreatePersonalApiKeyRequest {
            name: name.to_string(),
            r#type: None,
            expires_at: None,
            initial_grant: None,
            scopes: None,
        })
        .await
        .expect("create personal key")
        .id
}

/// A personal key authenticates as its user's own principal, so it has no V2
/// subject of its own: sharing the workspace with it must not rewrite or
/// revoke the user's grant.
#[tokio::test]
async fn a_personal_key_workspace_grant_leaves_the_users_v2_grant() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (client, ws, user) = login_user_with_workspace(&server, &db, "personal-ws").await;
    let target = workspace_target(ws.id.0);
    let key = personal_key(&client, "personal-ws-key").await;

    client
        .custos()
        .create_workspace_grant(&ws.slug, user_grant_req(user.id.0, "editor"))
        .await
        .expect("share with self");
    let before = grants_on(&db, &target).await;
    assert_eq!(before.len(), 1, "{before:?}");

    let shared = client
        .custos()
        .create_workspace_grant(&ws.slug, key_grant_req(key, "viewer"))
        .await
        .expect("share with the personal key");
    assert_eq!(shared.principal.id, key);
    assert_eq!(shared.role, "viewer");
    let after_grant = grants_on(&db, &target).await;
    let listed = client
        .custos()
        .list_workspace_grants(&ws.slug, None, None)
        .await
        .expect("list");
    assert_eq!(listed.items.len(), 2, "both V1 rows");

    client
        .custos()
        .create_workspace_grant(&ws.slug, user_grant_req(user.id.0, "editor"))
        .await
        .expect("share with self again");
    let restored = grants_on(&db, &target).await;
    client
        .custos()
        .delete_workspace_grant(&ws.slug, shared.id)
        .await
        .expect("revoke the key's share");
    let after_revoke = grants_on(&db, &target).await;

    let listed = client
        .custos()
        .list_workspace_grants(&ws.slug, None, None)
        .await
        .expect("list");
    assert_eq!(listed.items.len(), 1, "only the key's V1 row is gone");
    assert_eq!(listed.items[0].principal.id, user.id.0);
    assert_eq!((after_grant, after_revoke), (before, restored));

    db.teardown().await;
}

/// The project twin of the workspace case: the user's grant is the creator
/// grant the project was made with.
#[tokio::test]
async fn a_personal_key_project_grant_leaves_the_users_v2_grant() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (client, ws, user) = login_user_with_workspace(&server, &db, "personal-proj").await;
    let project = client
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "Personal Project".to_string(),
                slug: "personal-project".to_string(),
                task_prefix: "PERS".to_string(),
                visibility: Some("private".to_string()),
                visibility_role: None,
            },
        )
        .await
        .expect("create project");
    let target = project_target(project.id);
    let key = personal_key(&client, "personal-proj-key").await;
    let before = grants_on(&db, &target).await;
    assert_eq!(before.len(), 1, "{before:?}");
    assert_eq!(builtin(&before[0]), ("builtin", Some("admin"), Some(2)));

    let shared = client
        .custos()
        .create_project_grant(&ws.slug, &project.slug, key_grant_req(key, "viewer"))
        .await
        .expect("share with the personal key");
    assert_eq!(shared.principal.id, key);
    assert_eq!(shared.role, "viewer");
    let after_grant = grants_on(&db, &target).await;
    let listed = client
        .custos()
        .list_project_grants(&ws.slug, &project.slug, None, None)
        .await
        .expect("list");
    assert_eq!(listed.items.len(), 2, "both V1 rows");

    client
        .custos()
        .create_project_grant(&ws.slug, &project.slug, user_grant_req(user.id.0, "admin"))
        .await
        .expect("share with self");
    let restored = grants_on(&db, &target).await;
    client
        .custos()
        .delete_project_grant(&ws.slug, &project.slug, shared.id)
        .await
        .expect("revoke the key's share");
    let after_revoke = grants_on(&db, &target).await;

    let listed = client
        .custos()
        .list_project_grants(&ws.slug, &project.slug, None, None)
        .await
        .expect("list");
    assert_eq!(listed.items.len(), 1, "only the key's V1 row is gone");
    assert_eq!(listed.items[0].principal.id, user.id.0);
    assert_eq!((after_grant, after_revoke), (before, restored));

    db.teardown().await;
}

/// A project made through a personal key grants the creator role to the key
/// in V1; the V2 rows must not hand it to the key's user.
#[tokio::test]
async fn a_project_made_with_a_personal_key_grants_its_user_nothing_in_v2() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (client, ws, _user) = login_user_with_workspace(&server, &db, "personal-make").await;
    let key = client
        .custos()
        .create_personal_api_key(CreatePersonalApiKeyRequest {
            name: "personal-make-key".to_string(),
            r#type: None,
            expires_at: None,
            initial_grant: None,
            scopes: Some(vec![ApiKeyScope::ProjectsRead, ApiKeyScope::ProjectsCreate]),
        })
        .await
        .expect("create personal key");
    client
        .custos()
        .create_workspace_grant(&ws.slug, key_grant_req(key.id, "editor"))
        .await
        .expect("share with the personal key");

    let project = atlas_client::AtlasClient::new(server.base_url())
        .with_token(key.secret)
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "Key Project".to_string(),
                slug: "key-project".to_string(),
                task_prefix: "KEYP".to_string(),
                visibility: Some("private".to_string()),
                visibility_role: None,
            },
        )
        .await
        .expect("create project with the key");

    let listed = client
        .custos()
        .list_project_grants(&ws.slug, &project.slug, None, None)
        .await
        .expect("list");
    assert_eq!(listed.items.len(), 1, "the V1 creator grant");
    assert_eq!(listed.items[0].principal.id, key.id);
    assert_eq!(listed.items[0].role, "editor");
    let v2 = grants_on(&db, &project_target(project.id)).await;
    assert!(v2.is_empty(), "{v2:?}");

    db.teardown().await;
}

/// An agent key has its own principal, so its grant keeps a V2 twin that is
/// replaced on re-grant and revoked with the V1 row.
#[tokio::test]
async fn an_agent_key_grant_is_mirrored_on_the_agent_principal() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (client, ws, user) = login_user_with_workspace(&server, &db, "agent-grant").await;
    let target = workspace_target(ws.id.0);
    let agent = client
        .custos()
        .create_agent(CreateAgentRequest {
            display_name: "dual-agent".to_string(),
        })
        .await
        .expect("create agent");
    let key = client
        .custos()
        .create_agent_api_key(CreateAgentApiKeyRequest {
            agent_id: agent.id,
            name: "dual-agent-key".to_string(),
            r#type: None,
            expires_at: None,
            initial_grant: None,
            scopes: None,
        })
        .await
        .expect("create agent key")
        .id;

    client
        .custos()
        .create_workspace_grant(&ws.slug, key_grant_req(key, "viewer"))
        .await
        .expect("share with the agent key");
    let shared = client
        .custos()
        .create_workspace_grant(&ws.slug, key_grant_req(key, "editor"))
        .await
        .expect("re-share with the agent key");
    let grants = grants_on(&db, &target).await;
    assert_eq!(grants.len(), 1, "{grants:?}");
    assert_eq!(grants[0].subject_principal_id, Some(agent.id));
    assert_eq!(builtin(&grants[0]), ("builtin", Some("editor"), Some(2)));
    assert_eq!(grants[0].created_by, user.id.0);

    client
        .custos()
        .delete_workspace_grant(&ws.slug, shared.id)
        .await
        .expect("revoke the agent key's share");
    assert!(grants_on(&db, &target).await.is_empty());

    db.teardown().await;
}

const SHARING_CUSTOS_ACTIONS: [&str; 7] = [
    "custos::grant::create",
    "custos::grant::delete",
    "custos::group::create",
    "custos::group::update",
    "custos::group::delete",
    "custos::group::add_member",
    "custos::group::remove_member",
];

fn expected_sharing_actions() -> Vec<&'static str> {
    let mut actions = SHARING_CUSTOS_ACTIONS.to_vec();
    actions.sort();
    actions
}

fn role_custos_actions(role: &RoleRow) -> Vec<&str> {
    let mut actions: Vec<&str> = role
        .actions
        .iter()
        .filter(|action| action.starts_with("custos::"))
        .map(String::as_str)
        .collect();
    actions.sort();
    actions
}

const GROUP_ACTIONS: [&str; 5] = [
    "custos::group::create",
    "custos::group::update",
    "custos::group::delete",
    "custos::group::add_member",
    "custos::group::remove_member",
];

fn v2_builtin_grant(target: &str, role: &str) -> CreateGrantV2Request {
    CreateGrantV2Request {
        subject: SubjectDto::Principal {
            id: uuid::Uuid::now_v7(),
        },
        target: TargetDto::Ref {
            value: target.to_string(),
        },
        authority: AuthorityDto::Builtin {
            name: role.to_string(),
            version: 1,
        },
    }
}

fn v2_builtin_grant_to(target: &str, subject: uuid::Uuid, role: &str) -> CreateGrantV2Request {
    CreateGrantV2Request {
        subject: SubjectDto::Principal { id: subject },
        target: TargetDto::Ref {
            value: target.to_string(),
        },
        authority: AuthorityDto::Builtin {
            name: role.to_string(),
            version: 1,
        },
    }
}

fn v2_actions_grant(target: &str, actions: &[&str]) -> CreateGrantV2Request {
    CreateGrantV2Request {
        subject: SubjectDto::Principal {
            id: uuid::Uuid::now_v7(),
        },
        target: TargetDto::Ref {
            value: target.to_string(),
        },
        authority: AuthorityDto::Actions {
            actions: actions.iter().map(|raw| (*raw).to_string()).collect(),
        },
    }
}

async fn grant_all_scopes(db: &TestDb, key_id: uuid::Uuid) {
    let scopes: Vec<String> = Capability::ALL
        .iter()
        .map(|capability| capability.as_str().to_string())
        .collect();
    db.conn()
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE custos.api_keys SET scopes = $1 WHERE id = $2",
            [scopes.into(), key_id.into()],
        ))
        .await
        .expect("update key scopes");
}

async fn set_role_actions(db: &TestDb, role_id: uuid::Uuid, actions: Vec<String>) {
    db.conn()
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE custos.roles SET actions = $1 WHERE id = $2",
            [actions.into(), role_id.into()],
        ))
        .await
        .expect("update role actions");
}

fn assert_role_has_sharing_actions(role: &RoleRow, context: &str) {
    assert_eq!(
        role_custos_actions(role),
        expected_sharing_actions(),
        "{context}"
    );
}

const RELEASED_ADMIN_V1: [(&str, &str); 14] = [
    ("attachment", "delete read rename share_link"),
    ("automation_rule", "create delete read update"),
    (
        "board",
        "archive create delete manage_columns move presence read update",
    ),
    ("comment", "delete_own moderate update_own"),
    (
        "document",
        "attach comment copy create delete move presence purge read read_history restore share_link update update_content",
    ),
    (
        "folder",
        "copy create delete move purge read restore update",
    ),
    ("integration_config", "create delete read update"),
    (
        "project",
        "create delete manage_access purge read restore update",
    ),
    ("saved_search", "create delete read update"),
    ("share_link", "create read revoke"),
    (
        "task",
        "assign attach comment create delete manage_checklist move read read_activity reference update",
    ),
    ("task_view", "create delete read update"),
    ("webhook", "create delete read read_deliveries update"),
    (
        "workspace",
        "export import manage_access manage_config manage_members read read_activity subscribe_events update",
    ),
];

fn released_admin_v1_acta_actions() -> Vec<String> {
    let mut actions: Vec<String> = RELEASED_ADMIN_V1
        .iter()
        .flat_map(|(kind, names)| {
            names
                .split(' ')
                .map(move |name| format!("acta::{kind}::{name}"))
        })
        .collect();
    actions.sort();
    actions
}

/// A membership role row written before the sharing exception is upgraded
/// only by the startup step: the V2 grants route, GET /roles and membership
/// writes leave it untouched until startup runs, and a second startup run
/// changes nothing.
#[tokio::test]
async fn original_membership_role_rows_are_upgraded_by_startup_not_by_routes() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (client, owner_user) = login_user(&server, &db, "legacy-owner").await;
    let ws = client
        .acta()
        .create_workspace("Legacy Rows")
        .await
        .expect("create workspace");
    let owner = owner_role(&db).await.expect("owner role");
    let mut legacy_owner_actions = released_admin_v1_acta_actions();
    legacy_owner_actions
        .extend(["acta::workspace::transfer", "acta::workspace::delete"].map(String::from));
    legacy_owner_actions.sort();
    set_role_actions(&db, owner.id, legacy_owner_actions).await;
    let legacy_owner = owner_role(&db).await.expect("owner role");
    assert!(role_custos_actions(&legacy_owner).is_empty());

    let refused = client
        .custos()
        .create_grant_v2(v2_builtin_grant(&workspace_target(ws.id), "viewer"))
        .await
        .expect_err("a legacy owner has no grant::create until startup upgrades the row");
    assert_eq!(forbidden_status(refused), 403);
    let (platform_admin, _) = support::login_system_admin(&server, &db).await;
    platform_admin
        .custos()
        .list_roles("acta")
        .await
        .expect("list roles");
    assert_eq!(
        owner_role(&db).await.expect("owner role"),
        legacy_owner,
        "neither the grant route nor GET /roles upgrades the owner row"
    );

    let (_, first_admin) = login_user(&server, &db, "legacy-admin-one").await;
    client
        .acta()
        .add_member(&ws.slug, first_admin.id.0, "admin")
        .await
        .expect("add admin");
    let admin = admin_role(&db).await.expect("admin role");
    set_role_actions(&db, admin.id, released_admin_v1_acta_actions()).await;
    let legacy_admin = admin_role(&db).await.expect("admin role");

    let (_, second_admin) = login_user(&server, &db, "legacy-admin-two").await;
    client
        .acta()
        .add_member(&ws.slug, second_admin.id.0, "admin")
        .await
        .expect("add second admin");
    assert_eq!(
        admin_role(&db).await.expect("admin role"),
        legacy_admin,
        "a membership write does not upgrade the legacy admin row"
    );

    run_startup_membership_upgrade(&db).await;
    assert_role_has_sharing_actions(
        &owner_role(&db).await.expect("owner role"),
        "the startup step gave the legacy owner row the seven actions",
    );
    assert_role_has_sharing_actions(
        &admin_role(&db).await.expect("admin role"),
        "the startup step gave the legacy admin row the seven actions",
    );
    let upgraded_owner = owner_role(&db).await.expect("owner role");
    let upgraded_admin = admin_role(&db).await.expect("admin role");

    run_startup_membership_upgrade(&db).await;
    assert_eq!(
        owner_role(&db).await.expect("owner role"),
        upgraded_owner,
        "a second startup run leaves the owner row unchanged"
    );
    assert_eq!(
        admin_role(&db).await.expect("admin role"),
        upgraded_admin,
        "a second startup run leaves the admin row unchanged"
    );

    client
        .custos()
        .create_grant_v2(v2_builtin_grant_to(
            &workspace_target(ws.id),
            owner_user.id.0,
            "viewer",
        ))
        .await
        .expect("after startup the owner can share");

    db.teardown().await;
}

/// Startup leaves a reserved-name row whose actions match neither the legacy
/// nor the current set untouched.
#[tokio::test]
async fn startup_upgrade_leaves_a_non_matching_membership_role_row_untouched() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (client, _) = login_user(&server, &db, "nonmatch-owner").await;
    client
        .acta()
        .create_workspace("Non Matching")
        .await
        .expect("create workspace");
    let owner = owner_role(&db).await.expect("owner role");
    let mut non_matching = owner.actions.clone();
    non_matching.push("custos::grant::read".to_string());
    non_matching.sort();
    non_matching.dedup();
    set_role_actions(&db, owner.id, non_matching).await;
    let before = owner_role(&db).await.expect("owner role");
    assert!(role_custos_actions(&before).contains(&"custos::grant::read"));

    run_startup_membership_upgrade(&db).await;
    run_startup_membership_upgrade(&db).await;
    assert_eq!(
        owner_role(&db).await.expect("owner role"),
        before,
        "a reserved-name row with another action set is left untouched"
    );

    db.teardown().await;
}

/// A reserved role row with an eighth Custos action fails closed for its
/// holders only: V2 sharing by the owner is 503, an admin's V2 sharing and
/// V1 requests keep working, and the row is never rewritten.
#[tokio::test]
async fn a_reserved_role_with_an_eighth_custos_action_fails_closed_for_its_holders_only() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner_client, _) = login_user(&server, &db, "eighth-owner").await;
    let ws = owner_client
        .acta()
        .create_workspace("Eighth Action")
        .await
        .expect("create workspace");
    let (admin_client, admin) = login_user(&server, &db, "eighth-admin").await;
    owner_client
        .acta()
        .add_member(&ws.slug, admin.id.0, "admin")
        .await
        .expect("add admin");

    let owner = owner_role(&db).await.expect("owner role");
    let mut corrupted = owner.actions.clone();
    corrupted.push("custos::grant::read".to_string());
    corrupted.sort();
    corrupted.dedup();
    set_role_actions(&db, owner.id, corrupted.clone()).await;

    let owner_share = owner_client
        .custos()
        .create_grant_v2(v2_builtin_grant(&workspace_target(ws.id), "viewer"))
        .await
        .expect_err("the owner's stored role no longer resolves");
    let problem = problem_of(owner_share);
    assert_eq!(problem.status, 503, "{problem:?}");
    assert_eq!(problem.r#type, "urn:atlas:error:authorization-unavailable");

    admin_client
        .custos()
        .create_grant_v2(v2_builtin_grant_to(
            &workspace_target(ws.id),
            admin.id.0,
            "viewer",
        ))
        .await
        .expect("the admin's V2 sharing still works");

    if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On {
        let read = owner_client
            .acta()
            .list_projects(&ws.slug, None, None)
            .await
            .expect_err("the corrupted owner role is unavailable under V2");
        assert_eq!(problem_of(read).status, 503);
        let write = owner_client
            .acta()
            .create_project(
                &ws.slug,
                CreateProjectRequest {
                    name: "V1 Still Works".to_string(),
                    slug: "v1-still-works".to_string(),
                    task_prefix: "V1W".to_string(),
                    visibility: Some("private".to_string()),
                    visibility_role: None,
                },
            )
            .await
            .expect_err("the corrupted owner role is unavailable under V2");
        assert_eq!(problem_of(write).status, 503);
    } else {
        owner_client
            .acta()
            .list_projects(&ws.slug, None, None)
            .await
            .expect("the owner's V1 read keeps working");
        owner_client
            .acta()
            .create_project(
                &ws.slug,
                CreateProjectRequest {
                    name: "V1 Still Works".to_string(),
                    slug: "v1-still-works".to_string(),
                    task_prefix: "V1W".to_string(),
                    visibility: Some("private".to_string()),
                    visibility_role: None,
                },
            )
            .await
            .expect("the owner's V1 write keeps working");
    }
    admin_client
        .acta()
        .list_projects(&ws.slug, None, None)
        .await
        .expect("the admin's read keeps working");

    run_startup_membership_upgrade(&db).await;
    assert_eq!(
        owner_role(&db).await.expect("owner role").actions,
        corrupted,
        "the row is never rewritten"
    );

    db.teardown().await;
}

/// A grant whose authority is one of the two reserved workspace membership
/// roles is a membership: the V2 grant routes refuse to create or revoke it
/// for every caller, platform admins included, without changing stored rows
/// or writing audit rows; ordinary custom roles and built-in shares keep
/// working, and unreachable or unknown grant ids keep their existing answer.
#[tokio::test]
async fn membership_role_grants_are_refused_on_create_and_revoke_for_every_caller() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner_client, owner) = login_user(&server, &db, "guard-owner").await;
    let ws = owner_client
        .acta()
        .create_workspace("Membership Guard")
        .await
        .expect("create workspace");
    let target = workspace_target(ws.id);
    let owner_role_row = owner_role(&db).await.expect("owner role");
    let owner_grant = membership_grant_id(&db, &target, owner.id.0, owner_role_row.id).await;

    let (admin_client, admin) = login_user(&server, &db, "guard-admin").await;
    owner_client
        .acta()
        .add_member(&ws.slug, admin.id.0, "admin")
        .await
        .expect("add admin");
    let (_, admin_two) = login_user(&server, &db, "guard-admin-two").await;
    owner_client
        .acta()
        .add_member(&ws.slug, admin_two.id.0, "admin")
        .await
        .expect("add second admin");
    let admin_role_row = admin_role(&db).await.expect("admin role");
    let admin_grant = membership_grant_id(&db, &target, admin_two.id.0, admin_role_row.id).await;

    let (member_client, member) = login_user(&server, &db, "guard-member").await;
    owner_client
        .acta()
        .add_member(&ws.slug, member.id.0, "member")
        .await
        .expect("add member");

    let (platform_admin, _) = support::login_system_admin(&server, &db).await;
    let before_grants = grants_on(&db, &target).await;
    let before_owner_role = owner_role(&db).await.expect("owner role");
    let before_admin_role = admin_role(&db).await.expect("admin role");
    let before_audit = grant_audit_count(&db).await;

    for (client, grant_id, context) in [
        (
            &admin_client,
            owner_grant,
            "an admin cannot revoke the owner's membership grant",
        ),
        (
            &admin_client,
            admin_grant,
            "an admin cannot revoke another admin's membership grant",
        ),
        (
            &owner_client,
            owner_grant,
            "the last owner cannot revoke the owner's membership grant",
        ),
        (
            &platform_admin,
            owner_grant,
            "a platform admin cannot revoke the owner's membership grant",
        ),
        (
            &platform_admin,
            admin_grant,
            "a platform admin cannot revoke an admin's membership grant",
        ),
    ] {
        let refused = client
            .custos()
            .delete_grant_v2(grant_id)
            .await
            .expect_err(context);
        assert_membership_grant_reserved(refused, context);
    }

    let reserved_subject = SubjectDto::Principal {
        id: uuid::Uuid::now_v7(),
    };
    for (client, role_id, context) in [
        (
            &owner_client,
            owner_role_row.id,
            "an owner cannot grant the owner membership role",
        ),
        (
            &owner_client,
            admin_role_row.id,
            "an owner cannot grant the admin membership role",
        ),
        (
            &platform_admin,
            owner_role_row.id,
            "a platform admin cannot grant the owner membership role",
        ),
        (
            &platform_admin,
            admin_role_row.id,
            "a platform admin cannot grant the admin membership role",
        ),
    ] {
        let refused = client
            .custos()
            .create_grant_v2(CreateGrantV2Request {
                subject: reserved_subject.clone(),
                target: TargetDto::Ref {
                    value: target.clone(),
                },
                authority: AuthorityDto::Custom { role_id },
            })
            .await
            .expect_err(context);
        assert_membership_grant_reserved(refused, context);
    }

    assert_eq!(
        grants_on(&db, &target).await,
        before_grants,
        "no refused request changed a grant row"
    );
    assert_eq!(
        owner_role(&db).await.expect("owner role"),
        before_owner_role,
        "no refused request changed the owner role row"
    );
    assert_eq!(
        admin_role(&db).await.expect("admin role"),
        before_admin_role,
        "no refused request changed the admin role row"
    );
    assert_eq!(
        grant_audit_count(&db).await,
        before_audit,
        "no refused membership grant request wrote a grant audit row"
    );

    let member_refused = member_client
        .custos()
        .delete_grant_v2(owner_grant)
        .await
        .expect_err("an unreachable grant id stays 403");
    assert_eq!(forbidden_status(member_refused), 403);
    let unknown = platform_admin
        .custos()
        .delete_grant_v2(uuid::Uuid::now_v7())
        .await
        .expect_err("an unknown grant id stays 404");
    assert_eq!(problem_of(unknown).status, 404);

    let similar_role = platform_admin
        .custos()
        .create_role(CreateRoleRequest {
            product: "acta".to_string(),
            name: "acta:workspace".to_string(),
            actions: vec!["acta::document::read".to_string()],
        })
        .await
        .expect("an ordinary custom role with a similar name is created");
    let member_subject = SubjectDto::Principal { id: member.id.0 };
    let ordinary_grant = platform_admin
        .custos()
        .create_grant_v2(CreateGrantV2Request {
            subject: member_subject.clone(),
            target: TargetDto::Ref {
                value: target.clone(),
            },
            authority: AuthorityDto::Custom {
                role_id: similar_role.id,
            },
        })
        .await
        .expect("a grant with an ordinary custom role still works");
    platform_admin
        .custos()
        .delete_grant_v2(ordinary_grant.id)
        .await
        .expect("an ordinary custom role grant can still be revoked");

    let share = platform_admin
        .custos()
        .create_grant_v2(v2_builtin_grant_to(&target, member.id.0, "viewer"))
        .await
        .expect("a built-in workspace share still works");
    platform_admin
        .custos()
        .delete_grant_v2(share.id)
        .await
        .expect("a built-in workspace share can still be revoked");

    db.teardown().await;
}

struct HangingProvider;

#[async_trait]
impl ResourceProvider for HangingProvider {
    async fn validate_ref(&self, _resource: &ResourceRef) -> Result<bool, CapabilityError> {
        std::future::pending().await
    }

    async fn path_of(&self, _resource: &ResourceRef) -> Result<Vec<ResourceRef>, CapabilityError> {
        std::future::pending().await
    }

    async fn ancestors(
        &self,
        _resource: &ResourceRef,
    ) -> Result<Vec<ResourceRef>, CapabilityError> {
        std::future::pending().await
    }

    async fn members_of(
        &self,
        _set: &PrincipalSetId,
    ) -> Result<Vec<atlas_core::ids::PrincipalId>, CapabilityError> {
        std::future::pending().await
    }

    async fn catalog(&self) -> Result<ProviderCatalog, CapabilityError> {
        std::future::pending().await
    }

    async fn resource_facts(
        &self,
        _resources: &[ResourceRef],
    ) -> Result<Vec<ResourceFacts>, CapabilityError> {
        std::future::pending().await
    }
}

/// The audit-mode delegation check runs after the response: an evaluation
/// that never answers (a hanging provider with a long provider timeout)
/// does not delay the membership write, and its own timeout counts it as
/// `unavailable`.
#[tokio::test]
async fn a_hanging_delegation_check_does_not_delay_the_write() {
    let db = TestDb::create().await.expect("TestDb::create");
    let state = AppState::for_test(db.conn().clone())
        .await
        .expect("AppState::for_test");
    let settings = AuthorizationSettings {
        catalog: validation_catalog(&state.registry).expect("catalog"),
        deny_mode: DenyMode::Disabled,
        provider_timeout: Duration::from_secs(60),
    };
    let hanging = AuthorizationService::new(
        ProviderSet::new()
            .with("acta", Arc::new(HangingProvider))
            .with("custos", Arc::new(HangingProvider)),
        PgAuthorizationFactsStore {
            conn: db.conn().clone(),
        },
        PgGroupMembershipSource {
            conn: db.conn().clone(),
        },
        Arc::new(TokioSleeper),
        settings,
    );
    let recorder = PrometheusBuilder::new().build_recorder();
    let metrics = recorder.handle();
    let _recorder = metrics::set_default_local_recorder(&recorder);
    let server =
        TestServer::spawn_with_state(state.with_authorization_service(Arc::new(hanging))).await;
    let (owner_client, ws, _owner) = login_user_with_workspace(&server, &db, "prompt-owner").await;
    let (_, user) = login_user(&server, &db, "prompt-admin").await;

    let started = std::time::Instant::now();
    let added = tokio::time::timeout(
        Duration::from_secs(10),
        owner_client.acta().add_member(&ws.slug, user.id.0, "admin"),
    )
    .await
    .expect("the write must not wait for the delegation check")
    .expect("add admin");
    let elapsed = started.elapsed();

    assert_eq!(added.role.as_deref(), Some("admin"));
    assert!(
        elapsed < Duration::from_secs(2),
        "the response must not wait for the audit check, took {elapsed:?}"
    );
    assert_eq!(grants_on(&db, &workspace_target(ws.id.0)).await.len(), 1);

    let unavailable =
        format!("{WOULD_REFUSE_TOTAL}{{operation=\"add_member\",reason=\"unavailable\"}} 1");
    let mut rendered = metrics.render();
    for _ in 0..40 {
        if rendered.contains(&unavailable) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        rendered = metrics.render();
    }
    assert!(
        rendered.contains(&unavailable),
        "the timed-out check is counted as unavailable, got:\n{rendered}"
    );

    db.teardown().await;
}

fn forbidden_status(err: atlas_client::ClientError) -> u16 {
    match err {
        atlas_client::ClientError::Api(problem) => problem.status,
        other => panic!("expected an API problem, got {other:?}"),
    }
}

fn expect_forbidden(
    result: Result<atlas_api::dtos::authorization::GrantV2Dto, atlas_client::ClientError>,
) -> u16 {
    forbidden_status(result.expect_err("the request must be refused"))
}

fn problem_of(err: atlas_client::ClientError) -> atlas_api::problem::ProblemDetails {
    match err {
        atlas_client::ClientError::Api(problem) => problem,
        other => panic!("expected an API problem, got {other:?}"),
    }
}

fn assert_membership_grant_reserved(err: atlas_client::ClientError, context: &str) {
    let problem = problem_of(err);
    assert_eq!(problem.status, 422, "{context}: {problem:?}");
    let detail = problem.detail.unwrap_or_default();
    assert!(
        detail.contains("reserved for workspace membership roles"),
        "{context}: {detail}"
    );
    let hint = problem.hint.unwrap_or_default();
    assert!(
        hint.contains("/api/v2/acta/workspaces/{ws}/members"),
        "{context}: {hint}"
    );
}

fn reg5_registry() -> atlas_core::registry::Registry {
    atlas_core::registry::build(atlas_server::reg5::reg5_component_entries(
        atlas_server::reg5::StorageBackend::Filesystem,
    ))
    .expect("REG-5 entries build")
}

async fn run_startup_membership_upgrade(db: &TestDb) {
    upgrade_membership_roles(db.conn(), &reg5_registry())
        .await
        .expect("upgrade membership roles");
}

async fn membership_grant_id(
    db: &TestDb,
    target: &str,
    principal: uuid::Uuid,
    role_id: uuid::Uuid,
) -> uuid::Uuid {
    all_grants_on(db, target)
        .await
        .into_iter()
        .find(|row| {
            row.subject_principal_id == Some(principal)
                && row.authority_kind == "custom"
                && row.role_id == Some(role_id)
        })
        .map(|row| row.id)
        .expect("membership grant")
}

async fn grant_audit_count(db: &TestDb) -> i64 {
    CountRow::find_by_statement(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT COUNT(*)::bigint AS count FROM custos.security_audit_log \
         WHERE action LIKE 'grant.%'",
    ))
    .one(db.conn())
    .await
    .expect("query grant audit count")
    .expect("count row")
    .count
}

/// Owners and admins can share the workspace and its children through the V2
/// grants route with the roles they hold; the same route still refuses a
/// plain member, an editor asking beyond its authority, a key, another
/// workspace and a role above the actor's own.
#[tokio::test]
async fn owners_and_admins_share_through_v2_grants_within_their_authority() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner, _) = login_user(&server, &db, "v2-share-owner").await;
    let ws = owner
        .acta()
        .create_workspace("V2 Sharing")
        .await
        .expect("create workspace");
    let project = owner
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "V2 Share Project".to_string(),
                slug: "v2-share-project".to_string(),
                task_prefix: "VSP".to_string(),
                visibility: Some("private".to_string()),
                visibility_role: None,
            },
        )
        .await
        .expect("create project");
    let folder = owner
        .acta()
        .create_folder(
            &ws.slug,
            &project.slug,
            CreateFolderRequest {
                name: "Shared Folder".to_string(),
                parent_folder_id: None,
            },
        )
        .await
        .expect("create folder");
    let document = owner
        .acta()
        .create_document(
            &ws.slug,
            &project.slug,
            CreateDocumentRequest {
                title: "Shared Document".to_string(),
                folder_id: Some(folder.id),
                content: None,
            },
        )
        .await
        .expect("create document");
    let board = owner
        .acta()
        .create_board(
            &ws.slug,
            &project.slug,
            CreateBoardRequest {
                name: "Shared Board".to_string(),
                folder_id: Some(folder.id),
            },
        )
        .await
        .expect("create board");
    let (admin, admin_user) = login_user(&server, &db, "v2-share-admin").await;
    owner
        .acta()
        .add_member(&ws.slug, admin_user.id.0, "admin")
        .await
        .expect("add admin member");
    let (_, recipient) = login_user(&server, &db, "v2-share-recipient").await;
    owner
        .acta()
        .add_member(&ws.slug, recipient.id.0, "member")
        .await
        .expect("add recipient member");

    let targets = [
        workspace_target(ws.id),
        project_target(project.id),
        format!("acta::folder::{}", folder.id),
        format!("acta::document::{}", document.id),
        format!("acta::board::{}", board.id),
    ];
    for client in [&owner, &admin] {
        for target in &targets {
            for role in ["viewer", "editor", "admin"] {
                client
                    .custos()
                    .create_grant_v2(v2_builtin_grant_to(target, recipient.id.0, role))
                    .await
                    .unwrap_or_else(|error| {
                        panic!("sharing {target} with {role} failed: {error:?}")
                    });
            }
        }
    }

    let shared = owner
        .custos()
        .create_grant_v2(v2_builtin_grant_to(
            &workspace_target(ws.id),
            recipient.id.0,
            "editor",
        ))
        .await
        .expect("owner share to revoke");
    admin
        .custos()
        .delete_grant_v2(shared.id)
        .await
        .expect("an admin can revoke a grant on the workspace");

    let (member_client, member) = login_user(&server, &db, "v2-share-member").await;
    owner
        .acta()
        .add_member(&ws.slug, member.id.0, "member")
        .await
        .expect("add member");
    assert_eq!(
        expect_forbidden(
            member_client
                .custos()
                .create_grant_v2(v2_builtin_grant(&workspace_target(ws.id), "admin"))
                .await
        ),
        403
    );

    let (editor_client, editor) = login_user(&server, &db, "v2-share-editor").await;
    owner
        .acta()
        .add_member(&ws.slug, editor.id.0, "member")
        .await
        .expect("add editor member");
    owner
        .custos()
        .create_workspace_grant(&ws.slug, user_grant_req(editor.id.0, "editor"))
        .await
        .expect("share editor role");
    assert_eq!(
        expect_forbidden(
            editor_client
                .custos()
                .create_grant_v2(v2_builtin_grant(&workspace_target(ws.id), "admin"))
                .await
        ),
        403
    );

    let (other, _) = login_user(&server, &db, "v2-share-other").await;
    let other_ws = other
        .acta()
        .create_workspace("V2 Other")
        .await
        .expect("other workspace");
    for client in [&owner, &admin] {
        assert_eq!(
            expect_forbidden(
                client
                    .custos()
                    .create_grant_v2(v2_builtin_grant(&workspace_target(other_ws.id), "admin"))
                    .await
            ),
            403
        );
    }

    let group_a = owner
        .custos()
        .create_group(
            &ws.slug,
            CreateGroupRequest {
                name: "Workspace A Group".to_string(),
            },
        )
        .await
        .expect("group in workspace A");
    let group_b = other
        .custos()
        .create_group(
            &other_ws.slug,
            CreateGroupRequest {
                name: "Workspace B Group".to_string(),
            },
        )
        .await
        .expect("group in workspace B");
    for target in [
        format!("custos::group::{}", group_b.id),
        format!("custos::group::{}", group_a.id),
        "custos::platform::atlas".to_string(),
    ] {
        for client in [&owner, &admin] {
            assert_eq!(
                expect_forbidden(
                    client
                        .custos()
                        .create_grant_v2(v2_actions_grant(&target, &GROUP_ACTIONS))
                        .await
                ),
                403,
                "no group authority on {target}"
            );
        }
    }

    let owner_role_id = owner_role(&db).await.expect("owner role").id;
    let reserved_grant = admin
        .custos()
        .create_grant_v2(CreateGrantV2Request {
            subject: SubjectDto::Principal {
                id: uuid::Uuid::now_v7(),
            },
            target: TargetDto::Ref {
                value: workspace_target(ws.id),
            },
            authority: AuthorityDto::Custom {
                role_id: owner_role_id,
            },
        })
        .await
        .expect_err("an admin cannot grant the owner membership role");
    assert_eq!(
        forbidden_status(reserved_grant),
        403,
        "the owner role is beyond an admin's own authority"
    );

    let personal = owner
        .custos()
        .create_personal_api_key(CreatePersonalApiKeyRequest {
            name: "v2-share-personal".to_string(),
            r#type: None,
            expires_at: None,
            initial_grant: None,
            scopes: None,
        })
        .await
        .expect("personal key");
    grant_all_scopes(&db, personal.id).await;
    let personal_client =
        atlas_client::AtlasClient::new(server.base_url().to_string()).with_token(personal.secret);
    assert_eq!(
        expect_forbidden(
            personal_client
                .custos()
                .create_grant_v2(v2_builtin_grant(&workspace_target(ws.id), "viewer"))
                .await
        ),
        403
    );

    let agent = owner
        .custos()
        .create_agent(CreateAgentRequest {
            display_name: "v2-share-agent".to_string(),
        })
        .await
        .expect("agent");
    let agent_key = owner
        .custos()
        .create_agent_api_key(CreateAgentApiKeyRequest {
            agent_id: agent.id,
            name: "v2-share-agent-key".to_string(),
            r#type: None,
            expires_at: None,
            initial_grant: None,
            scopes: None,
        })
        .await
        .expect("agent key");
    grant_all_scopes(&db, agent_key.id).await;
    let agent_client =
        atlas_client::AtlasClient::new(server.base_url().to_string()).with_token(agent_key.secret);
    assert_eq!(
        expect_forbidden(
            agent_client
                .custos()
                .create_grant_v2(v2_builtin_grant(&workspace_target(ws.id), "viewer"))
                .await
        ),
        403
    );

    db.teardown().await;
}

#[test]
fn api_key_ceilings_lack_every_sharing_action() {
    let ceiling = atlas_server::authz::v2_ceiling::api_key_ceiling(&Capability::ALL);

    for raw in SHARING_CUSTOS_ACTIONS {
        let action: ActionId = raw.parse().expect("valid action id");
        assert!(!ceiling.permits(&action), "a key must lack {raw}");
    }
}

/// The audit-only delegation check no longer counts an owner or admin sharing
/// within its own authority as a would-be refusal.
#[tokio::test]
async fn legitimate_shares_by_owners_and_admins_are_not_counted_as_would_refuse() {
    let db = TestDb::create().await.expect("TestDb::create");
    let state = AppState::for_test(db.conn().clone())
        .await
        .expect("AppState::for_test");
    let recorder = PrometheusBuilder::new().build_recorder();
    let metrics = recorder.handle();
    let _recorder = metrics::set_default_local_recorder(&recorder);
    let server = TestServer::spawn_with_state(state).await;
    let (owner, _) = login_user(&server, &db, "metric-share-owner").await;
    let ws = owner
        .acta()
        .create_workspace("Metric Sharing")
        .await
        .expect("create workspace");
    let project = owner
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "Metric Project".to_string(),
                slug: "metric-project".to_string(),
                task_prefix: "MTR".to_string(),
                visibility: Some("private".to_string()),
                visibility_role: None,
            },
        )
        .await
        .expect("create project");
    let (_, sharee) = login_user(&server, &db, "metric-sharee").await;
    owner
        .acta()
        .add_member(&ws.slug, sharee.id.0, "member")
        .await
        .expect("add sharee member");
    let (admin, admin_user) = login_user(&server, &db, "metric-admin").await;
    owner
        .acta()
        .add_member(&ws.slug, admin_user.id.0, "admin")
        .await
        .expect("add admin");

    owner
        .custos()
        .create_workspace_grant(&ws.slug, user_grant_req(sharee.id.0, "viewer"))
        .await
        .expect("owner workspace share");
    owner
        .custos()
        .create_project_grant(
            &ws.slug,
            &project.slug,
            user_grant_req(sharee.id.0, "editor"),
        )
        .await
        .expect("owner project share");
    admin
        .custos()
        .create_workspace_grant(&ws.slug, user_grant_req(sharee.id.0, "viewer"))
        .await
        .expect("admin workspace share");
    admin
        .custos()
        .create_project_grant(
            &ws.slug,
            &project.slug,
            user_grant_req(sharee.id.0, "editor"),
        )
        .await
        .expect("admin project share");
    owner
        .custos()
        .create_workspace_grant(&ws.slug, user_grant_req(sharee.id.0, "admin"))
        .await
        .expect("owner admin-role workspace share");
    admin
        .custos()
        .create_project_grant(
            &ws.slug,
            &project.slug,
            user_grant_req(sharee.id.0, "admin"),
        )
        .await
        .expect("admin admin-role project share");

    tokio::time::sleep(Duration::from_millis(400)).await;
    let rendered = metrics.render();
    for operation in ["create_workspace_grant", "create_project_grant"] {
        for reason in ["missing_grant_create", "beyond_authority"] {
            let counted =
                format!("{WOULD_REFUSE_TOTAL}{{operation=\"{operation}\",reason=\"{reason}\"}}");
            assert!(
                !rendered.contains(&counted),
                "legitimate sharing must not be counted: {counted}\n{rendered}"
            );
        }
    }

    db.teardown().await;
}

/// A V1 share of `admin` on the workspace to a principal that is also an
/// admin member is a second, built-in row beside the membership's custom
/// role; deleting either leaves the other.
#[tokio::test]
async fn an_admin_share_coexists_with_an_admin_membership() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner_client, ws, _owner) = login_user_with_workspace(&server, &db, "coexist-owner").await;
    let (_, user) = login_user(&server, &db, "coexist-admin").await;
    let target = workspace_target(ws.id.0);

    owner_client
        .acta()
        .add_member(&ws.slug, user.id.0, "admin")
        .await
        .expect("add admin");
    let admin = admin_role(&db).await.expect("admin role");
    let share = owner_client
        .custos()
        .create_workspace_grant(&ws.slug, user_grant_req(user.id.0, "admin"))
        .await
        .expect("share the workspace as admin");

    let grants = grants_on(&db, &target).await;
    assert_eq!(grants.len(), 2, "{grants:?}");
    assert!(
        grants
            .iter()
            .all(|g| g.subject_principal_id == Some(user.id.0))
    );
    assert!(
        grants
            .iter()
            .any(|g| g.authority_kind == "custom" && g.role_id == Some(admin.id))
    );
    assert!(
        grants
            .iter()
            .any(|g| builtin(g) == ("builtin", Some("admin"), Some(2)))
    );

    owner_client
        .acta()
        .remove_member(&ws.slug, user.id.0)
        .await
        .expect("remove the membership");
    let grants = grants_on(&db, &target).await;
    assert_eq!(
        grants.len(),
        1,
        "the share outlives the membership: {grants:?}"
    );
    assert_eq!(builtin(&grants[0]), ("builtin", Some("admin"), Some(2)));

    owner_client
        .custos()
        .delete_workspace_grant(&ws.slug, share.id)
        .await
        .expect("delete the share");
    assert!(grants_on(&db, &target).await.is_empty());

    db.teardown().await;
}

/// Re-roling a member who also holds a share on the workspace replaces the
/// membership grant only; the share stays as it was.
#[tokio::test]
async fn re_roling_a_member_keeps_their_share() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner_client, ws, _owner) = login_user_with_workspace(&server, &db, "rerole-owner").await;
    let (_, user) = login_user(&server, &db, "rerole-member").await;
    let target = workspace_target(ws.id.0);

    owner_client
        .acta()
        .add_member(&ws.slug, user.id.0, "member")
        .await
        .expect("add member");
    owner_client
        .custos()
        .create_workspace_grant(&ws.slug, user_grant_req(user.id.0, "editor"))
        .await
        .expect("share the workspace as editor");
    let only_share = |rows: &[GrantRow]| {
        rows.iter()
            .filter(|g| builtin(g) == ("builtin", Some("editor"), Some(2)))
            .count()
    };
    assert_eq!(grants_on(&db, &target).await.len(), 1);

    owner_client
        .acta()
        .update_member_role(&ws.slug, user.id.0, "admin")
        .await
        .expect("promote to admin");
    let admin = admin_role(&db).await.expect("admin role");
    let grants: Vec<GrantRow> = all_grants_on(&db, &target)
        .await
        .into_iter()
        .filter(|g| g.subject_principal_id == Some(user.id.0))
        .collect();
    assert_eq!(grants.len(), 2, "{grants:?}");
    assert_eq!(only_share(&grants), 1);
    assert!(grants.iter().any(|g| g.role_id == Some(admin.id)));

    owner_client
        .acta()
        .update_member_role(&ws.slug, user.id.0, "owner")
        .await
        .expect("promote to owner");
    let owner = owner_role(&db).await.expect("owner role");
    let grants: Vec<GrantRow> = all_grants_on(&db, &target)
        .await
        .into_iter()
        .filter(|g| g.subject_principal_id == Some(user.id.0))
        .collect();
    assert_eq!(grants.len(), 2, "{grants:?}");
    assert_eq!(only_share(&grants), 1);
    assert!(grants.iter().any(|g| g.role_id == Some(owner.id)));
    assert!(!grants.iter().any(|g| g.role_id == Some(admin.id)));

    owner_client
        .acta()
        .update_member_role(&ws.slug, user.id.0, "member")
        .await
        .expect("demote to member");
    let grants = grants_on(&db, &target).await;
    assert_eq!(grants.len(), 1, "only the share is left: {grants:?}");
    assert_eq!(only_share(&grants), 1);

    db.teardown().await;
}

async fn agent_key(client: &atlas_client::AtlasClient, name: &str) -> (uuid::Uuid, uuid::Uuid) {
    let agent = client
        .custos()
        .create_agent(CreateAgentRequest {
            display_name: name.to_string(),
        })
        .await
        .expect("create agent");
    let key = client
        .custos()
        .create_agent_api_key(CreateAgentApiKeyRequest {
            agent_id: agent.id,
            name: format!("{name}-key"),
            r#type: None,
            expires_at: None,
            initial_grant: None,
            scopes: None,
        })
        .await
        .expect("create agent key");

    (agent.id, key.id)
}

/// The status of `DELETE /{family}/{key_id}/grants/{grant_id}`.
async fn revoke_key_grant(
    client: &atlas_client::AtlasClient,
    family: &str,
    key_id: uuid::Uuid,
    grant_id: uuid::Uuid,
) -> u16 {
    reqwest::Client::new()
        .delete(format!(
            "{}/api/v2/custos/{family}/{key_id}/grants/{grant_id}",
            client.base_url()
        ))
        .bearer_auth(client.token().expect("session token"))
        .header("x-atlas-csrf", "1")
        .send()
        .await
        .expect("revoke request")
        .status()
        .as_u16()
}

/// Creates a key of `family` with a workspace `initial_grant`, returning its id.
async fn key_with_initial_grant(
    client: &atlas_client::AtlasClient,
    family: &str,
    mut body: serde_json::Value,
    workspace: &str,
) -> uuid::Uuid {
    body["initial_grant"] = serde_json::json!({ "workspace": workspace, "role": "editor" });
    let response = reqwest::Client::new()
        .post(format!("{}/api/v2/custos/{family}", client.base_url()))
        .bearer_auth(client.token().expect("session token"))
        .header("x-atlas-csrf", "1")
        .json(&body)
        .send()
        .await
        .expect("create request");
    assert_eq!(response.status().as_u16(), 201);
    let created: serde_json::Value = response.json().await.expect("created key");

    created["id"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .expect("key id")
}

async fn private_project(client: &atlas_client::AtlasClient, ws: &str) -> (uuid::Uuid, String) {
    let project = client
        .acta()
        .create_project(
            ws,
            CreateProjectRequest {
                name: "Key Side".to_string(),
                slug: "key-side".to_string(),
                task_prefix: "KSID".to_string(),
                visibility: Some("private".to_string()),
                visibility_role: None,
            },
        )
        .await
        .expect("create project");

    (project.id, project.slug)
}

/// Revoking an agent key's grant from the key side revokes its V2 twin, on the
/// workspace and on a project.
#[tokio::test]
async fn revoking_an_agent_keys_grant_from_the_key_side_revokes_its_twin() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (client, ws, _user) = login_user_with_workspace(&server, &db, "key-side-revoke").await;
    let (project_id, project_slug) = private_project(&client, &ws.slug).await;
    let (_, key) = agent_key(&client, "key-side-agent").await;
    let workspace = workspace_target(ws.id.0);
    let project = project_target(project_id);
    let project_before = grants_on(&db, &project).await;

    let workspace_grant = client
        .custos()
        .create_workspace_grant(&ws.slug, key_grant_req(key, "viewer"))
        .await
        .expect("share the workspace");
    let project_grant = client
        .custos()
        .create_project_grant(&ws.slug, &project_slug, key_grant_req(key, "editor"))
        .await
        .expect("share the project");
    assert_eq!(grants_on(&db, &workspace).await.len(), 1);
    let project_shared = grants_on(&db, &project).await;
    assert_eq!(project_shared.len(), project_before.len() + 1);

    let status = revoke_key_grant(&client, "agent-api-keys", key, workspace_grant.id).await;
    assert_eq!(status, 204);
    let listed = client
        .custos()
        .list_agent_api_key_grants(key)
        .await
        .expect("list");
    assert_eq!(listed.len(), 1, "only the revoked V1 row is gone");
    assert_eq!(listed[0].id, project_grant.id);
    let v2 = grants_on(&db, &workspace).await;
    assert!(v2.is_empty(), "{v2:?}");
    assert_eq!(
        grants_on(&db, &project).await,
        project_shared,
        "the other grant keeps its twin"
    );

    let status = revoke_key_grant(&client, "agent-api-keys", key, project_grant.id).await;
    assert_eq!(status, 204);
    let listed = client
        .custos()
        .list_agent_api_key_grants(key)
        .await
        .expect("list");
    assert!(listed.is_empty());
    assert_eq!(grants_on(&db, &project).await, project_before);

    db.teardown().await;
}

/// An agent key created with `initial_grant` holds the grant in V2 too.
#[tokio::test]
async fn an_agent_keys_initial_grant_is_mirrored() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (client, ws, user) = login_user_with_workspace(&server, &db, "initial-agent").await;
    let agent = client
        .custos()
        .create_agent(CreateAgentRequest {
            display_name: "initial-agent".to_string(),
        })
        .await
        .expect("create agent");

    let key = key_with_initial_grant(
        &client,
        "agent-api-keys",
        serde_json::json!({ "agent_id": agent.id, "name": "initial-agent-key" }),
        &ws.slug,
    )
    .await;

    let listed = client
        .custos()
        .list_agent_api_key_grants(key)
        .await
        .expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].role, "editor");
    assert_eq!(listed[0].resource_kind, "workspace");
    let v2 = grants_on(&db, &workspace_target(ws.id.0)).await;
    assert_eq!(v2.len(), 1, "{v2:?}");
    assert_eq!(v2[0].subject_principal_id, Some(agent.id));
    assert_eq!(builtin(&v2[0]), ("builtin", Some("editor"), Some(2)));
    assert_eq!(v2[0].created_by, user.id.0);

    db.teardown().await;
}

/// The personal-key versions of both key-side routes leave the user's own V2
/// grants as they were and add none.
#[tokio::test]
async fn personal_key_side_grant_writes_leave_the_users_v2_grants() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (client, ws, user) = login_user_with_workspace(&server, &db, "personal-side").await;
    let (project_id, project_slug) = private_project(&client, &ws.slug).await;
    client
        .custos()
        .create_workspace_grant(&ws.slug, user_grant_req(user.id.0, "editor"))
        .await
        .expect("share with self");
    let workspace = workspace_target(ws.id.0);
    let project = project_target(project_id);
    let workspace_before = grants_on(&db, &workspace).await;
    let project_before = grants_on(&db, &project).await;
    assert_eq!(workspace_before.len(), 1, "{workspace_before:?}");
    assert_eq!(project_before.len(), 1, "{project_before:?}");

    let key = key_with_initial_grant(
        &client,
        "personal-api-keys",
        serde_json::json!({ "name": "personal-side-key" }),
        &ws.slug,
    )
    .await;
    assert_eq!(grants_on(&db, &workspace).await, workspace_before);
    client
        .custos()
        .create_project_grant(&ws.slug, &project_slug, key_grant_req(key, "viewer"))
        .await
        .expect("share the project with the key");

    let listed = client
        .custos()
        .list_personal_api_key_grants(key)
        .await
        .expect("list");
    assert_eq!(listed.len(), 2, "the initial grant and the project share");
    for grant in &listed {
        let status = revoke_key_grant(&client, "personal-api-keys", key, grant.id).await;
        assert_eq!(status, 204);
    }

    let listed = client
        .custos()
        .list_personal_api_key_grants(key)
        .await
        .expect("list");
    assert!(listed.is_empty());
    assert_eq!(grants_on(&db, &workspace).await, workspace_before);
    assert_eq!(grants_on(&db, &project).await, project_before);

    db.teardown().await;
}

/// A key-side revoke that answers 404 (unknown grant id, another key's grant,
/// a key the caller does not own) changes neither V1 nor V2.
#[tokio::test]
async fn a_refused_key_side_revoke_changes_nothing() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (client, ws, _user) = login_user_with_workspace(&server, &db, "refused-owner").await;
    let (stranger, _) = login_user(&server, &db, "refused-stranger").await;
    let target = workspace_target(ws.id.0);
    let (_, key) = agent_key(&client, "refused-agent").await;
    let (_, other_key) = agent_key(&client, "refused-other-agent").await;
    let grant = client
        .custos()
        .create_workspace_grant(&ws.slug, key_grant_req(key, "viewer"))
        .await
        .expect("share the workspace");
    let before = grants_on(&db, &target).await;
    assert_eq!(before.len(), 1, "{before:?}");

    for (caller, key_id, grant_id) in [
        (&client, key, uuid::Uuid::now_v7()),
        (&client, other_key, grant.id),
        (&client, uuid::Uuid::now_v7(), grant.id),
        (&stranger, key, grant.id),
    ] {
        let status = revoke_key_grant(caller, "agent-api-keys", key_id, grant_id).await;
        assert_eq!(status, 404);
    }

    let listed = client
        .custos()
        .list_agent_api_key_grants(key)
        .await
        .expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, grant.id);
    assert_eq!(grants_on(&db, &target).await, before);

    db.teardown().await;
}

async fn break_v2_grants(db: &TestDb, event: &str) {
    use sea_orm::ConnectionTrait;

    db.conn()
        .execute_unprepared(&format!(
            "CREATE FUNCTION custos.refuse_v2() RETURNS trigger LANGUAGE plpgsql AS \
             $$ BEGIN RAISE EXCEPTION 'refused by the test'; END $$; \
             CREATE TRIGGER refuse_v2 BEFORE {event} ON custos.grants_v2 \
             FOR EACH ROW EXECUTE FUNCTION custos.refuse_v2()"
        ))
        .await
        .expect("install the failing trigger");
}

/// A V2 failure rolls the V1 grant back; the key, committed before, survives.
#[tokio::test]
async fn a_failed_twin_of_an_initial_grant_rolls_back_the_v1_grant_only() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (client, ws, _user) = login_user_with_workspace(&server, &db, "initial-broken").await;
    let agent = client
        .custos()
        .create_agent(CreateAgentRequest {
            display_name: "broken".to_string(),
        })
        .await
        .expect("create agent");
    break_v2_grants(&db, "INSERT").await;

    let status = reqwest::Client::new()
        .post(format!(
            "{}/api/v2/custos/agent-api-keys",
            client.base_url()
        ))
        .bearer_auth(client.token().expect("session token"))
        .header("x-atlas-csrf", "1")
        .json(&serde_json::json!({
            "agent_id": agent.id,
            "name": "broken-key",
            "initial_grant": { "workspace": ws.slug, "role": "editor" },
        }))
        .send()
        .await
        .expect("create request")
        .status()
        .as_u16();
    assert_eq!(status, 500);

    let keys = client
        .custos()
        .list_agent_api_keys(None, None)
        .await
        .expect("list keys");
    assert_eq!(keys.items.len(), 1, "the key survives");
    let listed = client
        .custos()
        .list_agent_api_key_grants(keys.items[0].id)
        .await
        .expect("list grants");
    assert!(listed.is_empty(), "the V1 grant rolled back");
    assert!(grants_on(&db, &workspace_target(ws.id.0)).await.is_empty());

    db.teardown().await;
}

/// A V2 failure keeps the V1 grant a key-side revoke asked to delete.
#[tokio::test]
async fn a_failed_twin_revoke_keeps_the_v1_grant() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (client, ws, _user) = login_user_with_workspace(&server, &db, "revoke-broken").await;
    let (_, key) = agent_key(&client, "revoke-broken-agent").await;
    let grant = client
        .custos()
        .create_workspace_grant(&ws.slug, key_grant_req(key, "viewer"))
        .await
        .expect("share the workspace");
    let before = grants_on(&db, &workspace_target(ws.id.0)).await;
    break_v2_grants(&db, "DELETE").await;

    assert_eq!(
        revoke_key_grant(&client, "agent-api-keys", key, grant.id).await,
        500
    );

    let listed = client
        .custos()
        .list_agent_api_key_grants(key)
        .await
        .expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(grants_on(&db, &workspace_target(ws.id.0)).await, before);

    db.teardown().await;
}

/// A caller without authority who tries to grant a membership role gets the
/// ordinary audited 403, not the 422 reserved for callers who may delegate.
#[tokio::test]
async fn an_unauthorized_membership_role_grant_is_an_audited_403() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner, _) = login_user(&server, &db, "audit-owner").await;
    let ws = owner
        .acta()
        .create_workspace("Audited Refusal")
        .await
        .expect("create workspace");
    let (member, member_user) = login_user(&server, &db, "audit-member").await;
    owner
        .acta()
        .add_member(&ws.slug, member_user.id.0, "member")
        .await
        .expect("add member");
    let (foreign, _) = login_user(&server, &db, "audit-foreign").await;
    let secret = owner
        .custos()
        .create_personal_api_key(CreatePersonalApiKeyRequest {
            name: "audit-personal".to_string(),
            r#type: None,
            expires_at: None,
            initial_grant: None,
            scopes: None,
        })
        .await
        .expect("create personal key")
        .secret;
    let keyed = server.client().with_token(secret);
    let role_id = owner_role(&db).await.expect("owner role").id;
    let target = workspace_target(ws.id);
    let before = grants_on(&db, &target).await;

    for (client, context) in [
        (&member, "a plain member"),
        (&foreign, "a non-member"),
        (&keyed, "a personal key"),
    ] {
        let audited = grant_audit_count(&db).await;
        let refused = client
            .custos()
            .create_grant_v2(CreateGrantV2Request {
                subject: SubjectDto::Principal {
                    id: uuid::Uuid::now_v7(),
                },
                target: TargetDto::Ref {
                    value: target.clone(),
                },
                authority: AuthorityDto::Custom { role_id },
            })
            .await
            .expect_err(context);
        assert_eq!(forbidden_status(refused), 403, "{context}");
        assert_eq!(
            grant_audit_count(&db).await,
            audited + 1,
            "{context}: the refusal writes one grant.denied row"
        );
    }
    assert_eq!(grants_on(&db, &target).await, before);

    db.teardown().await;
}

fn recipient_grant_request(
    target: &str,
    subject: SubjectDto,
    authority: AuthorityDto,
) -> CreateGrantV2Request {
    CreateGrantV2Request {
        subject,
        target: TargetDto::Ref {
            value: target.to_string(),
        },
        authority,
    }
}

fn grant_request_for_target(
    target: TargetDto,
    subject: SubjectDto,
    authority: AuthorityDto,
) -> CreateGrantV2Request {
    CreateGrantV2Request {
        subject,
        target,
        authority,
    }
}

fn group_grant_req(group_id: uuid::Uuid, role: &str) -> CreateGrantRequest {
    CreateGrantRequest {
        principal: GrantPrincipal {
            r#type: "group".to_string(),
            id: group_id,
        },
        role: role.to_string(),
    }
}

fn assert_grant_refused(
    result: Result<atlas_api::dtos::authorization::GrantV2Dto, atlas_client::ClientError>,
    status: u16,
    expected_detail: &str,
    context: &str,
) {
    let problem = problem_of(result.expect_err(context));
    assert_eq!(problem.status, status, "{context}: {problem:?}");
    let detail = problem.detail.unwrap_or_default();
    assert!(
        detail.contains(expected_detail),
        "{context}: expected `{expected_detail}` in `{detail}`"
    );
}

async fn recipient_targets(
    owner: &atlas_client::AtlasClient,
    ws_id: uuid::Uuid,
    ws_slug: &str,
    project_slug: &str,
) -> Vec<String> {
    let project = owner
        .acta()
        .create_project(
            ws_slug,
            CreateProjectRequest {
                name: "Recipient Project".to_string(),
                slug: project_slug.to_string(),
                task_prefix: "RCP".to_string(),
                visibility: Some("private".to_string()),
                visibility_role: None,
            },
        )
        .await
        .expect("create project");
    let document = owner
        .acta()
        .create_document(
            ws_slug,
            project_slug,
            CreateDocumentRequest {
                title: "Recipient Document".to_string(),
                folder_id: None,
                content: None,
            },
        )
        .await
        .expect("create document");
    let board = owner
        .acta()
        .create_board(
            ws_slug,
            project_slug,
            CreateBoardRequest {
                name: "Recipient Board".to_string(),
                folder_id: None,
            },
        )
        .await
        .expect("create board");

    vec![
        workspace_target(ws_id),
        project_target(project.id),
        format!("acta::document::{}", document.id),
        format!("acta::board::{}", board.id),
    ]
}

fn agent_admin_message() -> &'static str {
    "Agents and scripts cannot be granted the Admin role."
}

#[tokio::test]
async fn acta_grants_refuse_admin_for_agents_by_every_authority_and_caller() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner, _) = login_user(&server, &db, "agent-admin-owner").await;
    let ws = owner
        .acta()
        .create_workspace("Agent Admin Recipients")
        .await
        .expect("create workspace");
    let targets = recipient_targets(&owner, ws.id, &ws.slug, "agent-admin-proj").await;
    let (admin_client, admin_user) = login_user(&server, &db, "agent-admin-admin").await;
    owner
        .acta()
        .add_member(&ws.slug, admin_user.id.0, "admin")
        .await
        .expect("add admin");
    let (platform_admin, _) = support::login_system_admin(&server, &db).await;
    let (agent_id, agent_key_id) = agent_key(&owner, "recipient-agent-admin").await;
    let admin_role = platform_admin
        .custos()
        .create_role(CreateRoleRequest {
            product: "acta".to_string(),
            name: "recipient-admin-role".to_string(),
            actions: vec![
                "acta::document::read".to_string(),
                "acta::project::manage_access".to_string(),
            ],
        })
        .await
        .expect("create admin-like custom role");
    let viewer_role = platform_admin
        .custos()
        .create_role(CreateRoleRequest {
            product: "acta".to_string(),
            name: "recipient-viewer-role".to_string(),
            actions: vec!["acta::document::read".to_string()],
        })
        .await
        .expect("create viewer-like custom role");
    let agent_subject = SubjectDto::Principal { id: agent_id };

    for (caller, caller_name) in [
        (&owner, "owner"),
        (&admin_client, "admin"),
        (&platform_admin, "platform admin"),
    ] {
        for target in &targets {
            for (authority_name, authority) in [
                (
                    "built-in admin",
                    AuthorityDto::Builtin {
                        name: "admin".to_string(),
                        version: 1,
                    },
                ),
                (
                    "admin custom role",
                    AuthorityDto::Custom {
                        role_id: admin_role.id,
                    },
                ),
                (
                    "explicit admin action",
                    AuthorityDto::Actions {
                        actions: vec!["acta::project::manage_access".to_string()],
                    },
                ),
            ] {
                let context = format!("{caller_name} {authority_name} to agent on {target}");
                assert_grant_refused(
                    caller
                        .custos()
                        .create_grant_v2(recipient_grant_request(
                            target,
                            agent_subject.clone(),
                            authority,
                        ))
                        .await,
                    403,
                    agent_admin_message(),
                    &context,
                );
            }
            for (role_name, authority) in [
                (
                    "built-in viewer",
                    AuthorityDto::Builtin {
                        name: "viewer".to_string(),
                        version: 1,
                    },
                ),
                (
                    "built-in editor",
                    AuthorityDto::Builtin {
                        name: "editor".to_string(),
                        version: 1,
                    },
                ),
                (
                    "viewer custom role",
                    AuthorityDto::Custom {
                        role_id: viewer_role.id,
                    },
                ),
                (
                    "explicit viewer action",
                    AuthorityDto::Actions {
                        actions: vec!["acta::document::read".to_string()],
                    },
                ),
            ] {
                let context = format!("{caller_name} {role_name} to agent on {target}");
                caller
                    .custos()
                    .create_grant_v2(recipient_grant_request(
                        target,
                        agent_subject.clone(),
                        authority,
                    ))
                    .await
                    .unwrap_or_else(|error| panic!("{context}: {error:?}"));
            }
        }
    }

    for (role, expected_status) in [("admin", 403), ("viewer", 201), ("editor", 201)] {
        let result = owner
            .custos()
            .create_workspace_grant(&ws.slug, key_grant_req(agent_key_id, role))
            .await;
        match (result, expected_status) {
            (Err(error), 403) => {
                let problem = problem_of(error);
                assert_eq!(problem.status, 403);
                assert_eq!(
                    problem.detail.unwrap_or_default(),
                    agent_admin_message(),
                    "V1 and V2 refuse admin for the same agent"
                );
            }
            (Ok(_), 201) => {}
            (other, _) => panic!("V1 {role} to agent answered unexpectedly: {other:?}"),
        }
    }

    db.teardown().await;
}

#[tokio::test]
async fn acta_grants_check_recipient_workspace_membership_for_every_caller_and_target() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner, _) = login_user(&server, &db, "recipient-scope-owner").await;
    let ws = owner
        .acta()
        .create_workspace("Recipient Scope")
        .await
        .expect("create workspace");
    let targets = recipient_targets(&owner, ws.id, &ws.slug, "recipient-scope-proj").await;
    let (admin_client, admin_user) = login_user(&server, &db, "recipient-scope-admin").await;
    owner
        .acta()
        .add_member(&ws.slug, admin_user.id.0, "admin")
        .await
        .expect("add admin");
    let (platform_admin, _) = support::login_system_admin(&server, &db).await;

    let (_, outsider) = login_user(&server, &db, "recipient-outsider").await;
    let (_, member) = login_user(&server, &db, "recipient-member").await;
    owner
        .acta()
        .add_member(&ws.slug, member.id.0, "member")
        .await
        .expect("add member");
    let (_, disabled) = login_user(&server, &db, "recipient-disabled").await;
    owner
        .acta()
        .add_member(&ws.slug, disabled.id.0, "member")
        .await
        .expect("add disabled-to-be member");
    platform_admin
        .custos()
        .disable_user(disabled.id.0)
        .await
        .expect("disable member");

    let own_group = owner
        .custos()
        .create_group(
            &ws.slug,
            CreateGroupRequest {
                name: "Recipient Own Group".to_string(),
            },
        )
        .await
        .expect("create own group");
    let (other, _) = login_user(&server, &db, "recipient-other-owner").await;
    let other_ws = other
        .acta()
        .create_workspace("Recipient Other")
        .await
        .expect("create other workspace");
    let foreign_group = other
        .custos()
        .create_group(
            &other_ws.slug,
            CreateGroupRequest {
                name: "Recipient Foreign Group".to_string(),
            },
        )
        .await
        .expect("create foreign group");
    let own_set = format!("acta::workspace::{}::members", ws.id);
    let foreign_set = format!("acta::workspace::{}::members", other_ws.id);
    let viewer_authority = || AuthorityDto::Builtin {
        name: "viewer".to_string(),
        version: 1,
    };

    for (caller, caller_name) in [
        (&owner, "owner"),
        (&admin_client, "admin"),
        (&platform_admin, "platform admin"),
    ] {
        for target in &targets {
            let refused_cases = [
                (
                    SubjectDto::Principal { id: outsider.id.0 },
                    "user is not a member of this workspace",
                    "non-member user",
                ),
                (
                    SubjectDto::Group {
                        id: foreign_group.id,
                    },
                    "group not found in this workspace or has been deleted",
                    "foreign group",
                ),
                (
                    SubjectDto::PrincipalSet {
                        id: foreign_set.clone(),
                    },
                    "target workspace's members",
                    "foreign members set",
                ),
            ];
            for (subject, detail, label) in refused_cases {
                let context = format!("{caller_name} {label} on {target}");
                assert_grant_refused(
                    caller
                        .custos()
                        .create_grant_v2(recipient_grant_request(
                            target,
                            subject,
                            viewer_authority(),
                        ))
                        .await,
                    422,
                    detail,
                    &context,
                );
            }
            let allowed_cases = [
                (SubjectDto::Principal { id: member.id.0 }, "member user"),
                (
                    SubjectDto::Principal { id: disabled.id.0 },
                    "disabled member user",
                ),
                (SubjectDto::Group { id: own_group.id }, "own group"),
                (
                    SubjectDto::PrincipalSet {
                        id: own_set.clone(),
                    },
                    "own members set",
                ),
            ];
            for (subject, label) in allowed_cases {
                let context = format!("{caller_name} {label} on {target}");
                caller
                    .custos()
                    .create_grant_v2(recipient_grant_request(target, subject, viewer_authority()))
                    .await
                    .unwrap_or_else(|error| panic!("{context}: {error:?}"));
            }
        }
    }

    for target in &targets {
        let rows = grants_on(&db, target).await;
        assert!(
            rows.iter()
                .all(|row| row.subject_principal_id != Some(outsider.id.0)),
            "no refused non-member grant persisted on {target}: {rows:?}"
        );
        assert!(
            rows.iter()
                .all(|row| row.subject_group_id != Some(foreign_group.id)),
            "no refused foreign group grant persisted on {target}: {rows:?}"
        );
        assert!(
            rows.iter()
                .all(|row| row.subject_principal_set.as_deref() != Some(foreign_set.as_str())),
            "no refused foreign members set grant persisted on {target}: {rows:?}"
        );
    }

    let v1_cases: Vec<(&str, CreateGrantRequest, Option<&str>)> = vec![
        (
            "non-member user",
            user_grant_req(outsider.id.0, "viewer"),
            Some("user is not a member of this workspace"),
        ),
        ("member user", user_grant_req(member.id.0, "viewer"), None),
        (
            "disabled member user",
            user_grant_req(disabled.id.0, "viewer"),
            None,
        ),
        ("own group", group_grant_req(own_group.id, "viewer"), None),
        (
            "foreign group",
            group_grant_req(foreign_group.id, "viewer"),
            Some("group not found in this workspace or has been deleted"),
        ),
    ];
    for (label, request, expected_detail) in &v1_cases {
        let workspace_result = owner
            .custos()
            .create_workspace_grant(&ws.slug, request.clone())
            .await;
        let project_result = owner
            .custos()
            .create_project_grant(&ws.slug, "recipient-scope-proj", request.clone())
            .await;
        for (route, result) in [("workspace", workspace_result), ("project", project_result)] {
            match expected_detail {
                Some(detail) => {
                    let problem = problem_of(result.expect_err(label));
                    assert_eq!(problem.status, 422, "V1 {route} {label}");
                    assert_eq!(
                        problem.detail.unwrap_or_default(),
                        *detail,
                        "V1 {route} {label}"
                    );
                }
                None => {
                    result.unwrap_or_else(|error| panic!("V1 {route} {label}: {error:?}"));
                }
            }
        }
    }

    db.teardown().await;
}

#[tokio::test]
async fn acta_confined_path_and_selector_grants_apply_the_workspace_recipient_rules() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner, _) = login_user(&server, &db, "s8-confined-owner").await;
    let ws = owner
        .acta()
        .create_workspace("S8 Confined")
        .await
        .expect("create workspace");
    let project = owner
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "S8 Project".to_string(),
                slug: "s8-confined-proj".to_string(),
                task_prefix: "S8C".to_string(),
                visibility: Some("private".to_string()),
                visibility_role: None,
            },
        )
        .await
        .expect("create project");
    let (platform_admin, _) = support::login_system_admin(&server, &db).await;
    let (_, member) = login_user(&server, &db, "s8-confined-member").await;
    owner
        .acta()
        .add_member(&ws.slug, member.id.0, "member")
        .await
        .expect("add member");
    let (_, outsider) = login_user(&server, &db, "s8-confined-outsider").await;
    let (agent_id, _) = agent_key(&owner, "s8-confined-agent").await;
    let own_group = owner
        .custos()
        .create_group(
            &ws.slug,
            CreateGroupRequest {
                name: "S8 Own Group".to_string(),
            },
        )
        .await
        .expect("create own group");
    let (other, _) = login_user(&server, &db, "s8-confined-other").await;
    let other_ws = other
        .acta()
        .create_workspace("S8 Other")
        .await
        .expect("create other workspace");
    let foreign_group = other
        .custos()
        .create_group(
            &other_ws.slug,
            CreateGroupRequest {
                name: "S8 Foreign Group".to_string(),
            },
        )
        .await
        .expect("create foreign group");
    let own_set = format!("acta::workspace::{}::members", ws.id);
    let foreign_set = format!("acta::workspace::{}::members", other_ws.id);
    let confined_targets = [
        (
            "workspace selector",
            format!("acta::workspace::{}/**", ws.id),
            TargetDto::Selector {
                value: format!("acta::workspace::{}/**", ws.id),
            },
        ),
        (
            "path inside the workspace",
            format!("acta::workspace::{}/project::{}", ws.id, project.id),
            TargetDto::Path {
                value: format!("acta::workspace::{}/project::{}", ws.id, project.id),
            },
        ),
    ];
    let viewer = || AuthorityDto::Builtin {
        name: "viewer".to_string(),
        version: 1,
    };
    let member_subject = SubjectDto::Principal { id: member.id.0 };

    for (_label, target_text, target) in &confined_targets {
        let target_text = target_text.clone();
        platform_admin
            .custos()
            .create_grant_v2(grant_request_for_target(
                target.clone(),
                member_subject.clone(),
                viewer(),
            ))
            .await
            .unwrap_or_else(|error| panic!("{target_text} member: {error:?}"));
        assert_grant_refused(
            platform_admin
                .custos()
                .create_grant_v2(grant_request_for_target(
                    target.clone(),
                    SubjectDto::Principal { id: outsider.id.0 },
                    viewer(),
                ))
                .await,
            422,
            "user is not a member of this workspace",
            &target_text,
        );
        platform_admin
            .custos()
            .create_grant_v2(grant_request_for_target(
                target.clone(),
                SubjectDto::Principal { id: agent_id },
                AuthorityDto::Builtin {
                    name: "editor".to_string(),
                    version: 1,
                },
            ))
            .await
            .unwrap_or_else(|error| panic!("{target_text} agent editor: {error:?}"));
        assert_grant_refused(
            platform_admin
                .custos()
                .create_grant_v2(grant_request_for_target(
                    target.clone(),
                    SubjectDto::Principal { id: agent_id },
                    AuthorityDto::Builtin {
                        name: "admin".to_string(),
                        version: 1,
                    },
                ))
                .await,
            403,
            agent_admin_message(),
            &target_text,
        );
        platform_admin
            .custos()
            .create_grant_v2(grant_request_for_target(
                target.clone(),
                SubjectDto::Group { id: own_group.id },
                viewer(),
            ))
            .await
            .unwrap_or_else(|error| panic!("{target_text} own group: {error:?}"));
        assert_grant_refused(
            platform_admin
                .custos()
                .create_grant_v2(grant_request_for_target(
                    target.clone(),
                    SubjectDto::Group {
                        id: foreign_group.id,
                    },
                    viewer(),
                ))
                .await,
            422,
            "group not found in this workspace or has been deleted",
            &target_text,
        );
        platform_admin
            .custos()
            .create_grant_v2(grant_request_for_target(
                target.clone(),
                SubjectDto::PrincipalSet {
                    id: own_set.clone(),
                },
                viewer(),
            ))
            .await
            .unwrap_or_else(|error| panic!("{target_text} own members set: {error:?}"));
        assert_grant_refused(
            platform_admin
                .custos()
                .create_grant_v2(grant_request_for_target(
                    target.clone(),
                    SubjectDto::PrincipalSet {
                        id: foreign_set.clone(),
                    },
                    viewer(),
                ))
                .await,
            422,
            "members principal set",
            &target_text,
        );
    }

    let selector_target = format!("acta::workspace::{}/**", ws.id);
    let path_target = format!("acta::workspace::{}/project::{}", ws.id, project.id);
    for target in [&selector_target, &path_target] {
        let rows = grants_on(&db, target).await;
        assert!(
            rows.iter()
                .all(|row| row.subject_principal_id != Some(outsider.id.0)),
            "no confined non-member grant persisted on {target}: {rows:?}"
        );
        assert!(
            rows.iter()
                .all(|row| row.subject_group_id != Some(foreign_group.id)),
            "no confined foreign group grant persisted on {target}: {rows:?}"
        );
        assert!(
            rows.iter()
                .all(|row| row.subject_principal_set.as_deref() != Some(foreign_set.as_str())),
            "no confined foreign members set grant persisted on {target}: {rows:?}"
        );
        assert!(
            rows.iter()
                .all(|row| !(row.subject_principal_id == Some(agent_id)
                    && row.authority_kind == "builtin"
                    && row.role_name.as_deref() == Some("admin"))),
            "no confined agent admin grant persisted on {target}: {rows:?}"
        );
    }

    for (label, target) in [
        (
            "missing workspace selector",
            TargetDto::Selector {
                value: format!("acta::workspace::{}/**", uuid::Uuid::now_v7()),
            },
        ),
        (
            "missing workspace path",
            TargetDto::Path {
                value: format!(
                    "acta::workspace::{}/project::{}",
                    uuid::Uuid::now_v7(),
                    uuid::Uuid::now_v7()
                ),
            },
        ),
    ] {
        assert_grant_refused(
            platform_admin
                .custos()
                .create_grant_v2(grant_request_for_target(
                    target,
                    member_subject.clone(),
                    viewer(),
                ))
                .await,
            422,
            "workspace",
            label,
        );
    }

    db.teardown().await;
}

#[tokio::test]
async fn acta_spanning_selectors_apply_only_the_agent_cap_and_refuse_members_sets() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner, _) = login_user(&server, &db, "s8-span-owner").await;
    let ws = owner
        .acta()
        .create_workspace("S8 Spanning")
        .await
        .expect("create workspace");
    let (platform_admin, _) = support::login_system_admin(&server, &db).await;
    let (_, member) = login_user(&server, &db, "s8-span-member").await;
    owner
        .acta()
        .add_member(&ws.slug, member.id.0, "member")
        .await
        .expect("add member");
    let (_, outsider) = login_user(&server, &db, "s8-span-outsider").await;
    let (agent_id, _) = agent_key(&owner, "s8-span-agent").await;
    let own_group = owner
        .custos()
        .create_group(
            &ws.slug,
            CreateGroupRequest {
                name: "S8 Span Own Group".to_string(),
            },
        )
        .await
        .expect("create own group");
    let (other, _) = login_user(&server, &db, "s8-span-other").await;
    let other_ws = other
        .acta()
        .create_workspace("S8 Span Other")
        .await
        .expect("create other workspace");
    let foreign_group = other
        .custos()
        .create_group(
            &other_ws.slug,
            CreateGroupRequest {
                name: "S8 Span Foreign Group".to_string(),
            },
        )
        .await
        .expect("create foreign group");
    let own_set = format!("acta::workspace::{}::members", ws.id);
    let spanning_targets = ["acta::**".to_string(), "acta::*".to_string()];
    let viewer = || AuthorityDto::Builtin {
        name: "viewer".to_string(),
        version: 1,
    };

    for target in &spanning_targets {
        let selector = TargetDto::Selector {
            value: target.clone(),
        };
        for (label, subject) in [
            ("member", SubjectDto::Principal { id: member.id.0 }),
            ("non-member", SubjectDto::Principal { id: outsider.id.0 }),
            ("own group", SubjectDto::Group { id: own_group.id }),
            (
                "foreign group",
                SubjectDto::Group {
                    id: foreign_group.id,
                },
            ),
        ] {
            platform_admin
                .custos()
                .create_grant_v2(grant_request_for_target(
                    selector.clone(),
                    subject,
                    viewer(),
                ))
                .await
                .unwrap_or_else(|error| panic!("{target} {label}: {error:?}"));
        }
        platform_admin
            .custos()
            .create_grant_v2(grant_request_for_target(
                selector.clone(),
                SubjectDto::Principal { id: agent_id },
                AuthorityDto::Builtin {
                    name: "editor".to_string(),
                    version: 1,
                },
            ))
            .await
            .unwrap_or_else(|error| panic!("{target} agent editor: {error:?}"));
        assert_grant_refused(
            platform_admin
                .custos()
                .create_grant_v2(grant_request_for_target(
                    selector.clone(),
                    SubjectDto::Principal { id: agent_id },
                    AuthorityDto::Builtin {
                        name: "admin".to_string(),
                        version: 1,
                    },
                ))
                .await,
            403,
            agent_admin_message(),
            target,
        );
        assert_grant_refused(
            platform_admin
                .custos()
                .create_grant_v2(grant_request_for_target(
                    selector,
                    SubjectDto::PrincipalSet {
                        id: own_set.clone(),
                    },
                    viewer(),
                ))
                .await,
            422,
            "spans workspaces",
            target,
        );
        let rows = grants_on(&db, target).await;
        assert!(
            rows.iter()
                .all(|row| row.subject_principal_set.as_deref() != Some(own_set.as_str())),
            "no members set grant persisted on spanning target {target}: {rows:?}"
        );
        assert!(
            rows.iter()
                .all(|row| !(row.subject_principal_id == Some(agent_id)
                    && row.authority_kind == "builtin"
                    && row.role_name.as_deref() == Some("admin"))),
            "no agent admin grant persisted on spanning target {target}: {rows:?}"
        );
    }

    assert_grant_refused(
        platform_admin
            .custos()
            .create_grant_v2(recipient_grant_request(
                &format!("acta::document::{}", uuid::Uuid::now_v7()),
                SubjectDto::Principal { id: member.id.0 },
                viewer(),
            ))
            .await,
        422,
        "Acta",
        "missing Acta ref",
    );

    let (custos_agent_id, _) = agent_key(&owner, "s8-custos-agent").await;
    platform_admin
        .custos()
        .create_grant_v2(recipient_grant_request(
            &format!("custos::group::{}", uuid::Uuid::now_v7()),
            SubjectDto::Principal {
                id: custos_agent_id,
            },
            AuthorityDto::Actions {
                actions: vec!["custos::group::read".to_string()],
            },
        ))
        .await
        .expect("Custos targets keep accepting any principal without Acta recipient rules");

    db.teardown().await;
}

#[tokio::test]
async fn acta_path_and_selector_targets_stay_platform_admin_only_and_audited() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner, _) = login_user(&server, &db, "s8-authz-owner").await;
    let ws = owner
        .acta()
        .create_workspace("S8 Authz")
        .await
        .expect("create workspace");
    let project = owner
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "S8 Authz Project".to_string(),
                slug: "s8-authz-proj".to_string(),
                task_prefix: "S8A".to_string(),
                visibility: Some("private".to_string()),
                visibility_role: None,
            },
        )
        .await
        .expect("create project");
    let (member_client, member) = login_user(&server, &db, "s8-authz-member").await;
    owner
        .acta()
        .add_member(&ws.slug, member.id.0, "member")
        .await
        .expect("add member");
    let member_subject = SubjectDto::Principal { id: member.id.0 };
    let viewer = || AuthorityDto::Builtin {
        name: "viewer".to_string(),
        version: 1,
    };
    let targets = [
        (
            format!("acta::workspace::{}/**", ws.id),
            TargetDto::Selector {
                value: format!("acta::workspace::{}/**", ws.id),
            },
        ),
        (
            format!("acta::workspace::{}/project::{}", ws.id, project.id),
            TargetDto::Path {
                value: format!("acta::workspace::{}/project::{}", ws.id, project.id),
            },
        ),
        (
            "acta::**".to_string(),
            TargetDto::Selector {
                value: "acta::**".to_string(),
            },
        ),
    ];

    for (_target_text, target) in &targets {
        let audited = grant_audit_count(&db).await;
        let refused = owner
            .custos()
            .create_grant_v2(grant_request_for_target(
                target.clone(),
                member_subject.clone(),
                viewer(),
            ))
            .await
            .expect_err("a delegate may not target a path or selector");
        let problem = problem_of(refused);
        assert_eq!(problem.status, 403, "{target:?}: {problem:?}");
        assert_eq!(
            problem.detail.unwrap_or_default(),
            "delegated grants must name one exact resource; paths and selectors are platform-admin only",
            "{target:?}"
        );
        assert_eq!(
            grant_audit_count(&db).await,
            audited + 1,
            "{target:?}: the refusal writes one grant.denied row"
        );

        let audited = grant_audit_count(&db).await;
        let refused = member_client
            .custos()
            .create_grant_v2(grant_request_for_target(
                target.clone(),
                member_subject.clone(),
                viewer(),
            ))
            .await
            .expect_err("a caller without authority may not target a path or selector");
        let problem = problem_of(refused);
        assert_eq!(problem.status, 403);
        assert_eq!(
            problem.detail.unwrap_or_default(),
            "delegated grants must name one exact resource; paths and selectors are platform-admin only"
        );
        assert_eq!(
            grant_audit_count(&db).await,
            audited + 1,
            "the audited refusal comes first"
        );
    }

    for (target_text, _) in &targets {
        assert!(
            grants_on(&db, target_text).await.is_empty(),
            "no refused path or selector grant was persisted on {target_text}"
        );
    }

    db.teardown().await;
}

#[tokio::test]
async fn an_unauthorized_acta_grant_is_audited_without_learning_the_recipient() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner, _) = login_user(&server, &db, "recipient-unauth-owner").await;
    let ws = owner
        .acta()
        .create_workspace("Recipient Unauthorized")
        .await
        .expect("create workspace");
    let target = workspace_target(ws.id);
    let (member_client, member) = login_user(&server, &db, "recipient-unauth-member").await;
    owner
        .acta()
        .add_member(&ws.slug, member.id.0, "member")
        .await
        .expect("add member");
    let (_, outsider) = login_user(&server, &db, "recipient-unauth-outsider").await;
    let (agent_id, _) = agent_key(&owner, "recipient-unauth-agent").await;
    let before = grants_on(&db, &target).await;

    for (label, subject, authority) in [
        (
            "non-member recipient",
            SubjectDto::Principal { id: outsider.id.0 },
            AuthorityDto::Builtin {
                name: "viewer".to_string(),
                version: 1,
            },
        ),
        (
            "agent admin recipient",
            SubjectDto::Principal { id: agent_id },
            AuthorityDto::Builtin {
                name: "admin".to_string(),
                version: 1,
            },
        ),
    ] {
        let audited = grant_audit_count(&db).await;
        let refused = member_client
            .custos()
            .create_grant_v2(recipient_grant_request(&target, subject, authority))
            .await
            .expect_err(label);
        let problem = problem_of(refused);
        assert_eq!(problem.status, 403, "{label}: {problem:?}");
        assert_eq!(
            problem.detail.unwrap_or_default(),
            "you may not delegate on this target",
            "{label}: the caller's audited refusal comes first"
        );
        assert_eq!(
            grant_audit_count(&db).await,
            audited + 1,
            "{label}: the refusal writes one grant.denied row"
        );
    }
    assert_eq!(grants_on(&db, &target).await, before);

    db.teardown().await;
}

/// A caller without authority learns nothing about the recipient: every kind
/// of subject, on a live or a missing workspace, gets one audited answer.
#[tokio::test]
async fn an_unauthorized_acta_grant_answers_the_same_for_every_recipient_kind() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner, _) = login_user(&server, &db, "same-refusal-owner").await;
    let ws = owner
        .acta()
        .create_workspace("Same Refusal")
        .await
        .expect("create workspace");
    let (member_client, member) = login_user(&server, &db, "same-refusal-member").await;
    owner
        .acta()
        .add_member(&ws.slug, member.id.0, "member")
        .await
        .expect("add member");
    let (agent_id, _) = agent_key(&owner, "same-refusal-agent").await;
    let group = owner
        .custos()
        .create_group(
            &ws.slug,
            CreateGroupRequest {
                name: "Same Refusal Group".to_string(),
            },
        )
        .await
        .expect("create group");
    let members = |workspace: uuid::Uuid| SubjectDto::PrincipalSet {
        id: format!("acta::workspace::{workspace}::members"),
    };
    let subjects = [
        SubjectDto::Principal { id: member.id.0 },
        SubjectDto::Principal {
            id: uuid::Uuid::now_v7(),
        },
        SubjectDto::Principal { id: agent_id },
        SubjectDto::Group { id: group.id },
        SubjectDto::Group {
            id: uuid::Uuid::now_v7(),
        },
        members(ws.id),
        members(uuid::Uuid::now_v7()),
    ];

    for target in [
        workspace_target(ws.id),
        workspace_target(uuid::Uuid::now_v7()),
    ] {
        for subject in &subjects {
            for role in ["viewer", "admin"] {
                let audited = grant_audit_count(&db).await;
                let refused = member_client
                    .custos()
                    .create_grant_v2(recipient_grant_request(
                        &target,
                        subject.clone(),
                        AuthorityDto::Builtin {
                            name: role.to_string(),
                            version: 1,
                        },
                    ))
                    .await;
                let problem = problem_of(refused.expect_err("no authority"));
                assert_eq!(problem.status, 403, "{target} {subject:?} {role}");
                assert_eq!(
                    problem.detail.as_deref(),
                    Some("you may not delegate on this target"),
                    "{target} {subject:?} {role}"
                );
                assert_eq!(problem.hint, None, "{target} {subject:?} {role}");
                assert_eq!(grant_audit_count(&db).await, audited + 1);
            }
        }
    }

    db.teardown().await;
}

#[tokio::test]
async fn root_follows_the_acta_recipient_rules() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner, _) = login_user(&server, &db, "root-recipient-owner").await;
    let ws = owner
        .acta()
        .create_workspace("Root Recipients")
        .await
        .expect("create workspace");
    let target = workspace_target(ws.id);
    let (agent_id, _) = agent_key(&owner, "root-recipient-agent").await;
    let deleted = owner
        .custos()
        .create_group(
            &ws.slug,
            CreateGroupRequest {
                name: "Deleted Group".to_string(),
            },
        )
        .await
        .expect("create group");
    owner
        .custos()
        .delete_group(&ws.slug, deleted.id)
        .await
        .expect("delete group");
    let root = support::login_root_user(&server, &db).await;
    let before = grants_on(&db, &target).await;

    for (subject, action, status, detail) in [
        (
            SubjectDto::Principal {
                id: uuid::Uuid::now_v7(),
            },
            "acta::document::read",
            422,
            "user is not a member of this workspace",
        ),
        (
            SubjectDto::Group { id: deleted.id },
            "acta::document::read",
            422,
            "group not found in this workspace or has been deleted",
        ),
        (
            SubjectDto::Principal { id: agent_id },
            "acta::project::manage_access",
            403,
            agent_admin_message(),
        ),
        (
            SubjectDto::Principal { id: agent_id },
            "custos::grant::delete",
            403,
            agent_admin_message(),
        ),
    ] {
        assert_grant_refused(
            root.custos()
                .create_grant_v2(recipient_grant_request(
                    &target,
                    subject,
                    AuthorityDto::Actions {
                        actions: vec![action.to_string()],
                    },
                ))
                .await,
            status,
            detail,
            action,
        );
    }
    assert_eq!(grants_on(&db, &target).await, before);

    db.teardown().await;
}

/// An alias of a workspace id would be stored as a grant that matches nothing.
#[tokio::test]
async fn a_non_canonical_workspace_id_is_refused_in_every_target_form() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner, owner_user) = login_user(&server, &db, "alias-owner").await;
    let ws = owner
        .acta()
        .create_workspace("Alias Target")
        .await
        .expect("create workspace");
    let (platform_admin, _) = support::login_system_admin(&server, &db).await;

    for id in [
        ws.id.to_string().to_uppercase(),
        ws.id.as_simple().to_string(),
        format!("{{{}}}", ws.id),
    ] {
        for target in [
            TargetDto::Ref {
                value: format!("acta::workspace::{id}"),
            },
            TargetDto::Path {
                value: format!("acta::workspace::{id}"),
            },
            TargetDto::Selector {
                value: format!("acta::workspace::{id}/**"),
            },
        ] {
            let context = format!("{target:?}");
            assert_grant_refused(
                platform_admin
                    .custos()
                    .create_grant_v2(grant_request_for_target(
                        target,
                        SubjectDto::Principal {
                            id: owner_user.id.0,
                        },
                        AuthorityDto::Builtin {
                            name: "viewer".to_string(),
                            version: 1,
                        },
                    ))
                    .await,
                422,
                "Acta target",
                &context,
            );
        }
    }

    db.teardown().await;
}

/// The S10 base grant is a grant of the reserved custom role
/// `acta:workspace-member`, refused on create and revoke like the owner and
/// admin membership roles.
#[tokio::test]
async fn workspace_members_base_grant_is_a_reserved_member_role() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (client, owner) = login_user(&server, &db, "member-role-owner").await;
    let ws = client
        .acta()
        .create_workspace("Member Role Base")
        .await
        .expect("create workspace");
    let target = workspace_target(ws.id);
    let members_id = format!("acta::workspace::{}::members", ws.id);

    let member_role = role_named(&db, "acta:workspace-member")
        .await
        .expect("workspace creation creates the reserved member role");
    assert!(
        role_custos_actions(&member_role).is_empty(),
        "the member role holds only its Acta actions"
    );
    for action in [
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
    ] {
        assert!(
            member_role.actions.iter().any(|held| held == action),
            "member role missing {action}"
        );
    }
    assert_eq!(
        member_role.actions.len(),
        12,
        "the member role holds exactly the S10 actions"
    );

    let base = all_grants_on(&db, &target)
        .await
        .into_iter()
        .find(|row| {
            row.subject_kind == "principal_set"
                && row.subject_principal_set.as_deref() == Some(members_id.as_str())
        })
        .expect("base members grant");
    assert_eq!(base.authority_kind, "custom");
    assert_eq!(base.role_id, Some(member_role.id));

    let (admin_client, admin_user) = login_user(&server, &db, "member-role-admin").await;
    client
        .acta()
        .add_member(&ws.slug, admin_user.id.0, "admin")
        .await
        .expect("add workspace admin");
    let owner_role = role_named(&db, "acta:workspace-owner")
        .await
        .expect("owner role");
    let admin_role = role_named(&db, "acta:workspace-admin")
        .await
        .expect("admin role");
    let workspace_grants = all_grants_on(&db, &target).await;
    let owner_grant = workspace_grants
        .iter()
        .find(|row| {
            row.role_id == Some(owner_role.id) && row.subject_principal_id == Some(owner.id.0)
        })
        .expect("owner membership grant");
    let admin_grant = workspace_grants
        .iter()
        .find(|row| {
            row.role_id == Some(admin_role.id) && row.subject_principal_id == Some(admin_user.id.0)
        })
        .expect("admin membership grant");

    let (platform_admin, _) = support::login_system_admin(&server, &db).await;
    let listed = platform_admin
        .custos()
        .list_grants_v2("acta")
        .await
        .expect("list grants");
    for (label, id) in [
        ("owner", owner_grant.id),
        ("admin", admin_grant.id),
        ("base", base.id),
    ] {
        assert!(
            listed.iter().any(|grant| grant.id == id),
            "platform admin must see the {label} membership grant"
        );
    }
    let created = platform_admin
        .custos()
        .create_grant_v2(CreateGrantV2Request {
            subject: SubjectDto::PrincipalSet {
                id: members_id.clone(),
            },
            target: TargetDto::Ref {
                value: target.clone(),
            },
            authority: AuthorityDto::Custom {
                role_id: member_role.id,
            },
        })
        .await;
    assert_eq!(
        problem_of(created.expect_err("base grant creation refused")).status,
        422
    );
    let deleted = platform_admin.custos().delete_grant_v2(base.id).await;
    assert_eq!(
        problem_of(deleted.expect_err("base grant revoke refused")).status,
        422
    );
    assert!(
        all_grants_on(&db, &target)
            .await
            .iter()
            .any(|row| row.id == base.id),
        "the refused revoke left the base grant in place"
    );

    let (member, member_user) = login_user(&server, &db, "member-role-plain").await;
    client
        .acta()
        .add_member(&ws.slug, member_user.id.0, "member")
        .await
        .expect("add plain member");
    let audited = grant_audit_count(&db).await;
    let refused = member
        .custos()
        .create_grant_v2(CreateGrantV2Request {
            subject: SubjectDto::PrincipalSet { id: members_id },
            target: TargetDto::Ref { value: target },
            authority: AuthorityDto::Custom {
                role_id: member_role.id,
            },
        })
        .await;
    let problem = problem_of(refused.expect_err("without authority"));
    assert_eq!(problem.status, 403);
    assert_eq!(
        grant_audit_count(&db).await,
        audited + 1,
        "the refusal without authority is audited before the reserved-role check"
    );
    let _ = (owner, admin_client);

    db.teardown().await;
}

/// Any `members` set share that is not the base grant stays an ordinary share.
#[tokio::test]
async fn members_set_shares_stay_creatable_listable_and_revocable() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner, ws, _) = login_user_with_workspace(&server, &db, "members-share-owner").await;
    let project = owner
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "Members Share".to_string(),
                slug: "members-share".to_string(),
                task_prefix: "MSH".to_string(),
                visibility: Some("private".to_string()),
                visibility_role: None,
            },
        )
        .await
        .expect("create project");
    let (platform_admin, _) = support::login_system_admin(&server, &db).await;
    let members_id = format!("acta::workspace::{}::members", ws.id.0);

    for target in [project_target(project.id), workspace_target(ws.id.0)] {
        let created = platform_admin
            .custos()
            .create_grant_v2(CreateGrantV2Request {
                subject: SubjectDto::PrincipalSet {
                    id: members_id.clone(),
                },
                target: TargetDto::Ref {
                    value: target.clone(),
                },
                authority: AuthorityDto::Builtin {
                    name: "viewer".to_string(),
                    version: 1,
                },
            })
            .await
            .unwrap_or_else(|error| panic!("members share on {target}: {error:?}"));
        assert_eq!(
            created.subject,
            SubjectDto::PrincipalSet {
                id: members_id.clone()
            }
        );
        let listed = platform_admin
            .custos()
            .list_grants_v2("acta")
            .await
            .expect("list grants");
        assert!(
            listed.iter().any(|grant| grant.id == created.id),
            "members share on {target} must be listable"
        );
        platform_admin
            .custos()
            .delete_grant_v2(created.id)
            .await
            .unwrap_or_else(|error| panic!("members share revoke on {target}: {error:?}"));
        let listed = platform_admin
            .custos()
            .list_grants_v2("acta")
            .await
            .expect("list grants");
        assert!(
            !listed.iter().any(|grant| grant.id == created.id),
            "revoked members share on {target} must leave the list"
        );
    }

    db.teardown().await;
}

/// Visibility dual-write and a workspace-level V1 share never touch the base
/// members grant.
#[tokio::test]
async fn visibility_and_workspace_shares_leave_the_members_base_grant_untouched() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner, ws, _) = login_user_with_workspace(&server, &db, "base-untouched-owner").await;
    let project = owner
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "Visibility".to_string(),
                slug: "visibility".to_string(),
                task_prefix: "VIS".to_string(),
                visibility: Some("workspace".to_string()),
                visibility_role: Some("viewer".to_string()),
            },
        )
        .await
        .expect("create project");
    let target = workspace_target(ws.id.0);
    let members_id = format!("acta::workspace::{}::members", ws.id.0);
    let base_before = all_grants_on(&db, &target)
        .await
        .into_iter()
        .find(|row| {
            row.subject_kind == "principal_set"
                && row.subject_principal_set.as_deref() == Some(members_id.as_str())
        })
        .expect("base members grant");
    let role = role_named(&db, "acta:workspace-member")
        .await
        .expect("member role");
    assert_eq!(base_before.authority_kind, "custom");
    assert_eq!(base_before.role_id, Some(role.id));

    owner
        .acta()
        .update_project(
            &ws.slug,
            &project.slug,
            UpdateProjectRequest {
                name: None,
                visibility: Some("private".to_string()),
                visibility_role: None,
                task_prefix: None,
            },
        )
        .await
        .expect("make private");
    owner
        .acta()
        .update_project(
            &ws.slug,
            &project.slug,
            UpdateProjectRequest {
                name: None,
                visibility: Some("workspace".to_string()),
                visibility_role: Some("editor".to_string()),
                task_prefix: None,
            },
        )
        .await
        .expect("make workspace visible");
    let (_, member) = login_user(&server, &db, "base-untouched-member").await;
    owner
        .acta()
        .add_member(&ws.slug, member.id.0, "member")
        .await
        .expect("add member");
    let share = owner
        .custos()
        .create_workspace_grant(&ws.slug, user_grant_req(member.id.0, "viewer"))
        .await
        .expect("workspace-level V1 share");
    owner
        .custos()
        .delete_workspace_grant(&ws.slug, share.id)
        .await
        .expect("revoke workspace-level V1 share");

    let base_after = all_grants_on(&db, &target)
        .await
        .into_iter()
        .find(|row| {
            row.subject_kind == "principal_set"
                && row.subject_principal_set.as_deref() == Some(members_id.as_str())
        })
        .expect("base members grant after writes");
    assert_eq!(base_after, base_before);

    db.teardown().await;
}

/// The share-recipient editor cap uses the same role lookup and also fails
/// closed as 503 when the registry declares no Acta editor role.
#[tokio::test]
async fn a_missing_editor_role_is_503_for_the_share_recipient_cap() {
    use atlas_core::registry::build;
    use atlas_server::reg5::{StorageBackend, reg5_component_entries};

    let db = TestDb::create().await.expect("TestDb::create");
    let mut entries = reg5_component_entries(StorageBackend::Filesystem);
    for entry in &mut entries {
        if entry.identity.stable_id.as_str() == "acta" {
            entry
                .authorization
                .role_definitions_v2
                .retain(|role| role.name != "editor");
        }
    }
    let registry = build(entries).expect("registry without editor");
    let mut state = AppState::for_test(db.conn().clone())
        .await
        .expect("AppState::for_test");
    state.registry = Arc::new(registry);
    let server = TestServer::spawn_with_state(state).await;
    let (owner, ws, _) =
        login_user_with_workspace(&server, &db, "missing-editor-share-owner").await;
    let agent = owner
        .custos()
        .create_agent(CreateAgentRequest {
            display_name: "missing-editor-agent".to_string(),
        })
        .await
        .expect("create agent");
    let (platform_admin, _) = support::login_system_admin(&server, &db).await;
    let result = platform_admin
        .custos()
        .create_grant_v2(CreateGrantV2Request {
            subject: SubjectDto::Principal { id: agent.id },
            target: TargetDto::Ref {
                value: workspace_target(ws.id.0),
            },
            authority: AuthorityDto::Actions {
                actions: vec!["acta::workspace::read".to_string()],
            },
        })
        .await;
    let problem = problem_of(result.expect_err("missing editor cap is unavailable"));
    assert_eq!(problem.status, 503);
    assert_eq!(problem.r#type, "urn:atlas:error:authorization-unavailable");

    db.teardown().await;
}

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

use atlas_api::dtos::{
    ApiKeyScope, CreateAgentApiKeyRequest, CreateAgentRequest, CreateGrantRequest,
    CreatePersonalApiKeyRequest, CreateProjectRequest, CreateUserRequest, GrantPrincipal,
    UpdateProjectRequest,
};
use atlas_server::authz::v2_access::{ADMIN_ROLE_NAME, OWNER_ROLE_NAME, WOULD_REFUSE_TOTAL};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use atlas_core::capabilities::{CapabilityError, ProviderCatalog, ResourceFacts, ResourceProvider};
use atlas_core::ids::{PrincipalSetId, ResourceRef};
use atlas_custos::authorize::{AuthorizationService, AuthorizationSettings, ProviderSet};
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

#[derive(Debug, FromQueryResult)]
struct RoleRow {
    id: uuid::Uuid,
    actions: Vec<String>,
}

#[derive(Debug, FromQueryResult)]
struct OwnerRow {
    owner_principal_id: Option<uuid::Uuid>,
}

/// Every V2 grant on `target`, oldest first.
async fn grants_on(db: &TestDb, target: &str) -> Vec<GrantRow> {
    GrantRow::find_by_statement(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT id, subject_kind, subject_principal_id, subject_principal_set, authority_kind, \
         role_name, role_version, role_id, created_by \
         FROM custos.grants_v2 WHERE target = $1 ORDER BY created_at ASC, id ASC",
        [target.into()],
    ))
    .all(db.conn())
    .await
    .expect("query grants")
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
        "SELECT id, actions FROM custos.roles WHERE product = 'acta' AND name = $1",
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
    assert!(
        role.actions
            .iter()
            .all(|action| action.starts_with("acta::"))
    );
    for expected in ["acta::workspace::transfer", "acta::workspace::delete"] {
        assert!(
            role.actions.iter().any(|a| a == expected),
            "missing {expected}"
        );
    }

    let grants = grants_on(&db, &workspace_target(workspace.id)).await;
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].subject_kind, "principal");
    assert_eq!(grants[0].subject_principal_id, Some(user.id.0));
    assert_eq!(grants[0].authority_kind, "custom");
    assert_eq!(grants[0].role_id, Some(role.id));
    assert_eq!(grants[0].created_by, user.id.0);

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
    assert_eq!(builtin(&grants[0]), ("builtin", Some("editor"), Some(1)));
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
    assert_eq!(grants_on(&db, &workspace_target(second.id)).await.len(), 1);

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

    assert_eq!(
        owner_of(&db, ws.id.0).await,
        None,
        "a workspace seeded through the repository carries no owner metadata"
    );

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
    assert!(
        admin
            .actions
            .iter()
            .all(|action| action.starts_with("acta::")),
        "the admin membership role carries no Custos action"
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
    assert_eq!(
        members_of(&db, ws.id.0).await,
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
    assert_eq!(members_of(&db, ws.id.0).await[0].role, "member");

    owner_client
        .acta()
        .update_member_role(&ws.slug, member.id.0, "owner")
        .await
        .expect("promote to owner");
    let grants = grants_on(&db, &target).await;
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].authority_kind, "custom");
    assert_eq!(
        grants[0].role_id,
        Some(owner_role(&db).await.expect("owner role").id)
    );
    assert_eq!(owner_of(&db, ws.id.0).await, Some(member.id.0));
    assert_eq!(members_of(&db, ws.id.0).await[0].role, "owner");

    owner_client
        .acta()
        .remove_member(&ws.slug, member.id.0)
        .await
        .expect("remove member");
    assert!(grants_on(&db, &target).await.is_empty());
    assert!(members_of(&db, ws.id.0).await.is_empty());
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
    let (_, invited_ws, _) = login_user_with_workspace(&server, &db, "invite-admin-ws").await;
    let (_, added_ws, _) = login_user_with_workspace(&server, &db, "add-admin-ws").await;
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
    let added_grants = grants_on(&db, &workspace_target(added_ws.id.0)).await;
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

    assert_eq!(
        members_of(&db, invited_ws.id.0).await,
        vec![MemberRow {
            principal_id: invited_id,
            role: "admin".to_string(),
            source: "membership".to_string(),
        }]
    );
    assert_eq!(
        members_of(&db, added_ws.id.0).await,
        vec![MemberRow {
            principal_id: added_user.id.0,
            role: "admin".to_string(),
            source: "membership".to_string(),
        }]
    );
    assert_eq!(owner_of(&db, invited_ws.id.0).await, None);

    db.teardown().await;
}

/// Inviting a user as `member` writes the projection row and no workspace
/// grant, identical to adding the same role through the members route.
#[tokio::test]
async fn inviting_a_member_writes_the_same_v2_projection_as_the_members_route() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (sysadmin, _) = support::login_system_admin(&server, &db).await;
    let (_, invited_ws, _) = login_user_with_workspace(&server, &db, "invite-member-ws").await;
    let (_, added_ws, _) = login_user_with_workspace(&server, &db, "add-member-ws").await;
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
        grants_on(&db, &workspace_target(added_ws.id.0))
            .await
            .is_empty(),
        "the members route also leaves no grant for a plain member"
    );
    assert_eq!(
        members_of(&db, invited_ws.id.0).await,
        vec![MemberRow {
            principal_id: invited_id,
            role: "member".to_string(),
            source: "membership".to_string(),
        }]
    );
    assert_eq!(
        members_of(&db, added_ws.id.0).await,
        vec![MemberRow {
            principal_id: added_user.id.0,
            role: "member".to_string(),
            source: "membership".to_string(),
        }]
    );
    assert_eq!(owner_of(&db, invited_ws.id.0).await, None);

    db.teardown().await;
}

/// The invite route refuses `owner` with 422 and writes no V2 rows.
#[tokio::test]
async fn inviting_an_owner_is_refused_without_v2_rows() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (sysadmin, _) = support::login_system_admin(&server, &db).await;
    let (_, ws, _) = login_user_with_workspace(&server, &db, "invite-owner-ws").await;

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
    assert!(grants_on(&db, &workspace_target(ws.id.0)).await.is_empty());
    assert!(members_of(&db, ws.id.0).await.is_empty());
    assert_eq!(v1_memberships_for_username(&db, "invited-owner").await, 0);
    assert_eq!(owner_of(&db, ws.id.0).await, None);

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
    assert!(
        members_of(&db, ws.id.0).await.is_empty(),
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
    assert_eq!(builtin(&grants[0]), ("builtin", Some("admin"), Some(1)));
    assert_eq!(grants[1].subject_kind, "principal_set");
    assert_eq!(
        grants[1].subject_principal_set.as_deref(),
        Some(members_set.as_str())
    );
    assert_eq!(builtin(&grants[1]), ("builtin", Some("editor"), Some(1)));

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
    assert_eq!(builtin(&grants[2]), ("builtin", Some("viewer"), Some(1)));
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
    assert_eq!(builtin(&grants[2]), ("builtin", Some("editor"), Some(1)));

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
    assert_eq!(builtin(set_grant), ("builtin", Some("viewer"), Some(1)));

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
    assert_eq!(builtin(shared), ("builtin", Some("viewer"), Some(1)));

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
    assert_eq!(builtin(&before[0]), ("builtin", Some("admin"), Some(1)));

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
    assert_eq!(builtin(&grants[0]), ("builtin", Some("editor"), Some(1)));
    assert_eq!(grants[0].created_by, user.id.0);

    client
        .custos()
        .delete_workspace_grant(&ws.slug, shared.id)
        .await
        .expect("revoke the agent key's share");
    assert!(grants_on(&db, &target).await.is_empty());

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
            .any(|g| builtin(g) == ("builtin", Some("admin"), Some(1)))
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
    assert_eq!(builtin(&grants[0]), ("builtin", Some("admin"), Some(1)));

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
            .filter(|g| builtin(g) == ("builtin", Some("editor"), Some(1)))
            .count()
    };
    assert_eq!(grants_on(&db, &target).await.len(), 1);

    owner_client
        .acta()
        .update_member_role(&ws.slug, user.id.0, "admin")
        .await
        .expect("promote to admin");
    let admin = admin_role(&db).await.expect("admin role");
    let grants = grants_on(&db, &target).await;
    assert_eq!(grants.len(), 2, "{grants:?}");
    assert_eq!(only_share(&grants), 1);
    assert!(grants.iter().any(|g| g.role_id == Some(admin.id)));

    owner_client
        .acta()
        .update_member_role(&ws.slug, user.id.0, "owner")
        .await
        .expect("promote to owner");
    let owner = owner_role(&db).await.expect("owner role");
    let grants = grants_on(&db, &target).await;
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
    assert_eq!(builtin(&v2[0]), ("builtin", Some("editor"), Some(1)));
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

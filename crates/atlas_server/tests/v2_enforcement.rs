//! V2 enforcement switch end-to-end (`v2-e7-s5e`, S1-S6): with the switch
//! on, the extractors decide from the V2 answer to each route's declared
//! question; 403/404 follow the decision, a system admin has no implicit
//! access to Acta resources, root is allowed, and group management is
//! decided on the workspace that owns the group.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod support;

use std::sync::Arc;

use atlas_api::dtos::groups::CreateGroupRequest;
use atlas_api::dtos::{CreateGrantRequest, GrantPrincipal};
use atlas_client::ClientError;
use atlas_custos::authorize::{AuthorizationSettings, ProviderSet};
use atlas_custos::eval::DenyMode;
use atlas_custos_postgres::repos::authorize::{PgAuthorizationFactsStore, PgGroupMembershipSource};
use atlas_server::authz::v2_service::{
    ServerAuthorizationService, TokioSleeper, validation_catalog,
};
use atlas_server::config::EnforcementMode;
use atlas_server::reg5::{StorageBackend, reg5_component_entries};
use atlas_server::state::AppState;
use support::{TestDb, TestServer};

fn status_of<T>(result: Result<T, ClientError>) -> u16 {
    match result {
        Ok(_) => 200,
        Err(ClientError::Api(problem)) => problem.status,
        Err(other) => panic!("unexpected client error: {other:?}"),
    }
}

async fn enforced_server(db: &TestDb) -> TestServer {
    let state = AppState::for_test(db.conn().clone())
        .await
        .expect("AppState::for_test")
        .with_enforce_mode(EnforcementMode::On);
    TestServer::spawn_with_state(state).await
}

/// Creates a user and a workspace through the routes so the durable V2 rows
/// (owner role grant, membership projection, default project/visibility)
/// come from the production dual-write.
async fn owner_with_workspace(
    server: &TestServer,
    db: &TestDb,
    username: &str,
) -> (
    atlas_client::AtlasClient,
    atlas_api::dtos::WorkspaceDto,
    atlas_custos::entities::identity::User,
) {
    let (client, user) = support::login_user(server, db, username).await;
    let ws = client
        .acta()
        .create_workspace(&format!("Workspace {username}"))
        .await
        .expect("create_workspace");
    (client, ws, user)
}

#[tokio::test]
async fn enforced_v2_allows_an_owner_on_the_workspace_they_own() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = enforced_server(&db).await;
    let (client, ws, _) = owner_with_workspace(&server, &db, "enf-owner").await;

    let read = client.acta().get_workspace(&ws.slug).await;
    assert_eq!(status_of(read), 200, "the owner's V2 grant allows the read");

    let projects = client.acta().list_projects(&ws.slug, None, None).await;
    assert_eq!(status_of(projects), 200);
}

#[tokio::test]
async fn enforced_v2_conceals_a_workspace_from_a_foreign_owner() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = enforced_server(&db).await;
    let (_owner, ws, _) = owner_with_workspace(&server, &db, "enf-tenant-a").await;
    let (other, _other_user) = support::login_user(&server, &db, "enf-tenant-b").await;

    let result = other.acta().get_workspace(&ws.slug).await;
    assert_eq!(
        status_of(result),
        404,
        "no V2 answer on another tenant hides the resource"
    );
}

#[tokio::test]
async fn enforced_v2_denies_what_the_declared_question_denies() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = enforced_server(&db).await;
    let (owner, ws, _) = owner_with_workspace(&server, &db, "enf-denied-owner").await;
    let (member, member_user) = support::login_user(&server, &db, "enf-denied-member").await;
    owner
        .acta()
        .add_member(&ws.slug, member_user.id.0, "member")
        .await
        .expect("add member");

    // Without a grant on the workspace the member holds no V2 action there:
    // NotFound (S3).
    let result = member
        .custos()
        .create_group(
            &ws.slug,
            CreateGroupRequest {
                name: "Nope".to_string(),
            },
        )
        .await;
    assert_eq!(status_of(result), 404);

    // With a V2 viewer grant on the workspace the member holds an action on
    // the target's kind but not group creation: Denied (S3).
    owner
        .custos()
        .create_workspace_grant(
            &ws.slug,
            CreateGrantRequest {
                principal: GrantPrincipal {
                    r#type: "user".to_string(),
                    id: member_user.id.0,
                },
                role: "viewer".to_string(),
            },
        )
        .await
        .expect("grant viewer on the workspace");
    let denied = member
        .custos()
        .create_group(
            &ws.slug,
            CreateGroupRequest {
                name: "Still Nope".to_string(),
            },
        )
        .await;
    assert_eq!(status_of(denied), 403);
}

#[tokio::test]
async fn enforced_v2_lets_an_owner_and_admin_manage_only_their_own_groups() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = enforced_server(&db).await;
    let (owner, ws, _) = owner_with_workspace(&server, &db, "enf-groups-owner").await;
    let (admin, admin_user) = support::login_user(&server, &db, "enf-groups-admin").await;
    owner
        .acta()
        .add_member(&ws.slug, admin_user.id.0, "admin")
        .await
        .expect("add admin");

    let created = owner
        .custos()
        .create_group(
            &ws.slug,
            CreateGroupRequest {
                name: "OwnerGroup".to_string(),
            },
        )
        .await;
    assert_eq!(status_of(created), 200);

    let admin_created = admin
        .custos()
        .create_group(
            &ws.slug,
            CreateGroupRequest {
                name: "AdminGroup".to_string(),
            },
        )
        .await;
    assert_eq!(status_of(admin_created), 200);

    let (_other_owner, other_ws, _) = owner_with_workspace(&server, &db, "enf-groups-other").await;
    let foreign = owner
        .custos()
        .create_group(
            &other_ws.slug,
            CreateGroupRequest {
                name: "ForeignGroup".to_string(),
            },
        )
        .await;
    assert_eq!(status_of(foreign), 404);
}

#[tokio::test]
async fn enforced_v2_has_no_implicit_access_for_a_system_admin_but_root_is_allowed() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = enforced_server(&db).await;
    let (_owner, ws, _) = owner_with_workspace(&server, &db, "enf-admin-owner").await;

    let (system_admin, _) = support::login_system_admin(&server, &db).await;
    let admin_read = system_admin.acta().get_workspace(&ws.slug).await;
    assert_eq!(
        status_of(admin_read),
        404,
        "S4: a system admin has no implicit Acta access"
    );
    let platform = system_admin.acta().list_platform_status_templates().await;
    assert_eq!(
        status_of(platform),
        200,
        "platform administration keeps working"
    );

    let root = support::login_root_user(&server, &db).await;
    let root_read = root.acta().get_workspace(&ws.slug).await;
    assert_eq!(status_of(root_read), 200, "S4: root is allowed");
}

#[tokio::test]
async fn enforced_v2_unavailable_answers_503() {
    let db = TestDb::create().await.expect("TestDb::create");
    let base = AppState::for_test(db.conn().clone())
        .await
        .expect("AppState::for_test");
    let registry = atlas_core::registry::build(reg5_component_entries(StorageBackend::Filesystem))
        .expect("REG-5 entries build");
    let catalog = validation_catalog(&registry).expect("validation catalog");
    let service = Arc::new(ServerAuthorizationService::new(
        ProviderSet::new(),
        PgAuthorizationFactsStore {
            conn: db.conn().clone(),
        },
        PgGroupMembershipSource {
            conn: db.conn().clone(),
        },
        Arc::new(TokioSleeper),
        AuthorizationSettings::new(catalog, DenyMode::Disabled),
    ));
    let state = base
        .with_enforce_mode(EnforcementMode::On)
        .with_authorization_service(service);
    let server = TestServer::spawn_with_state(state).await;
    let (client, ws, _) = owner_with_workspace(&server, &db, "enf-unavailable").await;

    let result = client.acta().get_workspace(&ws.slug).await;
    assert_eq!(status_of(result), 503);
}

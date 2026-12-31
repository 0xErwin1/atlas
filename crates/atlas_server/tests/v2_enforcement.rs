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

use atlas_api::dtos::authorization::{
    AuthorityDto, CreateDenyRequest, CreateGrantV2Request, CreateRoleRequest, SubjectDto,
    TargetDto, UpdateRoleRequest,
};
use atlas_api::dtos::groups::CreateGroupRequest;
use atlas_api::dtos::saved_searches::CreateSavedSearchRequest;
use atlas_api::dtos::{
    ApiKeyScope, CreateAgentApiKeyRequest, CreateAgentRequest, CreateGrantRequest,
    CreateProjectRequest, GrantPrincipal, UpdateWorkspaceRequest,
    boards_tasks::{
        CreateBoardRequest, CreateColumnRequest, CreateTaskRequest, UpdateBoardRequest,
    },
};
use atlas_client::ClientError;
use atlas_custos::authorize::{AuthorizationSettings, ProviderSet};
use atlas_custos::eval::DenyMode;
use atlas_custos_postgres::repos::authorize::{PgAuthorizationFactsStore, PgGroupMembershipSource};
use atlas_server::authz::v2_service::{
    ServerAuthorizationService, TokioSleeper, validation_catalog,
};
use atlas_server::config::{DenyModeConfig, EnforcementMode};
use atlas_server::persistence::repos::UserRepo;
use atlas_server::reg5::{StorageBackend, reg5_component_entries};
use atlas_server::state::AppState;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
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

    // The members grant gives the member other workspace actions, so an
    // action it lacks is Denied (S3, S10).
    let result = member
        .custos()
        .create_group(
            &ws.slug,
            CreateGroupRequest {
                name: "Nope".to_string(),
            },
        )
        .await;
    assert_eq!(status_of(result), 403);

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

#[tokio::test]
async fn enforced_v2_plain_member_keeps_workspace_level_access_and_private_project_is_hidden() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = enforced_server(&db).await;
    let (owner, ws, _owner_user) = owner_with_workspace(&server, &db, "enf-member-owner").await;

    let private = owner
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "Private".to_string(),
                slug: "private".to_string(),
                task_prefix: "PRV".to_string(),
                visibility: Some("private".to_string()),
                visibility_role: None,
            },
        )
        .await
        .expect("create private project");

    let (member, member_user) = support::login_user(&server, &db, "enf-member").await;
    owner
        .acta()
        .add_member(&ws.slug, member_user.id.0, "member")
        .await
        .expect("add member");

    assert_eq!(status_of(member.acta().get_workspace(&ws.slug).await), 200);
    assert_eq!(
        status_of(member.acta().list_workspace_members(&ws.slug).await),
        200
    );
    assert_eq!(
        status_of(
            member
                .acta()
                .list_workspace_activity(&ws.slug, None, None, None, None)
                .await
        ),
        200
    );
    assert!(
        member
            .acta()
            .create_saved_search(
                &ws.slug,
                CreateSavedSearchRequest {
                    name: "mine".to_string(),
                    query: "x".to_string(),
                }
            )
            .await
            .is_ok()
    );
    assert_eq!(
        status_of(member.acta().list_saved_searches(&ws.slug).await),
        200
    );
    assert_eq!(
        status_of(member.acta().list_task_views(&ws.slug).await),
        200
    );
    assert_eq!(
        status_of(
            member
                .acta()
                .update_workspace(
                    &ws.slug,
                    UpdateWorkspaceRequest {
                        name: "Renamed By Member".to_string(),
                    }
                )
                .await
        ),
        200
    );
    assert_eq!(
        status_of(member.acta().get_project(&ws.slug, &private.slug).await),
        404,
        "the members grant opens nothing inside a private project"
    );
}

#[tokio::test]
async fn enforced_v2_workspace_members_grant_is_not_an_ordinary_share() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = enforced_server(&db).await;
    let (_owner, ws, _) = owner_with_workspace(&server, &db, "enf-internal-owner").await;

    let row = db
        .conn()
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT id::text FROM custos.grants_v2 \
             WHERE subject_kind = 'principal_set' AND target = $1",
            [format!("acta::workspace::{}", ws.id).into()],
        ))
        .await
        .expect("query members grant")
        .expect("members grant row");
    let grant_id: uuid::Uuid = row
        .try_get::<String>("", "id")
        .expect("grant id")
        .parse()
        .expect("uuid");

    let (admin, _) = support::login_system_admin(&server, &db).await;
    let listed = admin
        .custos()
        .list_grants_v2("acta")
        .await
        .expect("list grants");
    assert!(
        listed.iter().any(|grant| grant.id == grant_id),
        "the workspace's members grant is listed like any other grant"
    );
    let delete = admin.custos().delete_grant_v2(grant_id).await;
    assert_eq!(status_of(delete), 422);
}

#[tokio::test]
async fn enforced_v2_global_key_of_root_reaches_its_ceiling_but_obeys_ceiling_and_denies() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = enforced_server(&db).await;
    let (owner, ws, _) = owner_with_workspace(&server, &db, "enf-global-owner").await;
    let project = owner
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "Global".to_string(),
                slug: "global".to_string(),
                task_prefix: "GLB".to_string(),
                visibility: Some("workspace".to_string()),
                visibility_role: Some("editor".to_string()),
            },
        )
        .await
        .expect("project");
    let board = owner
        .acta()
        .create_board(
            &ws.slug,
            &project.slug,
            CreateBoardRequest {
                folder_id: None,
                name: "Board".to_string(),
            },
        )
        .await
        .expect("board");
    let column = owner
        .acta()
        .create_column(
            &ws.slug,
            board.id,
            CreateColumnRequest {
                name: "Todo".to_string(),
                before: None,
                after: None,
                color: None,
            },
        )
        .await
        .expect("column");
    let task = owner
        .acta()
        .create_task(
            &ws.slug,
            board.id,
            CreateTaskRequest {
                references: vec![],
                column_id: column.id,
                title: "Root key task".to_string(),
                description: None,
                properties: None,
                before: None,
                after: None,
            },
        )
        .await
        .expect("task");

    let root = support::login_root_user(&server, &db).await;
    let agent = root
        .custos()
        .create_agent(CreateAgentRequest {
            display_name: "root-global-agent".to_string(),
        })
        .await
        .expect("create agent");
    let created = root
        .custos()
        .create_agent_api_key(CreateAgentApiKeyRequest {
            agent_id: agent.id,
            name: "root-global".to_string(),
            r#type: None,
            expires_at: None,
            initial_grant: None,
            scopes: Some(vec![ApiKeyScope::ConfigRead, ApiKeyScope::TasksRead]),
        })
        .await
        .expect("create key");
    root.custos()
        .set_agent_api_key_global(created.id, true)
        .await
        .expect("make global");
    let key = server.client().with_token(created.secret);

    assert_eq!(status_of(key.acta().get_workspace(&ws.slug).await), 200);
    assert_eq!(
        status_of(key.acta().get_task(&ws.slug, &task.readable_id).await),
        200
    );
    let update = key
        .acta()
        .update_task(
            &ws.slug,
            &task.readable_id,
            atlas_api::dtos::boards_tasks::UpdateTaskRequest {
                title: Some("should not happen".to_string()),
                ..Default::default()
            },
        )
        .await;
    assert_eq!(
        status_of(update),
        403,
        "the key's ceiling still bounds a global key of root"
    );

    db.teardown().await;
}

#[tokio::test]
async fn enforced_v2_global_key_of_root_never_passes_a_deny_or_a_disabled_creator() {
    let db = TestDb::create().await.expect("TestDb::create");
    let base = AppState::for_test(db.conn().clone())
        .await
        .expect("AppState::for_test");
    let state = base
        .with_enforce_mode(EnforcementMode::On)
        .with_deny_mode(DenyModeConfig::Enforced)
        .expect("deny mode");
    let server = TestServer::spawn_with_state(state).await;
    let (owner, ws, _) = owner_with_workspace(&server, &db, "enf-deny-owner").await;
    let project = owner
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "Deny".to_string(),
                slug: "deny".to_string(),
                task_prefix: "DNY".to_string(),
                visibility: Some("workspace".to_string()),
                visibility_role: Some("editor".to_string()),
            },
        )
        .await
        .expect("project");
    let board = owner
        .acta()
        .create_board(
            &ws.slug,
            &project.slug,
            CreateBoardRequest {
                folder_id: None,
                name: "Board".to_string(),
            },
        )
        .await
        .expect("board");
    let column = owner
        .acta()
        .create_column(
            &ws.slug,
            board.id,
            CreateColumnRequest {
                name: "Todo".to_string(),
                before: None,
                after: None,
                color: None,
            },
        )
        .await
        .expect("column");
    let task = owner
        .acta()
        .create_task(
            &ws.slug,
            board.id,
            CreateTaskRequest {
                references: vec![],
                column_id: column.id,
                title: "Denied task".to_string(),
                description: None,
                properties: None,
                before: None,
                after: None,
            },
        )
        .await
        .expect("task");

    let root = support::login_root_user(&server, &db).await;
    let root_user = db
        .user_repo()
        .find_root()
        .await
        .expect("find root")
        .expect("root");
    let agent = root
        .custos()
        .create_agent(CreateAgentRequest {
            display_name: "root-denied-agent".to_string(),
        })
        .await
        .expect("create agent");
    let created = root
        .custos()
        .create_agent_api_key(CreateAgentApiKeyRequest {
            agent_id: agent.id,
            name: "root-denied".to_string(),
            r#type: None,
            expires_at: None,
            initial_grant: None,
            scopes: Some(vec![ApiKeyScope::TasksRead]),
        })
        .await
        .expect("create key");
    root.custos()
        .set_agent_api_key_global(created.id, true)
        .await
        .expect("make global");

    root.custos()
        .create_deny(CreateDenyRequest {
            subject: SubjectDto::Principal { id: root_user.id.0 },
            target: TargetDto::Ref {
                value: format!("acta::workspace::{}", ws.id),
            },
            actions: vec!["acta::task::read".to_string()],
        })
        .await
        .expect("create deny");
    let key = server.client().with_token(created.secret.clone());
    let denied = key.acta().get_task(&ws.slug, &task.readable_id).await;
    assert_eq!(status_of(denied), 403, "the deny applies to the global key");

    db.conn()
        .execute_unprepared(&format!(
            "UPDATE custos.users SET disabled_at = now() WHERE id = '{}'",
            root_user.id.0
        ))
        .await
        .expect("disable creator");
    let closed = key.acta().get_task(&ws.slug, &task.readable_id).await;
    assert_eq!(
        status_of(closed),
        401,
        "a disabled creator closes the global key"
    );

    db.teardown().await;
}

#[tokio::test]
async fn enforced_v2_custom_role_edited_after_grant_is_still_capped() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = enforced_server(&db).await;
    let (owner, ws, _) = owner_with_workspace(&server, &db, "enf-cap-owner").await;
    let (admin, _) = support::login_system_admin(&server, &db).await;

    let role = admin
        .custos()
        .create_role(CreateRoleRequest {
            product: "acta".to_string(),
            name: "edited-after-grant".to_string(),
            actions: vec!["acta::document::read".to_string()],
        })
        .await
        .expect("create custom role");

    let agent = owner
        .custos()
        .create_agent(CreateAgentRequest {
            display_name: "cap-agent".to_string(),
        })
        .await
        .expect("create agent");
    let created = owner
        .custos()
        .create_agent_api_key(CreateAgentApiKeyRequest {
            agent_id: agent.id,
            name: "cap-key".to_string(),
            r#type: None,
            expires_at: None,
            initial_grant: None,
            scopes: Some(vec![ApiKeyScope::ConfigRead]),
        })
        .await
        .expect("create key");
    let row = db
        .conn()
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT principal_id::text FROM custos.api_keys WHERE id = $1",
            [created.id.into()],
        ))
        .await
        .expect("query agent principal")
        .expect("agent principal row");
    let agent_principal: uuid::Uuid = row
        .try_get::<String>("", "principal_id")
        .expect("principal id")
        .parse()
        .expect("uuid");

    admin
        .custos()
        .create_grant_v2(CreateGrantV2Request {
            subject: SubjectDto::Principal {
                id: agent_principal,
            },
            target: TargetDto::Ref {
                value: format!("acta::workspace::{}", ws.id),
            },
            authority: AuthorityDto::Custom { role_id: role.id },
        })
        .await
        .expect("grant custom role");

    admin
        .custos()
        .update_role(
            role.id,
            UpdateRoleRequest {
                name: None,
                actions: Some(vec!["acta::workspace::manage_access".to_string()]),
            },
        )
        .await
        .expect("edit role after grant");

    let key = server.client().with_token(created.secret);
    let audit = key
        .custos()
        .list_workspace_audit(&ws.slug, None, None, None, None, None)
        .await;
    assert_ne!(
        status_of(audit),
        200,
        "the editor cap still refuses admin actions"
    );
}

#[tokio::test]
async fn enforced_v2_global_key_of_root_obeys_set_denies_and_an_empty_scope_reaches_nothing() {
    let db = TestDb::create().await.expect("TestDb::create");
    let base = AppState::for_test(db.conn().clone())
        .await
        .expect("AppState::for_test");
    let state = base
        .with_enforce_mode(EnforcementMode::On)
        .with_deny_mode(DenyModeConfig::Enforced)
        .expect("deny mode");
    let server = TestServer::spawn_with_state(state).await;
    let (owner, ws, owner_user) = owner_with_workspace(&server, &db, "enf-set-deny-owner").await;
    let project = owner
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "Set Deny".to_string(),
                slug: "set-deny".to_string(),
                task_prefix: "SDN".to_string(),
                visibility: Some("workspace".to_string()),
                visibility_role: Some("editor".to_string()),
            },
        )
        .await
        .expect("project");
    let board = owner
        .acta()
        .create_board(
            &ws.slug,
            &project.slug,
            CreateBoardRequest {
                folder_id: None,
                name: "Board".to_string(),
            },
        )
        .await
        .expect("board");
    let column = owner
        .acta()
        .create_column(
            &ws.slug,
            board.id,
            CreateColumnRequest {
                name: "Todo".to_string(),
                before: None,
                after: None,
                color: None,
            },
        )
        .await
        .expect("column");
    let task = owner
        .acta()
        .create_task(
            &ws.slug,
            board.id,
            CreateTaskRequest {
                references: vec![],
                column_id: column.id,
                title: "Set Deny Task".to_string(),
                description: None,
                properties: None,
                before: None,
                after: None,
            },
        )
        .await
        .expect("task");

    let root = support::login_root_user(&server, &db).await;
    let root_user = db
        .user_repo()
        .find_root()
        .await
        .expect("find root")
        .expect("root");
    use atlas_acta_postgres::repos::identity::MembershipRepo as _;
    db.membership_repo()
        .add(
            &atlas_acta::actor::WorkspaceCtx::new(
                atlas_acta::WorkspaceId(ws.id),
                atlas_acta::actor::Actor::User(atlas_acta::actor::UserAttributionId(
                    owner_user.id.0,
                )),
            ),
            root_user.id,
            atlas_acta::entities::identity::MemberRole::Owner,
        )
        .await
        .expect("root membership");
    let agent = root
        .custos()
        .create_agent(CreateAgentRequest {
            display_name: "root-set-deny-agent".to_string(),
        })
        .await
        .expect("create agent");
    let created = root
        .custos()
        .create_agent_api_key(CreateAgentApiKeyRequest {
            agent_id: agent.id,
            name: "root-set-deny".to_string(),
            r#type: None,
            expires_at: None,
            initial_grant: None,
            scopes: Some(vec![ApiKeyScope::TasksRead]),
        })
        .await
        .expect("create key");
    root.custos()
        .set_agent_api_key_global(created.id, true)
        .await
        .expect("make global");
    let deny = root
        .custos()
        .create_deny(CreateDenyRequest {
            subject: SubjectDto::PrincipalSet {
                id: format!("acta::workspace::{}::members", ws.id),
            },
            target: TargetDto::Ref {
                value: format!("acta::workspace::{}", ws.id),
            },
            actions: vec!["acta::task::read".to_string()],
        })
        .await
        .expect("create set deny");
    let key = server.client().with_token(created.secret);
    let denied = key.acta().get_task(&ws.slug, &task.readable_id).await;
    assert_eq!(
        status_of(denied),
        403,
        "an enforced deny on the root user's members set binds its global key"
    );

    root.custos()
        .delete_deny(deny.id)
        .await
        .expect("remove deny");
    db.conn()
        .execute_unprepared(&format!(
            "UPDATE custos.api_keys SET scopes = ARRAY[]::text[] WHERE id = '{}'",
            created.id
        ))
        .await
        .expect("clear key scopes");
    let closed = key.acta().get_task(&ws.slug, &task.readable_id).await;
    assert_eq!(
        status_of(closed),
        404,
        "a global key of root with no scope reaches nothing"
    );

    db.teardown().await;
}

#[tokio::test]
async fn archived_board_writes_check_authorization_before_the_archive_guard() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = enforced_server(&db).await;
    let (owner, ws, _) = owner_with_workspace(&server, &db, "archive-guard-owner").await;
    let project = owner
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "Archive Guard".to_string(),
                slug: "archive-guard".to_string(),
                task_prefix: "ARG".to_string(),
                visibility: Some("private".to_string()),
                visibility_role: None,
            },
        )
        .await
        .expect("create project");
    let board = owner
        .acta()
        .create_board(
            &ws.slug,
            &project.slug,
            CreateBoardRequest {
                folder_id: None,
                name: "Archived".to_string(),
            },
        )
        .await
        .expect("create board");
    owner
        .acta()
        .archive_board(&ws.slug, board.id)
        .await
        .expect("archive board");

    let (outsider, _) = support::login_user(&server, &db, "archive-guard-outsider").await;
    let (viewer, viewer_user) = support::login_user(&server, &db, "archive-guard-viewer").await;
    let (editor, editor_user) = support::login_user(&server, &db, "archive-guard-editor").await;
    owner
        .acta()
        .add_member(&ws.slug, viewer_user.id.0, "member")
        .await
        .expect("add viewer member");
    owner
        .acta()
        .add_member(&ws.slug, editor_user.id.0, "member")
        .await
        .expect("add editor member");
    for (user_id, role) in [(viewer_user.id.0, "viewer"), (editor_user.id.0, "editor")] {
        owner
            .custos()
            .create_project_grant(
                &ws.slug,
                &project.slug,
                CreateGrantRequest {
                    principal: GrantPrincipal {
                        r#type: "user".to_string(),
                        id: user_id,
                    },
                    role: role.to_string(),
                },
            )
            .await
            .expect("grant project role");
    }

    let request = || UpdateBoardRequest {
        name: Some("Renamed".to_string()),
    };
    assert_eq!(
        status_of(
            outsider
                .acta()
                .update_board(&ws.slug, board.id, request())
                .await
        ),
        404,
        "a caller without access must not learn that the board exists or is archived"
    );
    assert_eq!(
        status_of(
            viewer
                .acta()
                .update_board(&ws.slug, board.id, request())
                .await
        ),
        403,
        "a viewer is refused authorization, not told the board is archived"
    );
    assert_eq!(
        status_of(
            editor
                .acta()
                .update_board(&ws.slug, board.id, request())
                .await
        ),
        409,
        "an editor is authorized and then meets the archive guard"
    );

    db.teardown().await;
}

#[tokio::test]
async fn stored_version_one_role_grants_keep_their_role_in_handlers() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = enforced_server(&db).await;
    let (owner, ws, _) = owner_with_workspace(&server, &db, "stored-role-owner").await;
    let (member_client, member) = support::login_user(&server, &db, "stored-role-member").await;
    let (_, other) = support::login_user(&server, &db, "stored-role-other").await;
    for user_id in [member.id.0, other.id.0] {
        owner
            .acta()
            .add_member(&ws.slug, user_id, "member")
            .await
            .expect("add member");
    }
    let editor_project = owner
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "Stored Editor".to_string(),
                slug: "stored-editor".to_string(),
                task_prefix: "STE".to_string(),
                visibility: Some("private".to_string()),
                visibility_role: None,
            },
        )
        .await
        .expect("editor project");
    let admin_project = owner
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "Stored Admin".to_string(),
                slug: "stored-admin".to_string(),
                task_prefix: "STA".to_string(),
                visibility: Some("private".to_string()),
                visibility_role: None,
            },
        )
        .await
        .expect("admin project");
    let root = support::login_root_user(&server, &db).await;
    for (project, role, share_role) in [
        (&editor_project, "editor", "viewer"),
        (&admin_project, "admin", "admin"),
    ] {
        root.custos()
            .create_grant_v2(CreateGrantV2Request {
                subject: SubjectDto::Principal { id: member.id.0 },
                target: TargetDto::Ref {
                    value: format!("acta::project::{}", project.id),
                },
                authority: AuthorityDto::Builtin {
                    name: role.to_string(),
                    version: 1,
                },
            })
            .await
            .unwrap_or_else(|error| panic!("seed stored {role}@1: {error:?}"));
        member_client
            .custos()
            .create_project_grant(
                &ws.slug,
                &project.slug,
                CreateGrantRequest {
                    principal: GrantPrincipal {
                        r#type: "user".to_string(),
                        id: other.id.0,
                    },
                    role: share_role.to_string(),
                },
            )
            .await
            .unwrap_or_else(|error| {
                panic!("stored {role}@1 must keep its role in the share handler: {error:?}")
            });
    }

    db.teardown().await;
}

#[tokio::test]
async fn workspace_config_reads_exclude_members_and_keep_viewers() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (owner, ws, _) = owner_with_workspace(&server, &db, "config-read-owner").await;
    let (member, member_user) = support::login_user(&server, &db, "config-read-member").await;
    let (viewer, viewer_user) = support::login_user(&server, &db, "config-read-viewer").await;
    for (user_id, role) in [(member_user.id.0, "member"), (viewer_user.id.0, "member")] {
        owner
            .acta()
            .add_member(&ws.slug, user_id, role)
            .await
            .expect("add member");
    }
    owner
        .custos()
        .create_workspace_grant(
            &ws.slug,
            CreateGrantRequest {
                principal: GrantPrincipal {
                    r#type: "user".to_string(),
                    id: viewer_user.id.0,
                },
                role: "viewer".to_string(),
            },
        )
        .await
        .expect("share viewer");
    for status in [
        status_of(viewer.acta().list_tags(&ws.slug).await),
        status_of(
            viewer
                .acta()
                .list_property_definitions(&ws.slug, None)
                .await,
        ),
        status_of(viewer.acta().list_status_templates(&ws.slug).await),
    ] {
        assert_eq!(status, 200, "a viewer keeps the V1 configuration reads");
    }
    for status in [
        status_of(member.acta().list_tags(&ws.slug).await),
        status_of(
            member
                .acta()
                .list_property_definitions(&ws.slug, None)
                .await,
        ),
        status_of(member.acta().list_status_templates(&ws.slug).await),
    ] {
        assert_ne!(
            status, 200,
            "a plain member must not gain configuration reads"
        );
    }
    assert_eq!(
        status_of(owner.acta().list_assignable_users(&ws.slug).await),
        200,
        "the owner keeps the administration read"
    );
    db.teardown().await;
}

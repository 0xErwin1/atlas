#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

//! A key passes a workspace gate only when its creator would pass that same
//! gate as a user: a grant on the key alone opens nothing.

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use atlas_acta::actor::{Actor, WorkspaceCtx};
use atlas_acta::entities::documents::WorkspaceAttachmentQuery;
use atlas_acta::entities::identity::MemberRole;
use atlas_acta::permissions::ResourceRef;
use atlas_acta::ports::documents::WorkspaceAttachmentRepo;
use atlas_acta::ports::search::SearchRepo;
use atlas_acta::search::parse_query;
use atlas_acta::semantic_search::{
    ResourceKind, SemanticIndexChunk, SemanticSearchQuery, SemanticSearchRepo,
    SemanticSearchSource, SemanticSearchTypeFilter,
};
use atlas_acta_postgres::repos::identity::{MembershipRepo, Workspace};
use atlas_acta_postgres::repos::search::PgSearchRepo;
use atlas_acta_postgres::repos::semantic_search::{PgSemanticIndexWriter, PgSemanticSearchRepo};
use atlas_api::dtos::{
    CreateProjectRequest,
    boards_tasks::{CreateBoardRequest, CreateColumnRequest, CreateTaskRequest},
    documents::CreateDocumentRequest,
    folders::CreateFolderRequest,
    groups::{AddGroupMemberRequest, CreateGroupRequest},
};
use atlas_client::AtlasClient;
use atlas_core::principal::{ApiKeyId, Principal, UserId};
use atlas_server::authz::policy::NewPermissionGrant;
use atlas_server::embeddings::DeterministicEmbeddingProvider;
use atlas_server::persistence::repos::{PgProjectRepo, PgWorkspaceAttachmentRepo, ProjectRepo};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::{Value, json};
use support::{TestDb, TestServer, login_user_with_workspace, path::api_url};

/// Workspace-wide reads that authorize workspace entry, not a resource role.
const ENTRY_GATED_READS: [&str; 7] = [
    "",
    "/members",
    "/projects",
    "/tasks",
    "/search?q=Secret",
    "/task-views",
    "/saved-searches",
];

const SCOPES: [&str; 8] = [
    "tasks:read",
    "docs:read",
    "boards:read",
    "folders:read",
    "projects:read",
    "task_views:read",
    "saved_searches:read",
    "saved_searches:create",
];

struct Victim {
    owner: AtlasClient,
    ws: Workspace,
}

/// A workspace holding a project and a task that entry-gated reads would show.
async fn seed_victim(server: &TestServer, db: &TestDb) -> Victim {
    let (owner, ws, _) = login_user_with_workspace(server, db, "victim").await;
    owner
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "Secret Project".to_string(),
                slug: "secret-project".to_string(),
                task_prefix: "SECR".to_string(),
                visibility: Some("workspace".to_string()),
                visibility_role: Some("viewer".to_string()),
            },
        )
        .await
        .expect("create project");
    let board = owner
        .acta()
        .create_board(
            &ws.slug,
            "secret-project",
            CreateBoardRequest {
                folder_id: None,
                name: "Board".to_string(),
            },
        )
        .await
        .expect("create board");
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
        .expect("create column");
    owner
        .acta()
        .create_task(
            &ws.slug,
            board.id,
            CreateTaskRequest {
                references: vec![],
                column_id: column.id,
                title: "Secret Task".to_string(),
                description: None,
                properties: None,
                before: None,
                after: None,
            },
        )
        .await
        .expect("create task");

    Victim { owner, ws }
}

async fn post(token: &str, url: String, body: Value) -> (u16, Value) {
    let response = reqwest::Client::new()
        .post(url)
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .expect("send post");
    let status = response.status().as_u16();
    (status, response.json().await.expect("json body"))
}

async fn get(server: &TestServer, token: &str, relative: &str) -> (u16, String) {
    let response = reqwest::Client::new()
        .get(api_url(server.base_url(), "acta", relative))
        .bearer_auth(token)
        .send()
        .await
        .expect("send get");
    let status = response.status().as_u16();
    (status, response.text().await.expect("body"))
}

async fn create_personal_key(
    server: &TestServer,
    creator: &AtlasClient,
    initial_grant: Option<&str>,
) -> (u16, Value) {
    let mut body = json!({ "name": "key", "scopes": SCOPES });
    if let Some(workspace) = initial_grant {
        body["initial_grant"] = json!({ "workspace": workspace, "role": "editor" });
    }
    post(
        creator.token().expect("session token"),
        api_url(server.base_url(), "custos", "/personal-api-keys"),
        body,
    )
    .await
}

async fn create_personal_key_scoped(
    server: &TestServer,
    creator: &AtlasClient,
    scopes: &[&str],
) -> (ApiKeyId, String) {
    let (status, body) = post(
        creator.token().expect("session token"),
        api_url(server.base_url(), "custos", "/personal-api-keys"),
        json!({ "name": "scoped-key", "scopes": scopes }),
    )
    .await;
    secret_of((status, body))
}

async fn full_access_key(
    server: &TestServer,
    db: &TestDb,
    creator: &AtlasClient,
    root: bool,
) -> (ApiKeyId, String) {
    let (key, secret) = if root {
        secret_of(create_agent_key(server, creator, None).await)
    } else {
        secret_of(create_personal_key(server, creator, None).await)
    };
    set_global(db, key).await;
    (key, secret)
}

async fn create_agent_key(
    server: &TestServer,
    creator: &AtlasClient,
    initial_grant: Option<&str>,
) -> (u16, Value) {
    let token = creator.token().expect("session token");
    let (status, agent) = post(
        token,
        api_url(server.base_url(), "custos", "/agents"),
        json!({ "display_name": "worker" }),
    )
    .await;
    assert_eq!(status, 201, "create agent: {agent}");

    let mut body = json!({ "agent_id": agent["id"], "name": "key", "scopes": SCOPES });
    if let Some(workspace) = initial_grant {
        body["initial_grant"] = json!({ "workspace": workspace, "role": "editor" });
    }
    post(
        token,
        api_url(server.base_url(), "custos", "/agent-api-keys"),
        body,
    )
    .await
}

fn secret_of((status, body): (u16, Value)) -> (ApiKeyId, String) {
    assert_eq!(status, 201, "create key: {body}");
    let id = body["id"].as_str().expect("id").parse().expect("uuid");
    let secret = body["secret"].as_str().expect("secret").to_string();
    (ApiKeyId(id), secret)
}

/// Grants the key directly, bypassing the creation-time check.
async fn seed_key_grant(db: &TestDb, ws: &Workspace, key: ApiKeyId) {
    seed_grant(db, ws, None, Some(key)).await;
}

async fn seed_grant(db: &TestDb, ws: &Workspace, user: Option<UserId>, key: Option<ApiKeyId>) {
    seed_grant_on(db, ws, ResourceRef::Workspace, user, key).await;
}

async fn seed_grant_on(
    db: &TestDb,
    ws: &Workspace,
    resource: ResourceRef,
    user: Option<UserId>,
    key: Option<ApiKeyId>,
) {
    support::seed_permission_grant(
        db,
        NewPermissionGrant {
            workspace_id: atlas_custos::WorkspaceScope(ws.id.0),
            user_id: user,
            api_key_id: key,
            group_id: None,
            resource_ref: atlas_acta::permissions::resource_ref_codec::to_core(&resource, ws.id),
            role: atlas_server::authz::ResourceRole::Editor,
            created_by_user_id: user,
            created_by_api_key_id: None,
        },
    )
    .await;
}

async fn count(db: &TestDb, table: &str) -> i64 {
    db.conn()
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!("SELECT count(*) AS n FROM {table}"),
        ))
        .await
        .expect("count query")
        .expect("count row")
        .try_get("", "n")
        .expect("count value")
}

async fn listed_workspaces(server: &TestServer, secret: &str) -> String {
    let (status, body) = get(server, secret, "/workspaces").await;
    assert_eq!(status, 200, "list workspaces: {body}");
    body
}

async fn create_saved_search(server: &TestServer, secret: &str, ws: &str) -> u16 {
    post(
        secret,
        api_url(
            server.base_url(),
            "acta",
            &format!("/workspaces/{ws}/saved-searches"),
        ),
        json!({ "name": "planted", "query": "Secret" }),
    )
    .await
    .0
}

async fn assert_shut_out(server: &TestServer, db: &TestDb, secret: &str, ws: &str) {
    let saved_before = count(db, "acta.saved_searches").await;
    let mut wrong = Vec::new();
    for path in ENTRY_GATED_READS {
        let (status, _) = get(server, secret, &format!("/workspaces/{ws}{path}")).await;
        if status != 404 {
            wrong.push(format!("GET {path:?}: {status}"));
        }
    }
    let status = create_saved_search(server, secret, ws).await;
    if status != 404 {
        wrong.push(format!("POST saved search: {status}"));
    }
    if listed_workspaces(server, secret).await.contains(ws) {
        wrong.push("GET /workspaces lists it".to_string());
    }
    assert!(wrong.is_empty(), "key is not shut out: {wrong:?}");
    assert_eq!(count(db, "acta.saved_searches").await, saved_before);
}

async fn assert_admitted(server: &TestServer, secret: &str, ws: &str) {
    for path in ENTRY_GATED_READS {
        let (status, body) = get(server, secret, &format!("/workspaces/{ws}{path}")).await;
        assert_eq!(status, 200, "GET {path:?}: {body}");
    }
    assert_eq!(create_saved_search(server, secret, ws).await, 201);
}

// --- S1, S3 -----------------------------------------------------------------

async fn outsider_with_a_seeded_grant_is_shut_out(global: bool) {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let victim = seed_victim(&server, &db).await;
    let (outsider, _, _) = login_user_with_workspace(&server, &db, "outsider").await;

    let (key, secret) = secret_of(create_personal_key(&server, &outsider, None).await);
    if global {
        set_global(&db, key).await;
    }
    seed_key_grant(&db, &victim.ws, key).await;

    assert_shut_out(&server, &db, &secret, &victim.ws.slug).await;

    db.teardown().await;
}

async fn set_global(db: &TestDb, key: ApiKeyId) {
    db.conn()
        .execute_unprepared(&format!(
            "UPDATE custos.api_keys SET is_global = true WHERE id = '{}'",
            key.0
        ))
        .await
        .expect("set global");
}

#[tokio::test]
async fn a_granted_key_of_an_outsider_reads_and_writes_nothing() {
    outsider_with_a_seeded_grant_is_shut_out(false).await;
}

#[tokio::test]
async fn a_granted_global_key_of_an_outsider_reads_and_writes_nothing() {
    outsider_with_a_seeded_grant_is_shut_out(true).await;
}

#[tokio::test]
async fn a_key_stops_working_when_its_creator_is_removed_from_the_workspace() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let victim = seed_victim(&server, &db).await;
    let (creator, _, user) = login_user_with_workspace(&server, &db, "leaver").await;
    add_member(&db, &victim.ws, user.id).await;

    let (_, secret) =
        secret_of(create_personal_key(&server, &creator, Some(&victim.ws.slug)).await);
    assert_admitted(&server, &secret, &victim.ws.slug).await;
    let (_, tasks) = get(
        &server,
        &secret,
        &format!("/workspaces/{}/tasks", victim.ws.slug),
    )
    .await;
    assert!(
        tasks.contains("Secret Task"),
        "seed must be visible: {tasks}"
    );

    victim
        .owner
        .acta()
        .remove_member(&victim.ws.slug, user.id.0)
        .await
        .expect("remove member");

    assert_shut_out(&server, &db, &secret, &victim.ws.slug).await;

    db.teardown().await;
}

// --- S2 ---------------------------------------------------------------------

async fn unreachable_initial_grant_leaves_nothing(agent: bool) {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let victim = seed_victim(&server, &db).await;
    let (outsider, _, _) = login_user_with_workspace(&server, &db, "outsider").await;
    let keys = count(&db, "custos.api_keys").await;
    let grants = count(&db, "custos.permission_grants").await;

    let mut bodies = Vec::new();
    for slug in [victim.ws.slug.as_str(), "no-such-workspace"] {
        let (status, mut body) = if agent {
            create_agent_key(&server, &outsider, Some(slug)).await
        } else {
            create_personal_key(&server, &outsider, Some(slug)).await
        };
        assert_eq!(status, 404, "{slug}: {body}");
        body.as_object_mut()
            .expect("problem object")
            .remove("request_id");
        bodies.push(body);
        assert_eq!(count(&db, "custos.api_keys").await, keys, "{slug}: key row");
        assert_eq!(
            count(&db, "custos.permission_grants").await,
            grants,
            "{slug}: grant row"
        );
    }
    assert_eq!(bodies[0], bodies[1]);

    db.teardown().await;
}

#[tokio::test]
async fn a_personal_key_is_not_created_for_an_unreachable_workspace() {
    unreachable_initial_grant_leaves_nothing(false).await;
}

#[tokio::test]
async fn an_agent_key_is_not_created_for_an_unreachable_workspace() {
    unreachable_initial_grant_leaves_nothing(true).await;
}

// --- S4 ---------------------------------------------------------------------

async fn add_member(db: &TestDb, ws: &Workspace, user: UserId) {
    add_member_role(db, ws, user, MemberRole::Member).await;
}

async fn add_member_role(db: &TestDb, ws: &Workspace, user: UserId, role: MemberRole) {
    let ctx = WorkspaceCtx::new(
        ws.id,
        Actor::User(atlas_acta::actor::UserAttributionId(user.0)),
    );
    db.membership_repo()
        .add(&ctx, user, role)
        .await
        .expect("add member");
}

/// Puts the user in a group holding a grant on the project. The API only admits
/// workspace members into a group.
async fn add_to_granted_group(victim: &Victim, user: UserId) {
    let group = victim
        .owner
        .custos()
        .create_group(
            &victim.ws.slug,
            CreateGroupRequest {
                name: "readers".to_string(),
            },
        )
        .await
        .expect("create group");
    victim
        .owner
        .custos()
        .create_project_grant(
            &victim.ws.slug,
            "secret-project",
            atlas_api::dtos::CreateGrantRequest {
                principal: atlas_api::dtos::GrantPrincipal {
                    r#type: "group".to_string(),
                    id: group.id,
                },
                role: "viewer".to_string(),
            },
        )
        .await
        .expect("grant group");
    victim
        .owner
        .custos()
        .add_group_member(
            &victim.ws.slug,
            group.id,
            AddGroupMemberRequest { user_id: user.0 },
        )
        .await
        .expect("add group member");
}

#[tokio::test]
async fn a_removed_member_still_in_a_granted_group_keeps_no_key_access() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let victim = seed_victim(&server, &db).await;
    let (creator, _, user) = login_user_with_workspace(&server, &db, "leaver").await;
    add_member(&db, &victim.ws, user.id).await;
    add_to_granted_group(&victim, user.id).await;

    let slug = victim.ws.slug.as_str();
    let (_, personal) = secret_of(create_personal_key(&server, &creator, Some(slug)).await);
    let (global_id, global) = secret_of(create_personal_key(&server, &creator, None).await);
    set_global(&db, global_id).await;
    assert_admitted(&server, &personal, slug).await;

    victim
        .owner
        .acta()
        .remove_member(slug, user.id.0)
        .await
        .expect("remove member");

    assert_shut_out(&server, &db, &personal, slug).await;
    assert_shut_out(&server, &db, &global, slug).await;
    assert_eq!(
        create_personal_key(&server, &creator, Some(slug)).await.0,
        404
    );

    db.teardown().await;
}

async fn legitimate_member_keys_keep_working(in_group: bool) {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let victim = seed_victim(&server, &db).await;
    let (creator, _, user) = login_user_with_workspace(&server, &db, "creator").await;
    add_member(&db, &victim.ws, user.id).await;
    if in_group {
        add_to_granted_group(&victim, user.id).await;
    }

    let slug = victim.ws.slug.as_str();
    let (_, personal) = secret_of(create_personal_key(&server, &creator, Some(slug)).await);
    let (_, agent) = secret_of(create_agent_key(&server, &creator, Some(slug)).await);
    let (global_id, global) = secret_of(create_personal_key(&server, &creator, None).await);
    set_global(&db, global_id).await;

    for secret in [&personal, &agent, &global] {
        assert_admitted(&server, secret, slug).await;
        assert!(listed_workspaces(&server, secret).await.contains(slug));
        let (status, body) = get(
            &server,
            secret,
            &format!("/workspaces/{slug}/projects/secret-project"),
        )
        .await;
        assert_eq!(status, 200, "read granted project: {body}");
    }

    db.teardown().await;
}

#[tokio::test]
async fn keys_of_a_member_keep_working() {
    legitimate_member_keys_keep_working(false).await;
}

#[tokio::test]
async fn keys_of_a_member_with_a_group_grant_keep_working() {
    legitimate_member_keys_keep_working(true).await;
}

#[tokio::test]
async fn a_grant_only_creators_key_reaches_exactly_the_gates_the_creator_does() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let victim = seed_victim(&server, &db).await;
    let (creator, _, user) = login_user_with_workspace(&server, &db, "guest").await;
    seed_grant(&db, &victim.ws, Some(user.id), None).await;

    let slug = victim.ws.slug.as_str();
    let (_, secret) = secret_of(create_personal_key(&server, &creator, Some(slug)).await);
    let session = creator.token().expect("session token").to_string();

    for path in [
        "",
        "/members",
        "/projects",
        "/tasks",
        "/projects/secret-project",
    ] {
        let expected = if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On
        {
            200
        } else {
            404
        };
        for token in [&session, &secret] {
            let (status, body) = get(&server, token, &format!("/workspaces/{slug}{path}")).await;
            assert_eq!(status, expected, "GET {path:?}: {body}");
        }
    }
    for token in [&session, &secret] {
        let (status, body) = get(
            &server,
            token,
            &format!("/workspaces/{slug}/search?q=Secret"),
        )
        .await;
        assert_eq!(status, 200, "search: {body}");
        assert!(body.contains("Secret Task"), "search: {body}");
    }
    assert!(!listed_workspaces(&server, &secret).await.contains(slug));
    assert!(!listed_workspaces(&server, &session).await.contains(slug));

    db.teardown().await;
}

#[tokio::test]
async fn keys_of_a_system_admin_keep_working() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let victim = seed_victim(&server, &db).await;
    let (admin, _) = support::login_system_admin(&server, &db).await;

    let (_, secret) = secret_of(create_personal_key(&server, &admin, Some(&victim.ws.slug)).await);
    if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On {
        for path in ENTRY_GATED_READS {
            let (status, body) = get(
                &server,
                &secret,
                &format!("/workspaces/{}{path}", victim.ws.slug),
            )
            .await;
            assert_eq!(status, 404, "GET {path:?}: {body}");
        }
    } else {
        assert_admitted(&server, &secret, &victim.ws.slug).await;
    }

    db.teardown().await;
}

#[tokio::test]
async fn agent_keys_of_the_root_user_keep_working() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let victim = seed_victim(&server, &db).await;
    let root = support::login_root_user(&server, &db).await;

    let (_, secret) = secret_of(create_agent_key(&server, &root, Some(&victim.ws.slug)).await);
    assert_admitted(&server, &secret, &victim.ws.slug).await;

    db.teardown().await;
}

// --- S6: rows, not only gates -------------------------------------------------

/// A plain member who cannot see a private project must not find its contents
/// by searching through a key they minted with a workspace-wide grant.
#[tokio::test]
async fn search_through_a_key_shows_no_more_than_its_creator_sees() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let victim = seed_victim(&server, &db).await;
    victim
        .owner
        .acta()
        .update_project(
            &victim.ws.slug,
            "secret-project",
            atlas_api::dtos::UpdateProjectRequest {
                visibility: Some("private".to_string()),
                visibility_role: None,
                ..Default::default()
            },
        )
        .await
        .expect("make the project private");
    let (member, _, user) = login_user_with_workspace(&server, &db, "member").await;
    add_member(&db, &victim.ws, user.id).await;

    let slug = victim.ws.slug.as_str();
    let (_, secret) = secret_of(create_personal_key(&server, &member, Some(slug)).await);
    let session = member.token().expect("session token").to_string();

    let search = format!("/workspaces/{slug}/search?q=Secret");
    let (status, as_user) = get(&server, &session, &search).await;
    assert_eq!(status, 200, "{as_user}");
    assert!(!as_user.contains("Secret Task"), "user: {as_user}");

    let (status, as_key) = get(&server, &secret, &search).await;
    assert_eq!(status, 200, "{as_key}");
    assert!(!as_key.contains("Secret Task"), "key: {as_key}");

    db.teardown().await;
}

// --- S6: every principal-filtered list --------------------------------------

/// The same four kinds of content in a workspace-visible and a private project.
struct Split {
    victim: Victim,
    secret_project: atlas_acta::ids::ProjectId,
    secret_document: atlas_acta::ids::DocumentId,
    open: Seeded,
    secret: Seeded,
}

struct Seeded {
    project: atlas_acta::ids::ProjectId,
    project_slug: String,
    folder: uuid::Uuid,
    board: uuid::Uuid,
    document: atlas_acta::ids::DocumentId,
    document_slug: String,
    task: uuid::Uuid,
    task_readable: String,
    document_attachment: uuid::Uuid,
    task_attachment: uuid::Uuid,
}

async fn seed_half(owner: &AtlasClient, ws: &str, label: &str, visibility: &str) -> Seeded {
    let slug = format!("{}-project", label.to_lowercase());
    let project = owner
        .acta()
        .create_project(
            ws,
            CreateProjectRequest {
                name: format!("{label} Project"),
                slug: slug.clone(),
                task_prefix: label[..4].to_uppercase(),
                visibility: Some(visibility.to_string()),
                visibility_role: (visibility == "workspace").then(|| "viewer".to_string()),
            },
        )
        .await
        .expect("create project");
    let folder = owner
        .acta()
        .create_folder(
            ws,
            &slug,
            CreateFolderRequest {
                name: format!("{label} Folder"),
                parent_folder_id: None,
            },
        )
        .await
        .expect("create folder");
    let board = owner
        .acta()
        .create_board(
            ws,
            &slug,
            CreateBoardRequest {
                folder_id: None,
                name: format!("{label} Board"),
            },
        )
        .await
        .expect("create board");
    let column = owner
        .acta()
        .create_column(
            ws,
            board.id,
            CreateColumnRequest {
                name: "Todo".to_string(),
                before: None,
                after: None,
                color: None,
            },
        )
        .await
        .expect("create column");
    let task = owner
        .acta()
        .create_task(
            ws,
            board.id,
            CreateTaskRequest {
                references: vec![],
                column_id: column.id,
                title: format!("{label} needle task"),
                description: None,
                properties: None,
                before: None,
                after: None,
            },
        )
        .await
        .expect("create task");
    let document = owner
        .acta()
        .create_document(
            ws,
            &slug,
            CreateDocumentRequest {
                title: format!("{label} needle doc"),
                folder_id: Some(folder.id),
                content: Some("needle".to_string()),
            },
        )
        .await
        .expect("create document");
    let task_attachment = owner
        .acta()
        .upload_task_attachment(
            ws,
            &task.readable_id,
            &format!("{label}-task.txt"),
            "text/plain",
            b"task".to_vec(),
        )
        .await
        .expect("upload task attachment");
    let document_attachment = owner
        .acta()
        .upload_attachment(
            ws,
            document.slug.as_deref().expect("slug"),
            &format!("{label}-doc.txt"),
            "text/plain",
            b"doc".to_vec(),
        )
        .await
        .expect("upload document attachment");

    Seeded {
        project: atlas_acta::ids::ProjectId(project.id),
        project_slug: slug,
        folder: folder.id,
        board: board.id,
        document: atlas_acta::ids::DocumentId(document.id),
        document_slug: document.slug.expect("document slug"),
        task: task.id,
        task_readable: task.readable_id,
        document_attachment: document_attachment.id,
        task_attachment: task_attachment.id,
    }
}

fn embeddings() -> Arc<DeterministicEmbeddingProvider> {
    Arc::new(DeterministicEmbeddingProvider::new("atlas-test-embedding", 1536).expect("provider"))
}

async fn seed_split(server: &TestServer, db: &TestDb) -> Split {
    let (owner, ws, _) = login_user_with_workspace(server, db, "victim").await;
    // Lists page by id, ascending or descending, so each half is first in one of them.
    let secret = seed_half(&owner, &ws.slug, "Secret", "private").await;
    let open = seed_half(&owner, &ws.slug, "Open", "workspace").await;

    let chunks: Vec<SemanticIndexChunk> = [("Secret", &secret), ("Open", &open)]
        .into_iter()
        .flat_map(|(label, half)| {
            [
                (ResourceKind::Document, half.document.0),
                (ResourceKind::Task, half.task),
            ]
            .map(|(kind, resource_id)| SemanticIndexChunk {
                workspace_id: ws.id,
                kind,
                resource_id,
                source: SemanticSearchSource::Content,
                chunk_ordinal: 0,
                content_hash: format!("{label} {resource_id}"),
                text: "needle".to_string(),
                excerpt: "needle".to_string(),
            })
        })
        .collect();
    PgSemanticIndexWriter::new(db.conn().clone(), embeddings())
        .index_chunks(&chunks)
        .await
        .expect("index chunks");

    Split {
        victim: Victim { owner, ws },
        secret_project: secret.project,
        secret_document: secret.document,
        open,
        secret,
    }
}

/// The principal-filtered lists: path, and the field naming each row.
const LISTS: [(&str, &str); 6] = [
    ("/search?q=needle", "title"),
    ("/search?q=needle&mode=hybrid", "title"),
    ("/semantic-search?q=needle", "title"),
    ("/attachments", "file_name"),
    ("/projects", "slug"),
    ("/activity", "task_readable_id"),
];

/// Every V1 list and search whose rows are filtered by the caller's grants.
const ALL_LISTS: [(&str, &str); 14] = [
    ("/search?q=needle", "title"),
    ("/search?q=needle&mode=hybrid", "title"),
    ("/search?q=needle&mode=semantic", "title"),
    ("/semantic-search?q=needle", "title"),
    ("/attachments", "file_name"),
    ("/projects", "slug"),
    ("/activity", "task_readable_id"),
    ("/tasks", "readable_id"),
    ("/projects/open-project/documents", "title"),
    ("/projects/secret-project/documents", "title"),
    ("/projects/open-project/folders", "name"),
    ("/projects/secret-project/folders", "name"),
    ("/projects/open-project/boards", "name"),
    ("/projects/secret-project/boards", "name"),
];

const MEMBER_HALVES: [&str; 14] = [
    "O", "O", "O", "O", "O", "O", "O", "O", "O", "404", "O", "404", "O", "404",
];
const ALL_HALVES: [&str; 14] = [
    "OS", "OS", "OS", "OS", "OS", "OS", "OS", "OS", "O", "S", "O", "S", "O", "S",
];
const GUEST_HALVES: [&str; 14] = [
    "S", "S", "S", "S", "S", "404", "404", "404", "404", "404", "404", "404", "404", "404",
];

type Reach = BTreeMap<String, BTreeSet<String>>;

/// Walks a list one row per page; a short page means filtering ran after LIMIT.
async fn walk(server: &TestServer, token: &str, path: &str, field: &str) -> BTreeSet<String> {
    let mut rows = BTreeSet::new();
    let mut cursor = String::new();
    for _ in 0..50 {
        let separator = if path.contains('?') { '&' } else { '?' };
        let (status, body) = get(server, token, &format!("{path}{separator}limit=1{cursor}")).await;
        if status == 404 {
            return BTreeSet::from(["404".to_string()]);
        }
        assert_eq!(status, 200, "{path}: {body}");
        let page: Value = serde_json::from_str(&body).expect("json page");
        let items = page["items"].as_array().expect("items");
        assert!(items.len() <= 1, "{path}: {body}");
        rows.extend(
            items
                .iter()
                .map(|item| item[field].as_str().expect("row name").to_string()),
        );
        if page["has_more"] != true {
            return rows;
        }
        assert_eq!(
            items.len(),
            1,
            "short page before the end of {path}: {body}"
        );
        cursor = format!("&cursor={}", page["next_cursor"].as_str().expect("cursor"));
    }
    panic!("{path} never ended");
}

async fn reach_for(server: &TestServer, token: &str, ws: &str, lists: &[(&str, &str)]) -> Reach {
    let mut reach = Reach::new();
    for (path, field) in lists {
        let rows = walk(server, token, &format!("/workspaces/{ws}{path}"), field).await;
        reach.insert(path.to_string(), rows);
    }
    reach
}

async fn reach(server: &TestServer, token: &str, ws: &str) -> Reach {
    reach_for(server, token, ws, &LISTS).await
}

/// Which halves each list shows, as `O`, `S`, `OS`, empty or `404`.
fn halves_for(lists: &[(&str, &str)], reach: &Reach) -> Vec<String> {
    lists
        .iter()
        .map(|(path, _)| {
            let rows = &reach[*path];
            if rows.contains("404") {
                return "404".to_string();
            }
            let shows = |prefix: &str| {
                rows.iter()
                    .any(|row| row.to_lowercase().starts_with(prefix))
            };
            let mut halves = String::new();
            if shows("open") {
                halves.push('O');
            }
            if shows("secr") {
                halves.push('S');
            }
            halves
        })
        .collect()
}

fn halves(reach: &Reach) -> Vec<String> {
    halves_for(&LISTS, reach)
}

/// The session and a key holding a workspace grant must see the same rows.
async fn assert_key_matches_creator(
    server: &TestServer,
    creator: &AtlasClient,
    ws: &str,
    expected: [&str; 6],
) {
    // Root may only create agent keys.
    let (_, secret) = secret_of(create_agent_key(server, creator, Some(ws)).await);
    let as_user = reach(server, creator.token().expect("session"), ws).await;
    let as_key = reach(server, &secret, ws).await;
    assert_eq!(halves(&as_user), expected, "user: {as_user:?}");
    assert_eq!(as_key, as_user);
}

#[tokio::test]
async fn a_plain_members_key_lists_only_what_the_member_sees() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let split = seed_split(&server, &db).await;
    let (member, _, user) = login_user_with_workspace(&server, &db, "member").await;
    add_member(&db, &split.victim.ws, user.id).await;

    assert_key_matches_creator(&server, &member, &split.victim.ws.slug, ["O"; 6]).await;

    db.teardown().await;
}

/// Search, attachments, projects and activity ignore group grants for users, so
/// they must for the user's keys too.
#[tokio::test]
async fn a_group_grant_gives_a_key_exactly_what_it_gives_the_member() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let split = seed_split(&server, &db).await;
    let (member, _, user) = login_user_with_workspace(&server, &db, "member").await;
    add_member(&db, &split.victim.ws, user.id).await;
    add_to_granted_group(&split.victim, user.id).await;

    assert_key_matches_creator(&server, &member, &split.victim.ws.slug, ["O"; 6]).await;

    db.teardown().await;
}

async fn guest_key_sees_only_the_granted_rows(
    resource: impl FnOnce(&Split) -> ResourceRef,
    expected: [&str; 6],
) {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let split = seed_split(&server, &db).await;
    let (guest, _, user) = login_user_with_workspace(&server, &db, "guest").await;
    seed_grant_on(&db, &split.victim.ws, resource(&split), Some(user.id), None).await;

    let expected = if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On {
        ["404"; 6]
    } else {
        expected
    };
    assert_key_matches_creator(&server, &guest, &split.victim.ws.slug, expected).await;

    db.teardown().await;
}

#[tokio::test]
async fn a_project_guests_key_lists_only_the_granted_project() {
    guest_key_sees_only_the_granted_rows(
        |split| ResourceRef::Project(split.secret_project),
        ["S", "S", "S", "S", "404", "404"],
    )
    .await;
}

#[tokio::test]
async fn a_document_guests_key_lists_only_the_granted_document() {
    guest_key_sees_only_the_granted_rows(
        |split| ResourceRef::Document(split.secret_document),
        ["S", "S", "S", "S", "404", "404"],
    )
    .await;
}

#[tokio::test]
async fn privileged_creators_keys_still_see_everything() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let split = seed_split(&server, &db).await;
    let ws = &split.victim.ws;
    let (admin, _, user) = login_user_with_workspace(&server, &db, "admin").await;
    let ctx = WorkspaceCtx::new(
        ws.id,
        Actor::User(atlas_acta::actor::UserAttributionId(user.id.0)),
    );
    db.membership_repo()
        .add(&ctx, user.id, MemberRole::Admin)
        .await
        .expect("add admin");
    let (system_admin, _) = support::login_system_admin(&server, &db).await;
    let root = support::login_root_user(&server, &db).await;

    for creator in [&split.victim.owner, &admin, &root] {
        assert_key_matches_creator(&server, creator, &ws.slug, ["OS"; 6]).await;
    }
    let system_admin_expected: [&str; 6] =
        if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On {
            ["404"; 6]
        } else {
            ["OS"; 6]
        };
    assert_key_matches_creator(&server, &system_admin, &ws.slug, system_admin_expected).await;

    db.teardown().await;
}

/// The creator's reach never adds to what the key's own grants cover.
#[tokio::test]
async fn an_owners_key_stays_within_its_own_grant() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let split = seed_split(&server, &db).await;
    let ws = &split.victim.ws;
    let (key, secret) = secret_of(create_personal_key(&server, &split.victim.owner, None).await);
    let resource = ResourceRef::Project(split.secret_project);
    seed_grant_on(&db, ws, resource, None, Some(key)).await;

    let as_key = reach(&server, &secret, &ws.slug).await;
    assert_eq!(halves(&as_key), ["S"; 6], "{as_key:?}");

    db.teardown().await;
}

fn expected_halves(expected: &[&str; 14]) -> Vec<String> {
    expected.iter().map(|half| half.to_string()).collect()
}

async fn assert_full_access_matches_creator(
    server: &TestServer,
    db: &TestDb,
    creator: &AtlasClient,
    ws: &str,
    root: bool,
    expected: &[&str; 14],
) {
    let (_, secret) = full_access_key(server, db, creator, root).await;
    let as_key = reach_for(server, &secret, ws, &ALL_LISTS).await;
    assert_eq!(
        halves_for(&ALL_LISTS, &as_key),
        expected_halves(expected),
        "key: {as_key:?}"
    );
    let as_creator = reach_for(
        server,
        creator.token().expect("session token"),
        ws,
        &ALL_LISTS,
    )
    .await;
    assert_eq!(
        halves_for(&ALL_LISTS, &as_creator),
        expected_halves(expected),
        "creator: {as_creator:?}"
    );
    assert_eq!(as_key, as_creator);
}

/// Every resource the key may open one by one returns 200, and every resource
/// outside the expected half returns 404.
async fn assert_opens(server: &TestServer, token: &str, split: &Split, open: bool, secret: bool) {
    let ws = &split.victim.ws.slug;
    let cases = [
        (
            format!("/workspaces/{ws}/projects/{}", split.open.project_slug),
            open,
        ),
        (
            format!("/workspaces/{ws}/projects/{}", split.secret.project_slug),
            secret,
        ),
        (
            format!("/workspaces/{ws}/documents/{}", split.open.document_slug),
            open,
        ),
        (
            format!("/workspaces/{ws}/documents/{}", split.secret.document_slug),
            secret,
        ),
        (
            format!("/workspaces/{ws}/tasks/{}", split.open.task_readable),
            open,
        ),
        (
            format!("/workspaces/{ws}/tasks/{}", split.secret.task_readable),
            secret,
        ),
        (
            format!("/workspaces/{ws}/folders/{}", split.open.folder),
            open,
        ),
        (
            format!("/workspaces/{ws}/folders/{}", split.secret.folder),
            secret,
        ),
        (
            format!("/workspaces/{ws}/boards/{}", split.open.board),
            open,
        ),
        (
            format!("/workspaces/{ws}/boards/{}", split.secret.board),
            secret,
        ),
        (
            format!(
                "/workspaces/{ws}/attachments/{}",
                split.open.document_attachment
            ),
            open,
        ),
        (
            format!(
                "/workspaces/{ws}/attachments/{}",
                split.secret.document_attachment
            ),
            secret,
        ),
        (
            format!(
                "/workspaces/{ws}/attachments/{}",
                split.open.task_attachment
            ),
            open,
        ),
        (
            format!(
                "/workspaces/{ws}/attachments/{}",
                split.secret.task_attachment
            ),
            secret,
        ),
    ];

    for (path, should_open) in cases {
        let (status, body) = get(server, token, &path).await;
        if should_open {
            assert_eq!(status, 200, "GET {path}: {body}");
        } else {
            assert_eq!(status, 404, "GET {path}: {body}");
        }
    }
}

#[tokio::test]
async fn full_access_keys_of_workspace_members_list_and_open_exactly_their_reach() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let split = seed_split(&server, &db).await;
    let ws = split.victim.ws.slug.clone();

    let (member, _, member_user) = support::login_user_with_workspace(&server, &db, "member").await;
    add_member(&db, &split.victim.ws, member_user.id).await;
    let (admin, _, admin_user) = support::login_user_with_workspace(&server, &db, "admin").await;
    add_member_role(&db, &split.victim.ws, admin_user.id, MemberRole::Admin).await;
    let (system_admin, _) = support::login_system_admin(&server, &db).await;
    let root = support::login_root_user(&server, &db).await;

    let (_, member_secret) = full_access_key(&server, &db, &member, false).await;
    assert_opens(&server, &member_secret, &split, true, false).await;
    let (_, admin_secret) = full_access_key(&server, &db, &admin, false).await;
    assert_opens(&server, &admin_secret, &split, true, true).await;
    let (_, root_secret) = full_access_key(&server, &db, &root, true).await;
    assert_opens(&server, &root_secret, &split, true, true).await;

    // L3 (accepted): under enforcement a system admin has no implicit Acta
    // access, so their key lists nothing the way they do.
    let system_admin_halves: [&str; 14] =
        if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On {
            ["404"; 14]
        } else {
            ALL_HALVES
        };
    for (creator, root_creator, expected) in [
        (&member, false, &MEMBER_HALVES),
        (&split.victim.owner, false, &ALL_HALVES),
        (&admin, false, &ALL_HALVES),
        (&system_admin, false, &system_admin_halves),
        (&root, true, &ALL_HALVES),
    ] {
        assert_full_access_matches_creator(&server, &db, creator, &ws, root_creator, expected)
            .await;
    }

    db.teardown().await;
}

#[tokio::test]
async fn full_access_keys_of_guests_list_exactly_what_the_guest_can_search() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let split = seed_split(&server, &db).await;
    let ws = split.victim.ws.slug.clone();

    let (doc_guest, doc_user) = support::login_user(&server, &db, "doc-guest").await;
    seed_grant_on(
        &db,
        &split.victim.ws,
        ResourceRef::Document(split.secret_document),
        Some(doc_user.id),
        None,
    )
    .await;
    // L7 (accepted): the guests hold only V1 grants, so under enforcement
    // they and their keys list nothing.
    let guest_halves: [&str; 14] =
        if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On {
            ["404"; 14]
        } else {
            GUEST_HALVES
        };
    assert_full_access_matches_creator(&server, &db, &doc_guest, &ws, false, &guest_halves).await;
    let (project_guest, project_user) = support::login_user(&server, &db, "project-guest").await;
    seed_grant_on(
        &db,
        &split.victim.ws,
        ResourceRef::Project(split.secret_project),
        Some(project_user.id),
        None,
    )
    .await;
    // Q9 (accepted): under enforcement the guest's seeded grant is also a V2
    // grant, and a grant inside the workspace is usable through the
    // project-scoped lists without workspace membership.
    let project_guest_halves: [&str; 14] =
        if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On {
            [
                "404", "404", "404", "404", "404", "404", "404", "404", "404", "S", "404", "S",
                "404", "S",
            ]
        } else {
            GUEST_HALVES
        };
    assert_full_access_matches_creator(
        &server,
        &db,
        &project_guest,
        &ws,
        false,
        &project_guest_halves,
    )
    .await;

    db.teardown().await;
}

#[tokio::test]
async fn full_access_keys_of_disabled_and_removed_creators_get_nothing() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let split = seed_split(&server, &db).await;
    let ws = split.victim.ws.slug.clone();

    let (disabled, _, disabled_user) =
        support::login_user_with_workspace(&server, &db, "disabled").await;
    add_member(&db, &split.victim.ws, disabled_user.id).await;
    let (_, disabled_secret) = full_access_key(&server, &db, &disabled, false).await;
    db.conn()
        .execute_unprepared(&format!(
            "UPDATE custos.users SET disabled_at = now() WHERE id = '{}'",
            disabled_user.id.0
        ))
        .await
        .expect("disable creator");

    let (removed, _, removed_user) =
        support::login_user_with_workspace(&server, &db, "removed").await;
    add_member(&db, &split.victim.ws, removed_user.id).await;
    let (_, removed_secret) = full_access_key(&server, &db, &removed, false).await;
    split
        .victim
        .owner
        .acta()
        .remove_member(&ws, removed_user.id.0)
        .await
        .expect("remove member");

    for (path, _) in ALL_LISTS {
        let (status, body) = get(
            &server,
            &disabled_secret,
            &format!("/workspaces/{ws}{path}"),
        )
        .await;
        assert_eq!(
            status, 401,
            "disabled creator must get nothing on {path}: {body}"
        );
    }
    let (status, _) = get(&server, &disabled_secret, "/workspaces").await;
    assert_eq!(status, 401, "disabled creator must list no workspaces");

    let reach = reach_for(&server, &removed_secret, &ws, &ALL_LISTS).await;
    for (path, _) in ALL_LISTS {
        assert_eq!(
            reach[path],
            BTreeSet::from(["404".to_string()]),
            "{path} must be closed: {reach:?}"
        );
    }
    assert!(
        !listed_workspaces(&server, &removed_secret)
            .await
            .contains(&ws)
    );

    db.teardown().await;
}

#[tokio::test]
async fn full_access_key_stays_within_its_scopes_and_toggles_off_next_request() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let split = seed_split(&server, &db).await;
    let ws = split.victim.ws.slug.clone();

    let (key_id, secret) =
        create_personal_key_scoped(&server, &split.victim.owner, &["tasks:read"]).await;
    set_global(&db, key_id).await;

    for path in [
        "/search?q=needle",
        "/search?q=needle&mode=hybrid",
        "/search?q=needle&mode=semantic",
        "/semantic-search?q=needle",
    ] {
        let (status, body) = get(&server, &secret, &format!("/workspaces/{ws}{path}")).await;
        assert_eq!(status, 200, "{path}: {body}");
        let page: Value = serde_json::from_str(&body).expect("json page");
        let items = page["items"].as_array().expect("items");
        assert!(!items.is_empty(), "{path}: {body}");
        assert!(
            items.iter().all(|item| item["title"]
                .as_str()
                .expect("title")
                .to_lowercase()
                .contains("task")),
            "docs leaked without docs:read on {path}: {body}"
        );
    }

    let (status, body) = get(&server, &secret, &format!("/workspaces/{ws}/attachments")).await;
    assert_eq!(status, 200, "/attachments: {body}");
    let page: Value = serde_json::from_str(&body).expect("attachments page");
    let items = page["items"].as_array().expect("items");
    assert!(!items.is_empty(), "attachments: {body}");
    assert!(
        items.iter().all(|item| item["file_name"]
            .as_str()
            .expect("file_name")
            .ends_with("-task.txt")),
        "document attachments leaked without docs:read: {body}"
    );

    let (status, _) = get(
        &server,
        &secret,
        &format!("/workspaces/{ws}/projects/open-project/documents"),
    )
    .await;
    // L3 (accepted): under enforcement a scoped key without the route's
    // action answers not-found, not V1's forbidden.
    let denied = if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On {
        404
    } else {
        403
    };
    assert_eq!(status, denied, "document list requires docs:read");

    split
        .victim
        .owner
        .custos()
        .set_personal_api_key_global(key_id.0, false)
        .await
        .expect("owner turns full access off");
    let (status, body) = get(
        &server,
        &secret,
        &format!("/workspaces/{ws}/search?q=needle"),
    )
    .await;
    if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On {
        // Accepted divergence: a personal key's V2 gate follows its creator,
        // so the request is still admitted, but with full access off no row
        // reaches the key — the revocation shows up as an empty page.
        assert_eq!(
            status, 200,
            "full access off must apply next request: {body}"
        );
        let page: Value = serde_json::from_str(&body).expect("json page");
        assert!(
            page["items"].as_array().is_some_and(Vec::is_empty),
            "full access off must apply next request: {body}"
        );
    } else {
        assert_eq!(
            status, 404,
            "full access off must apply next request: {body}"
        );
    }

    db.teardown().await;
}

/// A disabled creator cannot authenticate a key, so this asserts the queries.
#[tokio::test]
async fn the_queries_give_a_disabled_creators_key_no_rows() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let split = seed_split(&server, &db).await;
    let ws = &split.victim.ws;
    let (member, _, user) = login_user_with_workspace(&server, &db, "member").await;
    add_member(&db, ws, user.id).await;
    let (key, _) = secret_of(create_personal_key(&server, &member, Some(&ws.slug)).await);
    let principal = Principal::ApiKey(key);
    let ctx = WorkspaceCtx::new(
        ws.id,
        Actor::ApiKey(atlas_acta::actor::ApiKeyAttributionId(key.0)),
    );
    let counts = async || {
        let search = PgSearchRepo::new(db.conn().clone())
            .search(
                &ctx,
                &principal,
                &parse_query("needle"),
                50,
                None,
                false,
                true,
                true,
            )
            .await
            .expect("search");
        let semantic = PgSemanticSearchRepo::new(db.conn().clone(), embeddings())
            .search(&SemanticSearchQuery::new(
                ws.id,
                principal.clone(),
                "needle".to_string(),
                SemanticSearchTypeFilter {
                    documents: true,
                    tasks: true,
                },
                50,
                None,
                false,
                true,
                true,
            ))
            .await
            .expect("semantic search");
        let attachments = PgWorkspaceAttachmentRepo::new(db.conn().clone())
            .list(
                &ctx,
                &principal,
                &WorkspaceAttachmentQuery {
                    file_name: None,
                    owner_kind: None,
                    content_type_prefix: None,
                    after: None,
                    limit: 50,
                },
                false,
            )
            .await
            .expect("attachments");
        let projects = PgProjectRepo {
            conn: db.conn().clone(),
        }
        .list_visible(&ctx, &principal, None, 50)
        .await
        .expect("projects");
        [
            search.len(),
            semantic.len(),
            attachments.len(),
            projects.len(),
        ]
    };
    assert_eq!(counts().await, [2, 2, 2, 1]);

    db.conn()
        .execute_unprepared(&format!(
            "UPDATE custos.users SET disabled_at = now() WHERE id = '{}'",
            user.id.0
        ))
        .await
        .expect("disable creator");

    assert_eq!(counts().await, [0; 4]);

    db.teardown().await;
}

/// S2: a bad role is refused before the key exists, whatever the workspace.
#[tokio::test]
async fn an_invalid_initial_grant_role_leaves_no_key() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let (user, own, _) = login_user_with_workspace(&server, &db, "creator").await;
    let keys = count(&db, "custos.api_keys").await;

    for role in ["admin", "bogus", ""] {
        for slug in [own.slug.as_str(), "no-such-workspace"] {
            let (status, body) = post(
                user.token().expect("session token"),
                api_url(server.base_url(), "custos", "/personal-api-keys"),
                json!({
                    "name": "k",
                    "scopes": SCOPES,
                    "initial_grant": { "workspace": slug, "role": role },
                }),
            )
            .await;
            assert_eq!(status, 422, "{role:?} {slug}: {body}");
            assert_eq!(count(&db, "custos.api_keys").await, keys);
        }
    }

    db.teardown().await;
}

/// S6: a grant on a project the creator cannot see yields no rows.
#[tokio::test]
async fn a_key_granted_a_project_its_creator_cannot_see_lists_nothing() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = TestServer::spawn(&db).await;
    let split = seed_split(&server, &db).await;
    let ws = &split.victim.ws;
    let (member, _, user) = login_user_with_workspace(&server, &db, "member").await;
    add_member(&db, ws, user.id).await;
    let (key, secret) = secret_of(create_personal_key(&server, &member, None).await);
    let resource = ResourceRef::Project(split.secret_project);
    seed_grant_on(&db, ws, resource, None, Some(key)).await;

    assert_eq!(halves(&reach(&server, &secret, &ws.slug).await), [""; 6]);

    db.teardown().await;
}

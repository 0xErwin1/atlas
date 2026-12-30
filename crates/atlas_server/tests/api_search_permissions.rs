//! Permission integration test matrix for `GET /api/workspaces/{ws}/search`.
//!
//! Covers:
//! - API-key principal access: no-grant → 404 at route gate; ws-scope grant → sees rows;
//!   per-document grant sees only the granted doc. Guards the invariant that
//!   `membership_clause` is FALSE for ApiKey principals (grants are the only access path).
//! - Cross-tenant task isolation: a task in workspace B must never appear in searches
//!   by a workspace A principal.
//! - Cross-tenant document isolation (redundant with repo tests but proves the HTTP route).
//! - Intra-workspace: workspace owner sees documents and tasks; non-member gets 404.
//! - Workspace-scope grant does not leak cross-tenant documents to the grantee.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod support;

use atlas_acta::actor::Actor;
use atlas_acta::actor::WorkspaceCtx;
use atlas_acta::entities::boards_tasks::NewBoard;
use atlas_acta::entities::boards_tasks::NewTask;
use atlas_acta::entities::boards_tasks::PositionBetween;
use atlas_acta::entities::documents::NewDocument;
use atlas_acta::entities::identity::MemberRole;
use atlas_acta::entities::workspace_core::NewProject;
use atlas_acta::permissions::Visibility;
use atlas_acta::permissions::VisibilityRole;
use atlas_acta::ports::search::SearchRepo;
use atlas_acta::search::SearchQuery;
use atlas_acta::search::SearchSort;
use atlas_acta::search::TypeSet;
use atlas_acta_postgres::repos::boards_tasks::{BoardRepo, PgBoardRepo, PgTaskRepo, TaskRepo};
use atlas_acta_postgres::repos::documents::{DocumentRepo, PgDocumentRepo};
use atlas_acta_postgres::repos::identity::MembershipRepo;
use atlas_acta_postgres::repos::search::PgSearchRepo;
use atlas_api::dtos::search::{SearchHitDto, SearchKindDto};
use atlas_api::pagination::Page;
use atlas_core::principal::Principal;
use atlas_custos::capability::Capability;
use atlas_custos::capability::CapabilityAction;
use atlas_custos::capability::CapabilityFamily;
use atlas_custos_postgres::repos::identity::PgApiKeyRepo;
use atlas_custos_postgres::repos::permissions::PgPermissionGrantRepo;
use atlas_server::authz::ResourceRole;
use atlas_server::authz::policy::NewPermissionGrant;
use atlas_server::{
    auth::tokens::{generate_api_key, hash_token},
    persistence::repos::{
        ApiKeyRepo, NewApiKey, NewUser, PermissionGrantRepo, PgProjectRepo, ProjectRepo, UserRepo,
    },
};
use uuid::Uuid;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn search_url(base: &str, ws: &str, q: &str) -> String {
    support::path::api_url(base, "acta", &format!("/workspaces/{ws}/search?q={q}"))
}

async fn get_search_with_token(
    http: &reqwest::Client,
    token: &str,
    base: &str,
    ws: &str,
    q: &str,
) -> reqwest::Response {
    http.get(search_url(base, ws, q))
        .bearer_auth(token)
        .send()
        .await
        .expect("HTTP request")
}

async fn search_ids(
    http: &reqwest::Client,
    token: &str,
    base: &str,
    ws_slug: &str,
    q: &str,
) -> Vec<Uuid> {
    let resp = get_search_with_token(http, token, base, ws_slug, q).await;
    assert_eq!(
        resp.status().as_u16(),
        200,
        "expected 200 for search, got {:?}",
        resp.status()
    );
    let page: Page<SearchHitDto> = resp.json().await.expect("decode page");
    page.items.iter().map(|h| h.id).collect()
}

/// Seeds a workspace with an owner user and returns the workspace record and user.
async fn seed_workspace_with_member(
    db: &support::TestDb,
    username: &str,
) -> (
    atlas_acta_postgres::repos::identity::Workspace,
    atlas_server::persistence::repos::User,
) {
    support::seed_workspace(db, username).await
}

/// Grants an API key workspace-scope access.
async fn grant_ws_scope_for_key(
    db: &support::TestDb,
    ws_id: atlas_acta::ids::WorkspaceId,
    key_id: atlas_core::principal::ApiKeyId,
    grantor_id: atlas_core::principal::UserId,
) {
    support::seed_permission_grant(
        db,
        NewPermissionGrant {
            workspace_id: atlas_custos::WorkspaceScope((ws_id).0),
            user_id: None,
            api_key_id: Some(key_id),
            group_id: None,
            resource_ref: atlas_acta::permissions::resource_ref_codec::to_core(
                &atlas_acta::permissions::ResourceRef::Workspace,
                ws_id,
            ),
            role: ResourceRole::Viewer,
            created_by_user_id: Some(grantor_id),
            created_by_api_key_id: None,
        },
    )
    .await;
}

/// Grants an API key a per-document grant (document_id-scoped, all other resource ids NULL).
///
/// This is the document-level grant arm of the permission disjunction. A key with only
/// this grant must see the specific document and no other same-workspace document.
async fn grant_doc_for_key(
    db: &support::TestDb,
    ws_id: atlas_acta::ids::WorkspaceId,
    key_id: atlas_core::principal::ApiKeyId,
    doc_id: atlas_acta::ids::DocumentId,
    grantor_id: atlas_core::principal::UserId,
) {
    support::seed_permission_grant(
        db,
        NewPermissionGrant {
            workspace_id: atlas_custos::WorkspaceScope((ws_id).0),
            user_id: None,
            api_key_id: Some(key_id),
            group_id: None,
            resource_ref: atlas_acta::permissions::resource_ref_codec::to_core(
                &atlas_acta::permissions::ResourceRef::Document(doc_id),
                ws_id,
            ),
            role: ResourceRole::Viewer,
            created_by_user_id: Some(grantor_id),
            created_by_api_key_id: None,
        },
    )
    .await;
}

async fn grant_doc_for_user(
    db: &support::TestDb,
    ws_id: atlas_acta::ids::WorkspaceId,
    user_id: atlas_core::principal::UserId,
    doc_id: atlas_acta::ids::DocumentId,
    grantor_id: atlas_core::principal::UserId,
) {
    PgPermissionGrantRepo {
        conn: db.conn().clone(),
    }
    .upsert(NewPermissionGrant {
        workspace_id: atlas_custos::WorkspaceScope((ws_id).0),
        user_id: Some(user_id),
        api_key_id: None,
        group_id: None,
        resource_ref: atlas_acta::permissions::resource_ref_codec::to_core(
            &atlas_acta::permissions::ResourceRef::Document(doc_id),
            ws_id,
        ),
        role: ResourceRole::Viewer,
        created_by_user_id: Some(grantor_id),
        created_by_api_key_id: None,
    })
    .await
    .expect("grant document for user");
}

/// Creates an API key for a workspace with an explicit scope set and returns
/// (key_id, raw_token).
async fn create_api_key_with_scopes(
    db: &support::TestDb,
    ws_id: atlas_acta::ids::WorkspaceId,
    creator_id: atlas_core::principal::UserId,
    name: &str,
    scopes: Vec<Capability>,
) -> (atlas_core::principal::ApiKeyId, String) {
    let raw_token = generate_api_key();
    let token_hash = hash_token(&raw_token);

    let ctx = WorkspaceCtx::new(
        ws_id,
        Actor::User(atlas_acta::actor::UserAttributionId(creator_id.0)),
    );
    let key = PgApiKeyRepo {
        conn: db.conn().clone(),
    }
    .create(
        atlas_custos::WorkspaceScope(ctx.workspace_id.0),
        &ctx.actor,
        NewApiKey {
            name: name.to_string(),
            token_hash,
            type_: atlas_custos::entities::identity::ApiKeyType::Agent,
            expires_at: None,
            scopes,
        },
    )
    .await
    .expect("create api key");

    (key.id, raw_token)
}

/// Creates an API key for a workspace holding every capability and returns
/// (key_id, raw_token).
async fn create_api_key_for_ws(
    db: &support::TestDb,
    ws_id: atlas_acta::ids::WorkspaceId,
    creator_id: atlas_core::principal::UserId,
    name: &str,
) -> (atlas_core::principal::ApiKeyId, String) {
    create_api_key_with_scopes(db, ws_id, creator_id, name, Capability::ALL.to_vec()).await
}

fn read_scope(family: CapabilityFamily) -> Capability {
    Capability {
        family,
        action: CapabilityAction::Read,
    }
}

async fn seed_document(
    db: &support::TestDb,
    ctx: &WorkspaceCtx,
    title: &str,
    content: &str,
) -> atlas_acta::ids::DocumentId {
    let repo = PgDocumentRepo::new(db.conn().clone(), 50);
    let doc = repo
        .create(
            ctx,
            NewDocument {
                title: title.to_string(),
                slug: None,
                content: content.to_string(),
                folder_id: None,
                project_id: None,
                frontmatter: None,
            },
        )
        .await
        .expect("seed document");
    doc.id
}

async fn seed_task_with_board(
    db: &support::TestDb,
    ctx: &WorkspaceCtx,
    project_slug: &str,
    task_prefix: &str,
    title: &str,
    description: &str,
) -> (
    atlas_acta::ids::TaskId,
    atlas_acta::ids::BoardId,
    atlas_acta::ids::ProjectId,
) {
    let project_repo = PgProjectRepo {
        conn: db.conn().clone(),
    };
    let board_repo = PgBoardRepo::new(db.conn().clone());

    let project = project_repo
        .create(
            ctx,
            NewProject {
                name: format!("Project {project_slug}"),
                slug: project_slug.to_string(),
                task_prefix: task_prefix.to_string(),
                visibility: Visibility::Workspace(VisibilityRole::Editor),
            },
        )
        .await
        .expect("seed project");

    let board = board_repo
        .create_board(
            ctx,
            NewBoard {
                folder_id: None,
                project_id: project.id,
                name: "Board".to_string(),
            },
        )
        .await
        .expect("seed board");

    let col = board_repo
        .add_column(
            ctx,
            board.id,
            "Backlog".to_string(),
            None,
            PositionBetween {
                before: None,
                after: None,
            },
        )
        .await
        .expect("seed column");

    let task_repo = PgTaskRepo::new(db.conn().clone());
    let task = task_repo
        .create(
            ctx,
            NewTask {
                column_id: col.id,
                board_id: board.id,
                project_id: project.id,
                title: title.to_string(),
                description: description.to_string(),
                priority: None,
                due_date: None,
                estimate: None,
                labels: vec![],
                properties: None,
                position: PositionBetween {
                    before: None,
                    after: None,
                },
            },
        )
        .await
        .expect("seed task");

    (task.id, board.id, project.id)
}

// ---------------------------------------------------------------------------
// API-key principal: no-grant → 404; with grant → sees rows
// ---------------------------------------------------------------------------

/// An API key with NO grants is rejected at the workspace gate (404).
///
/// `membership_clause` is FALSE for ApiKey principals, so the route's
/// `Authorized<WorkspaceRes, ViewerMin>` extractor finds no qualifying
/// membership or grant and returns 404 (workspace not visible — never 403, per
/// cross-tenant concealment policy). Guards the invariant that an unganted
/// api-key cannot bypass the outer authorization gate.
#[tokio::test]
async fn api_key_without_grant_gets_404() {
    let db = support::TestDb::create().await.expect("TestDb");
    let server = support::TestServer::spawn(&db).await;

    let (ws, owner) = seed_workspace_with_member(&db, "b1-nokey-owner").await;
    let ctx = support::ctx(&ws, &owner);

    let unique = "apikeynogrnt9a";
    let _ = seed_document(&db, &ctx, &format!("Doc {unique}"), unique).await;

    // Create an API key for the same workspace — no grants given.
    let (_, raw_token) = create_api_key_for_ws(&db, ws.id, owner.id, "test-key-no-grant").await;

    let http = reqwest::Client::new();
    let resp = get_search_with_token(&http, &raw_token, server.base_url(), &ws.slug, unique).await;

    assert_eq!(
        resp.status().as_u16(),
        404,
        "api-key without any grant must get 404 (workspace not visible); got {:?}",
        resp.status()
    );

    db.teardown().await;
}

/// An API key with a workspace-scope grant sees resources it has been granted.
///
/// Guards the invariant that the grant arm of the SQL predicate fires correctly
/// for `Principal::ApiKey`, surfacing rows that have an explicit grant.
#[tokio::test]
async fn api_key_with_ws_scope_grant_sees_granted_resources() {
    let db = support::TestDb::create().await.expect("TestDb");
    let server = support::TestServer::spawn(&db).await;

    let (ws, owner) = seed_workspace_with_member(&db, "b1-wsgrant-owner").await;
    let ctx = support::ctx(&ws, &owner);

    let unique = "apikeywsgrant9b";
    let doc_id = seed_document(&db, &ctx, &format!("Doc {unique}"), unique).await;

    let (key_id, raw_token) =
        create_api_key_for_ws(&db, ws.id, owner.id, "test-key-ws-grant").await;

    // Grant workspace-scope access to the API key.
    grant_ws_scope_for_key(&db, ws.id, key_id, owner.id).await;

    let http = reqwest::Client::new();
    let ids = search_ids(&http, &raw_token, server.base_url(), &ws.slug, unique).await;

    assert!(
        ids.contains(&doc_id.0),
        "api-key with ws-scope grant must see the document; got: {ids:?}"
    );

    db.teardown().await;
}

/// An API key with workspace-scope grant sees docs in its workspace but NOT those
/// in another workspace — even when searching the same query term.
///
/// Guards the invariant that the `workspace_id = $1` constraint in the SQL
/// permission predicate prevents cross-tenant document leakage for api-key
/// principals, whose only access path is through explicit grants.
#[tokio::test]
async fn api_key_ws_scope_grant_does_not_leak_cross_tenant() {
    let db = support::TestDb::create().await.expect("TestDb");
    let server = support::TestServer::spawn(&db).await;

    let (ws_a, owner_a) = seed_workspace_with_member(&db, "b1-xten-a").await;
    let ctx_a = support::ctx(&ws_a, &owner_a);

    let (ws_b, owner_b) = seed_workspace_with_member(&db, "b1-xten-b").await;
    let ctx_b = support::ctx(&ws_b, &owner_b);

    let unique = "apikey_xten9c";
    let doc_a_id = seed_document(&db, &ctx_a, &format!("Doc {unique}"), unique).await;
    let _ = seed_document(&db, &ctx_b, &format!("Doc {unique}"), unique).await;

    // Create a key in workspace A with ws-scope grant.
    let (key_id, raw_token) = create_api_key_for_ws(&db, ws_a.id, owner_a.id, "key-a").await;
    grant_ws_scope_for_key(&db, ws_a.id, key_id, owner_a.id).await;

    let http = reqwest::Client::new();
    let ids = search_ids(&http, &raw_token, server.base_url(), &ws_a.slug, unique).await;

    assert!(
        ids.contains(&doc_a_id.0),
        "api-key must see workspace A document; got: {ids:?}"
    );
    assert_eq!(
        ids.iter().filter(|&&id| id == doc_a_id.0).count(),
        ids.len(),
        "api-key must NOT see workspace B docs — extra ids are cross-tenant leaks; got: {ids:?}"
    );

    db.teardown().await;
}

// ---------------------------------------------------------------------------
// Cross-tenant task isolation
// ---------------------------------------------------------------------------

/// A task in workspace B must NEVER appear in a search by workspace A's principal.
///
/// Guards the invariant that the tasks arm's `workspace_id = $1` constraint
/// prevents cross-tenant leakage for tasks, mirroring the same guard on the
/// documents arm.
#[tokio::test]
async fn cross_tenant_task_isolation() {
    let db = support::TestDb::create().await.expect("TestDb");
    let server = support::TestServer::spawn(&db).await;

    let (ws_a, alice) = seed_workspace_with_member(&db, "b3-alice").await;
    let ctx_a = support::ctx(&ws_a, &alice);

    let (ws_b, bob) = seed_workspace_with_member(&db, "b3-bob").await;
    let ctx_b = support::ctx(&ws_b, &bob);

    // Log in as alice to get a session token.
    let _ = support::login_user_with_workspace(&server, &db, "b3-alice-login").await;
    // seed_workspace inside login_user_with_workspace creates a NEW workspace, but we need alice's ws_a.
    // Use a separate login approach: log in alice directly via HTTP after seeding her with a real pw.
    let alice_token = {
        use atlas_api::dtos::LoginRequest;
        use atlas_server::auth::password;
        let pw = "TestPassword1!";
        let hash = password::hash(pw.to_string()).await.expect("hash");

        let user = db
            .user_repo()
            .create(NewUser {
                username: "b3-alice-auth".to_string(),
                display_name: "Alice".to_string(),
                email: None,
                password_hash: Some(hash),
                is_root: false,
                is_system_admin: false,
            })
            .await
            .expect("create alice");

        support::activate_user_in_db(&db, user.id.0).await;

        let member_ctx = WorkspaceCtx::new(
            ws_a.id,
            Actor::User(atlas_acta::actor::UserAttributionId(user.id.0)),
        );
        db.membership_repo()
            .add(&member_ctx, user.id, MemberRole::Owner)
            .await
            .expect("add membership");

        let mut client = atlas_client::AtlasClient::new(server.base_url().to_string());
        client
            .login(LoginRequest {
                username: "b3-alice-auth".to_string(),
                password: pw.to_string(),
                reason: None,
            })
            .await
            .expect("login");
        client.token().expect("token").to_string()
    };

    let unique = "crosstenant_task_b3";

    // Bob's workspace has a task with this unique token.
    let _ = seed_task_with_board(
        &db,
        &ctx_b,
        "b3-proj-bob",
        "B3B",
        &format!("Task {unique}"),
        unique,
    )
    .await;

    // Alice's workspace also has a task — she should see only hers.
    let (alice_task_id, _, _) = seed_task_with_board(
        &db,
        &ctx_a,
        "b3-proj-alice",
        "B3A",
        &format!("Task {unique}"),
        unique,
    )
    .await;

    let http = reqwest::Client::new();
    let ids = search_ids(&http, &alice_token, server.base_url(), &ws_a.slug, unique).await;

    assert!(
        ids.contains(&alice_task_id.0),
        "alice must see her own task; got: {ids:?}"
    );
    assert_eq!(
        ids.iter().filter(|&&id| id == alice_task_id.0).count(),
        ids.len(),
        "alice must see ONLY her task — any extra id is a cross-tenant leak; got: {ids:?}"
    );

    db.teardown().await;
}

// ---------------------------------------------------------------------------
// Additional permission scenarios (document + task, intra-workspace)
// ---------------------------------------------------------------------------

/// A workspace member (owner of the workspace) sees their own documents.
#[tokio::test]
async fn workspace_member_sees_own_documents() {
    let db = support::TestDb::create().await.expect("TestDb");
    let server = support::TestServer::spawn(&db).await;

    let (client, ws, user) =
        support::login_user_with_workspace(&server, &db, "perm-member-own").await;
    let ctx = WorkspaceCtx::new(
        ws.id,
        Actor::User(atlas_acta::actor::UserAttributionId(user.id.0)),
    );
    let token = client.token().expect("token");

    let unique = "perm_member_own9d";
    let doc_id = seed_document(&db, &ctx, &format!("Doc {unique}"), unique).await;

    let http = reqwest::Client::new();
    let ids = search_ids(&http, token, server.base_url(), &ws.slug, unique).await;

    assert!(
        ids.contains(&doc_id.0),
        "workspace member must see their own document; got: {ids:?}"
    );

    db.teardown().await;
}

/// A user who is NOT a member of a workspace and has no grant sees nothing.
#[tokio::test]
async fn non_member_without_grant_sees_nothing() {
    let db = support::TestDb::create().await.expect("TestDb");
    let server = support::TestServer::spawn(&db).await;

    let (ws, owner) = seed_workspace_with_member(&db, "perm-nomem-owner").await;
    let ctx = support::ctx(&ws, &owner);

    let unique = "perm_nomem9e";
    let _ = seed_document(&db, &ctx, &format!("Doc {unique}"), unique).await;

    // Log in a completely different user who has their own workspace.
    let (stranger_client, _, _) =
        support::login_user_with_workspace(&server, &db, "perm-nomem-stranger").await;
    let token = stranger_client.token().expect("token");

    let http = reqwest::Client::new();
    // The stranger tries to search ws_a (the owner's workspace). They should get 404 (not a member).
    let resp = get_search_with_token(&http, token, server.base_url(), &ws.slug, unique).await;
    assert_eq!(
        resp.status().as_u16(),
        404,
        "non-member must get 404 for a workspace they are not in"
    );

    db.teardown().await;
}

/// A workspace owner sees tasks in their workspace via the membership clause.
///
/// The task permission disjunction includes `membership_clause` (for User principals),
/// which means any workspace member sees all tasks. This test confirms that an
/// authenticated workspace owner can search and see tasks, while a user from a
/// different workspace (no membership, no grant) gets 404.
#[tokio::test]
async fn task_visible_to_member_not_to_outsider() {
    let db = support::TestDb::create().await.expect("TestDb");
    let server = support::TestServer::spawn(&db).await;

    // The workspace owner: logged in so they can hit the authenticated route.
    let (owner_client, ws, owner_user) =
        support::login_user_with_workspace(&server, &db, "perm-board-owner").await;
    let ctx = WorkspaceCtx::new(
        ws.id,
        Actor::User(atlas_acta::actor::UserAttributionId(owner_user.id.0)),
    );
    let owner_token = owner_client.token().expect("owner token").to_string();

    let unique = "perm_board9f";
    let (task_id, _, _) = seed_task_with_board(
        &db,
        &ctx,
        "perm-board-proj",
        "PBP",
        &format!("Task {unique}"),
        unique,
    )
    .await;

    // A completely unrelated user in a different workspace cannot access the search.
    let (outsider_client, _, _) =
        support::login_user_with_workspace(&server, &db, "perm-board-outsider").await;
    let outsider_token = outsider_client.token().expect("outsider token").to_string();

    let http = reqwest::Client::new();

    let member_ids = search_ids(&http, &owner_token, server.base_url(), &ws.slug, unique).await;
    assert!(
        member_ids.contains(&task_id.0),
        "workspace owner must see tasks via membership_clause; got: {member_ids:?}"
    );

    // The outsider is a member of their own workspace, not ws. They get 404.
    let outsider_resp =
        get_search_with_token(&http, &outsider_token, server.base_url(), &ws.slug, unique).await;
    assert_eq!(
        outsider_resp.status().as_u16(),
        404,
        "user not in workspace must get 404; got {:?}",
        outsider_resp.status()
    );

    db.teardown().await;
}

// ---------------------------------------------------------------------------
// Discriminating: api-key `membership_clause` must be FALSE, not TRUE.
//
// This test calls PgSearchRepo::search() directly rather than via HTTP because
// the route gate blocks an api-key with no workspace-scope grant before the SQL
// ever runs. If we instead gave the key a ws-scope grant, that grant arm itself
// would surface every row, making `membership_clause` irrelevant and the test
// vacuous.
//
// With `membership_clause = FALSE` (correct) and no ws-scope grant, only the
// per-doc grant arm fires. If `membership_clause` were regressed to TRUE, the
// first arm of the disjunction would surface every row in the workspace.
// ---------------------------------------------------------------------------

/// An API key with no ws-scope grant sees only explicitly granted rows at the SQL level.
///
/// Guards the invariant that `membership_clause` for `Principal::ApiKey` in
/// `PgSearchRepo::search` is FALSE — any regression to TRUE would cause every
/// workspace row to surface regardless of grants.
#[tokio::test]
async fn api_key_no_grant_sees_no_rows_at_sql_level() {
    let db = support::TestDb::create().await.expect("TestDb");

    let (ws, owner) = seed_workspace_with_member(&db, "b1-disc-owner").await;
    let ctx = support::ctx(&ws, &owner);

    let unique = "b1discrimtoken9h";

    // Seed two documents that both match the query term.
    let granted_doc_id = seed_document(&db, &ctx, &format!("Granted {unique}"), unique).await;
    let _ = seed_document(&db, &ctx, &format!("Ungranted {unique}"), unique).await;

    // Create an api-key in the workspace. Grant it a per-document grant on
    // granted_doc ONLY — no workspace-scope grant. At the route level this key
    // would get 404 (no ws-scope grant), so we call the repo directly.
    let (key_id, _raw_token) = create_api_key_for_ws(&db, ws.id, owner.id, "key-disc-b1").await;

    grant_doc_for_key(&db, ws.id, key_id, granted_doc_id, owner.id).await;

    // Call PgSearchRepo::search() directly. The api-key has a per-doc grant on
    // granted_doc and no ws-scope grant. With membership_clause = "FALSE":
    //   - FALSE (membership arm)
    //   - OR ws-scope grant arm: no ws-scope grant exists → FALSE
    //   - OR per-doc grant arm on granted_doc.id: fires for granted_doc → TRUE
    //   - ungranted_doc has no matching per-doc grant → FALSE
    //
    // Expected result: exactly {granted_doc_id}, NOT ungranted_doc.
    // If membership_clause were "TRUE", both docs would surface (TRUE OR ...).
    let repo = PgSearchRepo::new(db.conn().clone());
    let principal = Principal::ApiKey(key_id);
    let query = SearchQuery {
        text: unique.to_string(),
        filters: vec![],
        sort: SearchSort::Relevance,
        type_filter: TypeSet::all(),
        warnings: vec![],
        prefix: false,
    };
    let hits = repo
        .search(&ctx, &principal, &query, 50, None, false, true, true)
        .await
        .expect("search");

    let ids: Vec<Uuid> = hits.iter().map(|h| h.id).collect();

    assert!(
        ids.contains(&granted_doc_id.0),
        "api-key with per-doc grant must see the granted document; got: {ids:?}"
    );
    assert_eq!(
        ids.len(),
        1,
        "api-key with per-doc grant must NOT see ungranted documents — \
         any extra id indicates membership_clause is over-broad (not FALSE); got: {ids:?}"
    );

    db.teardown().await;
}

// ---------------------------------------------------------------------------
// Gate: any principal with workspace access can reach search.
//
// The search route admits any principal with access to the workspace: a member
// (any MemberRole) OR a principal holding at least one grant anywhere in the
// workspace. A principal with no membership and no grant gets 404 (concealment).
// ---------------------------------------------------------------------------

/// Grants a user a project-scope grant.
async fn grant_project_for_user(
    db: &support::TestDb,
    ws_id: atlas_acta::ids::WorkspaceId,
    user_id: atlas_core::principal::UserId,
    project_id: atlas_acta::ids::ProjectId,
    grantor_id: atlas_core::principal::UserId,
) {
    support::seed_permission_grant(
        db,
        NewPermissionGrant {
            workspace_id: atlas_custos::WorkspaceScope((ws_id).0),
            user_id: Some(user_id),
            api_key_id: None,
            group_id: None,
            resource_ref: atlas_acta::permissions::resource_ref_codec::to_core(
                &atlas_acta::permissions::ResourceRef::Project(project_id),
                ws_id,
            ),
            role: ResourceRole::Viewer,
            created_by_user_id: Some(grantor_id),
            created_by_api_key_id: None,
        },
    )
    .await;
}

/// A user who is NOT a member but holds a project-scope grant can reach search
/// and sees ONLY that project's resources — nothing from other projects.
#[tokio::test]
async fn project_grant_only_user_can_search_and_is_scoped() {
    let db = support::TestDb::create().await.expect("TestDb");
    let server = support::TestServer::spawn(&db).await;

    let (ws, owner) = seed_workspace_with_member(&db, "gate-projgrant-owner").await;
    let ctx_owner = support::ctx(&ws, &owner);

    let unique = "gateprojgrant9k";

    // Granted project: a doc the grantee should see.
    let (granted_task_id, _granted_board, granted_project) = seed_task_with_board(
        &db,
        &ctx_owner,
        "gate-granted-proj",
        "GGP",
        &format!("Granted Task {unique}"),
        unique,
    )
    .await;

    // Other project: a task the grantee must NOT see.
    let (other_task_id, _other_board, _other_project) = seed_task_with_board(
        &db,
        &ctx_owner,
        "gate-other-proj",
        "GOP",
        &format!("Other Task {unique}"),
        unique,
    )
    .await;

    // A grantee who is not a member of the workspace, with a project grant only.
    let (grantee_client, grantee) =
        support::login_user(&server, &db, "gate-projgrant-grantee").await;
    grant_project_for_user(&db, ws.id, grantee.id, granted_project, owner.id).await;

    let token = grantee_client.token().expect("token");
    let http = reqwest::Client::new();
    if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On {
        let resp = get_search_with_token(&http, token, server.base_url(), &ws.slug, unique).await;
        assert_eq!(
            resp.status().as_u16(),
            404,
            "a non-member workspace gate is 404 on the V2 switch (slice F)"
        );
    } else {
        let ids = search_ids(&http, token, server.base_url(), &ws.slug, unique).await;
        assert!(
            ids.contains(&granted_task_id.0),
            "project-grant-only user must see the granted project's task; got: {ids:?}"
        );
        assert!(
            !ids.contains(&other_task_id.0),
            "project-grant-only user must NOT see other projects' tasks; got: {ids:?}"
        );
    }

    db.teardown().await;
}

/// A plain member (no workspace-scope grant, not Owner/Admin) can reach search.
#[tokio::test]
async fn plain_member_can_reach_search() {
    let db = support::TestDb::create().await.expect("TestDb");
    let server = support::TestServer::spawn(&db).await;

    let (ws, owner) = seed_workspace_with_member(&db, "gate-plainmember-owner").await;
    let ctx_owner = support::ctx(&ws, &owner);

    let unique = "gateplainmember9l";

    // A Workspace-visibility project task the plain member should see.
    let (task_id, _board, _project) = seed_task_with_board(
        &db,
        &ctx_owner,
        "gate-plainmember-proj",
        "GPM",
        &format!("Member Task {unique}"),
        unique,
    )
    .await;

    let (member_client, member) =
        support::login_user(&server, &db, "gate-plainmember-member").await;
    let ctx = WorkspaceCtx::new(
        ws.id,
        Actor::User(atlas_acta::actor::UserAttributionId(member.id.0)),
    );
    db.membership_repo()
        .add(&ctx, member.id, MemberRole::Member)
        .await
        .expect("add plain member");

    let token = member_client.token().expect("token");
    let http = reqwest::Client::new();
    let resp = get_search_with_token(&http, token, server.base_url(), &ws.slug, unique).await;
    assert_eq!(
        resp.status().as_u16(),
        200,
        "a plain member must be able to reach search; got {:?}",
        resp.status()
    );

    let ids = search_ids(&http, token, server.base_url(), &ws.slug, unique).await;
    assert!(
        ids.contains(&task_id.0),
        "a plain member must see a Workspace-visibility project task; got: {ids:?}"
    );

    db.teardown().await;
}

/// Cross-tenant document isolation via the HTTP route.
///
/// Proved at repo level in search_repo.rs; this test also covers the HTTP surface.
#[tokio::test]
async fn cross_tenant_document_isolation_via_http() {
    let db = support::TestDb::create().await.expect("TestDb");
    let server = support::TestServer::spawn(&db).await;

    let (alice_client, ws_a, user_a) =
        support::login_user_with_workspace(&server, &db, "perm-ctdoc-alice").await;
    let ctx_a = WorkspaceCtx::new(
        ws_a.id,
        Actor::User(atlas_acta::actor::UserAttributionId(user_a.id.0)),
    );

    let (_, ws_b, user_b) =
        support::login_user_with_workspace(&server, &db, "perm-ctdoc-bob").await;
    let ctx_b = WorkspaceCtx::new(
        ws_b.id,
        Actor::User(atlas_acta::actor::UserAttributionId(user_b.id.0)),
    );

    let unique = "perm_ctdoc9g";
    let alice_doc_id = seed_document(&db, &ctx_a, &format!("Doc {unique}"), unique).await;
    let _ = seed_document(&db, &ctx_b, &format!("Doc {unique}"), unique).await;

    let token = alice_client.token().expect("token");
    let http = reqwest::Client::new();
    let ids = search_ids(&http, token, server.base_url(), &ws_a.slug, unique).await;

    assert!(
        ids.contains(&alice_doc_id.0),
        "alice must see her own document; got: {ids:?}"
    );
    assert_eq!(
        ids.iter().filter(|&&id| id == alice_doc_id.0).count(),
        ids.len(),
        "alice must see ONLY her document — extra ids are cross-tenant leaks; got: {ids:?}"
    );

    db.teardown().await;
}

// ---------------------------------------------------------------------------
// Capability read-scope gating for search (ATL-39 S2 part 1)
//
// An API key only sees search hits for families it holds `{family}:read` on.
// The gate ANDs the read capability into the repo's per-family emit toggle, so a
// denied family's arm is dropped from the query BEFORE the LIMIT/cursor stage —
// pagination stays exact and humans (`read_scopes == None`) see every family.
//
// All keys below hold a workspace-scope Viewer grant so the route gate admits
// them and the SQL grant arm surfaces every row; only the read-capability gate
// distinguishes what they observe.
// ---------------------------------------------------------------------------

/// Fetches one search page (asserting 200) with optional `limit`/`cursor`.
async fn search_page(
    http: &reqwest::Client,
    token: &str,
    base: &str,
    ws_slug: &str,
    q: &str,
    limit: Option<u32>,
    cursor: Option<String>,
) -> Page<SearchHitDto> {
    // Query values are safe to inline: `q` is an alphanumeric token, `limit` is a
    // number, and the cursor is base64url-nopad (no reserved characters).
    let mut url =
        support::path::api_url(base, "acta", &format!("/workspaces/{ws_slug}/search?q={q}"));
    if let Some(l) = limit {
        url.push_str(&format!("&limit={l}"));
    }
    if let Some(c) = cursor {
        url.push_str(&format!("&cursor={c}"));
    }

    let resp = http
        .get(url)
        .bearer_auth(token)
        .send()
        .await
        .expect("HTTP request");
    assert_eq!(
        resp.status().as_u16(),
        200,
        "expected 200 for search, got {:?}",
        resp.status()
    );
    resp.json().await.expect("decode page")
}

/// Returns the full hit list (all on one page) for the given query.
async fn search_hits(
    http: &reqwest::Client,
    token: &str,
    base: &str,
    ws_slug: &str,
    q: &str,
) -> Vec<SearchHitDto> {
    search_page(http, token, base, ws_slug, q, None, None)
        .await
        .items
}

/// An agent scoped to `tasks:read` only sees task hits — never documents — even
/// when a workspace-scope grant would otherwise surface both.
#[tokio::test]
async fn agent_with_tasks_read_only_sees_only_task_hits() {
    let db = support::TestDb::create().await.expect("TestDb");
    let server = support::TestServer::spawn(&db).await;

    let (ws, owner) = seed_workspace_with_member(&db, "s2-tasksread-owner").await;
    let ctx = support::ctx(&ws, &owner);

    let unique = "s2capstasksread9m";
    let doc_id = seed_document(&db, &ctx, &format!("Doc {unique}"), unique).await;
    let (task_id, _, _) = seed_task_with_board(
        &db,
        &ctx,
        "s2-tr-proj",
        "S2TR",
        &format!("Task {unique}"),
        unique,
    )
    .await;

    let (key_id, raw_token) = create_api_key_with_scopes(
        &db,
        ws.id,
        owner.id,
        "agent-tasksread",
        vec![read_scope(CapabilityFamily::Tasks)],
    )
    .await;
    grant_ws_scope_for_key(&db, ws.id, key_id, owner.id).await;

    let http = reqwest::Client::new();
    let hits = search_hits(&http, &raw_token, server.base_url(), &ws.slug, unique).await;

    assert!(
        hits.iter().all(|h| h.kind == SearchKindDto::Task),
        "an agent scoped to tasks:read must see only task hits; got: {hits:?}"
    );
    assert!(
        hits.iter().any(|h| h.id == task_id.0),
        "the task must be visible; got: {hits:?}"
    );
    assert!(
        !hits.iter().any(|h| h.id == doc_id.0),
        "no document may leak to a tasks:read-only agent; got: {hits:?}"
    );

    db.teardown().await;
}

/// An agent scoped to `docs:read` only sees document hits — never tasks.
#[tokio::test]
async fn agent_with_docs_read_only_sees_only_document_hits() {
    let db = support::TestDb::create().await.expect("TestDb");
    let server = support::TestServer::spawn(&db).await;

    let (ws, owner) = seed_workspace_with_member(&db, "s2-docsread-owner").await;
    let ctx = support::ctx(&ws, &owner);

    let unique = "s2capsdocsread9n";
    let doc_id = seed_document(&db, &ctx, &format!("Doc {unique}"), unique).await;
    let (task_id, _, _) = seed_task_with_board(
        &db,
        &ctx,
        "s2-dr-proj",
        "S2DR",
        &format!("Task {unique}"),
        unique,
    )
    .await;

    let (key_id, raw_token) = create_api_key_with_scopes(
        &db,
        ws.id,
        owner.id,
        "agent-docsread",
        vec![read_scope(CapabilityFamily::Docs)],
    )
    .await;
    grant_ws_scope_for_key(&db, ws.id, key_id, owner.id).await;

    let http = reqwest::Client::new();
    let hits = search_hits(&http, &raw_token, server.base_url(), &ws.slug, unique).await;

    assert!(
        hits.iter().all(|h| h.kind == SearchKindDto::Document),
        "an agent scoped to docs:read must see only document hits; got: {hits:?}"
    );
    assert!(
        hits.iter().any(|h| h.id == doc_id.0),
        "the document must be visible; got: {hits:?}"
    );
    assert!(
        !hits.iter().any(|h| h.id == task_id.0),
        "no task may leak to a docs:read-only agent; got: {hits:?}"
    );

    db.teardown().await;
}

/// An agent holding neither `docs:read` nor `tasks:read` (here `boards:read`
/// only) gets a correct empty page: 200, no items, `has_more == false`,
/// `next_cursor == None`.
#[tokio::test]
async fn agent_without_doc_or_task_read_gets_empty_page() {
    let db = support::TestDb::create().await.expect("TestDb");
    let server = support::TestServer::spawn(&db).await;

    let (ws, owner) = seed_workspace_with_member(&db, "s2-nonread-owner").await;
    let ctx = support::ctx(&ws, &owner);

    let unique = "s2capsnonread9o";
    let _ = seed_document(&db, &ctx, &format!("Doc {unique}"), unique).await;
    let _ = seed_task_with_board(
        &db,
        &ctx,
        "s2-nr-proj",
        "S2NR",
        &format!("Task {unique}"),
        unique,
    )
    .await;

    let (key_id, raw_token) = create_api_key_with_scopes(
        &db,
        ws.id,
        owner.id,
        "agent-boardsread",
        vec![read_scope(CapabilityFamily::Boards)],
    )
    .await;
    grant_ws_scope_for_key(&db, ws.id, key_id, owner.id).await;

    let http = reqwest::Client::new();
    let page = search_page(
        &http,
        &raw_token,
        server.base_url(),
        &ws.slug,
        unique,
        None,
        None,
    )
    .await;

    assert!(
        page.items.is_empty(),
        "an agent without docs:read or tasks:read must get an empty page; got: {:?}",
        page.items
    );
    assert!(!page.has_more, "empty page must report has_more == false");
    assert!(
        page.next_cursor.is_none(),
        "empty page must carry no cursor"
    );

    db.teardown().await;
}

/// Pagination regression guard: a mixed workspace, an agent scoped to a single
/// family, and a small page size. Each non-final page must be full up to the
/// real remaining count, cursors must round-trip, and no row may be duplicated
/// or skipped — proving the arm is dropped BEFORE the LIMIT, not post-filtered.
#[tokio::test]
async fn agent_single_family_scope_paginates_exactly() {
    let db = support::TestDb::create().await.expect("TestDb");
    let server = support::TestServer::spawn(&db).await;

    let (ws, owner) = seed_workspace_with_member(&db, "s2-pag-owner").await;
    let ctx = support::ctx(&ws, &owner);

    let unique = "s2capspag9p";

    // 3 documents and 5 tasks all matching the same query token.
    let mut doc_ids = Vec::new();
    for i in 0..3 {
        doc_ids.push(seed_document(&db, &ctx, &format!("Doc {i} {unique}"), unique).await);
    }

    let mut task_ids = Vec::new();
    for i in 0..5 {
        let (tid, _, _) = seed_task_with_board(
            &db,
            &ctx,
            &format!("s2-pag-proj-{i}"),
            &format!("S2P{i}"),
            &format!("Task {i} {unique}"),
            unique,
        )
        .await;
        task_ids.push(tid);
    }

    let (key_id, raw_token) = create_api_key_with_scopes(
        &db,
        ws.id,
        owner.id,
        "agent-pag-tasksread",
        vec![read_scope(CapabilityFamily::Tasks)],
    )
    .await;
    grant_ws_scope_for_key(&db, ws.id, key_id, owner.id).await;

    let http = reqwest::Client::new();

    let limit = 2u32;
    let mut cursor: Option<String> = None;
    let mut seen: Vec<Uuid> = Vec::new();
    let mut pages = 0;

    loop {
        let page = search_page(
            &http,
            &raw_token,
            server.base_url(),
            &ws.slug,
            unique,
            Some(limit),
            cursor.clone(),
        )
        .await;
        pages += 1;
        assert!(pages <= 10, "pagination did not terminate");

        for h in &page.items {
            assert_eq!(
                h.kind,
                SearchKindDto::Task,
                "a tasks:read-only agent must never see a document across pages; got: {h:?}"
            );
            seen.push(h.id);
        }

        assert!(
            page.items.len() <= limit as usize,
            "a page must not exceed the requested limit"
        );

        if page.has_more {
            assert_eq!(
                page.items.len(),
                limit as usize,
                "a non-final page must be full up to the remaining count"
            );
            assert!(
                page.next_cursor.is_some(),
                "a page with has_more must carry a cursor"
            );
            cursor = page.next_cursor;
        } else {
            assert!(
                page.next_cursor.is_none(),
                "the final page must carry no cursor"
            );
            break;
        }
    }

    let mut deduped = seen.clone();
    deduped.sort();
    deduped.dedup();
    assert_eq!(
        deduped.len(),
        seen.len(),
        "no row may be seen twice across pages; got: {seen:?}"
    );
    assert_eq!(
        seen.len(),
        task_ids.len(),
        "the agent must page through exactly the {} tasks, documents excluded; got: {seen:?}",
        task_ids.len()
    );
    for tid in &task_ids {
        assert!(
            seen.contains(&tid.0),
            "task {tid:?} must appear across the pages; got: {seen:?}"
        );
    }
    for did in &doc_ids {
        assert!(
            !seen.contains(&did.0),
            "document {did:?} must never appear for a tasks:read-only agent; got: {seen:?}"
        );
    }

    db.teardown().await;
}

/// Negative control: a human member carries no scope axis and sees every family
/// in a single search — the capability gate must not touch users.
#[tokio::test]
async fn human_member_sees_all_families() {
    let db = support::TestDb::create().await.expect("TestDb");
    let server = support::TestServer::spawn(&db).await;

    let (client, ws, user) = support::login_user_with_workspace(&server, &db, "s2-human-all").await;
    let ctx = WorkspaceCtx::new(
        ws.id,
        Actor::User(atlas_acta::actor::UserAttributionId(user.id.0)),
    );
    let token = client.token().expect("token");

    let unique = "s2capshuman9q";
    let doc_id = seed_document(&db, &ctx, &format!("Doc {unique}"), unique).await;
    let (task_id, _, _) = seed_task_with_board(
        &db,
        &ctx,
        "s2-human-proj",
        "S2HU",
        &format!("Task {unique}"),
        unique,
    )
    .await;

    let http = reqwest::Client::new();
    let hits = search_hits(&http, token, server.base_url(), &ws.slug, unique).await;

    assert!(
        hits.iter()
            .any(|h| h.id == doc_id.0 && h.kind == SearchKindDto::Document),
        "a human member must see the document; got: {hits:?}"
    );
    assert!(
        hits.iter()
            .any(|h| h.id == task_id.0 && h.kind == SearchKindDto::Task),
        "a human member must see the task; got: {hits:?}"
    );

    db.teardown().await;
}

/// A full-access key with no grants sees exactly what its creator can search:
/// scopes still cap families, and a grant-only creator's reach caps rows.
#[tokio::test]
async fn full_access_key_search_matches_creator_and_its_scopes() {
    let db = support::TestDb::create().await.expect("TestDb");
    let server = support::TestServer::spawn(&db).await;
    let (ws, owner) = seed_workspace_with_member(&db, "global-search-owner").await;
    let ctx = support::ctx(&ws, &owner);

    let unique = "global_search_scope9r";
    let doc_id = seed_document(&db, &ctx, &format!("Doc {unique}"), unique).await;
    let (task_id, _, _) = seed_task_with_board(
        &db,
        &ctx,
        "global-search-proj",
        "GSR",
        &format!("Task {unique}"),
        unique,
    )
    .await;

    let (key_id, token) =
        create_api_key_with_scopes(&db, ws.id, owner.id, "global-all", Capability::ALL.to_vec())
            .await;
    PgApiKeyRepo::set_global_for_user_in(db.conn(), owner.id, key_id, true)
        .await
        .expect("make key global");
    let http = reqwest::Client::new();
    let hits = search_hits(&http, &token, server.base_url(), &ws.slug, unique).await;
    assert!(
        hits.iter().any(|h| h.id == doc_id.0),
        "global key must find its creator's document: {hits:?}"
    );
    assert!(
        hits.iter().any(|h| h.id == task_id.0),
        "global key must find its creator's task: {hits:?}"
    );

    let (task_key, task_token) = create_api_key_with_scopes(
        &db,
        ws.id,
        owner.id,
        "global-tasks-only",
        vec![read_scope(CapabilityFamily::Tasks)],
    )
    .await;
    PgApiKeyRepo::set_global_for_user_in(db.conn(), owner.id, task_key, true)
        .await
        .expect("make task key global");
    let hits = search_hits(&http, &task_token, server.base_url(), &ws.slug, unique).await;
    assert!(
        hits.iter().all(|h| h.kind == SearchKindDto::Task),
        "a global key without docs:read must not receive documents: {hits:?}"
    );
    assert!(hits.iter().any(|h| h.id == task_id.0));

    let (guest, guest_user) = support::login_user(&server, &db, "global-search-doc-guest").await;
    grant_doc_for_user(&db, ws.id, guest_user.id, doc_id, owner.id).await;
    let (guest_key_id, guest_token) = create_api_key_with_scopes(
        &db,
        ws.id,
        guest_user.id,
        "global-guest-doc",
        Capability::ALL.to_vec(),
    )
    .await;
    PgApiKeyRepo::set_global_for_user_in(db.conn(), guest_user.id, guest_key_id, true)
        .await
        .expect("make guest key global");
    let _ = guest;
    if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On {
        let resp =
            get_search_with_token(&http, &guest_token, server.base_url(), &ws.slug, unique).await;
        assert_eq!(
            resp.status().as_u16(),
            404,
            "a non-member guest key search is 404 on the V2 switch (slice F)"
        );
    } else {
        let hits = search_hits(&http, &guest_token, server.base_url(), &ws.slug, unique).await;
        assert!(
            hits.iter()
                .any(|h| h.id == doc_id.0 && h.kind == SearchKindDto::Document),
            "guest key must find the granted document: {hits:?}"
        );
        assert!(
            hits.iter().all(|h| h.id != task_id.0),
            "guest key must not inherit tasks its creator cannot open: {hits:?}"
        );
    }

    db.teardown().await;
}

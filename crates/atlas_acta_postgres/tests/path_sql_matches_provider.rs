#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing
)]

//! Container-backed agreement between the two places Acta derives a row's
//! current path: `visibility_sql::path_sql`, which the V2 list predicate
//! reads, and `ActaResourceProvider::resource_facts`, which single-target
//! authorization reads. On the same live rows of every listed kind (nested
//! and workspace-level folders, project-less documents, boards in folders,
//! subtasks, a folder cycle and a chain whose paths cross the 64-node
//! bound at every kind), a row
//! has a SQL path exactly when the provider reports it existing, and the two
//! paths are equal.
//!
//! One difference is by design and pinned by its own test: a list under
//! `All` does not compute paths, so it still lists a live folder without a
//! reachable root that the provider reports missing.
//!
//! Runs against a disposable Postgres named by `ATLAS_TEST_DATABASE_URL`.

use atlas_acta::actor::{Actor, UserAttributionId, WorkspaceCtx};
use atlas_acta::ids::WorkspaceId;
use atlas_acta::provider::ActaResourceProvider;
use atlas_acta_postgres::repos::identity::{NewWorkspace, PgWorkspaceRepo, WorkspaceRepo};
use atlas_acta_postgres::repos::resource_store::PgActaResourceStore;
use atlas_acta_postgres::repos::visible_lists::{Page, PgVisibleListRepo};
use atlas_acta_postgres::visibility_sql::{VisibleKind, liveness_sql, path_sql};
use atlas_core::capabilities::{ResourceExistence, ResourceProvider};
use atlas_core::ids::ResourceRef;
use atlas_core::registry::Authorization;
use atlas_core::visibility::ListVisibility;
use atlas_custos::entities::identity::{ApiKeyType, NewApiKey, NewUser};
use atlas_custos_postgres::repos::identity::{ApiKeyRepo, PgApiKeyRepo, PgUserRepo, UserRepo};
use atlas_test_db::TestDb;
use sea_orm::{ConnectionTrait, DatabaseBackend, FromQueryResult, Statement};
use uuid::Uuid;

const KINDS: [(VisibleKind, &str, &str); 12] = [
    (VisibleKind::Workspace, "workspaces", "workspace"),
    (VisibleKind::Project, "projects", "project"),
    (VisibleKind::Folder, "folders", "folder"),
    (VisibleKind::Document, "documents", "document"),
    (VisibleKind::Board, "boards", "board"),
    (VisibleKind::Task, "tasks", "task"),
    (VisibleKind::Attachment, "attachments", "attachment"),
    (VisibleKind::SavedSearch, "saved_searches", "saved_search"),
    (VisibleKind::TaskView, "task_views", "task_view"),
    (VisibleKind::Webhook, "webhook_subscriptions", "webhook"),
    (
        VisibleKind::AutomationRule,
        "automation_rules",
        "automation_rule",
    ),
    (
        VisibleKind::IntegrationConfig,
        "integration_configs",
        "integration_config",
    ),
];

/// Folders in the deep chain, reaching past the 64-node path bound both
/// derivations apply.
const DEEP_CHAIN: usize = 70;

struct Seeded {
    owner: Uuid,
    workspace: Uuid,
    cycle: [Uuid; 2],
    deep: Vec<Uuid>,
}

async fn exec(db: &TestDb, sql: String) {
    db.conn()
        .execute_unprepared(&sql)
        .await
        .unwrap_or_else(|error| panic!("seed statement failed: {error}\n{sql}"));
}

async fn seed_identity(db: &TestDb) -> (Uuid, Uuid) {
    let owner = PgUserRepo {
        conn: db.conn().clone(),
    }
    .create(NewUser {
        username: "path-parity".to_string(),
        display_name: "path-parity".to_string(),
        email: None,
        password_hash: None,
        is_root: false,
        is_system_admin: false,
    })
    .await
    .expect("seed user")
    .id
    .0;
    let workspace = Uuid::now_v7();
    PgWorkspaceRepo {
        conn: db.conn().clone(),
    }
    .create(NewWorkspace {
        id: WorkspaceId(workspace),
        name: "path-parity".to_string(),
        slug: "path-parity".to_string(),
    })
    .await
    .expect("seed workspace");

    (owner, workspace)
}

fn folder_row(id: Uuid, ws: Uuid, project: Option<Uuid>, parent: Option<Uuid>, u: Uuid) -> String {
    let nullable = |id: Option<Uuid>| id.map_or_else(|| "NULL".to_string(), |id| format!("'{id}'"));

    format!(
        "('{id}', '{ws}', {}, {}, 'Folder {id}', '{u}', now(), now())",
        nullable(project),
        nullable(parent)
    )
}

/// A document, a board with one column, a task and its subtask under
/// `folder` (or at the project root when `folder` is `None`), with comments
/// and attachments on each of them.
fn contents(ws: Uuid, project: Uuid, folder: Option<Uuid>, u: Uuid, prefix: &str) -> String {
    let (document, board, column, task, subtask) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    let (doc_comment, task_comment, doc_attachment, task_attachment, comment_attachment) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    let folder = folder.map_or_else(|| "NULL".to_string(), |id| format!("'{id}'"));

    format!(
        "INSERT INTO acta.documents (id, workspace_id, project_id, folder_id, title, created_by_user_id) \
         VALUES ('{document}', '{ws}', '{project}', {folder}, 'Doc', '{u}'); \
         INSERT INTO acta.boards (id, workspace_id, project_id, folder_id, name, created_by_user_id, \
             created_at, updated_at) \
         VALUES ('{board}', '{ws}', '{project}', {folder}, 'Board', '{u}', now(), now()); \
         INSERT INTO acta.board_columns (id, workspace_id, board_id, name, position_key, \
             created_by_user_id, created_at, updated_at) \
         VALUES ('{column}', '{ws}', '{board}', 'Todo', 'a0', '{u}', now(), now()); \
         INSERT INTO acta.tasks (id, workspace_id, project_id, board_id, column_id, parent_task_id, \
             readable_id, title, position_key, created_by_user_id, created_at, updated_at) \
         VALUES ('{task}', '{ws}', '{project}', '{board}', '{column}', NULL, '{prefix}-1', 'Task', \
                 'a0', '{u}', now(), now()), \
                ('{subtask}', '{ws}', '{project}', '{board}', '{column}', '{task}', '{prefix}-2', \
                 'Subtask', 'a1', '{u}', now(), now()); \
         INSERT INTO acta.comments (id, workspace_id, document_id, body, created_by_user_id, \
             created_at, updated_at) \
         VALUES ('{doc_comment}', '{ws}', '{document}', 'Doc comment', '{u}', now(), now()); \
         INSERT INTO acta.comments (id, workspace_id, task_id, body, created_by_user_id, \
             created_at, updated_at) \
         VALUES ('{task_comment}', '{ws}', '{task}', 'Task comment', '{u}', now(), now()); \
         INSERT INTO acta.attachments (id, workspace_id, document_id, file_name, content_type, \
             size_bytes, sha256, created_by_user_id, created_at, updated_at) \
         VALUES ('{doc_attachment}', '{ws}', '{document}', 'doc.txt', 'text/plain', 1, \
                 '{prefix}-doc', '{u}', now(), now()); \
         INSERT INTO acta.attachments (id, workspace_id, task_id, file_name, content_type, \
             size_bytes, sha256, created_by_user_id, created_at, updated_at) \
         VALUES ('{task_attachment}', '{ws}', '{task}', 'task.txt', 'text/plain', 1, \
                 '{prefix}-task', '{u}', now(), now()); \
         INSERT INTO acta.attachments (id, workspace_id, comment_id, file_name, content_type, \
             size_bytes, sha256, created_by_user_id, created_at, updated_at) \
         VALUES ('{comment_attachment}', '{ws}', '{task_comment}', 'comment.txt', 'text/plain', 1, \
                 '{prefix}-comment', '{u}', now(), now())"
    )
}

async fn seed(db: &TestDb) -> Seeded {
    let (u, ws) = seed_identity(db).await;
    let project = Uuid::now_v7();
    let (outer, inner, loose) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let cycle = [Uuid::now_v7(), Uuid::now_v7()];
    let deep: Vec<Uuid> = (0..DEEP_CHAIN).map(|_| Uuid::now_v7()).collect();
    let (loose_doc, bare_doc) = (Uuid::now_v7(), Uuid::now_v7());

    let mut folders = vec![
        folder_row(outer, ws, Some(project), None, u),
        folder_row(inner, ws, Some(project), Some(outer), u),
        folder_row(loose, ws, None, None, u),
        folder_row(cycle[0], ws, Some(project), None, u),
        folder_row(cycle[1], ws, Some(project), Some(cycle[0]), u),
    ];
    for (depth, folder) in deep.iter().enumerate() {
        let parent = depth.checked_sub(1).map(|above| deep[above]);
        folders.push(folder_row(*folder, ws, Some(project), parent, u));
    }

    exec(
        db,
        format!(
            "INSERT INTO acta.projects (id, workspace_id, name, slug, task_prefix, next_task_number, \
                 visibility, created_by_user_id, created_at, updated_at) \
             VALUES ('{project}', '{ws}', 'P', 'p', 'PP', 1, 'workspace', '{u}', now(), now()); \
             INSERT INTO acta.folders (id, workspace_id, project_id, parent_folder_id, name, \
                 created_by_user_id, created_at, updated_at) \
             VALUES {}; \
             UPDATE acta.folders SET parent_folder_id = '{}' WHERE id = '{}'; \
             INSERT INTO acta.documents (id, workspace_id, project_id, folder_id, title, created_by_user_id) \
             VALUES ('{loose_doc}', '{ws}', NULL, '{loose}', 'Loose', '{u}'), \
                    ('{bare_doc}', '{ws}', NULL, NULL, 'Bare', '{u}')",
            folders.join(", "),
            cycle[1],
            cycle[0],
        ),
    )
    .await;

    let placements = [
        (None, "RT"),
        (Some(inner), "IN"),
        (Some(cycle[1]), "CY"),
        (Some(deep[59]), "DC"),
        (Some(deep[62]), "DA"),
        (Some(deep[DEEP_CHAIN - 1]), "DB"),
    ];
    for (folder, prefix) in placements {
        exec(db, contents(ws, project, folder, u, prefix)).await;
    }

    let integration_key = PgApiKeyRepo {
        conn: db.conn().clone(),
    }
    .create_for_user(
        atlas_core::principal::UserId(u),
        NewApiKey {
            name: "path-parity-integration".to_string(),
            token_hash: "path-parity-integration-hash".to_string(),
            type_: ApiKeyType::Integration,
            expires_at: None,
            scopes: Vec::new(),
        },
    )
    .await
    .expect("seed integration key")
    .id
    .0;

    exec(
        db,
        format!(
            "INSERT INTO acta.saved_searches (id, workspace_id, name, query, owner_user_id) \
             VALUES ('{}', '{ws}', 'Search', 'q', '{u}'); \
             INSERT INTO acta.task_views (id, workspace_id, name, owner_user_id) \
             VALUES ('{}', '{ws}', 'View', '{u}'); \
             INSERT INTO acta.webhook_subscriptions (id, workspace_id, target_url, event_types, \
                 scope_type, encrypted_secret, secret_nonce, created_by_user_id) \
             VALUES ('{}', '{ws}', 'https://example.invalid/hook', ARRAY['task.created'], \
                 'workspace', '\\x00', '\\x00', '{u}'); \
             INSERT INTO acta.automation_rules (id, workspace_id, name, is_active, trigger_event_type, \
                 action_type, action_params, created_by_user_id, created_at, updated_at) \
             VALUES ('{}', '{ws}', 'Rule', true, 'external.github.push', 'create_task', \
                 '{{}}'::jsonb, '{u}', now(), now()); \
             INSERT INTO acta.integration_configs (id, workspace_id, integration, encrypted_secret, \
                 secret_nonce, integration_api_key_id, created_by_user_id) \
             VALUES ('{}', '{ws}', 'github', '\\x00', '\\x00', '{integration_key}', '{u}')",
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
        ),
    )
    .await;

    Seeded {
        owner: u,
        workspace: ws,
        cycle,
        deep,
    }
}

struct DeletionCase {
    table: &'static str,
    node: Uuid,
    attachment_probe: Option<Uuid>,
}

fn deletion_case(table: &'static str, node: Uuid, attachment_probe: Option<Uuid>) -> DeletionCase {
    DeletionCase {
        table,
        node,
        attachment_probe,
    }
}

async fn seed_deletion(db: &TestDb) -> Vec<DeletionCase> {
    let (u, ws) = seed_identity(db).await;
    let project = Uuid::now_v7();
    let (outer, inner, loose) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let (doc_folder, doc_bare) = (Uuid::now_v7(), Uuid::now_v7());
    let (board_folder, board_project) = (Uuid::now_v7(), Uuid::now_v7());
    let (column_folder, column_project) = (Uuid::now_v7(), Uuid::now_v7());
    let (task, subtask, task_project) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let (doc_comment, task_comment) = (Uuid::now_v7(), Uuid::now_v7());
    let (doc_attachment, task_attachment, comment_attachment, doc_comment_attachment) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    let (saved, view, webhook, automation, integration) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );

    exec(
        db,
        format!(
            "INSERT INTO acta.projects (id, workspace_id, name, slug, task_prefix, next_task_number, \
                 visibility, created_by_user_id, created_at, updated_at) \
             VALUES ('{project}', '{ws}', 'D', 'd', 'DP', 1, 'workspace', '{u}', now(), now()); \
             INSERT INTO acta.folders (id, workspace_id, project_id, parent_folder_id, name, \
                 created_by_user_id, created_at, updated_at) \
             VALUES ('{outer}', '{ws}', '{project}', NULL, 'Outer', '{u}', now(), now()), \
                    ('{inner}', '{ws}', '{project}', '{outer}', 'Inner', '{u}', now(), now()), \
                    ('{loose}', '{ws}', NULL, NULL, 'Loose', '{u}', now(), now()); \
             INSERT INTO acta.documents (id, workspace_id, project_id, folder_id, title, created_by_user_id) \
             VALUES ('{doc_folder}', '{ws}', '{project}', '{inner}', 'Folder doc', '{u}'), \
                    ('{doc_bare}', '{ws}', NULL, NULL, 'Bare doc', '{u}'); \
             INSERT INTO acta.boards (id, workspace_id, project_id, folder_id, name, created_by_user_id, \
                 created_at, updated_at) \
             VALUES ('{board_folder}', '{ws}', '{project}', '{inner}', 'Folder board', '{u}', now(), now()), \
                    ('{board_project}', '{ws}', '{project}', NULL, 'Project board', '{u}', now(), now()); \
             INSERT INTO acta.board_columns (id, workspace_id, board_id, name, position_key, \
                 created_by_user_id, created_at, updated_at) \
             VALUES ('{column_folder}', '{ws}', '{board_folder}', 'Todo', 'a0', '{u}', now(), now()), \
                    ('{column_project}', '{ws}', '{board_project}', 'Todo', 'a0', '{u}', now(), now()); \
             INSERT INTO acta.tasks (id, workspace_id, project_id, board_id, column_id, parent_task_id, \
                 readable_id, title, position_key, created_by_user_id, created_at, updated_at) \
             VALUES ('{task}', '{ws}', '{project}', '{board_folder}', '{column_folder}', NULL, \
                     'DP-1', 'Task', 'a0', '{u}', now(), now()), \
                    ('{subtask}', '{ws}', '{project}', '{board_folder}', '{column_folder}', '{task}', \
                     'DP-2', 'Subtask', 'a1', '{u}', now(), now()), \
                    ('{task_project}', '{ws}', '{project}', '{board_project}', '{column_project}', NULL, \
                     'DP-3', 'Project task', 'a0', '{u}', now(), now()); \
             INSERT INTO acta.comments (id, workspace_id, document_id, body, created_by_user_id, \
                 created_at, updated_at) \
             VALUES ('{doc_comment}', '{ws}', '{doc_folder}', 'Doc comment', '{u}', now(), now()); \
             INSERT INTO acta.comments (id, workspace_id, task_id, body, created_by_user_id, \
                 created_at, updated_at) \
             VALUES ('{task_comment}', '{ws}', '{task}', 'Task comment', '{u}', now(), now()); \
             INSERT INTO acta.attachments (id, workspace_id, document_id, file_name, content_type, \
                 size_bytes, sha256, created_by_user_id, created_at, updated_at) \
             VALUES ('{doc_attachment}', '{ws}', '{doc_folder}', 'doc.txt', 'text/plain', 1, 'dd', '{u}', now(), now()); \
             INSERT INTO acta.attachments (id, workspace_id, task_id, file_name, content_type, \
                 size_bytes, sha256, created_by_user_id, created_at, updated_at) \
             VALUES ('{task_attachment}', '{ws}', '{task}', 'task.txt', 'text/plain', 1, 'ta', '{u}', now(), now()); \
             INSERT INTO acta.attachments (id, workspace_id, comment_id, file_name, content_type, \
                 size_bytes, sha256, created_by_user_id, created_at, updated_at) \
             VALUES ('{comment_attachment}', '{ws}', '{task_comment}', 'comment.txt', 'text/plain', 1, 'ca', '{u}', now(), now()), \
                    ('{doc_comment_attachment}', '{ws}', '{doc_comment}', 'dc.txt', 'text/plain', 1, 'dc', '{u}', now(), now()); \
             INSERT INTO acta.saved_searches (id, workspace_id, name, query, owner_user_id) \
             VALUES ('{saved}', '{ws}', 'Search', 'q', '{u}'); \
             INSERT INTO acta.task_views (id, workspace_id, name, owner_user_id) \
             VALUES ('{view}', '{ws}', 'View', '{u}'); \
             INSERT INTO acta.webhook_subscriptions (id, workspace_id, target_url, event_types, \
                 scope_type, encrypted_secret, secret_nonce, created_by_user_id) \
             VALUES ('{webhook}', '{ws}', 'https://example.invalid/hook', ARRAY['task.created'], \
                 'workspace', '\\x00', '\\x00', '{u}'); \
             INSERT INTO acta.automation_rules (id, workspace_id, name, is_active, trigger_event_type, \
                 action_type, action_params, created_by_user_id, created_at, updated_at) \
             VALUES ('{automation}', '{ws}', 'Rule', true, 'external.github.push', 'create_task', \
                 '{{}}'::jsonb, '{u}', now(), now());",
        ),
    )
    .await;

    let integration_key = PgApiKeyRepo {
        conn: db.conn().clone(),
    }
    .create_for_user(
        atlas_core::principal::UserId(u),
        NewApiKey {
            name: "path-parity-integration".to_string(),
            token_hash: "path-parity-integration-hash".to_string(),
            type_: ApiKeyType::Integration,
            expires_at: None,
            scopes: Vec::new(),
        },
    )
    .await
    .expect("seed integration key")
    .id
    .0;
    exec(
        db,
        format!(
            "INSERT INTO acta.integration_configs (id, workspace_id, integration, encrypted_secret, \
                 secret_nonce, integration_api_key_id, created_by_user_id) \
             VALUES ('{integration}', '{ws}', 'github', '\\x00', '\\x00', '{integration_key}', '{u}')",
        ),
    )
    .await;

    vec![
        deletion_case("workspaces", ws, Some(doc_attachment)),
        deletion_case("projects", project, Some(doc_attachment)),
        deletion_case("folders", outer, Some(doc_attachment)),
        deletion_case("folders", inner, Some(doc_attachment)),
        deletion_case("folders", loose, Some(doc_attachment)),
        deletion_case("documents", doc_folder, Some(doc_attachment)),
        deletion_case("documents", doc_bare, Some(doc_attachment)),
        deletion_case("boards", board_folder, Some(task_attachment)),
        deletion_case("boards", board_project, Some(task_attachment)),
        deletion_case("tasks", task, Some(comment_attachment)),
        deletion_case("tasks", subtask, Some(task_attachment)),
        deletion_case("tasks", task_project, Some(task_attachment)),
        deletion_case("attachments", doc_attachment, Some(doc_attachment)),
        deletion_case("attachments", task_attachment, Some(task_attachment)),
        deletion_case("attachments", comment_attachment, Some(comment_attachment)),
        deletion_case(
            "attachments",
            doc_comment_attachment,
            Some(doc_comment_attachment),
        ),
        deletion_case("saved_searches", saved, Some(doc_attachment)),
        deletion_case("task_views", view, Some(doc_attachment)),
        deletion_case("webhook_subscriptions", webhook, Some(doc_attachment)),
        deletion_case("automation_rules", automation, Some(doc_attachment)),
        deletion_case("integration_configs", integration, Some(doc_attachment)),
        deletion_case("comments", task_comment, Some(comment_attachment)),
        deletion_case("comments", doc_comment, Some(doc_comment_attachment)),
    ]
}

fn provider(db: &TestDb) -> ActaResourceProvider<PgActaResourceStore> {
    ActaResourceProvider::new(
        PgActaResourceStore {
            conn: db.conn().clone(),
        },
        &Authorization {
            resource_kinds: Vec::new(),
            actions: Vec::new(),
            role_definitions: Vec::new(),
            role_definitions_v2: Vec::new(),
            principal_sets: Vec::new(),
            provider: true,
        },
    )
}

#[derive(Debug, FromQueryResult)]
struct PathRow {
    id: Uuid,
    path: Option<String>,
}

#[derive(Debug, FromQueryResult)]
struct LivePathRow {
    id: Uuid,
    path: Option<String>,
    live: bool,
}

/// Every row of `table` with its SQL path, NULL when it has none.
async fn sql_paths(db: &TestDb, kind: VisibleKind, table: &str) -> Vec<PathRow> {
    PathRow::find_by_statement(Statement::from_string(
        DatabaseBackend::Postgres,
        format!(
            "SELECT listed.id AS id, array_to_string({}, '/') AS path \
             FROM acta.{table} listed ORDER BY listed.id",
            path_sql(kind, "listed"),
        ),
    ))
    .all(db.conn())
    .await
    .unwrap_or_else(|error| panic!("{table}: path query failed: {error}"))
}

/// Every row of `table`, or only `only_id`, with its SQL path and liveness
/// condition.
async fn sql_live_paths(
    db: &TestDb,
    kind: VisibleKind,
    table: &str,
    only_id: Option<Uuid>,
) -> Vec<LivePathRow> {
    let filter = if only_id.is_some() {
        "WHERE listed.id = $1"
    } else {
        ""
    };
    let sql = format!(
        "SELECT listed.id AS id, array_to_string({}, '/') AS path, ({}) AS live \
         FROM acta.{table} listed {filter} ORDER BY listed.id",
        path_sql(kind, "listed"),
        liveness_sql(kind, "listed"),
    );
    let values: Vec<sea_orm::Value> = only_id.map(Into::into).into_iter().collect();
    LivePathRow::find_by_statement(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        sql,
        values,
    ))
    .all(db.conn())
    .await
    .unwrap_or_else(|error| panic!("{table}: live path query failed: {error}"))
}

#[tokio::test]
async fn liveness_sql_and_path_sql_match_the_provider_when_a_node_is_deleted() {
    let db = TestDb::create().await.expect("TestDb::create");
    let cases = seed_deletion(&db).await;
    let provider = provider(&db);
    let mut compared = 0usize;

    for case in cases {
        let table = case.table;
        let node = case.node;
        let toggle = |deleted: bool| {
            let sql = if deleted {
                format!("UPDATE acta.{table} SET deleted_at = now() WHERE id = $1")
            } else {
                format!("UPDATE acta.{table} SET deleted_at = NULL WHERE id = $1")
            };
            let conn = db.conn().clone();
            async move {
                conn.execute_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    sql,
                    [node.into()],
                ))
                .await
                .unwrap_or_else(|error| panic!("{table}/{node}: toggle failed: {error}"));
            }
        };
        toggle(true).await;

        let mut queried: Vec<(&'static str, Vec<LivePathRow>)> = Vec::new();
        let mut refs: Vec<ResourceRef> = Vec::new();
        for (kind, listed_table, ref_kind) in KINDS {
            let only = (listed_table == "attachments")
                .then_some(case.attachment_probe)
                .flatten();
            let rows = sql_live_paths(&db, kind, listed_table, only).await;
            refs.extend(
                rows.iter()
                    .map(|row| format!("acta::{ref_kind}::{}", row.id).parse().unwrap()),
            );
            queried.push((listed_table, rows));
        }
        let facts = provider.resource_facts(&refs).await.unwrap();
        let mut fact_iter = facts.iter();

        for (listed_table, rows) in &queried {
            for row in rows {
                let fact = fact_iter.next().expect("one fact per row");
                let exists = fact.existence == ResourceExistence::Exists;
                let sql_path = row.path.as_ref().map(|path| format!("acta::{path}"));
                assert_eq!(
                    row.live && sql_path.is_some(),
                    exists,
                    "{listed_table} row {} after deleting {table}/{node}: existence",
                    row.id
                );
                if row.path.is_some() {
                    assert_eq!(
                        row.live, exists,
                        "{listed_table} row {} after deleting {table}/{node}: liveness",
                        row.id
                    );
                }
                if exists {
                    assert_eq!(
                        sql_path,
                        fact.path.as_ref().map(ToString::to_string),
                        "{listed_table} row {} after deleting {table}/{node}: path",
                        row.id
                    );
                }
                compared += 1;
            }
        }

        toggle(false).await;
    }

    assert!(compared > 400, "only {compared} row checks compared");
    db.teardown().await.expect("teardown");
}

#[tokio::test]
async fn the_sql_path_of_every_row_is_the_path_the_provider_reports() {
    let db = TestDb::create().await.expect("TestDb::create");
    seed(&db).await;
    let provider = provider(&db);
    let mut compared = 0usize;
    let mut missing = 0usize;

    for (kind, table, ref_kind) in KINDS {
        let rows = sql_paths(&db, kind, table).await;
        let refs: Vec<ResourceRef> = rows
            .iter()
            .map(|row| format!("acta::{ref_kind}::{}", row.id).parse().unwrap())
            .collect();
        let facts = provider.resource_facts(&refs).await.unwrap();

        for (row, fact) in rows.iter().zip(&facts) {
            let reported = match fact.existence {
                ResourceExistence::Exists => fact.path.as_ref().map(ToString::to_string),
                ResourceExistence::Missing => None,
            };
            let sql = row.path.as_ref().map(|path| format!("acta::{path}"));

            assert_eq!(sql, reported, "{table} row {}", row.id);
            compared += 1;
            missing += usize::from(reported.is_none());
        }
    }

    assert!(compared > 90, "only {compared} rows compared");
    assert!(missing > 10, "only {missing} rows without a path");

    db.teardown().await.expect("teardown");
}

/// The named difference: `All` compiles to `TRUE` and never computes a
/// path, so a live folder that never reaches a root (a cycle, or past the
/// walk's depth) is still listed, while the provider reports it missing.
#[tokio::test]
async fn under_all_a_list_keeps_live_rows_the_provider_reports_missing() {
    let db = TestDb::create().await.expect("TestDb::create");
    let seeded = seed(&db).await;
    let rootless = [
        seeded.cycle[0],
        seeded.cycle[1],
        seeded.deep[DEEP_CHAIN - 1],
    ];

    let listed: Vec<Uuid> = PgVisibleListRepo {
        conn: db.conn().clone(),
    }
    .list_folders_v2(
        &WorkspaceCtx::new(
            WorkspaceId(seeded.workspace),
            Actor::User(UserAttributionId(seeded.owner)),
        ),
        &ListVisibility::All,
        None,
        Page {
            after_id: None,
            limit: 500,
        },
    )
    .await
    .unwrap()
    .into_iter()
    .map(|folder| folder.id.0)
    .collect();
    let refs: Vec<ResourceRef> = rootless
        .iter()
        .map(|id| format!("acta::folder::{id}").parse().unwrap())
        .collect();
    let facts = provider(&db).resource_facts(&refs).await.unwrap();

    for (id, fact) in rootless.iter().zip(&facts) {
        assert!(listed.contains(id), "{id} is listed under All");
        assert_eq!(fact.existence, ResourceExistence::Missing, "{id}");
    }

    db.teardown().await.expect("teardown");
}

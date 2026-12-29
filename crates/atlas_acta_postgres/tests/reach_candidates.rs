#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing
)]

//! Container-backed comparison for reachability narrowing: on a seeded world
//! of every readable Acta kind, `reachable_workspaces_v2` must return the
//! same live workspaces as applying the full V2 predicate over the whole
//! table of each kind plus the membership branch. Conjunctions cover the
//! creator-limit shape, where both sides carry grants.

use std::collections::BTreeSet;

use atlas_acta::ids::WorkspaceId;
use atlas_acta_postgres::repos::identity::{NewWorkspace, PgWorkspaceRepo, WorkspaceRepo};
use atlas_acta_postgres::repos::visible_lists::PgVisibleListRepo;
use atlas_acta_postgres::visibility_sql::{VisibleKind, liveness_sql, predicate_to_sql};
use atlas_core::principal::UserId;
use atlas_core::visibility::{ListVisibility, VisibilityGrant, VisibilityTarget};
use atlas_custos::entities::identity::{ApiKeyType, NewApiKey, NewUser};
use atlas_custos_postgres::repos::identity::{ApiKeyRepo, PgApiKeyRepo, PgUserRepo, UserRepo};
use atlas_test_db::TestDb;
use sea_orm::sea_query::ArrayType;
use sea_orm::{ConnectionTrait, DatabaseBackend, FromQueryResult, Statement, Value};
use uuid::Uuid;

const KINDS: [VisibleKind; 12] = [
    VisibleKind::Workspace,
    VisibleKind::Project,
    VisibleKind::Folder,
    VisibleKind::Document,
    VisibleKind::Board,
    VisibleKind::Task,
    VisibleKind::Attachment,
    VisibleKind::SavedSearch,
    VisibleKind::TaskView,
    VisibleKind::Webhook,
    VisibleKind::AutomationRule,
    VisibleKind::IntegrationConfig,
];

struct World {
    workspaces: [Uuid; 4],
    member: Uuid,
    projects: Vec<Uuid>,
    folders: Vec<Uuid>,
    child_folders: Vec<Uuid>,
    documents: Vec<Uuid>,
    boards: Vec<Uuid>,
    tasks: Vec<Uuid>,
    attachments: Vec<Uuid>,
    comments: Vec<Uuid>,
    saved_searches: Vec<Uuid>,
    task_views: Vec<Uuid>,
    webhooks: Vec<Uuid>,
    automation_rules: Vec<Uuid>,
    integrations: Vec<Uuid>,
    moved_document: Uuid,
}

async fn exec(db: &TestDb, sql: &str) {
    db.conn()
        .execute_unprepared(sql)
        .await
        .unwrap_or_else(|error| panic!("seed statement failed: {error}\n{sql}"));
}

async fn seed_user(db: &TestDb, name: &str) -> Uuid {
    PgUserRepo {
        conn: db.conn().clone(),
    }
    .create(NewUser {
        username: name.to_string(),
        display_name: name.to_string(),
        email: None,
        password_hash: None,
        is_root: false,
        is_system_admin: false,
    })
    .await
    .expect("seed user")
    .id
    .0
}

async fn seed_workspace(db: &TestDb, slug: &str) -> Uuid {
    let workspace = Uuid::now_v7();
    PgWorkspaceRepo {
        conn: db.conn().clone(),
    }
    .create(NewWorkspace {
        id: WorkspaceId(workspace),
        name: slug.to_string(),
        slug: slug.to_string(),
    })
    .await
    .expect("seed workspace");
    workspace
}

async fn seed_world(db: &TestDb) -> World {
    let owner = seed_user(db, "reach-candidates-owner").await;
    let member = seed_user(db, "reach-candidates-member").await;
    let mut workspaces = [Uuid::nil(); 4];
    for (index, workspace) in workspaces.iter_mut().enumerate() {
        *workspace = seed_workspace(db, &format!("reach-candidates-{index}")).await;
    }
    let deleted_workspace = seed_workspace(db, "reach-candidates-deleted").await;
    PgWorkspaceRepo {
        conn: db.conn().clone(),
    }
    .soft_delete(WorkspaceId(deleted_workspace))
    .await
    .expect("soft delete workspace");

    let integration_key = PgApiKeyRepo {
        conn: db.conn().clone(),
    }
    .create_for_user(
        UserId(owner),
        NewApiKey {
            name: "reach-candidates-integration".to_string(),
            token_hash: "reach-candidates-integration-hash".to_string(),
            type_: ApiKeyType::Integration,
            expires_at: None,
            scopes: Vec::new(),
        },
    )
    .await
    .expect("seed integration key")
    .id
    .0;

    let mut projects = Vec::new();
    let mut folders = Vec::new();
    let mut child_folders = Vec::new();
    let mut documents = Vec::new();
    let mut boards = Vec::new();
    let mut tasks = Vec::new();
    let mut attachments = Vec::new();
    let mut comments = Vec::new();
    let mut saved_searches = Vec::new();
    let mut task_views = Vec::new();
    let mut webhooks = Vec::new();
    let mut automation_rules = Vec::new();
    let mut integrations = Vec::new();

    let mut statements: Vec<String> = Vec::new();
    for (index, workspace) in workspaces.iter().enumerate() {
        let project = Uuid::now_v7();
        let folder = Uuid::now_v7();
        let child = Uuid::now_v7();
        let document = Uuid::now_v7();
        let board = Uuid::now_v7();
        let column = Uuid::now_v7();
        let task = Uuid::now_v7();
        let comment = Uuid::now_v7();
        let attachment = Uuid::now_v7();
        let saved = Uuid::now_v7();
        let view = Uuid::now_v7();
        let webhook = Uuid::now_v7();
        let rule = Uuid::now_v7();
        let integration = Uuid::now_v7();
        let prefix = format!("RC{index}");

        projects.push(project);
        folders.push(folder);
        child_folders.push(child);
        documents.push(document);
        boards.push(board);
        tasks.push(task);
        attachments.push(attachment);
        comments.push(comment);
        saved_searches.push(saved);
        task_views.push(view);
        webhooks.push(webhook);
        automation_rules.push(rule);
        integrations.push(integration);

        statements.push(format!(
            "INSERT INTO acta.projects (id, workspace_id, name, slug, task_prefix, next_task_number, \
                 visibility, created_by_user_id, created_at, updated_at) \
             VALUES ('{project}', '{workspace}', 'P{index}', 'p{index}', '{prefix}', 10, 'workspace', \
                 '{owner}', now(), now()); \
             INSERT INTO acta.folders (id, workspace_id, project_id, parent_folder_id, name, \
                 created_by_user_id, created_at, updated_at) \
             VALUES ('{folder}', '{workspace}', '{project}', NULL, 'F{index}', '{owner}', now(), now()), \
                    ('{child}', '{workspace}', '{project}', '{folder}', 'C{index}', '{owner}', now(), now()); \
             INSERT INTO acta.documents (id, workspace_id, project_id, folder_id, title, \
                 created_by_user_id, created_at, updated_at) \
             VALUES ('{document}', '{workspace}', '{project}', '{child}', 'D{index}', \
                 '{owner}', now(), now()); \
             INSERT INTO acta.boards (id, workspace_id, project_id, folder_id, name, \
                 created_by_user_id, created_at, updated_at) \
             VALUES ('{board}', '{workspace}', '{project}', NULL, 'B{index}', '{owner}', now(), now()); \
             INSERT INTO acta.board_columns (id, workspace_id, board_id, name, position_key, \
                 created_by_user_id, created_at, updated_at) \
             VALUES ('{column}', '{workspace}', '{board}', 'Todo', 'a0', '{owner}', now(), now()); \
             INSERT INTO acta.tasks (id, workspace_id, project_id, board_id, column_id, \
                 parent_task_id, readable_id, title, position_key, created_by_user_id, \
                 created_at, updated_at) \
             VALUES ('{task}', '{workspace}', '{project}', '{board}', '{column}', NULL, \
                 '{prefix}-1', 'Task', 'a0', '{owner}', now(), now()); \
             INSERT INTO acta.comments (id, workspace_id, document_id, body, created_by_user_id, \
                 created_at, updated_at) \
             VALUES ('{comment}', '{workspace}', '{document}', 'body', '{owner}', now(), now()); \
             INSERT INTO acta.attachments (id, workspace_id, document_id, comment_id, file_name, \
                 content_type, size_bytes, sha256, created_by_user_id, created_at, updated_at) \
             VALUES ('{attachment}', '{workspace}', '{document}', NULL, 'file.txt', 'text/plain', \
                 3, 'abc', '{owner}', now(), now()); \
             INSERT INTO acta.saved_searches (id, workspace_id, name, query, owner_user_id, \
                 created_at, updated_at) \
             VALUES ('{saved}', '{workspace}', 'Search{index}', 'q', '{owner}', now(), now()); \
             INSERT INTO acta.task_views (id, workspace_id, name, filters, owner_user_id, \
                 created_at, updated_at) \
             VALUES ('{view}', '{workspace}', 'View{index}', '{{}}', '{owner}', now(), now()); \
             INSERT INTO acta.webhook_subscriptions (id, workspace_id, target_url, event_types, \
                 scope_type, encrypted_secret, secret_nonce, created_by_user_id) \
             VALUES ('{webhook}', '{workspace}', 'https://example.invalid/hook', ARRAY['task.created'], \
                 'workspace', '\\x00', '\\x00', '{owner}'); \
             INSERT INTO acta.automation_rules (id, workspace_id, name, is_active, trigger_event_type, \
                 action_type, action_params, created_by_user_id, created_at, updated_at) \
             VALUES ('{rule}', '{workspace}', 'Rule{index}', true, 'external.github.push', 'create_task', \
                 '{{}}'::jsonb, '{owner}', now(), now()); \
             INSERT INTO acta.integration_configs (id, workspace_id, integration, encrypted_secret, \
                 secret_nonce, integration_api_key_id, created_by_user_id) \
             VALUES ('{integration}', '{workspace}', 'github', '\\x00', '\\x00', \
                 '{integration_key}', '{owner}')"
        ));
    }

    let moved_document = Uuid::now_v7();
    statements.push(format!(
        "INSERT INTO acta.documents (id, workspace_id, project_id, folder_id, title, \
             created_by_user_id, created_at, updated_at) \
         VALUES ('{moved_document}', '{}', '{}', '{}', 'Moved', '{owner}', now(), now()); \
         UPDATE acta.documents SET workspace_id = '{}', project_id = '{}', folder_id = NULL \
         WHERE id = '{moved_document}'; \
         INSERT INTO acta.workspace_memberships (id, workspace_id, user_id, role, created_at, updated_at) \
         VALUES ('{}', '{}', '{member}', 'member', now(), now())",
        workspaces[0],
        projects[0],
        child_folders[0],
        workspaces[1],
        projects[1],
        Uuid::now_v7(),
        workspaces[0],
    ));

    let deleted_document = Uuid::now_v7();
    statements.push(format!(
        "INSERT INTO acta.documents (id, workspace_id, project_id, folder_id, title, \
             created_by_user_id, created_at, updated_at, deleted_at) \
         VALUES ('{deleted_document}', '{}', '{}', NULL, 'Deleted', '{owner}', now(), now(), now())",
        workspaces[2], projects[2],
    ));

    exec(db, &statements.join("; ")).await;

    World {
        workspaces,
        member,
        projects,
        folders,
        child_folders,
        documents,
        boards,
        tasks,
        attachments,
        comments,
        saved_searches,
        task_views,
        webhooks,
        automation_rules,
        integrations,
        moved_document,
    }
}

fn table_of(kind: VisibleKind) -> &'static str {
    match kind {
        VisibleKind::Workspace => "workspaces",
        VisibleKind::Project => "projects",
        VisibleKind::Folder => "folders",
        VisibleKind::Document => "documents",
        VisibleKind::Board => "boards",
        VisibleKind::Task => "tasks",
        VisibleKind::Attachment => "attachments",
        VisibleKind::SavedSearch => "saved_searches",
        VisibleKind::TaskView => "task_views",
        VisibleKind::Webhook => "webhook_subscriptions",
        VisibleKind::AutomationRule => "automation_rules",
        VisibleKind::IntegrationConfig => "integration_configs",
    }
}

fn workspace_array(ids: &[Uuid]) -> Value {
    Value::Array(
        ArrayType::Uuid,
        Some(Box::new(
            ids.iter().map(|id| Value::Uuid(Some(*id))).collect(),
        )),
    )
}

#[derive(Debug, FromQueryResult)]
struct WorkspaceIdRow {
    workspace_id: Uuid,
}

async fn uuid_rows(db: &TestDb, sql: String, values: Vec<Value>) -> Vec<Uuid> {
    WorkspaceIdRow::find_by_statement(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        sql,
        values,
    ))
    .all(db.conn())
    .await
    .unwrap_or_else(|error| panic!("query failed: {error}"))
    .into_iter()
    .map(|row| row.workspace_id)
    .collect()
}

/// The live workspaces the full predicate over every table selects, plus
/// the membership branch, with no candidate narrowing.
async fn full_reach(
    db: &TestDb,
    member: Option<Uuid>,
    membership: &ListVisibility,
    kinds: &[(VisibleKind, ListVisibility)],
) -> BTreeSet<Uuid> {
    let mut ids: Vec<Uuid> = Vec::new();
    if let Some(member) = member {
        let mut values: Vec<Value> = vec![Value::from(member)];
        let predicate = predicate_to_sql(membership, VisibleKind::Workspace, "w", 2);
        values.extend(predicate.binds);
        let sql = format!(
            "SELECT DISTINCT reach_membership.workspace_id AS workspace_id \
             FROM acta.workspace_memberships reach_membership \
             JOIN acta.workspaces w ON w.id = reach_membership.workspace_id \
             WHERE reach_membership.user_id = $1 AND w.deleted_at IS NULL AND {}",
            predicate.where_clause
        );
        ids.extend(uuid_rows(db, sql, values).await);
    }
    for (kind, visibility) in kinds {
        if matches!(visibility, ListVisibility::Nothing) {
            continue;
        }
        let fragment = predicate_to_sql(visibility, *kind, "listed", 1);
        let liveness = liveness_sql(*kind, "listed");
        let column = if *kind == VisibleKind::Workspace {
            "listed.id"
        } else {
            "listed.workspace_id"
        };
        let sql = format!(
            "SELECT DISTINCT {column} AS workspace_id FROM acta.{} listed \
             WHERE {liveness} AND ({})",
            table_of(*kind),
            fragment.where_clause
        );
        ids.extend(uuid_rows(db, sql, fragment.binds).await);
    }
    ids.sort_unstable();
    ids.dedup();
    uuid_rows(
        db,
        "SELECT id AS workspace_id FROM acta.workspaces \
         WHERE deleted_at IS NULL AND id = ANY($1::uuid[])"
            .to_string(),
        vec![workspace_array(&ids)],
    )
    .await
    .into_iter()
    .collect()
}

fn all_kinds(visibility: &ListVisibility) -> Vec<(VisibleKind, ListVisibility)> {
    KINDS
        .into_iter()
        .map(|kind| (kind, visibility.clone()))
        .collect()
}

fn grant(target: VisibilityTarget, allow: bool) -> VisibilityGrant {
    VisibilityGrant { target, allow }
}

fn rules(grants: Vec<VisibilityGrant>, denies: Vec<VisibilityTarget>) -> ListVisibility {
    ListVisibility::Rules { grants, denies }
}

fn ref_target(kind: &str, id: Uuid) -> VisibilityTarget {
    VisibilityTarget::Ref(
        format!("acta::{kind}::{id}")
            .parse()
            .expect("valid ref target"),
    )
}

fn path_target(segments: &[(&str, Uuid)]) -> VisibilityTarget {
    let joined: Vec<String> = segments
        .iter()
        .map(|(kind, id)| format!("{kind}::{id}"))
        .collect();
    VisibilityTarget::Path(
        format!("acta::{}", joined.join("/"))
            .parse()
            .expect("valid path target"),
    )
}

fn selector_target(raw: &str) -> VisibilityTarget {
    VisibilityTarget::Selector(raw.parse().expect("valid selector target"))
}

async fn assert_narrowed_matches_full(
    db: &TestDb,
    repo: &PgVisibleListRepo,
    name: &str,
    member: Option<Uuid>,
    membership: &ListVisibility,
    kinds: Vec<(VisibleKind, ListVisibility)>,
) {
    let actual: BTreeSet<Uuid> = repo
        .reachable_workspaces_v2(member, membership, &kinds)
        .await
        .unwrap_or_else(|error| panic!("{name}: reach failed: {error}"))
        .into_iter()
        .map(|workspace| workspace.id.0)
        .collect();
    let expected = full_reach(db, member, membership, &kinds).await;
    assert_eq!(actual, expected, "{name}");
}

#[tokio::test]
async fn narrowed_reach_matches_full_predicate_for_rule_targets_and_denies() {
    let db = TestDb::create().await.expect("TestDb::create");
    let world = seed_world(&db).await;
    let repo = PgVisibleListRepo {
        conn: db.conn().clone(),
    };
    let w = world.workspaces;

    let cases: Vec<(&str, ListVisibility)> = vec![
        (
            "refs of every kind",
            rules(
                vec![
                    grant(ref_target("workspace", w[1]), true),
                    grant(ref_target("project", world.projects[1]), true),
                    grant(ref_target("folder", world.folders[2]), true),
                    grant(ref_target("document", world.documents[3]), true),
                    grant(ref_target("board", world.boards[0]), true),
                    grant(ref_target("task", world.tasks[2]), true),
                    grant(ref_target("attachment", world.attachments[1]), true),
                    grant(ref_target("comment", world.comments[3]), true),
                    grant(ref_target("saved_search", world.saved_searches[0]), true),
                    grant(ref_target("task_view", world.task_views[1]), true),
                    grant(ref_target("webhook", world.webhooks[2]), true),
                    grant(
                        ref_target("automation_rule", world.automation_rules[3]),
                        true,
                    ),
                    grant(
                        ref_target("integration_config", world.integrations[0]),
                        true,
                    ),
                    grant(ref_target("task", world.tasks[0]), false),
                ],
                Vec::new(),
            ),
        ),
        (
            "path grants",
            rules(
                vec![
                    grant(path_target(&[("workspace", w[0])]), true),
                    grant(
                        path_target(&[("workspace", w[1]), ("project", world.projects[1])]),
                        true,
                    ),
                    grant(
                        path_target(&[
                            ("workspace", w[2]),
                            ("project", world.projects[2]),
                            ("folder", world.folders[2]),
                        ]),
                        true,
                    ),
                    grant(
                        path_target(&[
                            ("workspace", w[3]),
                            ("project", world.projects[3]),
                            ("folder", world.folders[3]),
                            ("folder", world.child_folders[3]),
                            ("document", world.documents[3]),
                        ]),
                        true,
                    ),
                ],
                Vec::new(),
            ),
        ),
        (
            "selector grants",
            rules(
                vec![
                    grant(
                        selector_target(&format!("acta::workspace::{}/**", w[0])),
                        true,
                    ),
                    grant(
                        selector_target(&format!(
                            "acta::workspace::{}/project::{}",
                            w[1], world.projects[1]
                        )),
                        true,
                    ),
                    grant(
                        selector_target(&format!("acta::workspace::{}/*/**", w[2])),
                        true,
                    ),
                ],
                Vec::new(),
            ),
        ),
        (
            "wildcard-leading selector",
            rules(
                vec![
                    grant(selector_target("acta::*"), true),
                    grant(ref_target("task", world.tasks[1]), false),
                ],
                Vec::new(),
            ),
        ),
        (
            "non-workspace first selector segment",
            rules(
                vec![grant(
                    selector_target(&format!("acta::project::{}/**", world.projects[0])),
                    true,
                )],
                Vec::new(),
            ),
        ),
        (
            "enforced denies",
            rules(
                vec![
                    grant(ref_target("project", world.projects[0]), true),
                    grant(ref_target("task", world.tasks[1]), true),
                    grant(
                        selector_target(&format!("acta::workspace::{}/**", w[2])),
                        true,
                    ),
                    grant(ref_target("document", world.documents[3]), true),
                ],
                vec![
                    ref_target("workspace", w[0]),
                    ref_target("task", world.tasks[1]),
                    selector_target(&format!("acta::workspace::{}/**", w[2])),
                    ref_target("document", world.documents[3]),
                ],
            ),
        ),
        (
            "moved document reference",
            rules(
                vec![grant(ref_target("document", world.moved_document), true)],
                Vec::new(),
            ),
        ),
    ];

    for (name, visibility) in &cases {
        assert_narrowed_matches_full(
            &db,
            &repo,
            name,
            None,
            &ListVisibility::All,
            all_kinds(visibility),
        )
        .await;
    }

    let membership_deny = rules(
        vec![grant(selector_target("acta::**"), true)],
        vec![ref_target("workspace", w[0])],
    );
    let with_membership = rules(
        vec![
            grant(ref_target("workspace", w[3]), true),
            grant(ref_target("project", world.projects[2]), true),
        ],
        Vec::new(),
    );
    assert_narrowed_matches_full(
        &db,
        &repo,
        "membership with workspace deny and grants",
        Some(world.member),
        &membership_deny,
        all_kinds(&with_membership),
    )
    .await;

    db.teardown().await.expect("teardown");
}

#[tokio::test]
async fn narrowed_reach_matches_full_predicate_for_conjunctions_and_creator_limits() {
    let db = TestDb::create().await.expect("TestDb::create");
    let world = seed_world(&db).await;
    let repo = PgVisibleListRepo {
        conn: db.conn().clone(),
    };
    let w = world.workspaces;

    let conjunction = |left: ListVisibility, right: ListVisibility| {
        ListVisibility::And(Box::new(left), Box::new(right))
    };
    let workspace_set = |ids: &[Uuid]| {
        rules(
            ids.iter()
                .map(|id| grant(ref_target("workspace", *id), true))
                .collect(),
            Vec::new(),
        )
    };

    let cases: Vec<(&str, ListVisibility)> = vec![
        (
            "disjoint workspace conjunctions",
            conjunction(workspace_set(&[w[0]]), workspace_set(&[w[1]])),
        ),
        (
            "overlapping workspace conjunctions",
            conjunction(workspace_set(&[w[0], w[1]]), workspace_set(&[w[1], w[2]])),
        ),
        (
            "nested conjunctions",
            conjunction(
                conjunction(workspace_set(&[w[0], w[1]]), workspace_set(&[w[1], w[2]])),
                workspace_set(&[w[1], w[3]]),
            ),
        ),
        (
            "conjunction with all",
            conjunction(ListVisibility::All, workspace_set(&[w[1]])),
        ),
        (
            "conjunction with wildcard-leading selector",
            conjunction(
                rules(vec![grant(selector_target("acta::**"), true)], Vec::new()),
                workspace_set(&[w[2]]),
            ),
        ),
        (
            "conjunction of ref and path",
            conjunction(
                rules(
                    vec![grant(ref_target("task", world.tasks[0]), true)],
                    Vec::new(),
                ),
                rules(
                    vec![grant(
                        path_target(&[("workspace", w[0]), ("project", world.projects[0])]),
                        true,
                    )],
                    Vec::new(),
                ),
            ),
        ),
        (
            "conjunction with block and deny",
            conjunction(
                rules(
                    vec![
                        grant(ref_target("project", world.projects[1]), true),
                        grant(
                            selector_target(&format!("acta::workspace::{}/**", w[1])),
                            true,
                        ),
                        grant(ref_target("task", world.tasks[1]), false),
                    ],
                    vec![ref_target("document", world.documents[1])],
                ),
                rules(
                    vec![
                        grant(ref_target("folder", world.folders[1]), true),
                        grant(ref_target("task", world.tasks[2]), true),
                    ],
                    vec![ref_target("workspace", w[1])],
                ),
            ),
        ),
        (
            "creator limit over workspace and project targets",
            conjunction(
                rules(
                    vec![
                        grant(ref_target("project", world.projects[0]), true),
                        grant(ref_target("task", world.tasks[2]), true),
                        grant(ref_target("document", world.documents[3]), true),
                    ],
                    Vec::new(),
                ),
                rules(
                    vec![
                        grant(ref_target("workspace", w[2]), true),
                        grant(ref_target("project", world.projects[3]), true),
                    ],
                    Vec::new(),
                ),
            ),
        ),
    ];

    for (name, visibility) in &cases {
        assert_narrowed_matches_full(
            &db,
            &repo,
            name,
            None,
            &ListVisibility::All,
            all_kinds(visibility),
        )
        .await;
    }

    let creator_limit = conjunction(
        rules(
            vec![
                grant(ref_target("task", world.tasks[1]), true),
                grant(ref_target("project", world.projects[2]), true),
            ],
            Vec::new(),
        ),
        rules(
            vec![
                grant(ref_target("workspace", w[1]), true),
                grant(ref_target("project", world.projects[2]), true),
            ],
            Vec::new(),
        ),
    );
    assert_narrowed_matches_full(
        &db,
        &repo,
        "creator limit over membership",
        Some(world.member),
        &ListVisibility::All,
        all_kinds(&creator_limit),
    )
    .await;

    db.teardown().await.expect("teardown");
}

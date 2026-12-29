#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! `related-title-leaks` T3: `m20260925_000060_acta_reindex_subtask_parents`
//! round-trip, idempotency, and missing-pgvector behavior.

mod support;

use std::sync::Arc;

use async_trait::async_trait;
use atlas_acta::actor::WorkspaceCtx;
use atlas_acta::entities::boards_tasks::{NewBoard, NewTask, PositionBetween};
use atlas_acta::entities::workspace_core::NewProject;
use atlas_acta::ids::{BoardId, ColumnId, ProjectId, WorkspaceId};
use atlas_acta::permissions::Visibility;
use atlas_acta::semantic_search::{
    EmbeddingInput, EmbeddingProvider, ResourceKind, SemanticSearchSource,
};
use atlas_acta_postgres::repos::boards_tasks::{BoardRepo, PgBoardRepo};
use atlas_acta_postgres::repos::search_index_queue::PgSearchIndexQueueRepo;
use atlas_acta_postgres::repos::semantic_search::PgSemanticIndexWriter;
use atlas_core::error::DomainError;
use atlas_server::persistence::migrator::ComposedMigrator;
use atlas_server::persistence::repos::{PgProjectRepo, ProjectRepo};
use atlas_server::semantic_indexer::chunk_semantic_text;
use atlas_server::services::TaskService;
use sea_orm::{ConnectionTrait, DatabaseBackend, FromQueryResult, Statement};
use sea_orm_migration::prelude::MigratorTrait;
use support::TestDb;
use uuid::Uuid;

const MIGRATION: &str = "m20260925_000060_acta_reindex_subtask_parents";

fn steps_before_migration() -> u32 {
    let historical = migration::Migrator::migrations().len();
    let custos = atlas_custos_postgres::migrations::custos_new().len();
    let acta = atlas_acta_postgres::migrations::acta_new();
    let offset = acta
        .iter()
        .position(|migration| migration.name() == MIGRATION)
        .expect("the related-title-leaks migration is present in acta_new()");
    (historical + custos + offset) as u32
}

fn migration() -> Box<dyn sea_orm_migration::prelude::MigrationTrait> {
    atlas_acta_postgres::migrations::acta_new()
        .into_iter()
        .find(|migration| migration.name() == MIGRATION)
        .expect("migration present in acta_new()")
}

struct FixedEmbeddingProvider;

#[async_trait]
impl EmbeddingProvider for FixedEmbeddingProvider {
    async fn embed(&self, inputs: &[EmbeddingInput]) -> Result<Vec<Vec<f32>>, DomainError> {
        Ok(inputs
            .iter()
            .map(|_| {
                let mut vector = vec![0.0_f32; 1536];
                if let Some(value) = vector.first_mut() {
                    *value = 1.0;
                }
                vector
            })
            .collect())
    }

    fn model(&self) -> &str {
        "related-title-leaks-migration-test"
    }

    fn dimensions(&self) -> usize {
        1536
    }
}

struct ProjectIds {
    project_id: ProjectId,
    board_id: BoardId,
    column_id: ColumnId,
}

async fn seed_project(db: &TestDb, ctx: &WorkspaceCtx, slug: &str, prefix: &str) -> ProjectIds {
    let project = PgProjectRepo {
        conn: db.conn().clone(),
    }
    .create(
        ctx,
        NewProject {
            name: slug.to_owned(),
            slug: slug.to_owned(),
            task_prefix: prefix.to_owned(),
            visibility: Visibility::Private,
        },
    )
    .await
    .expect("seed project");

    let board = PgBoardRepo::new(db.conn().clone())
        .create_board(
            ctx,
            NewBoard {
                folder_id: None,
                project_id: project.id,
                name: "Board".to_owned(),
            },
        )
        .await
        .expect("seed board");
    let column = PgBoardRepo::new(db.conn().clone())
        .add_column(
            ctx,
            board.id,
            "Backlog".to_owned(),
            None,
            PositionBetween {
                before: None,
                after: None,
            },
        )
        .await
        .expect("seed column");

    ProjectIds {
        project_id: project.id,
        board_id: board.id,
        column_id: column.id,
    }
}

async fn create_task(
    tasks: &TaskService,
    ctx: &WorkspaceCtx,
    ids: &ProjectIds,
    title: &str,
    parent: Option<atlas_acta::ids::TaskId>,
) -> atlas_acta::entities::boards_tasks::Task {
    let new = NewTask {
        project_id: ids.project_id,
        board_id: ids.board_id,
        column_id: ids.column_id,
        title: title.to_owned(),
        description: "migration test description".to_owned(),
        priority: None,
        due_date: None,
        estimate: None,
        labels: vec![],
        properties: None,
        position: PositionBetween {
            before: None,
            after: None,
        },
    };
    match parent {
        Some(parent_id) => {
            tasks
                .create_with_references_under(ctx, new, Some(parent_id), vec![])
                .await
                .expect("create sub-task")
                .task
        }
        None => tasks.create(ctx, new).await.expect("create task"),
    }
}

async fn index_resources(
    db: &TestDb,
    workspace_id: WorkspaceId,
    resources: &[(ResourceKind, Uuid)],
) {
    let writer = PgSemanticIndexWriter::new(db.conn().clone(), Arc::new(FixedEmbeddingProvider));
    let mut chunks = Vec::new();
    for (kind, resource_id) in resources {
        let source = match kind {
            ResourceKind::Task => SemanticSearchSource::Aggregate,
            ResourceKind::Document => SemanticSearchSource::Content,
        };
        chunks.extend(chunk_semantic_text(
            workspace_id,
            *kind,
            *resource_id,
            source,
            "stale parent aggregate text",
            1500,
        ));
    }
    writer.index_chunks(&chunks).await.expect("index chunks");
}

async fn clear_queue(db: &TestDb) {
    db.conn()
        .execute_unprepared("DELETE FROM acta.search_index_queue")
        .await
        .expect("clear search_index_queue");
}

#[derive(Debug, FromQueryResult)]
struct EmbeddingState {
    stale: bool,
}

async fn embedding_by_resource(db: &TestDb, resource_id: Uuid) -> Vec<EmbeddingState> {
    EmbeddingState::find_by_statement(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT stale_at IS NOT NULL AS stale FROM acta.search_embeddings \
         WHERE resource_id = $1 ORDER BY chunk_ordinal",
        vec![resource_id.into()],
    ))
    .all(db.conn())
    .await
    .expect("read search_embeddings")
}

#[derive(Debug, FromQueryResult)]
struct CountRow {
    count: i64,
}

async fn embedding_count(db: &TestDb, resource_id: Uuid) -> i64 {
    CountRow::find_by_statement(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT count(*)::bigint AS count FROM acta.search_embeddings WHERE resource_id = $1",
        vec![resource_id.into()],
    ))
    .one(db.conn())
    .await
    .expect("count embeddings")
    .expect("count row")
    .count
}

#[derive(Debug, FromQueryResult)]
struct QueueState {
    attempt_count: i32,
    locked: bool,
    has_error: bool,
    due_now: bool,
}

async fn queue_state(db: &TestDb, resource_id: Uuid) -> Option<QueueState> {
    QueueState::find_by_statement(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT attempt_count, locked_until IS NOT NULL AS locked, \
                last_error IS NOT NULL AS has_error, next_attempt_at <= now() AS due_now \
         FROM acta.search_index_queue \
         WHERE resource_kind = 'task' AND resource_id = $1",
        vec![resource_id.into()],
    ))
    .one(db.conn())
    .await
    .expect("read queue state")
}

async fn queue_count(db: &TestDb, resource_id: Uuid) -> i64 {
    CountRow::find_by_statement(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT count(*)::bigint AS count FROM acta.search_index_queue \
         WHERE resource_kind = 'task' AND resource_id = $1",
        vec![resource_id.into()],
    ))
    .one(db.conn())
    .await
    .expect("count queue rows")
    .expect("count row")
    .count
}

#[tokio::test]
async fn migration_marks_indexed_parent_stale_and_upserts_queue_row() {
    let db = TestDb::create_with_migration_steps(Some(steps_before_migration()))
        .await
        .expect("TestDb paused before the migration");
    let (workspace, owner) = support::seed_workspace(&db, "rlm-parent").await;
    let ctx = support::ctx(&workspace, &owner);
    let parent_project = seed_project(&db, &ctx, "rlm-parent-project", "RLP").await;
    let child_project = seed_project(&db, &ctx, "rlm-child-project", "RLC").await;
    let tasks = TaskService::new(db.conn().clone());

    let parent = create_task(&tasks, &ctx, &parent_project, "Parent", None).await;
    let _child = create_task(
        &tasks,
        &ctx,
        &child_project,
        "Foreign child",
        Some(parent.id),
    )
    .await;
    let document_id = Uuid::now_v7();
    index_resources(
        &db,
        workspace.id,
        &[
            (ResourceKind::Task, parent.id.0),
            (ResourceKind::Document, document_id),
        ],
    )
    .await;
    assert_eq!(embedding_count(&db, parent.id.0).await, 1);
    clear_queue(&db).await;

    PgSearchIndexQueueRepo::enqueue_task_in(db.conn(), workspace.id, parent.id)
        .await
        .expect("seed queue row");
    db.conn()
        .execute_unprepared(&format!(
            "UPDATE acta.search_index_queue \
             SET attempt_count = 3, next_attempt_at = now() + interval '1 hour', \
                 locked_until = now() + interval '1 hour', last_error = 'previous failure' \
             WHERE resource_id = '{}'",
            parent.id.0
        ))
        .await
        .expect("age queue row");

    ComposedMigrator::up(db.conn(), Some(1))
        .await
        .expect("apply the migration");

    let parent_rows = embedding_by_resource(&db, parent.id.0).await;
    assert_eq!(
        embedding_count(&db, parent.id.0).await,
        1,
        "no embedding row is deleted"
    );
    assert!(
        parent_rows.iter().all(|row| row.stale),
        "the parent's stored chunks must be marked stale"
    );
    let document_rows = embedding_by_resource(&db, document_id).await;
    assert!(
        document_rows.iter().all(|row| !row.stale),
        "document chunks are untouched"
    );

    let state = queue_state(&db, parent.id.0)
        .await
        .expect("parent must be enqueued");
    assert_eq!(state.attempt_count, 0, "upsert resets attempt_count");
    assert!(!state.locked, "upsert clears locked_until");
    assert!(!state.has_error, "upsert clears last_error");
    assert!(state.due_now, "upsert resets next_attempt_at to now");

    migration()
        .up(&sea_orm_migration::SchemaManager::new(db.conn()))
        .await
        .expect("re-applying up must be idempotent");
    assert_eq!(embedding_count(&db, parent.id.0).await, 1);
    assert_eq!(
        queue_count(&db, parent.id.0).await,
        1,
        "repeat enqueue coalesces onto one row"
    );
    assert!(
        embedding_by_resource(&db, parent.id.0)
            .await
            .iter()
            .all(|row| row.stale)
    );

    db.teardown().await;
}

#[tokio::test]
async fn migration_reindexes_an_indexed_task_whose_foreign_child_was_detached() {
    let db = TestDb::create_with_migration_steps(Some(steps_before_migration()))
        .await
        .expect("TestDb paused before the migration");
    let (workspace, owner) = support::seed_workspace(&db, "rlm-detached").await;
    let ctx = support::ctx(&workspace, &owner);
    let parent_project = seed_project(&db, &ctx, "rlm-detached-parent", "RDP").await;
    let child_project = seed_project(&db, &ctx, "rlm-detached-child", "RDC").await;
    let tasks = TaskService::new(db.conn().clone());

    let parent = create_task(&tasks, &ctx, &parent_project, "Parent", None).await;
    let child = create_task(
        &tasks,
        &ctx,
        &child_project,
        "Foreign child",
        Some(parent.id),
    )
    .await;
    tasks
        .promote_subtask(&ctx, child.id)
        .await
        .expect("detach the foreign child");
    index_resources(&db, workspace.id, &[(ResourceKind::Task, parent.id.0)]).await;
    clear_queue(&db).await;

    ComposedMigrator::up(db.conn(), Some(1))
        .await
        .expect("apply the migration");

    assert!(
        embedding_by_resource(&db, parent.id.0)
            .await
            .iter()
            .all(|row| row.stale),
        "a task that could have been a parent must be reindexed even after detach"
    );
    assert!(
        queue_state(&db, parent.id.0).await.is_some(),
        "the detached parent's task must be enqueued"
    );

    db.teardown().await;
}

#[tokio::test]
async fn migration_succeeds_without_search_embeddings_and_stays_idempotent() {
    let db = TestDb::create_with_migration_steps(Some(steps_before_migration()))
        .await
        .expect("TestDb paused before the migration");
    let (workspace, owner) = support::seed_workspace(&db, "rlm-no-vector").await;
    let ctx = support::ctx(&workspace, &owner);
    let parent_project = seed_project(&db, &ctx, "rlm-no-vector-parent", "RNP").await;
    let child_project = seed_project(&db, &ctx, "rlm-no-vector-child", "RNC").await;
    let tasks = TaskService::new(db.conn().clone());

    let parent = create_task(&tasks, &ctx, &parent_project, "Parent", None).await;
    let _child = create_task(
        &tasks,
        &ctx,
        &child_project,
        "Foreign child",
        Some(parent.id),
    )
    .await;
    clear_queue(&db).await;
    db.conn()
        .execute_unprepared("DROP TABLE acta.search_embeddings")
        .await
        .expect("drop optional search_embeddings table");

    ComposedMigrator::up(db.conn(), Some(1))
        .await
        .expect("migration must succeed without pgvector's table");
    assert!(
        queue_state(&db, parent.id.0).await.is_some(),
        "live foreign parents are still enqueued without search_embeddings"
    );

    migration()
        .up(&sea_orm_migration::SchemaManager::new(db.conn()))
        .await
        .expect("repeat up without search_embeddings must be idempotent");
    assert_eq!(queue_count(&db, parent.id.0).await, 1);

    db.teardown().await;
}

#[tokio::test]
async fn migration_down_is_a_safe_noop() {
    let db = TestDb::create_with_migration_steps(Some(steps_before_migration()))
        .await
        .expect("TestDb paused before the migration");
    let (workspace, owner) = support::seed_workspace(&db, "rlm-down").await;
    let ctx = support::ctx(&workspace, &owner);
    let parent_project = seed_project(&db, &ctx, "rlm-down-parent", "RDN").await;
    let tasks = TaskService::new(db.conn().clone());

    let parent = create_task(&tasks, &ctx, &parent_project, "Parent", None).await;
    index_resources(&db, workspace.id, &[(ResourceKind::Task, parent.id.0)]).await;
    clear_queue(&db).await;
    db.conn()
        .execute_unprepared(&format!(
            "INSERT INTO acta.search_index_queue \
             (id, workspace_id, resource_kind, resource_id, enqueued_at, attempt_count, \
              next_attempt_at, locked_until, last_error) \
             VALUES (gen_random_uuid(), '{}', 'task', '{}', now(), 0, now(), NULL, NULL)",
            workspace.id.0, parent.id.0
        ))
        .await
        .expect("seed queue row");

    ComposedMigrator::up(db.conn(), Some(1))
        .await
        .expect("apply the migration");
    assert_eq!(embedding_count(&db, parent.id.0).await, 1);
    assert!(queue_state(&db, parent.id.0).await.is_some());

    ComposedMigrator::down(db.conn(), Some(1))
        .await
        .expect("down must be safe");
    assert_eq!(
        embedding_count(&db, parent.id.0).await,
        1,
        "down leaves stored embeddings in place"
    );
    assert!(
        queue_state(&db, parent.id.0).await.is_some(),
        "down leaves queued work in place"
    );

    db.teardown().await;
}

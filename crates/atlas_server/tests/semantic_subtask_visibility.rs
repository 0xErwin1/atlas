#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! A task's semantic index carries only the sub-tasks that share its board and
//! project, while every sub-task remains indexed as a resource of its own.

mod support;

use async_trait::async_trait;
use atlas_acta::actor::WorkspaceCtx;
use atlas_acta::entities::boards_tasks::{
    NewBoard, NewTask, NewTaskChecklistItem, PositionBetween,
};
use atlas_acta::entities::workspace_core::NewProject;
use atlas_acta::permissions::Visibility;
use atlas_acta::semantic_search::{
    EmbeddingInput, EmbeddingProvider, ResourceKind, SemanticSearchQuery, SemanticSearchRepo,
    SemanticSearchTypeFilter,
};
use atlas_acta_postgres::repos::boards_tasks::{BoardRepo, PgBoardRepo};
use atlas_acta_postgres::repos::semantic_search::{PgSemanticIndexWriter, PgSemanticSearchRepo};
use atlas_core::error::DomainError;
use atlas_core::principal::Principal;
use atlas_server::persistence::repos::{PgProjectRepo, PgSemanticIndexer, ProjectRepo};
use atlas_server::search_indexer::SearchIndexWorker;
use atlas_server::services::TaskService;
use sea_orm::{DatabaseBackend, FromQueryResult, Statement};
use std::sync::Arc;
use uuid::Uuid;

struct MarkerEmbeddingProvider;

#[async_trait]
impl EmbeddingProvider for MarkerEmbeddingProvider {
    async fn embed(&self, inputs: &[EmbeddingInput]) -> Result<Vec<Vec<f32>>, DomainError> {
        Ok(inputs
            .iter()
            .map(|input| {
                let mut vector = vec![0.0_f32; 1536];
                let axis = if input.text.contains("crossboardsecretmarker") {
                    0
                } else {
                    1
                };
                if let Some(value) = vector.get_mut(axis) {
                    *value = 1.0;
                }
                vector
            })
            .collect())
    }

    fn model(&self) -> &str {
        "semantic-subtask-visibility-test"
    }

    fn dimensions(&self) -> usize {
        1536
    }
}

#[derive(Debug, FromQueryResult)]
struct EmbeddingRow {
    excerpt: String,
}

async fn embedding_rows(db: &support::TestDb, resource_id: Uuid) -> Vec<EmbeddingRow> {
    EmbeddingRow::find_by_statement(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT excerpt FROM acta.search_embeddings \
         WHERE resource_id = $1 ORDER BY chunk_ordinal",
        vec![resource_id.into()],
    ))
    .all(db.conn())
    .await
    .expect("read search_embeddings")
}

struct ProjectIds {
    project_id: atlas_acta::ids::ProjectId,
    board_id: atlas_acta::ids::BoardId,
    column_id: atlas_acta::ids::ColumnId,
}

async fn seed_project(
    db: &support::TestDb,
    ctx: &WorkspaceCtx,
    slug: &str,
    prefix: &str,
) -> ProjectIds {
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

#[tokio::test]
async fn cross_board_subtask_text_stays_out_of_parent_index_and_subtask_stays_indexed()
-> Result<(), Box<dyn std::error::Error>> {
    let db = support::TestDb::create().await.expect("TestDb::create");
    let (workspace, owner) = support::seed_workspace(&db, "semantic-subtask-visibility").await;
    let ctx = support::ctx(&workspace, &owner);
    let parent_project = seed_project(&db, &ctx, "parent-project", "PAR").await;
    let child_project = seed_project(&db, &ctx, "child-project", "CHD").await;
    let tasks = TaskService::new(db.conn().clone());

    let parent = tasks
        .create(
            &ctx,
            NewTask {
                project_id: parent_project.project_id,
                board_id: parent_project.board_id,
                column_id: parent_project.column_id,
                title: "Parent task".to_owned(),
                description: "parent visible marker".to_owned(),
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
        .await?;

    let same_board_child = tasks
        .create_with_references_under(
            &ctx,
            NewTask {
                project_id: parent_project.project_id,
                board_id: parent_project.board_id,
                column_id: parent_project.column_id,
                title: "Same board child".to_owned(),
                description: "sameboardmarker".to_owned(),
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
            Some(parent.id),
            vec![],
        )
        .await?
        .task;

    let cross_board_child = tasks
        .create_with_references_under(
            &ctx,
            NewTask {
                project_id: child_project.project_id,
                board_id: child_project.board_id,
                column_id: child_project.column_id,
                title: "Hidden cross board child".to_owned(),
                description: "crossboardsecretmarker".to_owned(),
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
            Some(parent.id),
            vec![],
        )
        .await?
        .task;

    tasks
        .add_checklist_item(
            &ctx,
            NewTaskChecklistItem {
                task_id: cross_board_child.id,
                title: "crossboardchecklistmarker".to_owned(),
                position: PositionBetween {
                    before: None,
                    after: None,
                },
            },
        )
        .await?;

    let provider = Arc::new(MarkerEmbeddingProvider);
    let writer = Arc::new(PgSemanticIndexWriter::new(
        db.conn().clone(),
        provider.clone(),
    ));
    let indexer = Arc::new(PgSemanticIndexer::new(db.conn().clone(), writer));
    SearchIndexWorker::new(
        db.conn().clone(),
        indexer,
        std::time::Duration::from_millis(50),
        16,
    )
    .drain_once()
    .await?;

    let parent_rows = embedding_rows(&db, parent.id.0).await;
    assert!(!parent_rows.is_empty(), "parent task must be indexed");
    let parent_text = parent_rows
        .iter()
        .map(|row| row.excerpt.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        parent_text.contains("sameboardmarker"),
        "same-board subtask text stays part of the parent aggregate: {parent_text:?}"
    );
    assert!(
        parent_text.contains(&same_board_child.readable_id),
        "same-board subtask readable id stays present: {parent_text:?}"
    );
    for hidden in [
        cross_board_child.readable_id.clone(),
        cross_board_child.title.clone(),
        "crossboardsecretmarker".to_owned(),
        "crossboardchecklistmarker".to_owned(),
    ] {
        assert!(
            !parent_text.contains(&hidden),
            "parent index must not contain cross-board subtask text {hidden:?}: {parent_text:?}"
        );
    }

    let child_rows = embedding_rows(&db, cross_board_child.id.0).await;
    assert!(
        !child_rows.is_empty(),
        "sub-task must keep its own indexed resource"
    );
    let child_text = child_rows
        .iter()
        .map(|row| row.excerpt.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(child_text.contains("crossboardsecretmarker"));

    let repo = PgSemanticSearchRepo::new(db.conn().clone(), provider);
    let hits = repo
        .search(&SemanticSearchQuery::new(
            workspace.id,
            Principal::User(owner.id),
            "crossboardsecretmarker".to_owned(),
            SemanticSearchTypeFilter::tasks(),
            10,
            None,
            false,
            true,
            true,
        ))
        .await?;
    let child_hit = hits
        .iter()
        .find(|hit| hit.id == cross_board_child.id.0)
        .expect("sub-task stays findable by itself in semantic search");
    assert_eq!(child_hit.kind, ResourceKind::Task);
    assert!(child_hit.excerpt.contains("crossboardsecretmarker"));
    if let Some(parent_hit) = hits.iter().find(|hit| hit.id == parent.id.0) {
        assert!(
            !parent_hit.excerpt.contains("crossboardsecretmarker"),
            "parent search hit must not expose cross-board subtask text: {:?}",
            parent_hit.excerpt
        );
    }

    db.teardown().await;
    Ok(())
}

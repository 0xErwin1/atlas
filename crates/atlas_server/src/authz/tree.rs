//! Bulk descendant lookups and authorization questions for tree operations.

use sea_orm::{DatabaseBackend, DatabaseConnection, FromQueryResult, Statement};

use atlas_acta::ids::{BoardId, FolderId, ProjectId, TaskId, WorkspaceId};
use atlas_core::ids::{ActionId, ResourceRef};
use uuid::Uuid;

use crate::authz::authorized::{acta_core_action, acta_core_ref};
use crate::error::ApiError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TreeItem {
    pub(crate) kind: String,
    pub(crate) id: Uuid,
}

#[derive(FromQueryResult)]
struct TreeRow {
    kind: String,
    id: Uuid,
}

pub(crate) async fn folder_tree(
    db: &DatabaseConnection,
    workspace_id: WorkspaceId,
    folder_id: FolderId,
) -> Result<Vec<TreeItem>, ApiError> {
    query(
        db,
        r#"
        WITH RECURSIVE tree_folders AS (
            SELECT id FROM acta.folders
            WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL
          UNION ALL
            SELECT child.id FROM acta.folders child
            JOIN tree_folders parent ON child.parent_folder_id = parent.id
            WHERE child.workspace_id = $1 AND child.deleted_at IS NULL
        ), tree_boards AS (
            SELECT id FROM acta.boards
            WHERE workspace_id = $1 AND deleted_at IS NULL
              AND folder_id IN (SELECT id FROM tree_folders)
        ), tree_documents AS (
            SELECT id FROM acta.documents
            WHERE workspace_id = $1 AND deleted_at IS NULL
              AND folder_id IN (SELECT id FROM tree_folders)
        ), tree_tasks AS (
            SELECT id FROM acta.tasks
            WHERE workspace_id = $1 AND deleted_at IS NULL
              AND board_id IN (SELECT id FROM tree_boards)
        ), tree_comments AS (
            SELECT id FROM acta.comments
            WHERE workspace_id = $1 AND deleted_at IS NULL
              AND (document_id IN (SELECT id FROM tree_documents)
                   OR task_id IN (SELECT id FROM tree_tasks))
        )
        SELECT 'folder' AS kind, id FROM tree_folders
        UNION ALL SELECT 'document', id FROM tree_documents
        UNION ALL SELECT 'board', id FROM tree_boards
        UNION ALL SELECT 'task', id FROM tree_tasks
        UNION ALL SELECT 'comment', id FROM tree_comments
        UNION ALL SELECT 'attachment', id FROM acta.attachments
        WHERE workspace_id = $1 AND deleted_at IS NULL
          AND (document_id IN (SELECT id FROM tree_documents)
               OR task_id IN (SELECT id FROM tree_tasks)
               OR comment_id IN (SELECT id FROM tree_comments))
        "#,
        [workspace_id.0.into(), folder_id.0.into()],
    )
    .await
}

pub(crate) async fn project_tree(
    db: &DatabaseConnection,
    workspace_id: WorkspaceId,
    project_id: ProjectId,
) -> Result<Vec<TreeItem>, ApiError> {
    query(
        db,
        r#"
        WITH RECURSIVE tree_folders AS (
            SELECT id FROM acta.folders
            WHERE workspace_id = $1 AND project_id = $2 AND deleted_at IS NULL
          UNION ALL
            SELECT child.id FROM acta.folders child
            JOIN tree_folders parent ON child.parent_folder_id = parent.id
            WHERE child.workspace_id = $1 AND child.deleted_at IS NULL
        ), tree_boards AS (
            SELECT id FROM acta.boards
            WHERE workspace_id = $1 AND deleted_at IS NULL
              AND (project_id = $2 OR folder_id IN (SELECT id FROM tree_folders))
        ), tree_documents AS (
            SELECT id FROM acta.documents
            WHERE workspace_id = $1 AND deleted_at IS NULL
              AND (project_id = $2 OR folder_id IN (SELECT id FROM tree_folders))
        ), tree_tasks AS (
            SELECT id FROM acta.tasks
            WHERE workspace_id = $1 AND deleted_at IS NULL
              AND board_id IN (SELECT id FROM tree_boards)
        ), tree_comments AS (
            SELECT id FROM acta.comments
            WHERE workspace_id = $1 AND deleted_at IS NULL
              AND (document_id IN (SELECT id FROM tree_documents)
                   OR task_id IN (SELECT id FROM tree_tasks))
        )
        SELECT 'project' AS kind, id FROM acta.projects
        WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL
        UNION ALL SELECT 'folder', id FROM tree_folders
        UNION ALL SELECT 'document', id FROM tree_documents
        UNION ALL SELECT 'board', id FROM tree_boards
        UNION ALL SELECT 'task', id FROM tree_tasks
        UNION ALL SELECT 'comment', id FROM tree_comments
        UNION ALL SELECT 'attachment', id FROM acta.attachments
        WHERE workspace_id = $1 AND deleted_at IS NULL
          AND (document_id IN (SELECT id FROM tree_documents)
               OR task_id IN (SELECT id FROM tree_tasks)
               OR comment_id IN (SELECT id FROM tree_comments))
        "#,
        [workspace_id.0.into(), project_id.0.into()],
    )
    .await
}

pub(crate) async fn board_tree(
    db: &DatabaseConnection,
    workspace_id: WorkspaceId,
    board_id: BoardId,
) -> Result<Vec<TreeItem>, ApiError> {
    query(
        db,
        r#"
        WITH tree_tasks AS (
            SELECT id FROM acta.tasks
            WHERE workspace_id = $1 AND board_id = $2 AND deleted_at IS NULL
        ), tree_comments AS (
            SELECT id FROM acta.comments
            WHERE workspace_id = $1 AND deleted_at IS NULL
              AND task_id IN (SELECT id FROM tree_tasks)
        )
        SELECT 'board' AS kind, id FROM acta.boards
        WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL
        UNION ALL SELECT 'task', id FROM tree_tasks
        UNION ALL SELECT 'comment', id FROM tree_comments
        UNION ALL SELECT 'attachment', id FROM acta.attachments
        WHERE workspace_id = $1 AND deleted_at IS NULL
          AND (task_id IN (SELECT id FROM tree_tasks)
               OR comment_id IN (SELECT id FROM tree_comments))
        "#,
        [workspace_id.0.into(), board_id.0.into()],
    )
    .await
}

pub(crate) async fn task_tree(
    db: &DatabaseConnection,
    workspace_id: WorkspaceId,
    task_id: TaskId,
) -> Result<Vec<TreeItem>, ApiError> {
    query(
        db,
        r#"
        WITH RECURSIVE tree_tasks AS (
            SELECT id FROM acta.tasks
            WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL
          UNION ALL
            SELECT child.id FROM acta.tasks child
            JOIN tree_tasks parent ON child.parent_task_id = parent.id
            WHERE child.workspace_id = $1 AND child.deleted_at IS NULL
        ), tree_comments AS (
            SELECT id FROM acta.comments
            WHERE workspace_id = $1 AND deleted_at IS NULL
              AND task_id IN (SELECT id FROM tree_tasks)
        )
        SELECT 'task' AS kind, id FROM tree_tasks
        UNION ALL SELECT 'comment', id FROM tree_comments
        UNION ALL SELECT 'attachment', id FROM acta.attachments
        WHERE workspace_id = $1 AND deleted_at IS NULL
          AND (task_id IN (SELECT id FROM tree_tasks)
               OR comment_id IN (SELECT id FROM tree_comments))
        "#,
        [workspace_id.0.into(), task_id.0.into()],
    )
    .await
}

async fn query(
    db: &DatabaseConnection,
    sql: &str,
    values: [sea_orm::Value; 2],
) -> Result<Vec<TreeItem>, ApiError> {
    let rows = TreeRow::find_by_statement(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        sql,
        values,
    ))
    .all(db)
    .await
    .map_err(|error| ApiError::Internal {
        message: error.to_string(),
    })?;

    Ok(rows
        .into_iter()
        .map(|row| TreeItem {
            kind: row.kind,
            id: row.id,
        })
        .collect())
}

pub(crate) fn delete_questions(
    items: &[TreeItem],
) -> Result<Vec<(ActionId, ResourceRef)>, ApiError> {
    items
        .iter()
        .map(|item| {
            let verb = match item.kind.as_str() {
                "project" | "folder" | "document" | "board" | "task" | "attachment" => "delete",
                "comment" => "delete_own",
                other => {
                    return Err(ApiError::Internal {
                        message: format!("a tree item has no delete action: {other}"),
                    });
                }
            };
            Ok((
                acta_core_action(&item.kind, verb)?,
                acta_core_ref(&item.kind, item.id)?,
            ))
        })
        .collect()
}

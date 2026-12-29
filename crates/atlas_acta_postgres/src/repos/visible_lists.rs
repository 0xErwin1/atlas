//! V2 list reads for projects, folders, boards and tasks: the workspace's
//! live rows that a V2 list visibility predicate selects, filtered inside
//! WHERE so LIMIT and the id cursor only ever see visible rows (ACTA-AUTHZ-3,
//! EVAL-5). Additive: no route calls them until the V2 cutover; the V1 lists
//! and their gates are unchanged. Documents have their V2 variant beside the
//! V1 list on `PgDocumentRepo`.

use atlas_acta::actor::WorkspaceCtx;
use atlas_acta::entities::boards_tasks::{Board, Task};
use atlas_acta::entities::identity::Workspace;
use atlas_acta::entities::workspace_core::{Folder, Project};
use atlas_acta::ids::{BoardId, ProjectId};
use atlas_core::error::DomainError;
use atlas_core::visibility::ListVisibility;
use atlas_postgres::db_err;
use sea_orm::{
    DatabaseBackend, DatabaseConnection, EntityTrait, FromQueryResult, Statement, Value,
};
use uuid::Uuid;

use crate::entities::boards_tasks::{board, board_from, task, task_from};
use crate::entities::identity::{workspace, workspace_from};
use crate::entities::workspace_core::{folder, folder_from, project, project_from};
use crate::live_ancestors::{
    board_chain_is_live_sql, comment_chain_is_live_sql, document_chain_is_live_sql,
    folder_chain_is_live_sql, project_is_live_sql, task_chain_is_live_sql,
};
use crate::visibility_sql::{VisibleKind, predicate_to_sql};

pub struct PgVisibleListRepo {
    pub conn: DatabaseConnection,
}

/// The alias every V2 list gives its row.
const LISTED: &str = "listed";

/// One page of a V2 list: the rows after `after_id`, at most `limit`, in id
/// order.
#[derive(Debug, Clone, Copy)]
pub struct Page {
    pub after_id: Option<Uuid>,
    pub limit: u64,
}

impl PgVisibleListRepo {
    /// Live projects of the workspace that `visibility` (for
    /// `acta::project::read`) selects.
    pub async fn list_projects_v2(
        &self,
        ctx: &WorkspaceCtx,
        visibility: &ListVisibility,
        page: Page,
    ) -> Result<Vec<Project>, DomainError> {
        let query = ListQuery {
            kind: VisibleKind::Project,
            table: "projects",
            liveness: "TRUE".to_string(),
            filters: Vec::new(),
        };

        let rows = self
            .rows::<project::Entity>(ctx, visibility, query, page)
            .await?;

        Ok(rows.into_iter().map(project_from).collect())
    }

    /// Live folders of the workspace, optionally of one project, that
    /// `visibility` (for `acta::folder::read`) selects.
    pub async fn list_folders_v2(
        &self,
        ctx: &WorkspaceCtx,
        visibility: &ListVisibility,
        project: Option<ProjectId>,
        page: Page,
    ) -> Result<Vec<Folder>, DomainError> {
        let query = ListQuery {
            kind: VisibleKind::Folder,
            table: "folders",
            liveness: format!(
                "{} AND {}",
                project_is_live_sql(&format!("{LISTED}.project_id")),
                folder_chain_is_live_sql(&format!("{LISTED}.id")),
            ),
            filters: project.map(|id| ("project_id", id.0)).into_iter().collect(),
        };

        let rows = self
            .rows::<folder::Entity>(ctx, visibility, query, page)
            .await?;

        Ok(rows.into_iter().map(folder_from).collect())
    }

    /// Live boards of the workspace, optionally of one project, that
    /// `visibility` (for `acta::board::read`) selects.
    pub async fn list_boards_v2(
        &self,
        ctx: &WorkspaceCtx,
        visibility: &ListVisibility,
        project: Option<ProjectId>,
        page: Page,
    ) -> Result<Vec<Board>, DomainError> {
        let query = ListQuery {
            kind: VisibleKind::Board,
            table: "boards",
            liveness: board_chain_is_live_sql(&format!("{LISTED}.id")),
            filters: project.map(|id| ("project_id", id.0)).into_iter().collect(),
        };

        let rows = self
            .rows::<board::Entity>(ctx, visibility, query, page)
            .await?;

        Ok(rows.into_iter().map(board_from).collect())
    }

    /// Live top-level tasks of the workspace, optionally of one board, that
    /// `visibility` (for `acta::task::read`) selects. Subtasks are left out,
    /// as the V1 workspace task list leaves them out.
    pub async fn list_tasks_v2(
        &self,
        ctx: &WorkspaceCtx,
        visibility: &ListVisibility,
        board: Option<BoardId>,
        page: Page,
    ) -> Result<Vec<Task>, DomainError> {
        let query = ListQuery {
            kind: VisibleKind::Task,
            table: "tasks",
            liveness: format!(
                "{LISTED}.parent_task_id IS NULL AND {}",
                task_chain_is_live_sql(&format!("{LISTED}.id")),
            ),
            filters: board.map(|id| ("board_id", id.0)).into_iter().collect(),
        };

        let rows = self
            .rows::<task::Entity>(ctx, visibility, query, page)
            .await?;

        Ok(rows.into_iter().map(task_from).collect())
    }

    /// The live workspaces `member_principal` belongs to via
    /// `acta.workspace_memberships` or that hold a live row of any `kinds`
    /// visibility admits. `membership_visibility` is the workspace-path
    /// predicate that must also hold for the membership branch (enforced
    /// denies of `workspace::read` on the workspace). `None` suppresses the
    /// membership branch, as for an API key with an inactive creator. Every
    /// kind runs its own fixed-shape query once, then the reachable workspaces
    /// are loaded once.
    pub async fn reachable_workspaces_v2(
        &self,
        member_principal: Option<Uuid>,
        membership_visibility: &ListVisibility,
        kinds: &[(VisibleKind, ListVisibility)],
    ) -> Result<Vec<Workspace>, DomainError> {
        let mut ids: Vec<Uuid> = Vec::new();
        if let Some(member_principal) = member_principal {
            let mut values: Vec<Value> = vec![member_principal.into()];
            let membership = predicate_to_sql(
                membership_visibility,
                VisibleKind::Workspace,
                "w",
                values.len() + 1,
            );
            values.extend(membership.binds);
            let sql = format!(
                "SELECT DISTINCT reach_membership.workspace_id AS workspace_id \
                 FROM acta.workspace_memberships reach_membership \
                 JOIN acta.workspaces w ON w.id = reach_membership.workspace_id \
                 WHERE reach_membership.user_id = $1 AND w.deleted_at IS NULL AND {}",
                membership.where_clause
            );
            ids.extend(self.workspace_ids(sql, values).await?);
        }

        for (kind, visibility) in kinds {
            if matches!(visibility, ListVisibility::Nothing) {
                continue;
            }
            let alias = if *kind == VisibleKind::Workspace {
                "w"
            } else {
                LISTED
            };
            let mut values: Vec<Value> = Vec::new();
            let fragment = predicate_to_sql(visibility, *kind, alias, 1);
            values.extend(fragment.binds);
            let sql = if *kind == VisibleKind::Workspace {
                format!(
                    "SELECT DISTINCT w.id AS workspace_id FROM acta.workspaces w \
                     WHERE w.deleted_at IS NULL AND ({})",
                    fragment.where_clause
                )
            } else {
                let Some((table, liveness)) = kind_source(*kind) else {
                    continue;
                };
                format!(
                    "SELECT DISTINCT {LISTED}.workspace_id AS workspace_id FROM {table} {LISTED} \
                     WHERE {liveness} AND ({})",
                    fragment.where_clause
                )
            };
            ids.extend(self.workspace_ids(sql, values).await?);
        }

        if ids.is_empty() {
            return Ok(Vec::new());
        }
        ids.sort_unstable();
        ids.dedup();

        let mut values: Vec<Value> = Vec::new();
        let mut placeholders: Vec<String> = Vec::with_capacity(ids.len());
        for id in ids {
            values.push(id.into());
            placeholders.push(format!("${}", values.len()));
        }
        let sql = format!(
            "SELECT w.* FROM acta.workspaces w \
             WHERE w.deleted_at IS NULL AND w.id IN ({}) \
             ORDER BY w.created_at ASC, w.id ASC",
            placeholders.join(", ")
        );
        let rows = workspace::Entity::find()
            .from_raw_sql(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                sql,
                values,
            ))
            .all(&self.conn)
            .await
            .map_err(db_err)?;

        Ok(rows.into_iter().map(workspace_from).collect())
    }

    async fn workspace_ids(
        &self,
        sql: String,
        values: Vec<Value>,
    ) -> Result<Vec<Uuid>, DomainError> {
        #[derive(Debug, FromQueryResult)]
        struct WorkspaceIdRow {
            workspace_id: Uuid,
        }

        let rows = WorkspaceIdRow::find_by_statement(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            sql,
            values,
        ))
        .all(&self.conn)
        .await
        .map_err(db_err)?;

        Ok(rows.into_iter().map(|row| row.workspace_id).collect())
    }

    /// The rows of `query.table` in the workspace that are not deleted,
    /// pass `query.liveness` and the equality `query.filters`, and that
    /// `visibility` selects, one page in id order.
    async fn rows<E>(
        &self,
        ctx: &WorkspaceCtx,
        visibility: &ListVisibility,
        query: ListQuery,
        page: Page,
    ) -> Result<Vec<E::Model>, DomainError>
    where
        E: EntityTrait,
        E::Model: FromQueryResult,
    {
        let mut values: Vec<sea_orm::Value> = vec![ctx.workspace_id.0.into()];
        let fragment = predicate_to_sql(visibility, query.kind, LISTED, values.len() + 1);
        values.extend(fragment.binds);

        let mut conditions: Vec<String> = Vec::new();
        for (column, id) in query.filters {
            values.push(id.into());
            conditions.push(format!("AND {LISTED}.{column} = ${}", values.len()));
        }
        if let Some(after_id) = page.after_id {
            values.push(after_id.into());
            conditions.push(format!("AND {LISTED}.id > ${}", values.len()));
        }

        let sql = format!(
            "SELECT {LISTED}.* FROM acta.{table} {LISTED} \
             WHERE {LISTED}.workspace_id = $1 \
               AND {LISTED}.deleted_at IS NULL \
               AND {liveness} \
               AND {visible} \
               {conditions} \
             ORDER BY {LISTED}.id \
             LIMIT {limit}",
            table = query.table,
            liveness = query.liveness,
            visible = fragment.where_clause,
            conditions = conditions.join(" "),
            limit = page.limit,
        );

        E::find()
            .from_raw_sql(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                sql,
                values,
            ))
            .all(&self.conn)
            .await
            .map_err(db_err)
    }
}

/// The table and liveness condition of a kind's live rows, `None` for the
/// workspace itself (the outer query owns its table).
fn kind_source(kind: VisibleKind) -> Option<(&'static str, String)> {
    let source = match kind {
        VisibleKind::Workspace => return None,
        VisibleKind::Project => ("acta.projects", "listed.deleted_at IS NULL".to_string()),
        VisibleKind::Folder => (
            "acta.folders",
            format!(
                "listed.deleted_at IS NULL AND {} AND {}",
                project_is_live_sql("listed.project_id"),
                folder_chain_is_live_sql("listed.id"),
            ),
        ),
        VisibleKind::Document => (
            "acta.documents",
            format!(
                "listed.deleted_at IS NULL AND {} AND {}",
                project_is_live_sql("listed.project_id"),
                folder_chain_is_live_sql("listed.folder_id"),
            ),
        ),
        VisibleKind::Board => (
            "acta.boards",
            format!(
                "listed.deleted_at IS NULL AND {}",
                board_chain_is_live_sql("listed.id")
            ),
        ),
        VisibleKind::Task => (
            "acta.tasks",
            format!(
                "listed.deleted_at IS NULL AND {}",
                task_chain_is_live_sql("listed.id")
            ),
        ),
        VisibleKind::Attachment => (
            "acta.attachments",
            format!(
                "listed.deleted_at IS NULL AND CASE \
                   WHEN listed.comment_id IS NOT NULL THEN {comment} \
                   WHEN listed.document_id IS NOT NULL THEN {document} \
                   WHEN listed.task_id IS NOT NULL THEN {task} \
                   ELSE FALSE END",
                comment = comment_chain_is_live_sql("listed.comment_id"),
                document = document_chain_is_live_sql("listed.document_id"),
                task = task_chain_is_live_sql("listed.task_id"),
            ),
        ),
        VisibleKind::SavedSearch => (
            "acta.saved_searches",
            "listed.deleted_at IS NULL".to_string(),
        ),
        VisibleKind::TaskView => ("acta.task_views", "listed.deleted_at IS NULL".to_string()),
        VisibleKind::Webhook => (
            "acta.webhook_subscriptions",
            "listed.deleted_at IS NULL".to_string(),
        ),
        VisibleKind::AutomationRule => (
            "acta.automation_rules",
            "listed.deleted_at IS NULL".to_string(),
        ),
        VisibleKind::IntegrationConfig => (
            "acta.integration_configs",
            "listed.deleted_at IS NULL".to_string(),
        ),
    };

    Some(source)
}

/// What distinguishes one kind's V2 list: its table, its liveness beyond
/// its own `deleted_at`, and its optional equality filters.
struct ListQuery {
    kind: VisibleKind,
    table: &'static str,
    liveness: String,
    filters: Vec<(&'static str, Uuid)>,
}

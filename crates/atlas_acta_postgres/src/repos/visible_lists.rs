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
use sea_orm::sea_query::ArrayType;
use sea_orm::{
    DatabaseBackend, DatabaseConnection, EntityTrait, FromQueryResult, Statement, Value,
};
use uuid::Uuid;

use crate::entities::boards_tasks::{board, board_from, task, task_from};
use crate::entities::identity::{workspace, workspace_from};
use crate::entities::workspace_core::{folder, folder_from, project, project_from};
use crate::visibility_sql::{VisibleKind, liveness_sql, predicate_to_sql};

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
            liveness: liveness_sql(VisibleKind::Project, LISTED),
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
            liveness: liveness_sql(VisibleKind::Folder, LISTED),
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
            liveness: liveness_sql(VisibleKind::Board, LISTED),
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
                liveness_sql(VisibleKind::Task, LISTED),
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
        let mut membership_ids: Vec<Uuid> = Vec::new();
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
            membership_ids = self.workspace_ids(sql, values).await?;
        }
        membership_ids.sort_unstable();
        membership_ids.dedup();
        let mut ids: Vec<Uuid> = membership_ids.clone();
        let excluded = (!membership_ids.is_empty()).then(|| workspace_array(&membership_ids));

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
            let excluded_param = excluded.as_ref().map(|excluded| {
                values.push(excluded.clone());
                values.len()
            });
            let sql = if *kind == VisibleKind::Workspace {
                let from = excluded_param.map_or_else(
                    || "acta.workspaces w".to_string(),
                    |param| {
                        format!(
                            "(SELECT w.* FROM acta.workspaces w \
                              WHERE w.id NOT IN (SELECT unnest(${param}::uuid[])) OFFSET 0) w"
                        )
                    },
                );
                format!(
                    "SELECT DISTINCT w.id AS workspace_id FROM {from} \
                     WHERE w.deleted_at IS NULL AND ({})",
                    fragment.where_clause
                )
            } else {
                let Some((table, liveness)) = kind_source(*kind) else {
                    continue;
                };
                let from = excluded_param.map_or_else(
                    || format!("{table} {LISTED}"),
                    |param| {
                        format!(
                            "(SELECT {LISTED}.* FROM {table} {LISTED} \
                              WHERE {LISTED}.workspace_id NOT IN (SELECT unnest(${param}::uuid[])) \
                              OFFSET 0) {LISTED}"
                        )
                    },
                );
                format!(
                    "SELECT DISTINCT {LISTED}.workspace_id AS workspace_id FROM {from} \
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

        let values: Vec<Value> = vec![workspace_array(&ids)];
        let sql = "SELECT w.* FROM acta.workspaces w \
             WHERE w.deleted_at IS NULL AND w.id = ANY($1) \
             ORDER BY w.created_at ASC, w.id ASC";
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
    let table = match kind {
        VisibleKind::Workspace => return None,
        VisibleKind::Project => "acta.projects",
        VisibleKind::Folder => "acta.folders",
        VisibleKind::Document => "acta.documents",
        VisibleKind::Board => "acta.boards",
        VisibleKind::Task => "acta.tasks",
        VisibleKind::Attachment => "acta.attachments",
        VisibleKind::SavedSearch => "acta.saved_searches",
        VisibleKind::TaskView => "acta.task_views",
        VisibleKind::Webhook => "acta.webhook_subscriptions",
        VisibleKind::AutomationRule => "acta.automation_rules",
        VisibleKind::IntegrationConfig => "acta.integration_configs",
    };

    Some((table, liveness_sql(kind, LISTED)))
}

fn workspace_array(ids: &[Uuid]) -> Value {
    Value::Array(
        ArrayType::Uuid,
        Some(Box::new(
            ids.iter().map(|id| Value::Uuid(Some(*id))).collect(),
        )),
    )
}

/// What distinguishes one kind's V2 list: its table, its liveness beyond
/// its own `deleted_at`, and its optional equality filters.
struct ListQuery {
    kind: VisibleKind,
    table: &'static str,
    liveness: String,
    filters: Vec<(&'static str, Uuid)>,
}

//! V2 list reads for projects, folders, boards and tasks: the workspace's
//! live rows that a V2 list visibility predicate selects, filtered inside
//! WHERE so LIMIT and the id cursor only ever see visible rows (ACTA-AUTHZ-3,
//! EVAL-5). Additive: no route calls them until the V2 cutover; the V1 lists
//! and their gates are unchanged. Documents have their V2 variant beside the
//! V1 list on `PgDocumentRepo`.

use std::collections::{BTreeMap, BTreeSet};

use atlas_acta::actor::WorkspaceCtx;
use atlas_acta::entities::boards_tasks::{Board, Task};
use atlas_acta::entities::identity::Workspace;
use atlas_acta::entities::workspace_core::{Folder, Project};
use atlas_acta::ids::{BoardId, ProjectId};
use atlas_core::error::DomainError;
use atlas_core::ids::SelectorSegment;
use atlas_core::visibility::{ListVisibility, VisibilityTarget};
use atlas_postgres::db_err;
use sea_orm::sea_query::ArrayType;
use sea_orm::{
    DatabaseBackend, DatabaseConnection, EntityTrait, FromQueryResult, Statement, Value,
};
use uuid::Uuid;

use crate::entities::boards_tasks::{board, board_from, task, task_from};
use crate::entities::identity::{workspace, workspace_from};
use crate::entities::workspace_core::{folder, folder_from, project, project_from};
use crate::visibility_sql::{ACTA_PRODUCT, VisibleKind, liveness_sql, predicate_to_sql};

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
    /// kind that a winning grant can cover runs its own fixed-shape query
    /// once, restricted to candidate workspaces resolved from the winning
    /// grant targets before the full predicate decides (a wildcard-leading
    /// selector keeps all workspaces), then the reachable workspaces are
    /// loaded once.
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
        let mut found: BTreeSet<Uuid> = membership_ids.into_iter().collect();

        let candidates: Vec<WorkspaceCandidates> = kinds
            .iter()
            .map(|(_, visibility)| workspace_candidates(visibility))
            .collect();
        let mut ref_targets: BTreeMap<&'static str, Vec<Uuid>> = BTreeMap::new();
        for candidate in &candidates {
            collect_candidate_refs(candidate, &mut ref_targets);
        }
        for ids in ref_targets.values_mut() {
            ids.sort_unstable();
            ids.dedup();
        }
        ref_targets.retain(|_, ids| !ids.is_empty());
        let resolved_refs = if ref_targets.is_empty() {
            BTreeMap::new()
        } else {
            self.resolve_candidate_refs(&ref_targets).await?
        };

        for ((kind, visibility), candidate) in kinds.iter().zip(&candidates) {
            if !kind_is_coverable(*kind, visibility) {
                continue;
            }
            let source = kind_source(*kind);
            let resolved = resolve_candidates(candidate, &resolved_refs);
            let own_ids = own_ref_ids(*kind, candidate, source.table);
            let (sql, values) =
                kind_reach_query(*kind, &source, visibility, &resolved, own_ids, &found);
            let kind_ids = self.workspace_ids(sql, values).await?;
            found.extend(kind_ids);
        }
        if found.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<Uuid> = found.into_iter().collect();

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

    async fn resolve_candidate_refs(
        &self,
        refs: &BTreeMap<&'static str, Vec<Uuid>>,
    ) -> Result<BTreeMap<String, BTreeMap<Uuid, Uuid>>, DomainError> {
        #[derive(Debug, FromQueryResult)]
        struct CandidateRefRow {
            table_name: String,
            id: Uuid,
            workspace_id: Uuid,
        }

        let mut values: Vec<Value> = Vec::new();
        let mut sources: Vec<String> = Vec::new();
        for (table, ids) in refs {
            values.push(workspace_array(ids));
            sources.push(format!(
                "SELECT '{table}'::text AS table_name, id, workspace_id FROM {table} \
                 WHERE id = ANY(${}::uuid[])",
                values.len()
            ));
        }
        let sql = format!(
            "SELECT table_name, id, workspace_id FROM ({}) candidate_refs",
            sources.join(" UNION ALL ")
        );
        let rows = CandidateRefRow::find_by_statement(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            sql,
            values,
        ))
        .all(&self.conn)
        .await
        .map_err(db_err)?;

        let mut resolved: BTreeMap<String, BTreeMap<Uuid, Uuid>> = BTreeMap::new();
        for row in rows {
            resolved
                .entry(row.table_name)
                .or_default()
                .insert(row.id, row.workspace_id);
        }
        Ok(resolved)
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

/// The workspaces a predicate's winning grants can cover.
#[derive(Debug, Clone, PartialEq, Eq)]
enum WorkspaceCandidates {
    /// Every workspace, when a grant selector can match any path root.
    Any,
    /// Workspaces named by literal roots and by referenced rows' current
    /// workspaces. An empty set means no row can be covered.
    Targeted(CandidateTargets),
    /// The intersection of both sides' candidate workspaces for a
    /// conjunction.
    Intersection(Box<WorkspaceCandidates>, Box<WorkspaceCandidates>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct CandidateTargets {
    workspaces: Vec<Uuid>,
    refs: BTreeMap<&'static str, Vec<Uuid>>,
}

impl CandidateTargets {
    fn push_workspace(&mut self, workspace: Uuid) {
        self.workspaces.push(workspace);
    }

    fn push_ref(&mut self, table: &'static str, id: Uuid) {
        self.refs.entry(table).or_default().push(id);
    }

    fn normalize(mut self) -> Self {
        self.workspaces.sort_unstable();
        self.workspaces.dedup();
        for ids in self.refs.values_mut() {
            ids.sort_unstable();
            ids.dedup();
        }
        self
    }

    fn is_empty(&self) -> bool {
        self.workspaces.is_empty() && self.refs.is_empty()
    }
}

fn workspace_candidates(visibility: &ListVisibility) -> WorkspaceCandidates {
    match visibility {
        ListVisibility::All => WorkspaceCandidates::Any,
        ListVisibility::Nothing => WorkspaceCandidates::Targeted(CandidateTargets::default()),
        ListVisibility::Rules { grants, .. } => {
            let mut targets = CandidateTargets::default();
            for grant in grants
                .iter()
                .filter(|grant| grant.allow && grant.target.product() == ACTA_PRODUCT)
            {
                match &grant.target {
                    VisibilityTarget::Ref(reference) => {
                        if reference.kind() == "workspace"
                            && let Ok(id) = Uuid::parse_str(reference.id())
                        {
                            targets.push_workspace(id);
                        } else if let Some(table) = reference_table(reference.kind())
                            && let Ok(id) = Uuid::parse_str(reference.id())
                        {
                            targets.push_ref(table, id);
                        }
                    }
                    VisibilityTarget::Path(path) => {
                        if let Some(root) = path.segments().next()
                            && root.kind() == "workspace"
                            && let Ok(id) = Uuid::parse_str(root.id())
                        {
                            targets.push_workspace(id);
                        }
                    }
                    VisibilityTarget::Selector(selector) => match selector.segments().first() {
                        Some(SelectorSegment::Literal(segment))
                            if segment.kind() == "workspace" =>
                        {
                            if let Ok(id) = Uuid::parse_str(segment.id()) {
                                targets.push_workspace(id);
                            }
                        }
                        Some(SelectorSegment::Literal(_)) => {}
                        Some(SelectorSegment::Any) | None => return WorkspaceCandidates::Any,
                    },
                }
            }
            WorkspaceCandidates::Targeted(targets.normalize())
        }
        // A conjunction permits only rows both sides permit, so every row it
        // permits lies in the intersection of both sides' candidates.
        ListVisibility::And(left, right) => {
            match (workspace_candidates(left), workspace_candidates(right)) {
                (WorkspaceCandidates::Any, other) | (other, WorkspaceCandidates::Any) => other,
                (WorkspaceCandidates::Targeted(left), WorkspaceCandidates::Targeted(right)) => {
                    if left.is_empty() || right.is_empty() {
                        WorkspaceCandidates::Targeted(CandidateTargets::default())
                    } else if left.refs.is_empty() && right.refs.is_empty() {
                        let workspaces = left
                            .workspaces
                            .into_iter()
                            .filter(|workspace| right.workspaces.binary_search(workspace).is_ok())
                            .collect();
                        WorkspaceCandidates::Targeted(CandidateTargets {
                            workspaces,
                            refs: BTreeMap::new(),
                        })
                    } else {
                        WorkspaceCandidates::Intersection(
                            Box::new(WorkspaceCandidates::Targeted(left)),
                            Box::new(WorkspaceCandidates::Targeted(right)),
                        )
                    }
                }
                (left, right) => WorkspaceCandidates::Intersection(Box::new(left), Box::new(right)),
            }
        }
    }
}

/// Whether any winning grant target of `visibility` can possibly cover a
/// row of `kind`. A reference covers a row only when its target kind
/// appears in the row's path; path and selector targets are conservatively
/// assumed able to cover every kind.
fn kind_is_coverable(kind: VisibleKind, visibility: &ListVisibility) -> bool {
    match visibility {
        ListVisibility::All => true,
        ListVisibility::Nothing => false,
        ListVisibility::Rules { grants, .. } => grants.iter().any(|grant| {
            grant.allow
                && grant.target.product() == ACTA_PRODUCT
                && target_may_cover(kind, &grant.target)
        }),
        ListVisibility::And(left, right) => {
            kind_is_coverable(kind, left) && kind_is_coverable(kind, right)
        }
    }
}

fn target_may_cover(kind: VisibleKind, target: &VisibilityTarget) -> bool {
    match target {
        VisibilityTarget::Ref(reference) => path_segment_kinds(kind).contains(&reference.kind()),
        VisibilityTarget::Path(_) | VisibilityTarget::Selector(_) => true,
    }
}

fn path_segment_kinds(kind: VisibleKind) -> &'static [&'static str] {
    match kind {
        VisibleKind::Workspace => &["workspace"],
        VisibleKind::Project => &["workspace", "project"],
        VisibleKind::Folder => &["workspace", "project", "folder"],
        VisibleKind::Document => &["workspace", "project", "folder", "document"],
        VisibleKind::Board => &["workspace", "project", "folder", "board"],
        VisibleKind::Task => &["workspace", "project", "folder", "board", "task"],
        VisibleKind::Attachment => &[
            "workspace",
            "project",
            "folder",
            "board",
            "task",
            "document",
            "comment",
            "attachment",
        ],
        VisibleKind::SavedSearch => &["workspace", "saved_search"],
        VisibleKind::TaskView => &["workspace", "task_view"],
        VisibleKind::Webhook => &["workspace", "webhook"],
        VisibleKind::AutomationRule => &["workspace", "automation_rule"],
        VisibleKind::IntegrationConfig => &["workspace", "integration_config"],
    }
}

fn reference_table(kind: &str) -> Option<&'static str> {
    match kind {
        "project" => Some("acta.projects"),
        "folder" => Some("acta.folders"),
        "document" => Some("acta.documents"),
        "board" => Some("acta.boards"),
        "task" => Some("acta.tasks"),
        "comment" => Some("acta.comments"),
        "attachment" => Some("acta.attachments"),
        "saved_search" => Some("acta.saved_searches"),
        "task_view" => Some("acta.task_views"),
        "webhook" => Some("acta.webhook_subscriptions"),
        "automation_rule" => Some("acta.automation_rules"),
        "integration_config" => Some("acta.integration_configs"),
        _ => None,
    }
}

/// The workspace candidates after resolving referenced rows to their current
/// workspaces.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ResolvedCandidates {
    Any,
    Set(BTreeSet<Uuid>),
}

fn collect_candidate_refs(
    candidates: &WorkspaceCandidates,
    refs: &mut BTreeMap<&'static str, Vec<Uuid>>,
) {
    match candidates {
        WorkspaceCandidates::Any => {}
        WorkspaceCandidates::Targeted(targets) => {
            for (table, ids) in &targets.refs {
                refs.entry(table).or_default().extend_from_slice(ids);
            }
        }
        WorkspaceCandidates::Intersection(left, right) => {
            collect_candidate_refs(left, refs);
            collect_candidate_refs(right, refs);
        }
    }
}

fn resolve_candidates(
    candidates: &WorkspaceCandidates,
    resolved_refs: &BTreeMap<String, BTreeMap<Uuid, Uuid>>,
) -> ResolvedCandidates {
    match candidates {
        WorkspaceCandidates::Any => ResolvedCandidates::Any,
        WorkspaceCandidates::Targeted(targets) => {
            let mut workspaces: BTreeSet<Uuid> = targets.workspaces.iter().copied().collect();
            for (table, ids) in &targets.refs {
                if let Some(by_id) = resolved_refs.get(*table) {
                    for id in ids {
                        if let Some(workspace_id) = by_id.get(id) {
                            workspaces.insert(*workspace_id);
                        }
                    }
                }
            }
            ResolvedCandidates::Set(workspaces)
        }
        WorkspaceCandidates::Intersection(left, right) => match (
            resolve_candidates(left, resolved_refs),
            resolve_candidates(right, resolved_refs),
        ) {
            (ResolvedCandidates::Any, other) | (other, ResolvedCandidates::Any) => other,
            (ResolvedCandidates::Set(left), ResolvedCandidates::Set(right)) => {
                ResolvedCandidates::Set(left.intersection(&right).copied().collect())
            }
        },
    }
}

/// The exact row ids a kind query may narrow to when the only winning grant
/// targets are exact references to rows of that same kind. Folder references
/// are excluded because they also cover descendant folders.
fn own_ref_ids<'a>(
    kind: VisibleKind,
    candidates: &'a WorkspaceCandidates,
    source_table: &str,
) -> Option<&'a [Uuid]> {
    if kind == VisibleKind::Folder {
        return None;
    }
    let WorkspaceCandidates::Targeted(targets) = candidates else {
        return None;
    };
    if !targets.workspaces.is_empty() || targets.refs.len() != 1 {
        return None;
    }
    let (table, ids) = targets.refs.iter().next()?;
    (*table == source_table).then_some(ids.as_slice())
}

/// The table, alias, workspace column and liveness of one listed kind's rows.
struct KindSource {
    table: &'static str,
    alias: &'static str,
    workspace_column: &'static str,
    liveness: String,
}

impl KindSource {
    fn workspace_column(&self) -> String {
        format!("{}.{}", self.alias, self.workspace_column)
    }
}

fn kind_source(kind: VisibleKind) -> KindSource {
    let (table, alias, workspace_column) = match kind {
        VisibleKind::Workspace => ("acta.workspaces", "w", "id"),
        VisibleKind::Project => ("acta.projects", LISTED, "workspace_id"),
        VisibleKind::Folder => ("acta.folders", LISTED, "workspace_id"),
        VisibleKind::Document => ("acta.documents", LISTED, "workspace_id"),
        VisibleKind::Board => ("acta.boards", LISTED, "workspace_id"),
        VisibleKind::Task => ("acta.tasks", LISTED, "workspace_id"),
        VisibleKind::Attachment => ("acta.attachments", LISTED, "workspace_id"),
        VisibleKind::SavedSearch => ("acta.saved_searches", LISTED, "workspace_id"),
        VisibleKind::TaskView => ("acta.task_views", LISTED, "workspace_id"),
        VisibleKind::Webhook => ("acta.webhook_subscriptions", LISTED, "workspace_id"),
        VisibleKind::AutomationRule => ("acta.automation_rules", LISTED, "workspace_id"),
        VisibleKind::IntegrationConfig => ("acta.integration_configs", LISTED, "workspace_id"),
    };

    KindSource {
        table,
        alias,
        workspace_column,
        liveness: liveness_sql(kind, alias),
    }
}

fn kind_reach_query(
    kind: VisibleKind,
    source: &KindSource,
    visibility: &ListVisibility,
    candidates: &ResolvedCandidates,
    own_ids: Option<&[Uuid]>,
    found: &BTreeSet<Uuid>,
) -> (String, Vec<Value>) {
    let mut values: Vec<Value> = Vec::new();
    let fragment = predicate_to_sql(visibility, kind, source.alias, 1);
    values.extend(fragment.binds);
    let workspace_column = source.workspace_column();
    let mut inner_conditions: Vec<String> = Vec::new();
    if let Some(ids) = own_ids {
        if ids.is_empty() {
            inner_conditions.push("FALSE".to_string());
        } else {
            values.push(workspace_array(ids));
            inner_conditions.push(format!(
                "{}.id = ANY(${}::uuid[])",
                source.alias,
                values.len()
            ));
        }
    } else {
        match candidates {
            ResolvedCandidates::Any => {
                if !found.is_empty() {
                    let found_ids: Vec<Uuid> = found.iter().copied().collect();
                    values.push(workspace_array(&found_ids));
                    inner_conditions.push(format!(
                        "{workspace_column} NOT IN (SELECT unnest(${}::uuid[]))",
                        values.len()
                    ));
                }
            }
            ResolvedCandidates::Set(set) => {
                let remaining: Vec<Uuid> = set
                    .iter()
                    .copied()
                    .filter(|workspace_id| !found.contains(workspace_id))
                    .collect();
                if remaining.is_empty() {
                    inner_conditions.push("FALSE".to_string());
                } else {
                    values.push(workspace_array(&remaining));
                    inner_conditions.push(format!(
                        "{workspace_column} = ANY(${}::uuid[])",
                        values.len()
                    ));
                }
            }
        }
    }
    let from = if inner_conditions.is_empty() {
        format!("{} {}", source.table, source.alias)
    } else {
        format!(
            "(SELECT {}.* FROM {} {} WHERE {} OFFSET 0) {}",
            source.alias,
            source.table,
            source.alias,
            inner_conditions.join(" AND "),
            source.alias
        )
    };
    let sql = format!(
        "SELECT DISTINCT {workspace_column} AS workspace_id FROM {from} \
         WHERE {} AND ({})",
        source.liveness, fragment.where_clause
    );

    (sql, values)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace_rules(ids: &[Uuid]) -> ListVisibility {
        ListVisibility::Rules {
            grants: ids
                .iter()
                .map(|id| atlas_core::visibility::VisibilityGrant {
                    target: VisibilityTarget::Ref(
                        format!("acta::workspace::{id}")
                            .parse()
                            .expect("valid workspace ref"),
                    ),
                    allow: true,
                })
                .collect(),
            denies: Vec::new(),
        }
    }

    fn targeted_workspaces(candidates: WorkspaceCandidates) -> Vec<Uuid> {
        match candidates {
            WorkspaceCandidates::Targeted(targets) => targets.workspaces,
            _ => panic!("expected targeted candidates"),
        }
    }

    #[test]
    fn a_conjunction_intersects_literal_workspace_candidates() {
        let first = Uuid::now_v7();
        let second = Uuid::now_v7();
        let third = Uuid::now_v7();
        let visibility = ListVisibility::And(
            Box::new(workspace_rules(&[first, second])),
            Box::new(workspace_rules(&[second, third])),
        );

        assert_eq!(
            targeted_workspaces(workspace_candidates(&visibility)),
            vec![second]
        );

        let disjoint = ListVisibility::And(
            Box::new(workspace_rules(&[first])),
            Box::new(workspace_rules(&[second])),
        );
        assert!(targeted_workspaces(workspace_candidates(&disjoint)).is_empty());
    }

    #[test]
    fn a_conjunction_with_any_keeps_the_other_side_candidates() {
        let workspace = Uuid::now_v7();
        let visibility = ListVisibility::And(
            Box::new(ListVisibility::All),
            Box::new(workspace_rules(&[workspace])),
        );

        assert_eq!(
            targeted_workspaces(workspace_candidates(&visibility)),
            vec![workspace]
        );
    }

    fn project_rules(id: Uuid) -> ListVisibility {
        ListVisibility::Rules {
            grants: vec![atlas_core::visibility::VisibilityGrant {
                target: VisibilityTarget::Ref(
                    format!("acta::project::{id}")
                        .parse()
                        .expect("valid project ref"),
                ),
                allow: true,
            }],
            denies: Vec::new(),
        }
    }

    #[test]
    fn a_conjunction_intersects_resolved_reference_candidates() {
        let first = Uuid::now_v7();
        let second = Uuid::now_v7();
        let third = Uuid::now_v7();
        let shared = Uuid::now_v7();
        let other = Uuid::now_v7();
        let mut projects = BTreeMap::new();
        projects.insert(first, shared);
        projects.insert(second, other);
        projects.insert(third, shared);
        let mut resolved = BTreeMap::new();
        resolved.insert("acta.projects".to_string(), projects);

        let overlapping = ListVisibility::And(
            Box::new(project_rules(first)),
            Box::new(project_rules(third)),
        );
        assert_eq!(
            resolve_candidates(&workspace_candidates(&overlapping), &resolved),
            ResolvedCandidates::Set(BTreeSet::from([shared]))
        );

        let disjoint = ListVisibility::And(
            Box::new(project_rules(first)),
            Box::new(project_rules(second)),
        );
        assert_eq!(
            resolve_candidates(&workspace_candidates(&disjoint), &resolved),
            ResolvedCandidates::Set(BTreeSet::new())
        );
    }
}

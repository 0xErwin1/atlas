//! The V2 list visibility predicate as a SQL condition over the current
//! resource path of a listed Acta row (ACTA-AUTHZ-3, EVAL-5, PROV-3), applied
//! inside WHERE so LIMIT, cursors and counts only ever see visible rows.
//!
//! The condition reproduces the evaluator's `permits(path)`: a deny target
//! covering any node of the row's chain hides it; otherwise, among the grant
//! targets covering the chain, those at the nearest level and, within it,
//! the strongest specificity decide, and the row is visible when any of them
//! allows. Every segment text, tier and effect is a bound parameter.
//!
//! Each path builder yields a `text[]` of `<kind>::<id>` segments, root first,
//! shaped exactly as Acta's resource provider reports paths (D-E7-7):
//! `workspace/project?/folder*/document|board`, a task through its own board
//! (a subtask too), and a project directly under its workspace. A folder
//! chain is walked up to its root-most folder, whose project (if any) sits
//! between the workspace and the folders.
//!
//! Every derived `path` column is fenced with `OFFSET 0`: Postgres otherwise
//! substitutes its expression into each reference, copying the recursive
//! folder walk many times over and spending seconds compiling the plan.

use atlas_acta::provider::MAX_CHAIN_DEPTH;
use atlas_core::ids::{SelectorSegment, Specificity};
use atlas_core::visibility::{ListVisibility, VisibilityGrant, VisibilityTarget};
use sea_orm::Value;

/// A WHERE condition and the values its placeholders bind, numbered from
/// the `first_bind` the caller passed.
#[derive(Debug, Clone, PartialEq)]
pub struct SqlFragment {
    pub where_clause: String,
    pub binds: Vec<Value>,
}

/// The visibility of `kind` rows aliased `alias` as a WHERE condition.
/// Placeholders start at `$first_bind`.
pub fn predicate_to_sql(
    visibility: &ListVisibility,
    kind: VisibleKind,
    alias: &str,
    first_bind: usize,
) -> SqlFragment {
    match constant_of(visibility) {
        Some(true) => return constant("TRUE"),
        Some(false) => return constant("FALSE"),
        None => {}
    }

    let mut binder = Binder::starting_at(first_bind);
    let condition = condition_sql(visibility, &mut binder);

    SqlFragment {
        where_clause: format!(
            "EXISTS (SELECT 1 FROM (SELECT {path} AS path OFFSET 0) {PATH_ALIAS} \
             WHERE {condition})",
            path = path_sql(kind, alias),
        ),
        binds: binder.binds,
    }
}

/// The constant truth value of a predicate, when it has one.
fn constant_of(visibility: &ListVisibility) -> Option<bool> {
    match visibility {
        ListVisibility::All => Some(true),
        ListVisibility::Nothing => Some(false),
        ListVisibility::Rules { grants, .. } => (!grants
            .iter()
            .any(|grant| grant.target.product() == ACTA_PRODUCT))
        .then_some(false),
        ListVisibility::And(left, right) => match (constant_of(left), constant_of(right)) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), other) | (other, Some(true)) => other,
            (None, None) => None,
        },
    }
}

/// Translates a non-constant predicate into a condition over the derived
/// `visibility_path.path` column. `All` branches of a conjunction are
/// skipped without touching the binder.
fn condition_sql(visibility: &ListVisibility, binder: &mut Binder) -> String {
    match visibility {
        ListVisibility::All => "TRUE".to_string(),
        ListVisibility::Nothing => "FALSE".to_string(),
        ListVisibility::Rules { grants, denies } => {
            let coverable: Vec<&VisibilityGrant> = grants
                .iter()
                .filter(|grant| grant.target.product() == ACTA_PRODUCT)
                .collect();

            rules_condition(&coverable, denies, binder)
        }
        ListVisibility::And(left, right) => {
            let left = (constant_of(left) != Some(true)).then(|| condition_sql(left, binder));
            let right = (constant_of(right) != Some(true)).then(|| condition_sql(right, binder));

            match (left, right) {
                (None, None) => "TRUE".to_string(),
                (Some(condition), None) | (None, Some(condition)) => format!("({condition})"),
                (Some(left), Some(right)) => format!("({left}) AND ({right})"),
            }
        }
    }
}

fn rules_condition(
    grants: &[&VisibilityGrant],
    denies: &[VisibilityTarget],
    binder: &mut Binder,
) -> String {
    let winner = winning_allow_sql(grants, binder);
    let blocked: Vec<String> = denies
        .iter()
        .filter(|target| target.product() == ACTA_PRODUCT)
        .map(|target| format!("{} IS NOT NULL", level_sql(target, binder)))
        .collect();

    if blocked.is_empty() {
        winner
    } else {
        format!("NOT ({}) AND {winner}", blocked.join(" OR "))
    }
}

/// The product every Acta row path belongs to; targets of any other product
/// never cover one.
pub(crate) const ACTA_PRODUCT: &str = "acta";

/// The derived table carrying the row's path inside the condition.
const PATH_ALIAS: &str = "visibility_path";

fn constant(condition: &str) -> SqlFragment {
    SqlFragment {
        where_clause: condition.to_string(),
        binds: Vec::new(),
    }
}

/// Numbers placeholders from a starting index and keeps their values.
struct Binder {
    next: usize,
    binds: Vec<Value>,
}

impl Binder {
    fn starting_at(first: usize) -> Self {
        Self {
            next: first,
            binds: Vec::new(),
        }
    }

    fn bind(&mut self, value: impl Into<Value>) -> String {
        let placeholder = format!("${}", self.next);
        self.next += 1;
        self.binds.push(value.into());

        placeholder
    }
}

/// Whether the grants at the nearest covering level and strongest tier
/// include an allow. A grant's tier is its rank among the distinct
/// specificities of the rules, so equal specificities share a rank.
fn winning_allow_sql(grants: &[&VisibilityGrant], binder: &mut Binder) -> String {
    let mut tiers: Vec<Specificity> = grants
        .iter()
        .map(|grant| grant.target.specificity())
        .collect();
    tiers.sort();
    tiers.dedup();

    let rows: Vec<String> = grants
        .iter()
        .map(|grant| {
            let level = level_sql(&grant.target, binder);
            let tier = tiers
                .iter()
                .position(|tier| *tier == grant.target.specificity())
                .unwrap_or_default();
            let tier = binder.bind(i32::try_from(tier).unwrap_or(i32::MAX));
            let allow = binder.bind(grant.allow);

            format!("({level}, {tier}::int, {allow}::bool)")
        })
        .collect();

    format!(
        "COALESCE((SELECT bool_or(ranked.allow) FROM (\
             SELECT rule.allow, rank() OVER (ORDER BY rule.level, rule.tier DESC) AS place \
             FROM (VALUES {rows}) AS rule(level, tier, allow) \
             WHERE rule.level IS NOT NULL\
         ) ranked WHERE ranked.place = 1), FALSE)",
        rows = rows.join(", "),
    )
}

/// The chain level of the nearest node of the row's path that `target`
/// covers, as a `bigint` that is NULL when it covers none. Level 0 is the
/// row itself. The caller has checked the target's product.
fn level_sql(target: &VisibilityTarget, binder: &mut Binder) -> String {
    let path = format!("{PATH_ALIAS}.path");
    let length = format!("cardinality({path})::bigint");

    match target {
        VisibilityTarget::Ref(reference) => {
            let segment = binder.bind(format!("{}::{}", reference.kind(), reference.id()));

            format!(
                "(SELECT {length} - max(node.ordinal) \
                  FROM unnest({path}) WITH ORDINALITY AS node(element, ordinal) \
                  WHERE node.element = {segment})"
            )
        }
        VisibilityTarget::Path(exact) => {
            let segments: Vec<String> = exact.segments().map(ToString::to_string).collect();
            let depth = segments.len();
            let matched = prefix_matches(&path, segments.into_iter().map(Some), binder);

            format!("(CASE WHEN {length} >= {depth} {matched} THEN {length} - {depth} END)")
        }
        VisibilityTarget::Selector(selector) => {
            let segments = selector.segments().iter().map(|segment| match segment {
                SelectorSegment::Literal(literal) => Some(literal.to_string()),
                SelectorSegment::Any => None,
            });
            let explicit = selector.segments().len();
            let matched = prefix_matches(&path, segments, binder);

            if selector.is_open_ended() {
                let shortest = explicit.max(1);
                format!("(CASE WHEN {length} >= {shortest} {matched} THEN 0::bigint END)")
            } else {
                format!(
                    "(CASE WHEN {length} >= {explicit} {matched} THEN {length} - {explicit} END)"
                )
            }
        }
    }
}

/// `AND path[i] = $n` for every literal segment, 1-based; a wildcard
/// matches any element.
fn prefix_matches(
    path: &str,
    segments: impl Iterator<Item = Option<String>>,
    binder: &mut Binder,
) -> String {
    segments
        .enumerate()
        .filter_map(|(index, segment)| segment.map(|text| (index + 1, text)))
        .map(|(position, text)| format!(" AND {path}[{position}] = {}", binder.bind(text)))
        .collect()
}

/// The Acta resource kinds whose lists the V2 visibility predicate filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisibleKind {
    Workspace,
    Project,
    Folder,
    Document,
    Board,
    Task,
    Attachment,
    SavedSearch,
    TaskView,
    Webhook,
    AutomationRule,
    IntegrationConfig,
}

impl VisibleKind {
    /// The singular Acta kind name, as it appears in actions and paths.
    pub fn kind(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Project => "project",
            Self::Folder => "folder",
            Self::Document => "document",
            Self::Board => "board",
            Self::Task => "task",
            Self::Attachment => "attachment",
            Self::SavedSearch => "saved_search",
            Self::TaskView => "task_view",
            Self::Webhook => "webhook",
            Self::AutomationRule => "automation_rule",
            Self::IntegrationConfig => "integration_config",
        }
    }

    /// Every row-backed Acta kind that declares a `read` action. Share links
    /// declare `share_link::read` but have no rows this release, so Acta's
    /// provider reports them missing; none can make a workspace reachable.
    pub const READABLE_KINDS: [Self; 12] = [
        Self::Workspace,
        Self::Project,
        Self::Folder,
        Self::Document,
        Self::Board,
        Self::Task,
        Self::Attachment,
        Self::SavedSearch,
        Self::TaskView,
        Self::Webhook,
        Self::AutomationRule,
        Self::IntegrationConfig,
    ];
}

/// SQL for the path of the `kind` row aliased `alias`, NULL when the row
/// has none: its folder chain never reaches a root folder, or the path has
/// more than [`MAX_CHAIN_DEPTH`] nodes, the bound Acta's provider applies.
pub fn path_sql(kind: VisibleKind, alias: &str) -> String {
    format!(
        "(SELECT CASE WHEN cardinality(bounded.path) <= {MAX_CHAIN_DEPTH} THEN bounded.path END \
          FROM (SELECT {unbounded} AS path OFFSET 0) bounded)",
        unbounded = unbounded_path_sql(kind, alias),
    )
}

fn unbounded_path_sql(kind: VisibleKind, alias: &str) -> String {
    match kind {
        VisibleKind::Workspace => format!("ARRAY['workspace::' || {alias}.id::text]"),
        VisibleKind::Project => format!(
            "ARRAY['workspace::' || {alias}.workspace_id::text, 'project::' || {alias}.id::text]"
        ),
        VisibleKind::Folder => folder_prefix_sql(&format!("{alias}.id")),
        VisibleKind::Document => document_path_sql(alias),
        VisibleKind::Board => board_path_sql(alias),
        VisibleKind::Task => extended_sql(
            &format!(
                "SELECT {board} FROM acta.boards path_board WHERE path_board.id = {alias}.board_id",
                board = board_path_sql("path_board"),
            ),
            &format!("'task::' || {alias}.id::text"),
        ),
        VisibleKind::Attachment => extended_sql(
            &format!(
                "CASE WHEN {alias}.comment_id IS NOT NULL THEN {comment} \
                      WHEN {alias}.document_id IS NOT NULL THEN {document} \
                      WHEN {alias}.task_id IS NOT NULL THEN {task} END",
                comment = comment_path_by_id_sql(&format!("{alias}.comment_id")),
                document = document_path_by_id_sql(&format!("{alias}.document_id")),
                task = task_path_by_id_sql(&format!("{alias}.task_id")),
            ),
            &format!("'attachment::' || {alias}.id::text"),
        ),
        VisibleKind::SavedSearch => workspace_child_path_sql(alias, "saved_search"),
        VisibleKind::TaskView => workspace_child_path_sql(alias, "task_view"),
        VisibleKind::Webhook => workspace_child_path_sql(alias, "webhook"),
        VisibleKind::AutomationRule => workspace_child_path_sql(alias, "automation_rule"),
        VisibleKind::IntegrationConfig => workspace_child_path_sql(alias, "integration_config"),
    }
}

fn document_path_sql(alias: &str) -> String {
    extended_sql(
        &format!(
            "CASE WHEN {alias}.folder_id IS NOT NULL THEN {folder} \
                  ELSE {workspace_or_project} END",
            folder = folder_prefix_sql(&format!("{alias}.folder_id")),
            workspace_or_project = workspace_and_project_sql(alias),
        ),
        &format!("'document::' || {alias}.id::text"),
    )
}

fn workspace_child_path_sql(alias: &str, kind: &str) -> String {
    format!("ARRAY['workspace::' || {alias}.workspace_id::text, '{kind}::' || {alias}.id::text]")
}

/// The path of an attachment's parent document, through its current parent
/// and folder chain; NULL when the parent is missing or has no path.
fn document_path_by_id_sql(document_id: &str) -> String {
    let base = format!(
        "CASE WHEN path_document.folder_id IS NOT NULL THEN {folder} \
              ELSE {workspace_or_project} END",
        folder = folder_prefix_sql("path_document.folder_id"),
        workspace_or_project = workspace_and_project_sql("path_document"),
    );

    format!(
        "(SELECT {extended} \
          FROM acta.documents path_document \
          WHERE path_document.id = {document_id})",
        extended = extended_sql(&base, "'document::' || path_document.id::text"),
    )
}

/// The path of a task by id, through its own board; NULL when missing.
fn task_path_by_id_sql(task_id: &str) -> String {
    format!(
        "(SELECT {extended} \
          FROM acta.tasks path_task \
          JOIN acta.boards path_task_board ON path_task_board.id = path_task.board_id \
          WHERE path_task.id = {task_id})",
        extended = extended_sql(
            &board_path_sql("path_task_board"),
            "'task::' || path_task.id::text",
        ),
    )
}

/// The path of a comment by id, through its task or document; NULL when
/// missing.
fn comment_path_by_id_sql(comment_id: &str) -> String {
    let base = format!(
        "CASE \
             WHEN path_comment.task_id IS NOT NULL THEN {task} \
             WHEN path_comment.document_id IS NOT NULL THEN {document} \
         END",
        task = task_path_by_id_sql("path_comment.task_id"),
        document = document_path_by_id_sql("path_comment.document_id"),
    );

    format!(
        "(SELECT {extended} \
          FROM acta.comments path_comment \
          WHERE path_comment.id = {comment_id})",
        extended = extended_sql(&base, "'comment::' || path_comment.id::text"),
    )
}

/// `workspace` then, when the row has one, `project`.
fn workspace_and_project_sql(alias: &str) -> String {
    format!(
        "ARRAY['workspace::' || {alias}.workspace_id::text] \
         || CASE WHEN {alias}.project_id IS NULL THEN ARRAY[]::text[] \
                 ELSE ARRAY['project::' || {alias}.project_id::text] END"
    )
}

/// A board sits under its folder when it has one, else under its project.
fn board_path_sql(alias: &str) -> String {
    extended_sql(
        &format!(
            "CASE WHEN {alias}.folder_id IS NOT NULL THEN {folder} \
                  ELSE ARRAY['workspace::' || {alias}.workspace_id::text, \
                             'project::' || {alias}.project_id::text] END",
            folder = folder_prefix_sql(&format!("{alias}.folder_id")),
        ),
        &format!("'board::' || {alias}.id::text"),
    )
}

/// `parent` with `element` appended, NULL when `parent` is NULL. A plain
/// `||` would turn a parent without a path into a one-element path.
fn extended_sql(parent: &str, element: &str) -> String {
    format!(
        "(SELECT CASE WHEN extension.path IS NULL THEN NULL \
                      ELSE extension.path || ARRAY[{element}] END \
          FROM (SELECT ({parent}) AS path OFFSET 0) extension)"
    )
}

/// The path of the folder `folder_id`: its workspace, the root-most
/// folder's project when set, then every folder from the root down to it.
/// A chain that never reaches a folder without a parent, through a cycle or
/// past the depth bound, has no path (NULL), so no rule covers the row, as
/// Acta's provider reports such a folder missing.
fn folder_prefix_sql(folder_id: &str) -> String {
    format!(
        "(WITH RECURSIVE path_up AS (\
             SELECT path_folder.id, path_folder.parent_folder_id, path_folder.project_id, \
                    path_folder.workspace_id, ARRAY[path_folder.id] AS seen, 1 AS depth \
             FROM acta.folders path_folder WHERE path_folder.id = {folder_id} \
             UNION ALL \
             SELECT path_parent.id, path_parent.parent_folder_id, path_parent.project_id, \
                    path_parent.workspace_id, path_up.seen || path_parent.id, path_up.depth + 1 \
             FROM acta.folders path_parent \
             JOIN path_up ON path_parent.id = path_up.parent_folder_id \
             WHERE NOT path_parent.id = ANY(path_up.seen) AND path_up.depth < {MAX_CHAIN_DEPTH}\
         ) \
         SELECT ARRAY['workspace::' || path_root.workspace_id::text] \
                || CASE WHEN path_root.project_id IS NULL THEN ARRAY[]::text[] \
                        ELSE ARRAY['project::' || path_root.project_id::text] END \
                || (SELECT array_agg('folder::' || path_chain.id::text ORDER BY path_chain.depth DESC) \
                    FROM path_up path_chain) \
         FROM path_up path_root WHERE path_root.parent_folder_id IS NULL)"
    )
}

/// The V2 liveness condition of a `kind` row aliased `alias`: every live
/// node of the row's current path must be live, matching Acta's provider.
/// Unlike the V1 chain helpers, folder-backed rows take their project from
/// the root-most folder's path rather than their own `project_id`, and the
/// check is shared by every V2 consumer without altering V1 queries.
pub fn liveness_sql(kind: VisibleKind, alias: &str) -> String {
    match kind {
        VisibleKind::Workspace => format!("{alias}.deleted_at IS NULL"),
        VisibleKind::Project => format!(
            "({alias}.deleted_at IS NULL AND {})",
            workspace_row_live_sql(&format!("{alias}.workspace_id")),
        ),
        VisibleKind::Folder => folder_path_live_sql(&format!("{alias}.id")),
        VisibleKind::Document => document_row_live_sql(alias),
        VisibleKind::Board => board_row_live_sql(alias),
        VisibleKind::Task => format!(
            "({alias}.deleted_at IS NULL AND {})",
            board_path_live_sql(&format!("{alias}.board_id")),
        ),
        VisibleKind::Attachment => attachment_row_live_sql(alias),
        VisibleKind::SavedSearch
        | VisibleKind::TaskView
        | VisibleKind::Webhook
        | VisibleKind::AutomationRule
        | VisibleKind::IntegrationConfig => workspace_child_row_live_sql(alias),
    }
}

fn document_row_live_sql(alias: &str) -> String {
    format!(
        "({alias}.deleted_at IS NULL AND CASE \
              WHEN {alias}.folder_id IS NOT NULL THEN {folder} \
              ELSE ({workspace} AND ({alias}.project_id IS NULL OR {project})) \
            END)",
        folder = folder_path_live_sql(&format!("{alias}.folder_id")),
        workspace = workspace_row_live_sql(&format!("{alias}.workspace_id")),
        project = project_row_live_sql(&format!("{alias}.project_id")),
    )
}

fn board_row_live_sql(alias: &str) -> String {
    format!(
        "({alias}.deleted_at IS NULL AND CASE \
              WHEN {alias}.folder_id IS NOT NULL THEN {folder} \
              ELSE ({project} AND {workspace}) \
            END)",
        folder = folder_path_live_sql(&format!("{alias}.folder_id")),
        project = project_row_live_sql(&format!("{alias}.project_id")),
        workspace = workspace_row_live_sql(&format!("{alias}.workspace_id")),
    )
}

fn attachment_row_live_sql(alias: &str) -> String {
    format!(
        "({alias}.deleted_at IS NULL AND EXISTS (\
          SELECT 1 FROM (\
               SELECT live_comment.deleted_at, live_comment.task_id, \
                      live_comment.document_id \
               FROM acta.comments live_comment \
               WHERE live_comment.id = {alias}.comment_id \
                 AND {alias}.comment_id IS NOT NULL \
               UNION ALL \
               SELECT live_document.deleted_at, NULL::uuid, live_document.id \
               FROM acta.documents live_document \
               WHERE live_document.id = {alias}.document_id \
                 AND {alias}.comment_id IS NULL \
                 AND {alias}.document_id IS NOT NULL \
               UNION ALL \
               SELECT live_task.deleted_at, live_task.id, NULL::uuid \
               FROM acta.tasks live_task \
               WHERE live_task.id = {alias}.task_id \
                 AND {alias}.comment_id IS NULL \
                 AND {alias}.document_id IS NULL \
                 AND {alias}.task_id IS NOT NULL\
             ) attachment_parent \
          WHERE attachment_parent.deleted_at IS NULL \
            AND CASE \
                  WHEN attachment_parent.task_id IS NOT NULL THEN {task} \
                  WHEN attachment_parent.document_id IS NOT NULL THEN {document} \
                  ELSE FALSE \
                END))",
        task = task_path_live_sql("attachment_parent.task_id"),
        document = document_path_live_sql("attachment_parent.document_id"),
    )
}

fn workspace_child_row_live_sql(alias: &str) -> String {
    format!(
        "({alias}.deleted_at IS NULL AND {})",
        workspace_row_live_sql(&format!("{alias}.workspace_id")),
    )
}

fn workspace_row_live_sql(workspace_id: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM acta.workspaces live_workspace \
         WHERE live_workspace.id = {workspace_id} AND live_workspace.deleted_at IS NULL)"
    )
}

fn project_row_live_sql(project_id: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM acta.projects live_project \
         JOIN acta.workspaces live_workspace ON live_workspace.id = live_project.workspace_id \
         WHERE live_project.id = {project_id} AND live_project.deleted_at IS NULL \
           AND live_workspace.deleted_at IS NULL)"
    )
}

fn folder_path_live_sql(folder_id: &str) -> String {
    format!(
        "(EXISTS (SELECT 1 FROM acta.folders live_leaf WHERE live_leaf.id = {folder_id}) \
          AND NOT EXISTS (\
             WITH RECURSIVE folder_up AS (\
                 SELECT live_folder.id, live_folder.parent_folder_id, live_folder.project_id, \
                        live_folder.workspace_id, live_folder.deleted_at, \
                        ARRAY[live_folder.id] AS seen \
                 FROM acta.folders live_folder WHERE live_folder.id = {folder_id} \
                 UNION ALL \
                 SELECT parent.id, parent.parent_folder_id, parent.project_id, \
                        parent.workspace_id, parent.deleted_at, path.seen || parent.id \
                 FROM acta.folders parent \
                 JOIN folder_up path ON parent.id = path.parent_folder_id \
                 WHERE NOT parent.id = ANY(path.seen)\
             ) \
             SELECT 1 FROM folder_up \
             WHERE folder_up.deleted_at IS NOT NULL \
                OR NOT EXISTS (SELECT 1 FROM acta.workspaces live_workspace \
                               WHERE live_workspace.id = folder_up.workspace_id \
                                 AND live_workspace.deleted_at IS NULL) \
                OR (folder_up.parent_folder_id IS NULL \
                    AND folder_up.project_id IS NOT NULL \
                    AND NOT EXISTS (SELECT 1 FROM acta.projects live_project \
                                    WHERE live_project.id = folder_up.project_id \
                                      AND live_project.deleted_at IS NULL))\
          ))"
    )
}

fn document_path_live_sql(document_id: &str) -> String {
    format!(
        "(EXISTS (SELECT 1 FROM acta.documents live_document \
          WHERE live_document.id = {document_id} AND live_document.deleted_at IS NULL \
            AND CASE \
                  WHEN live_document.folder_id IS NOT NULL THEN {folder} \
                  ELSE ({workspace} \
                        AND (live_document.project_id IS NULL \
                             OR {project})) \
                END))",
        folder = folder_path_live_sql("live_document.folder_id"),
        workspace = workspace_row_live_sql("live_document.workspace_id"),
        project = project_row_live_sql("live_document.project_id"),
    )
}

fn board_path_live_sql(board_id: &str) -> String {
    format!(
        "(EXISTS (SELECT 1 FROM acta.boards live_board \
          WHERE live_board.id = {board_id} AND live_board.deleted_at IS NULL \
            AND CASE \
                  WHEN live_board.folder_id IS NOT NULL THEN {folder} \
                  ELSE ({project} AND {workspace}) \
                END))",
        folder = folder_path_live_sql("live_board.folder_id"),
        project = project_row_live_sql("live_board.project_id"),
        workspace = workspace_row_live_sql("live_board.workspace_id"),
    )
}

fn task_path_live_sql(task_id: &str) -> String {
    format!(
        "(EXISTS (SELECT 1 FROM acta.tasks live_task \
          WHERE live_task.id = {task_id} AND live_task.deleted_at IS NULL \
            AND {board}))",
        board = board_path_live_sql("live_task.board_id"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORKSPACE: &str = "acta::workspace::0190c3a4-5b6e-7f80-9a1b-2c3d4e5f6a7b";

    fn grant(target: VisibilityTarget, allow: bool) -> VisibilityGrant {
        VisibilityGrant { target, allow }
    }

    fn reference(raw: &str) -> VisibilityTarget {
        VisibilityTarget::Ref(raw.parse().unwrap())
    }

    fn texts(binds: &[Value]) -> Vec<String> {
        binds
            .iter()
            .filter_map(|value| match value {
                Value::String(Some(text)) => Some(text.to_string()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn all_and_nothing_are_constant_conditions_without_binds() {
        let all = predicate_to_sql(&ListVisibility::All, VisibleKind::Document, "d", 3);
        let nothing = predicate_to_sql(&ListVisibility::Nothing, VisibleKind::Document, "d", 3);

        assert_eq!(all.where_clause, "TRUE");
        assert!(all.binds.is_empty());
        assert_eq!(nothing.where_clause, "FALSE");
        assert!(nothing.binds.is_empty());
    }

    #[test]
    fn rules_that_never_cover_an_acta_row_select_nothing() {
        let rules = ListVisibility::Rules {
            grants: vec![grant(reference("custos::group::g1"), true)],
            denies: vec![],
        };

        let fragment = predicate_to_sql(&rules, VisibleKind::Task, "t", 1);

        assert_eq!(fragment.where_clause, "FALSE");
        assert!(fragment.binds.is_empty());
    }

    #[test]
    fn a_grant_binds_its_segment_tier_and_effect_from_the_first_placeholder() {
        let rules = ListVisibility::Rules {
            grants: vec![grant(reference(WORKSPACE), true)],
            denies: vec![],
        };

        let fragment = predicate_to_sql(&rules, VisibleKind::Document, "d", 4);

        assert_eq!(
            texts(&fragment.binds),
            ["workspace::0190c3a4-5b6e-7f80-9a1b-2c3d4e5f6a7b"]
        );
        assert_eq!(fragment.binds.len(), 3);
        assert!(fragment.where_clause.contains("$4"));
        assert!(fragment.where_clause.contains("$6"));
        assert!(!fragment.where_clause.contains("$7"));
        assert!(!fragment.where_clause.contains("$3"));
        assert!(fragment.where_clause.contains("d.folder_id"));
        assert!(!fragment.where_clause.contains("0190c3a4"));
    }

    #[test]
    fn a_conjunction_translates_both_conditions_with_continuing_placeholders() {
        let left = ListVisibility::Rules {
            grants: vec![grant(reference(WORKSPACE), true)],
            denies: vec![],
        };
        let right = ListVisibility::Rules {
            grants: vec![grant(
                VisibilityTarget::Path(format!("{WORKSPACE}/folder::f1").parse().unwrap()),
                true,
            )],
            denies: vec![reference("acta::folder::f2")],
        };
        let visibility = ListVisibility::And(Box::new(left), Box::new(right));

        let fragment = predicate_to_sql(&visibility, VisibleKind::Document, "d", 4);

        assert_ne!(fragment.where_clause, "FALSE");
        assert!(fragment.where_clause.contains("OFFSET 0"));
        assert!(fragment.where_clause.contains("$4"));
        assert!(fragment.where_clause.contains("$7"));
        assert!(fragment.where_clause.contains("$8"));
        assert_eq!(
            texts(&fragment.binds),
            [
                "workspace::0190c3a4-5b6e-7f80-9a1b-2c3d4e5f6a7b",
                "workspace::0190c3a4-5b6e-7f80-9a1b-2c3d4e5f6a7b",
                "folder::f1",
                "folder::f2",
            ]
        );
        assert_eq!(fragment.binds.len(), 8);
    }

    #[test]
    fn every_target_shape_binds_its_segments_and_denies_add_a_blocking_clause() {
        let rules = ListVisibility::Rules {
            grants: vec![
                grant(
                    VisibilityTarget::Path(format!("{WORKSPACE}/project::p1").parse().unwrap()),
                    true,
                ),
                grant(
                    VisibilityTarget::Selector(
                        format!("{WORKSPACE}/*/folder::f1/**").parse().unwrap(),
                    ),
                    false,
                ),
            ],
            denies: vec![reference("acta::folder::f2")],
        };

        let fragment = predicate_to_sql(&rules, VisibleKind::Folder, "f", 1);

        assert_eq!(
            texts(&fragment.binds),
            [
                "workspace::0190c3a4-5b6e-7f80-9a1b-2c3d4e5f6a7b",
                "project::p1",
                "workspace::0190c3a4-5b6e-7f80-9a1b-2c3d4e5f6a7b",
                "folder::f1",
                "folder::f2",
            ]
        );
        assert!(fragment.where_clause.contains("NOT ("));
        assert!(!fragment.where_clause.contains("folder::f"));
    }
}

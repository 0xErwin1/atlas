//! `GET /api/workspaces/{ws}/events` — the live-updates Server-Sent Events stream.
//!
//! The connect gate is `WorkspaceAccess`: any principal with access to the
//! workspace (a member of any role, or a holder of any grant anywhere in the
//! workspace) may open a stream. Per-event authorization is then applied to every
//! forwarded event, so a principal whose only access is a narrow board/project
//! grant still connects, but sees only the events they may view.
//!
//! For each `LiveEvent` published to the in-process hub the stream:
//! 1. drops cross-tenant events (`workspace_id` mismatch) without a DB hit;
//! 2. for an API-key (agent) connection, drops events for families the key does
//!    not hold `{family}:read` on — a capability pre-filter applied before the
//!    role check; human, root, and group principals carry no scope axis and skip it;
//! 3. resolves the principal's effective role on the event's most-specific
//!    resource (board, else project, else workspace) via the same domain logic the
//!    `Authorized` extractor uses, forwarding only when the role is at least Viewer;
//! 4. forwards the raw envelope JSON verbatim as the SSE `data`, named by the
//!    domain `event_type`.
//!
//! The API-key read-capability set is loaded once, when the connect gate
//! (`WorkspaceAccess`) admits the stream, and reused for every event: capability
//! scopes are static for the life of a key, so — unlike the per-resource ROLE
//! decision — they are never re-loaded per event nor cached in the TTL map below.
//!
//! Per-resource decisions are cached per connection with a short TTL so repeated
//! events on the same board do not re-query the database, while a revoked grant
//! still takes effect within the connection's lifetime.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    extract::State,
    response::sse::{Event, KeepAlive, Sse},
};
use futures::Stream;
use sea_orm::DatabaseConnection;
use serde::Deserialize;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::time::Instant;
use uuid::Uuid;

use atlas_acta::actor::Actor;
use atlas_acta::actor::WorkspaceCtx;
use atlas_acta::entities::identity::MemberRole;
use atlas_acta::entities::identity::Workspace;
use atlas_acta::ids::BoardId;
use atlas_acta::ids::ProjectId;
use atlas_acta::permissions::ResourceRef;
use atlas_core::principal::Principal;
use atlas_core::principal::UserId;
use atlas_custos::capability::CapabilityFamily;

use crate::{
    authz::{
        authorized::{
            ReadScopeSet, acta_core_action, acta_core_ref, build_board_chain, build_document_chain,
            can_secondary_see, resolve_folder_ancestry,
        },
        extractors::WorkspaceAccess,
        policy::{ChainSegment, ResourceChain},
    },
    config::EnforcementMode,
    error::ApiError,
    live::LiveEvent,
    persistence::repos::{PgProjectRepo, ProjectRepo},
    state::AppState,
};

/// How long a per-resource authorization decision is trusted before it is
/// re-resolved. Short enough that a revoked grant takes effect within the
/// connection's lifetime; long enough that a burst of events on one board does
/// not re-query the database for each event.
const DECISION_TTL: Duration = Duration::from_secs(30);

/// Idle keep-alive interval, so proxies do not drop an otherwise silent stream.
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(15);

/// Opens a live-updates SSE stream for the authenticated principal.
///
/// Authorization to open the stream is enforced by the `WorkspaceAccess`
/// extractor before any response body is produced, so an unauthenticated or
/// cross-tenant request is rejected without ever opening a stream.
#[utoipa::path(
    get,
    path = "/workspaces/{ws}/events",
    tag = "events",
    security(("bearer_auth" = [])),
    params(
        ("ws" = String, Path, description = "Workspace slug"),
    ),
    responses(
        (
            status = 200,
            description = "Server-Sent Events stream of live workspace updates",
            content_type = "text/event-stream",
            body = String,
        ),
        (status = 401, description = "Unauthenticated"),
        (status = 404, description = "Workspace not found or principal has no access"),
    )
)]
pub(crate) async fn stream_events(
    access: WorkspaceAccess,
    State(state): State<AppState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let connection = ConnectionState {
        app: state.clone(),
        receiver: state.live.subscribe(),
        db: state.db.clone(),
        principal: access.principal,
        membership: access.membership,
        workspace: access.workspace,
        read_scopes: access.read_scopes,
        decisions: HashMap::new(),
    };

    Sse::new(event_stream(connection)).keep_alive(KeepAlive::new().interval(KEEP_ALIVE_INTERVAL))
}

/// Per-connection state threaded through the event stream.
struct ConnectionState {
    app: AppState,
    receiver: broadcast::Receiver<LiveEvent>,
    db: Arc<DatabaseConnection>,
    principal: Principal,
    membership: Option<MemberRole>,
    workspace: Workspace,
    /// The API key's read-capability set, loaded once at connect time and present
    /// only for a `Principal::ApiKey` connection. `None` for users, root, and
    /// groups, which have no scope axis and read every family. Static for the
    /// connection's lifetime, so it is deliberately not part of the TTL-refreshed
    /// `decisions` cache below.
    read_scopes: Option<ReadScopeSet>,
    /// Cache of per-resource authorization decisions, keyed by resource kind,
    /// resource id, and deletion state with the instant the decision was made.
    decisions: HashMap<EventDecisionKey, (bool, Instant)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum EventResourceKind {
    Document,
    Folder,
    Board,
    Project,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct EventDecisionKey {
    kind: EventResourceKind,
    id: Uuid,
    is_deletion: bool,
}

/// Builds the SSE event stream from the connection's broadcast receiver.
///
/// Filtering is expressed by *not* yielding an item; only forwarded events and
/// the lag `resync` signal produce SSE frames, so the stream item is infallible.
/// A `Lagged` receiver emits a single `resync` event (the client should reload),
/// then continues; a `Closed` channel ends the stream.
fn event_stream(state: ConnectionState) -> impl Stream<Item = Result<Event, Infallible>> {
    futures::stream::unfold(state, |mut state| async move {
        loop {
            match state.receiver.recv().await {
                Ok(event) => {
                    if event.workspace_id != state.workspace.id.0 {
                        continue;
                    }

                    if authorize_event(&mut state, &event).await {
                        let frame = Event::default()
                            .event(event.event_type.as_str())
                            .data(event.payload.as_ref());
                        return Some((Ok(frame), state));
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    let frame = Event::default().event("resync").data("");
                    return Some((Ok(frame), state));
                }
                Err(RecvError::Closed) => return None,
            }
        }
    })
}

/// The document and folder ids an event names.
///
/// Presence events already carry `document_id` on the `LiveEvent`. Outbox-sourced
/// events carry it inside the envelope's `data` object, so the id is read from
/// the payload here rather than by widening the stored schema.
fn event_resource_ids(event: &LiveEvent) -> (Option<Uuid>, Option<Uuid>) {
    #[derive(Deserialize)]
    struct PayloadIds {
        #[serde(default)]
        data: Option<DataIds>,
    }

    #[derive(Deserialize)]
    struct DataIds {
        #[serde(default)]
        document_id: Option<Uuid>,
        #[serde(default)]
        folder_id: Option<Uuid>,
    }

    let data = serde_json::from_str::<PayloadIds>(&event.payload)
        .ok()
        .and_then(|payload| payload.data);

    let document_id = event
        .document_id
        .or_else(|| data.as_ref().and_then(|ids| ids.document_id));
    let folder_id = data.and_then(|ids| ids.folder_id);

    (document_id, folder_id)
}

fn event_is_deletion(event: &LiveEvent) -> bool {
    event.event_type.ends_with(".deleted")
}

/// Decides whether `event` may be forwarded to this connection's principal,
/// consulting and refreshing the per-resource decision cache.
///
/// A workspace-level event that names no resource is always forwarded: the
/// connect gate already proved the principal has workspace access. An event
/// naming a document, folder, board or project is resolved through that
/// resource's own permission chain and fails closed when it cannot be resolved.
async fn authorize_event(state: &mut ConnectionState, event: &LiveEvent) -> bool {
    // Capability pre-filter: an agent only receives events for families it holds
    // `{family}:read` on. Applied before the role check and only for a scoped
    // ApiKey connection; humans, root, and groups carry no scope axis (`None`).
    if let Some(read_scopes) = &state.read_scopes
        && !event_allowed_by_read_scopes(read_scopes, event)
    {
        return false;
    }

    // Most-specific resource first: a document- or folder-scoped event is gated
    // by its own chain, never by the coarser board/project routing.
    let Some(key) = event_decision_key(event) else {
        return true;
    };

    if let Some((allowed, decided_at)) = state.decisions.get(&key)
        && decided_at.elapsed() < DECISION_TTL
    {
        return *allowed;
    }

    let allowed = resolve_event_access(state, event).await;
    state.decisions.insert(key, (allowed, Instant::now()));
    allowed
}

fn event_decision_key(event: &LiveEvent) -> Option<EventDecisionKey> {
    let (document_id, folder_id) = event_resource_ids(event);
    let is_deletion = event_is_deletion(event);
    if let Some(id) = document_id {
        return Some(EventDecisionKey {
            kind: EventResourceKind::Document,
            id,
            is_deletion,
        });
    }
    if let Some(id) = folder_id {
        return Some(EventDecisionKey {
            kind: EventResourceKind::Folder,
            id,
            is_deletion,
        });
    }
    if let Some(id) = event.board_id {
        return Some(EventDecisionKey {
            kind: EventResourceKind::Board,
            id,
            is_deletion,
        });
    }
    event.project_id.map(|id| EventDecisionKey {
        kind: EventResourceKind::Project,
        id,
        is_deletion,
    })
}

/// The capability family that gates an event's `event_type` for API-key
/// read-scope filtering.
///
/// The `event_type` string is `family.action` (e.g. `task.created`); the family
/// is derived from its prefix. `presence.updated` carries no family in its type —
/// it is resolved from the event's routing ids by the caller. Any prefix outside
/// the known set is `Unknown` and dropped for a scoped agent (fail closed), so a
/// newly introduced event type never leaks to an under-scoped key by default.
enum EventTypeFamily {
    /// Governed by exactly one capability family; require `{family}:read`.
    Family(CapabilityFamily),
    /// `presence.updated`: the family lives in the routing ids, not the type.
    Presence,
    /// No known family and not presence: dropped for a scoped agent (fail closed).
    Unknown,
}

/// Classifies an `event_type` string into the capability family that gates it.
///
/// Boards and columns fold into the `Boards` family, mirroring the route registry
/// gating column and status-template routes as `boards:*`.
fn classify_event_type(event_type: &str) -> EventTypeFamily {
    let prefix = event_type.split('.').next().unwrap_or(event_type);

    match prefix {
        "task" => EventTypeFamily::Family(CapabilityFamily::Tasks),
        "document" => EventTypeFamily::Family(CapabilityFamily::Docs),
        "board" | "column" => EventTypeFamily::Family(CapabilityFamily::Boards),
        "folder" => EventTypeFamily::Family(CapabilityFamily::Folders),
        "project" => EventTypeFamily::Family(CapabilityFamily::Projects),
        "presence" => EventTypeFamily::Presence,
        _ => EventTypeFamily::Unknown,
    }
}

/// The capability family a `presence.updated` event is gated by, resolved from its
/// routing ids most-specific-first — mirroring `authorize_event`'s
/// document → board precedence. `None` for a workspace-level presence event
/// carrying neither id, which the connect gate already authorized.
fn presence_read_family(event: &LiveEvent) -> Option<CapabilityFamily> {
    if event.document_id.is_some() {
        Some(CapabilityFamily::Docs)
    } else if event.board_id.is_some() {
        Some(CapabilityFamily::Boards)
    } else {
        None
    }
}

/// Whether a scoped API-key connection may receive `event` given its read
/// capabilities. Called only for `Principal::ApiKey` connections carrying a
/// `ReadScopeSet`; users, root, and groups bypass this entirely.
///
/// Fails closed: an event whose type maps to no known family (and is not a
/// resolvable workspace-level or presence case) is not forwarded.
fn event_allowed_by_read_scopes(read_scopes: &ReadScopeSet, event: &LiveEvent) -> bool {
    match classify_event_type(&event.event_type) {
        EventTypeFamily::Family(family) => read_scopes.allows(family),
        EventTypeFamily::Presence => match presence_read_family(event) {
            Some(family) => read_scopes.allows(family),
            None => true,
        },
        EventTypeFamily::Unknown => false,
    }
}

/// Resolves the principal's effective role on the event's most-specific resource
/// and returns whether it is at least Viewer. Any resolution failure — a deleted
/// or unresolvable resource, or a database error — is treated as "not viewable"
/// (fail closed). Under enforcement a deletion event is decided on its closest
/// live container, because V2 treats the deleted row as missing.
async fn resolve_event_access(state: &ConnectionState, event: &LiveEvent) -> bool {
    let Some(key) = event_decision_key(event) else {
        return true;
    };
    let deletion = event_is_deletion(event);
    let enforced = state.app.enforce_authorize == EnforcementMode::On;

    let chain = match build_event_chain(&state.db, &state.workspace, event).await {
        Ok(Some(chain)) => chain,
        Ok(None) if enforced && deletion && matches!(key.kind, EventResourceKind::Project) => {
            ResourceChain {
                segments: vec![ChainSegment {
                    resource: ResourceRef::Workspace,
                    visibility: None,
                }],
            }
        }
        Ok(None) | Err(_) => return false,
    };

    let (kind, id) = if enforced && deletion {
        // `task.deleted` and `column.deleted` key the live board, which V2
        // still sees, so the board itself is the closest live container; the
        // other deletion events key the deleted row, whose closest live
        // container is the next chain segment.
        let segment = if matches!(event.event_type.as_str(), "task.deleted" | "column.deleted") {
            chain.segments.first()
        } else {
            chain.segments.get(1).or_else(|| chain.segments.first())
        };
        let Some(segment) = segment else {
            return false;
        };
        match segment.resource {
            ResourceRef::Workspace => ("workspace", state.workspace.id.0),
            ResourceRef::Project(id) => ("project", id.0),
            ResourceRef::Folder(id) => ("folder", id.0),
            ResourceRef::Document(id) => ("document", id.0),
            ResourceRef::Board(id) => ("board", id.0),
        }
    } else {
        let kind = match key.kind {
            EventResourceKind::Document => "document",
            EventResourceKind::Folder => "folder",
            EventResourceKind::Board => "board",
            EventResourceKind::Project => "project",
        };
        (kind, key.id)
    };
    let Ok(target) = acta_core_ref(kind, id) else {
        return false;
    };
    let Ok(action) = acta_core_action(kind, "read") else {
        return false;
    };

    matches!(
        can_secondary_see(
            &state.app,
            &state.principal,
            state.membership.clone(),
            &state.workspace,
            &chain,
            &target,
            &action,
        )
        .await,
        Ok(true)
    )
}

/// Builds the permission chain for the event's most-specific resource, reusing
/// the same chain builders the request extractors use.
///
/// Document and folder events resolve through the document or folder they name,
/// including outbox-sourced project-less events whose id lives in the payload.
/// Board-scoped events resolve against the `board → project → workspace` chain.
/// A `*.deleted` event still resolves through its soft-deleted resource so a
/// principal who could see it learns of the deletion, without leaking one they
/// could not. Returns `Ok(None)` when the scope cannot be resolved (fail closed).
async fn build_event_chain(
    db: &DatabaseConnection,
    workspace: &Workspace,
    event: &LiveEvent,
) -> Result<Option<ResourceChain>, ApiError> {
    let allow_deleted = event_is_deletion(event);
    let (document_id, folder_id) = event_resource_ids(event);

    if let Some(document_uuid) = document_id {
        return build_document_event_chain(db, workspace, document_uuid, allow_deleted).await;
    }

    if let Some(folder_uuid) = folder_id {
        return build_folder_event_chain(db, workspace, folder_uuid, allow_deleted).await;
    }

    if let Some(board_uuid) = event.board_id {
        let board_id = BoardId(board_uuid);

        let project_id = match event.project_id {
            Some(project_uuid) => ProjectId(project_uuid),
            None => match load_board_project(db, workspace, board_id, allow_deleted).await? {
                Some(project_id) => project_id,
                None => return Ok(None),
            },
        };

        let chain = build_board_chain(db, workspace, board_id, project_id).await?;
        return Ok(Some(chain));
    }

    if let Some(project_uuid) = event.project_id {
        return build_project_chain(db, workspace, ProjectId(project_uuid)).await;
    }

    Ok(None)
}

/// Looks up the board's project, used for board-scoped events whose routing
/// omits the project id (e.g. `column.deleted`). A deletion may follow the
/// board's own, so it also reads a soft-deleted board.
async fn load_board_project(
    db: &DatabaseConnection,
    workspace: &Workspace,
    board_id: BoardId,
    allow_deleted: bool,
) -> Result<Option<ProjectId>, ApiError> {
    use atlas_acta_postgres::entities::boards_tasks::board;
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

    let mut query =
        board::Entity::find_by_id(board_id.0).filter(board::Column::WorkspaceId.eq(workspace.id.0));
    if !allow_deleted {
        query = query.filter(board::Column::DeletedAt.is_null());
    }

    let row = query.one(db).await.map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    Ok(row.map(|r| ProjectId(r.project_id)))
}

/// Builds the full `document → folder ancestry → project → workspace` chain for a
/// document-scoped event, reusing the same builder the document request extractors
/// use so event visibility exactly equals document view access.
///
/// The document is re-loaded from its id (the event carries no folder/project
/// routing) so its folder ancestry and effective project are resolved fresh.
/// A `*.deleted` event may load the soft-deleted row so whoever could open the
/// document still receives its deletion; other events require the live row.
/// Returns `Ok(None)` when the document is absent (cross-tenant or unresolvable),
/// which fails the event closed.
async fn build_document_event_chain(
    db: &DatabaseConnection,
    workspace: &Workspace,
    document_uuid: Uuid,
    allow_deleted: bool,
) -> Result<Option<ResourceChain>, ApiError> {
    use atlas_acta_postgres::entities::documents::{document, document_from};
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

    let mut query = document::Entity::find_by_id(document_uuid)
        .filter(document::Column::WorkspaceId.eq(workspace.id.0));
    if !allow_deleted {
        query = query.filter(document::Column::DeletedAt.is_null());
    }

    let row = query.one(db).await.map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    let Some(row) = row else {
        return Ok(None);
    };

    let doc = document_from(row).map_err(|message| ApiError::Internal { message })?;
    let chain = build_document_chain(db, workspace, &doc).await?;

    Ok(Some(chain))
}

/// Folders the permission resolver reads above a leaf folder.
const MAX_FOLDER_ANCESTORS: usize = 31;

/// Builds the `folder ancestry → project → workspace` chain for a folder-scoped
/// event. The folder itself is always the first segment so a grant on it (or a
/// project visibility) admits a deletion event after the row is soft-deleted;
/// non-deleted events require the leaf row to be live.
async fn build_folder_event_chain(
    db: &DatabaseConnection,
    workspace: &Workspace,
    folder_uuid: Uuid,
    allow_deleted: bool,
) -> Result<Option<ResourceChain>, ApiError> {
    use atlas_acta_postgres::entities::workspace_core::{folder, folder_from};
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

    let mut query = folder::Entity::find_by_id(folder_uuid)
        .filter(folder::Column::WorkspaceId.eq(workspace.id.0));
    if !allow_deleted {
        query = query.filter(folder::Column::DeletedAt.is_null());
    }

    let row = query.one(db).await.map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;

    let Some(row) = row else {
        return Ok(None);
    };

    let leaf = folder_from(row);
    let mut segments = vec![ChainSegment {
        resource: ResourceRef::Folder(leaf.id),
        visibility: None,
    }];

    // The resolver's chain counts the leaf in its depth bound; loading the leaf
    // apart admits a deleted one, so its ancestry is cut one level shorter.
    let mut ancestors = match leaf.parent_folder_id {
        Some(parent_id) => resolve_folder_ancestry(db, workspace.id, parent_id).await?,
        None => Vec::new(),
    };
    ancestors.truncate(MAX_FOLDER_ANCESTORS);
    let effective_project_id = ancestors
        .last()
        .map_or(leaf.project_id, |root| root.project_id);
    segments.extend(ancestors.into_iter().map(|folder| ChainSegment {
        resource: ResourceRef::Folder(folder.id),
        visibility: None,
    }));

    if let Some(project_id) = effective_project_id {
        let repo = PgProjectRepo { conn: db.clone() };
        let ctx = WorkspaceCtx::new(
            workspace.id,
            Actor::User(atlas_acta::actor::UserAttributionId(UserId::new().0)),
        );
        let project = repo
            .find(&ctx, project_id)
            .await
            .map_err(|e| ApiError::Internal {
                message: e.to_string(),
            })?;

        if let Some(p) = project {
            segments.push(ChainSegment {
                resource: ResourceRef::Project(project_id),
                visibility: Some(p.visibility.clone()),
            });
        }
    }

    segments.push(ChainSegment {
        resource: ResourceRef::Workspace,
        visibility: None,
    });

    Ok(Some(ResourceChain { segments }))
}

/// Builds the `project → workspace` chain for a project-scoped event, carrying
/// the project's visibility so member visibility contributes to resolution.
/// Returns `Ok(None)` when the project is absent (deleted or cross-tenant).
async fn build_project_chain(
    db: &DatabaseConnection,
    workspace: &Workspace,
    project_id: ProjectId,
) -> Result<Option<ResourceChain>, ApiError> {
    let repo = PgProjectRepo { conn: db.clone() };
    let ctx = WorkspaceCtx::new(
        workspace.id,
        Actor::User(atlas_acta::actor::UserAttributionId(UserId::new().0)),
    );

    let Some(project) = repo
        .find(&ctx, project_id)
        .await
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?
    else {
        return Ok(None);
    };

    let chain = ResourceChain {
        segments: vec![
            ChainSegment {
                resource: ResourceRef::Project(project_id),
                visibility: Some(project.visibility.clone()),
            },
            ChainSegment {
                resource: ResourceRef::Workspace,
                visibility: None,
            },
        ],
    };

    Ok(Some(chain))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Arc;

    use atlas_acta::entities::events::BoardCreatedPayload;
    use atlas_acta::entities::events::BoardDeletedPayload;
    use atlas_acta::entities::events::BoardMovedPayload;
    use atlas_acta::entities::events::BoardUpdatedPayload;
    use atlas_acta::entities::events::ColumnCreatedPayload;
    use atlas_acta::entities::events::ColumnDeletedPayload;
    use atlas_acta::entities::events::DocumentCreatedPayload;
    use atlas_acta::entities::events::DocumentDeletedPayload;
    use atlas_acta::entities::events::DocumentMovedPayload;
    use atlas_acta::entities::events::DocumentUpdatedPayload;
    use atlas_acta::entities::events::DomainEvent;
    use atlas_acta::entities::events::FolderCreatedPayload;
    use atlas_acta::entities::events::FolderDeletedPayload;
    use atlas_acta::entities::events::ProjectCreatedPayload;
    use atlas_acta::entities::events::TaskCreatedPayload;
    use atlas_acta::entities::events::TaskDeletedPayload;
    use atlas_acta::entities::events::TaskMovedPayload;
    use atlas_acta::entities::events::TaskUpdatedPayload;
    use atlas_acta::ids::BoardId;
    use atlas_acta::ids::ColumnId;
    use atlas_acta::ids::DocumentId;
    use atlas_acta::ids::FolderId;
    use atlas_acta::ids::ProjectId;
    use atlas_acta::ids::RevisionId;
    use atlas_acta::ids::TaskId;
    use atlas_custos::capability::Capability;
    use atlas_custos::capability::CapabilityAction;

    fn nid<T: From<Uuid>>() -> T {
        Uuid::now_v7().into()
    }

    /// Every domain event this system emits, one instance per variant. The
    /// exhaustiveness guard is [`expected_family`]'s catch-all-free match: adding a
    /// `DomainEvent` variant fails to compile until it is consciously classified,
    /// and this list must then be extended for the round-trip assertion to cover it.
    fn all_domain_events() -> Vec<DomainEvent> {
        vec![
            DomainEvent::TaskCreated(TaskCreatedPayload {
                task_id: TaskId(nid()),
                title: "t".into(),
                project_id: ProjectId(nid()),
                board_id: BoardId(nid()),
                column_id: ColumnId(nid()),
            }),
            DomainEvent::TaskUpdated(TaskUpdatedPayload {
                task_id: TaskId(nid()),
                changed_fields: vec!["title".into()],
            }),
            DomainEvent::TaskMoved(TaskMovedPayload {
                task_id: TaskId(nid()),
                from_column_id: ColumnId(nid()),
                to_column_id: ColumnId(nid()),
            }),
            DomainEvent::TaskDeleted(TaskDeletedPayload {
                task_id: TaskId(nid()),
            }),
            DomainEvent::DocumentCreated(DocumentCreatedPayload {
                document_id: DocumentId(nid()),
                slug: "d".into(),
                title: "D".into(),
                project_id: None,
                folder_id: None,
            }),
            DomainEvent::DocumentUpdated(DocumentUpdatedPayload {
                document_id: DocumentId(nid()),
                revision_id: RevisionId(nid()),
                seq: 1,
            }),
            DomainEvent::DocumentDeleted(DocumentDeletedPayload {
                document_id: DocumentId(nid()),
            }),
            DomainEvent::DocumentMoved(DocumentMovedPayload {
                document_id: DocumentId(nid()),
                from_folder_id: None,
                to_folder_id: None,
                project_id: None,
            }),
            DomainEvent::BoardCreated(BoardCreatedPayload {
                board_id: BoardId(nid()),
                project_id: ProjectId(nid()),
                name: "b".into(),
            }),
            DomainEvent::BoardUpdated(BoardUpdatedPayload {
                board_id: BoardId(nid()),
                changed_fields: vec!["name".into()],
            }),
            DomainEvent::BoardDeleted(BoardDeletedPayload {
                board_id: BoardId(nid()),
                project_id: ProjectId(nid()),
            }),
            DomainEvent::BoardMoved(BoardMovedPayload {
                board_id: BoardId(nid()),
                from_folder_id: None,
                to_folder_id: None,
                project_id: ProjectId(nid()),
            }),
            DomainEvent::ColumnCreated(ColumnCreatedPayload {
                board_id: BoardId(nid()),
                column_id: ColumnId(nid()),
                name: "c".into(),
            }),
            DomainEvent::ColumnDeleted(ColumnDeletedPayload {
                board_id: BoardId(nid()),
                column_id: ColumnId(nid()),
            }),
            DomainEvent::FolderCreated(FolderCreatedPayload {
                folder_id: FolderId(nid()),
                project_id: None,
                name: "f".into(),
            }),
            DomainEvent::FolderDeleted(FolderDeletedPayload {
                folder_id: FolderId(nid()),
                project_id: None,
            }),
            DomainEvent::ProjectCreated(ProjectCreatedPayload {
                project_id: ProjectId(nid()),
                name: "p".into(),
                slug: "p".into(),
            }),
        ]
    }

    /// The family every domain event must be gated by. The match has no catch-all,
    /// so a new `DomainEvent` variant forces a compile error here — the conscious
    /// classification the design requires — rather than silently failing open or
    /// closed at runtime.
    fn expected_family(event: &DomainEvent) -> CapabilityFamily {
        match event {
            DomainEvent::TaskCreated(_)
            | DomainEvent::TaskUpdated(_)
            | DomainEvent::TaskMoved(_)
            | DomainEvent::TaskDeleted(_) => CapabilityFamily::Tasks,
            DomainEvent::DocumentCreated(_)
            | DomainEvent::DocumentUpdated(_)
            | DomainEvent::DocumentMoved(_)
            | DomainEvent::DocumentDeleted(_) => CapabilityFamily::Docs,
            DomainEvent::BoardCreated(_)
            | DomainEvent::BoardUpdated(_)
            | DomainEvent::BoardDeleted(_)
            | DomainEvent::BoardMoved(_)
            | DomainEvent::ColumnCreated(_)
            | DomainEvent::ColumnDeleted(_) => CapabilityFamily::Boards,
            DomainEvent::FolderCreated(_) | DomainEvent::FolderDeleted(_) => {
                CapabilityFamily::Folders
            }
            DomainEvent::ProjectCreated(_) => CapabilityFamily::Projects,
        }
    }

    fn live_event(
        event_type: &str,
        board_id: Option<Uuid>,
        document_id: Option<Uuid>,
    ) -> LiveEvent {
        LiveEvent {
            workspace_id: Uuid::now_v7(),
            project_id: None,
            board_id,
            document_id,
            event_type: event_type.to_string(),
            payload: Arc::from("{}"),
        }
    }

    fn read_scopes(families: &[CapabilityFamily]) -> ReadScopeSet {
        let scopes: Vec<Capability> = families
            .iter()
            .map(|family| Capability {
                family: *family,
                action: CapabilityAction::Read,
            })
            .collect();

        ReadScopeSet::from_scopes(&scopes)
    }

    #[test]
    fn every_domain_event_type_classifies_to_its_family() {
        for event in all_domain_events() {
            let expected = expected_family(&event);
            match classify_event_type(event.event_type()) {
                EventTypeFamily::Family(family) => assert_eq!(
                    family,
                    expected,
                    "{} must gate on {expected:?}",
                    event.event_type()
                ),
                EventTypeFamily::Presence | EventTypeFamily::Unknown => {
                    panic!("{} must classify as a family", event.event_type())
                }
            }
        }
    }

    #[test]
    fn presence_family_resolves_by_routing_id_most_specific_first() {
        let doc = Uuid::now_v7();
        let board = Uuid::now_v7();

        // Document presence gates on Docs even when a board id is also present.
        assert_eq!(
            presence_read_family(&live_event("presence.updated", Some(board), Some(doc))),
            Some(CapabilityFamily::Docs)
        );
        assert_eq!(
            presence_read_family(&live_event("presence.updated", Some(board), None)),
            Some(CapabilityFamily::Boards)
        );
        assert_eq!(
            presence_read_family(&live_event("presence.updated", None, None)),
            None
        );
    }

    #[test]
    fn scoped_agent_receives_only_held_families() {
        let scopes = read_scopes(&[CapabilityFamily::Tasks, CapabilityFamily::Docs]);

        assert!(event_allowed_by_read_scopes(
            &scopes,
            &live_event("task.created", None, None)
        ));
        assert!(event_allowed_by_read_scopes(
            &scopes,
            &live_event("document.updated", None, None)
        ));
        assert!(!event_allowed_by_read_scopes(
            &scopes,
            &live_event("board.created", None, None)
        ));
        assert!(!event_allowed_by_read_scopes(
            &scopes,
            &live_event("column.created", None, None)
        ));
        assert!(!event_allowed_by_read_scopes(
            &scopes,
            &live_event("folder.created", None, None)
        ));
        assert!(!event_allowed_by_read_scopes(
            &scopes,
            &live_event("project.created", None, None)
        ));
    }

    #[test]
    fn presence_gate_follows_routed_family() {
        let doc_only = read_scopes(&[CapabilityFamily::Docs]);
        let board_only = read_scopes(&[CapabilityFamily::Boards]);
        let doc = Uuid::now_v7();
        let board = Uuid::now_v7();

        assert!(event_allowed_by_read_scopes(
            &doc_only,
            &live_event("presence.updated", None, Some(doc))
        ));
        assert!(!event_allowed_by_read_scopes(
            &doc_only,
            &live_event("presence.updated", Some(board), None)
        ));
        assert!(event_allowed_by_read_scopes(
            &board_only,
            &live_event("presence.updated", Some(board), None)
        ));

        // Workspace-level presence (no routing id) is forwarded once connected,
        // regardless of which families the key holds.
        let none = read_scopes(&[]);
        assert!(event_allowed_by_read_scopes(
            &none,
            &live_event("presence.updated", None, None)
        ));
    }

    #[test]
    fn unknown_event_type_is_dropped_for_scoped_agent() {
        // A key holding every read family still drops an event whose type maps to
        // no known family: fail closed, never fail open.
        let all = read_scopes(&[
            CapabilityFamily::Tasks,
            CapabilityFamily::Docs,
            CapabilityFamily::Boards,
            CapabilityFamily::Folders,
            CapabilityFamily::Projects,
        ]);

        assert!(!event_allowed_by_read_scopes(
            &all,
            &live_event("widget.exploded", None, None)
        ));
        assert!(!event_allowed_by_read_scopes(
            &all,
            &live_event("no_delimiter", None, None)
        ));
    }
}

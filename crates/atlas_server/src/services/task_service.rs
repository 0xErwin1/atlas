use atlas_acta::actor::WorkspaceCtx;
use atlas_acta::entities::boards_tasks::ActivityKind;
use atlas_acta::entities::boards_tasks::ActivityPayload;
use atlas_acta::entities::boards_tasks::AssigneeRef;
use atlas_acta::entities::boards_tasks::InitialTaskReference;
use atlas_acta::entities::boards_tasks::NewTask;
use atlas_acta::entities::boards_tasks::NewTaskActivity;
use atlas_acta::entities::boards_tasks::NewTaskAssignee;
use atlas_acta::entities::boards_tasks::NewTaskChecklistItem;
use atlas_acta::entities::boards_tasks::NewTaskReference;
use atlas_acta::entities::boards_tasks::PositionBetween;
use atlas_acta::entities::boards_tasks::ReferenceKind;
use atlas_acta::entities::boards_tasks::Task;
use atlas_acta::entities::boards_tasks::TaskActivity;
use atlas_acta::entities::boards_tasks::TaskAssignee;
use atlas_acta::entities::boards_tasks::TaskChecklistItem;
use atlas_acta::entities::boards_tasks::TaskChecklistItemPatch;
use atlas_acta::entities::boards_tasks::TaskPatch;
use atlas_acta::entities::boards_tasks::TaskReference;
use atlas_acta::entities::comments::Comment;
use atlas_acta::entities::comments::CommentOwner;
use atlas_acta::entities::events::DomainEvent;
use atlas_acta::entities::events::TaskCreatedPayload;
use atlas_acta::entities::events::TaskDeletedPayload;
use atlas_acta::entities::events::TaskMovedPayload;
use atlas_acta::entities::events::TaskUpdatedPayload;
use atlas_acta::ids::BoardId;
use atlas_acta::ids::ChecklistItemId;
use atlas_acta::ids::ColumnId;
use atlas_acta::ids::CommentDraftId;
use atlas_acta::ids::CommentId;
use atlas_acta::ids::ProjectId;
use atlas_acta::ids::TaskActivityId;
use atlas_acta::ids::TaskId;
use atlas_acta::ids::TaskReferenceId;
use atlas_core::error::DomainError;
use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter,
    QuerySelect, TransactionTrait,
};

use atlas_acta::entities::documents::ExtractedLink;
use atlas_acta::entities::documents::LinkSource;
use sea_orm::ConnectionTrait;

use atlas_acta_postgres::entities::boards_tasks::{
    board, board_column, task, task_checklist_item, task_checklist_item_from,
};
use atlas_acta_postgres::entities::documents::comment_attachment_draft;
use atlas_acta_postgres::repos::boards_tasks::{
    PgTaskActivityRepo, PgTaskAssigneeRepo, PgTaskChecklistRepo, PgTaskReferenceRepo, PgTaskRepo,
    TaskActivityRepo as _,
};
use atlas_acta_postgres::repos::comments::{CommentRepo as _, PgCommentRepo};
use atlas_acta_postgres::repos::documents::PgDocumentLinkRepo;
use atlas_acta_postgres::repos::outbox::PgOutboxRepo;
use atlas_acta_postgres::repos::search_index_queue::PgSearchIndexQueueRepo;
use atlas_postgres::db_err;

/// Result of a checklist item promotion: the three records committed atomically.
pub struct PromotionResult {
    pub task: Task,
    pub parent_reference: TaskReference,
    pub checklist_item: TaskChecklistItem,
}

/// The task and references created in a single task-creation transaction.
pub struct CreateTaskWithReferencesResult {
    pub task: Task,
    pub references: Vec<TaskReference>,
}

/// Coordinates multi-table transactions for task mutations.
///
/// Every state-changing method opens one `DatabaseTransaction`, runs the core
/// mutation and the activity append on that same connection, then commits once.
/// A failure at any step rolls back both the mutation and the activity, satisfying
/// the "no tearing" requirement from spec Req 7 and the move↔activity atomicity
/// guarantee from the design.
pub struct TaskService {
    conn: DatabaseConnection,
    comments: crate::services::CommentService,
}

impl TaskService {
    pub fn new(conn: DatabaseConnection) -> Self {
        Self {
            comments: crate::services::CommentService::new(conn.clone()),
            conn,
        }
    }

    pub fn with_comment_service(
        conn: DatabaseConnection,
        comments: crate::services::CommentService,
    ) -> Self {
        Self { conn, comments }
    }

    /// Creates a task and appends a `Created` activity in the same transaction.
    pub async fn create(&self, ctx: &WorkspaceCtx, new: NewTask) -> Result<Task, DomainError> {
        Ok(self
            .create_with_references(ctx, new, Vec::new())
            .await?
            .task)
    }

    /// Creates a task and its pre-validated initial references atomically.
    pub async fn create_with_references(
        &self,
        ctx: &WorkspaceCtx,
        new: NewTask,
        initial_references: Vec<InitialTaskReference>,
    ) -> Result<CreateTaskWithReferencesResult, DomainError> {
        self.create_with_references_under(ctx, new, None, initial_references)
            .await
    }

    /// Creates a task — or, when `parent` is given, a sub-task of it — together
    /// with its pre-validated initial references, atomically.
    ///
    /// A sub-task is an ordinary task carrying a parent: it takes the same fields,
    /// validation and activity as any other creation. The only extra work is
    /// re-indexing the parent, whose child set changed.
    pub async fn create_with_references_under(
        &self,
        ctx: &WorkspaceCtx,
        new: NewTask,
        parent: Option<TaskId>,
        initial_references: Vec<InitialTaskReference>,
    ) -> Result<CreateTaskWithReferencesResult, DomainError> {
        let txn = self.conn.begin().await.map_err(db_err)?;

        let target_board_id = new.board_id;
        let target_column_id = new.column_id;
        let target_project_id = new.project_id;
        validate_column_in_board(
            &txn,
            ctx,
            target_board_id,
            target_column_id,
            target_project_id,
        )
        .await?;

        let task = PgTaskRepo::create_in(&txn, ctx, new, parent).await?;

        let mut references = Vec::with_capacity(initial_references.len());
        for reference in initial_references {
            references.push(
                PgTaskReferenceRepo::create_in(
                    &txn,
                    ctx,
                    NewTaskReference {
                        source_task_id: task.id,
                        kind: reference.kind,
                        target_task_id: reference.target_task_id,
                        target_document_id: reference.target_document_id,
                    },
                )
                .await?,
            );
        }

        sync_task_description_links(&txn, ctx, task.id, &task.description).await?;

        PgTaskActivityRepo::append_in(
            &txn,
            ctx,
            NewTaskActivity {
                task_id: task.id,
                kind: ActivityKind::Created,
                payload: ActivityPayload::Created,
            },
        )
        .await?;

        PgOutboxRepo::insert_in(
            &txn,
            ctx,
            Some(task.project_id),
            Some(task.board_id),
            DomainEvent::TaskCreated(TaskCreatedPayload {
                task_id: task.id,
                title: task.title.clone(),
                project_id: task.project_id,
                board_id: task.board_id,
                column_id: task.column_id,
            }),
        )
        .await?;

        PgSearchIndexQueueRepo::enqueue_task_in(&txn, ctx.workspace_id, task.id).await?;
        if let Some(parent_id) = parent {
            PgSearchIndexQueueRepo::enqueue_task_in(&txn, ctx.workspace_id, parent_id).await?;
        }

        txn.commit().await.map_err(db_err)?;
        Ok(CreateTaskWithReferencesResult { task, references })
    }

    /// Converts an existing task into a sub-task of `parent_id`, and records the
    /// change as a `FieldChanged` activity.
    ///
    /// The task keeps its own board, column and position: only the parent link
    /// changes, so a sub-task may live on a different board than its parent (moves
    /// already cross boards). Re-parenting to the current parent is a no-op.
    ///
    /// Rejects self-parenting and any link that would close a cycle, since the
    /// parent chain is walked by both the UI and the indexer.
    pub async fn set_parent(
        &self,
        ctx: &WorkspaceCtx,
        id: TaskId,
        parent_id: TaskId,
    ) -> Result<Task, DomainError> {
        use sea_orm::IntoActiveModel;

        if id == parent_id {
            return Err(DomainError::InvalidInput {
                message: "a task cannot be its own parent".into(),
            });
        }

        let txn = self.conn.begin().await.map_err(db_err)?;

        let before = live_task_in(&txn, ctx, id).await?;
        let parent = live_task_in(&txn, ctx, parent_id).await?;

        if before.parent_task_id == Some(parent.id) {
            txn.rollback().await.map_err(db_err)?;
            return Ok(atlas_acta_postgres::entities::boards_tasks::task_from(
                before,
            ));
        }

        if is_descendant_of(&txn, ctx, TaskId(parent.id), id).await? {
            txn.rollback().await.map_err(db_err)?;
            return Err(DomainError::InvalidInput {
                message: "cannot re-parent a task under one of its own sub-tasks".into(),
            });
        }

        let task_project_id = ProjectId(before.project_id);
        let task_board_id = BoardId(before.board_id);
        let old_parent_id = before.parent_task_id.map(TaskId);
        let old_parent = match before.parent_task_id {
            Some(p) => serde_json::Value::String(p.to_string()),
            None => serde_json::Value::Null,
        };

        let mut active = before.into_active_model();
        active.parent_task_id = Set(Some(parent.id));
        active.updated_at = Set(Utc::now());
        let updated = active.update(&txn).await.map_err(db_err)?;

        PgTaskActivityRepo::append_in(
            &txn,
            ctx,
            NewTaskActivity {
                task_id: id,
                kind: ActivityKind::FieldChanged,
                payload: ActivityPayload::FieldChanged {
                    field: "parent_task_id".into(),
                    old_value: old_parent,
                    new_value: serde_json::Value::String(parent.id.to_string()),
                },
            },
        )
        .await?;

        PgOutboxRepo::insert_in(
            &txn,
            ctx,
            Some(task_project_id),
            Some(task_board_id),
            DomainEvent::TaskUpdated(TaskUpdatedPayload {
                task_id: id,
                changed_fields: vec!["parent_task_id".into()],
            }),
        )
        .await?;

        PgSearchIndexQueueRepo::enqueue_task_in(&txn, ctx.workspace_id, id).await?;
        PgSearchIndexQueueRepo::enqueue_task_in(&txn, ctx.workspace_id, TaskId(parent.id)).await?;
        if let Some(previous) = old_parent_id {
            PgSearchIndexQueueRepo::enqueue_task_in(&txn, ctx.workspace_id, previous).await?;
        }

        txn.commit().await.map_err(db_err)?;
        Ok(atlas_acta_postgres::entities::boards_tasks::task_from(
            updated,
        ))
    }

    /// Promotes a sub-task to a top-level board task by clearing its parent, and
    /// records the change as a `FieldChanged` activity. No-op (idempotent) when the
    /// task already has no parent.
    pub async fn promote_subtask(
        &self,
        ctx: &WorkspaceCtx,
        id: TaskId,
    ) -> Result<Task, DomainError> {
        use sea_orm::IntoActiveModel;

        let txn = self.conn.begin().await.map_err(db_err)?;

        let before = live_task_in(&txn, ctx, id).await?;

        let task_project_id = ProjectId(before.project_id);
        let task_board_id = BoardId(before.board_id);

        let old_parent_id = before.parent_task_id.map(TaskId);
        let old_parent = match before.parent_task_id {
            Some(p) => serde_json::Value::String(p.to_string()),
            None => {
                txn.rollback().await.map_err(db_err)?;
                return Ok(atlas_acta_postgres::entities::boards_tasks::task_from(
                    before,
                ));
            }
        };

        let mut active = before.into_active_model();
        active.parent_task_id = Set(None);
        active.updated_at = Set(Utc::now());
        let updated = active.update(&txn).await.map_err(db_err)?;

        PgTaskActivityRepo::append_in(
            &txn,
            ctx,
            NewTaskActivity {
                task_id: id,
                kind: ActivityKind::FieldChanged,
                payload: ActivityPayload::FieldChanged {
                    field: "parent_task_id".into(),
                    old_value: old_parent,
                    new_value: serde_json::Value::Null,
                },
            },
        )
        .await?;

        PgOutboxRepo::insert_in(
            &txn,
            ctx,
            Some(task_project_id),
            Some(task_board_id),
            DomainEvent::TaskUpdated(TaskUpdatedPayload {
                task_id: id,
                changed_fields: vec!["parent_task_id".into()],
            }),
        )
        .await?;

        PgSearchIndexQueueRepo::enqueue_task_in(&txn, ctx.workspace_id, id).await?;
        if let Some(parent_id) = old_parent_id {
            PgSearchIndexQueueRepo::enqueue_task_in(&txn, ctx.workspace_id, parent_id).await?;
        }

        txn.commit().await.map_err(db_err)?;
        Ok(atlas_acta_postgres::entities::boards_tasks::task_from(
            updated,
        ))
    }

    /// Patches a task and appends one `FieldChanged` activity per changed field,
    /// all in a single transaction.
    pub async fn patch(
        &self,
        ctx: &WorkspaceCtx,
        id: TaskId,
        patch: TaskPatch,
    ) -> Result<Task, DomainError> {
        let txn = self.conn.begin().await.map_err(db_err)?;

        let before = task::Entity::find_by_id(id.0)
            .filter(task::Column::WorkspaceId.eq(ctx.workspace_id.0))
            .filter(task::Column::DeletedAt.is_null())
            .one(&txn)
            .await
            .map_err(db_err)?
            .ok_or(DomainError::NotFound {
                entity: "task",
                id: id.0,
            })
            .map(atlas_acta_postgres::entities::boards_tasks::task_from)?;

        let fields_changed: Vec<(String, serde_json::Value, serde_json::Value)> =
            collect_field_changes(&before, &patch);

        let description_changed = patch.description.is_some();

        let updated = PgTaskRepo::patch_in(&txn, ctx, id, patch).await?;

        if description_changed {
            sync_task_description_links(&txn, ctx, id, &updated.description).await?;
        }

        let changed_field_names: Vec<String> =
            fields_changed.iter().map(|(f, _, _)| f.clone()).collect();

        // A description autosaves in rapid bursts and, unlike a document, has no
        // revision history to anchor a "changed" entry to — recording one per save
        // only floods the activity feed with uninformative noise. Description edits
        // are still carried by the TaskUpdated event (and their wikilinks synced
        // above) but are never written as an activity entry. Every other field IS
        // recorded, coalescing consecutive same-field edits by the same actor so a
        // burst collapses to a single entry.
        for (field, old_value, new_value) in fields_changed {
            if field == "description" {
                continue;
            }

            PgTaskActivityRepo::append_or_coalesce_field_change_in(
                &txn, ctx, id, field, old_value, new_value,
            )
            .await?;
        }

        if !changed_field_names.is_empty() {
            PgOutboxRepo::insert_in(
                &txn,
                ctx,
                Some(before.project_id),
                Some(before.board_id),
                DomainEvent::TaskUpdated(TaskUpdatedPayload {
                    task_id: id,
                    changed_fields: changed_field_names,
                }),
            )
            .await?;
        }

        PgSearchIndexQueueRepo::enqueue_task_in(&txn, ctx.workspace_id, id).await?;
        if let Some(parent_id) = before.parent_task_id {
            PgSearchIndexQueueRepo::enqueue_task_in(&txn, ctx.workspace_id, parent_id).await?;
        }

        txn.commit().await.map_err(db_err)?;
        Ok(updated)
    }

    /// Moves a task to a new column and position, recording a `Moved` activity,
    /// all in a single transaction.
    ///
    /// The move (including any resequence+retry) and the activity append run on the
    /// same `DatabaseTransaction`, satisfying the move↔activity atomicity guarantee.
    pub async fn move_task(
        &self,
        ctx: &WorkspaceCtx,
        id: TaskId,
        column_id: ColumnId,
        position: PositionBetween,
    ) -> Result<Task, DomainError> {
        let txn = self.conn.begin().await.map_err(db_err)?;

        let before = task::Entity::find_by_id(id.0)
            .filter(task::Column::WorkspaceId.eq(ctx.workspace_id.0))
            .filter(task::Column::DeletedAt.is_null())
            .one(&txn)
            .await
            .map_err(db_err)?
            .ok_or(DomainError::NotFound {
                entity: "task",
                id: id.0,
            })
            .map(atlas_acta_postgres::entities::boards_tasks::task_from)?;

        // Clients send neighbour anchors as task ids; translate them to the
        // neighbours' fractional position keys before computing the new key.
        // A move may cross boards; PgTaskRepo::move_to_in resolves the target
        // board/project from the destination column.
        let resolved = PositionBetween {
            before: resolve_anchor_key(&txn, ctx, position.before.as_deref()).await?,
            after: resolve_anchor_key(&txn, ctx, position.after.as_deref()).await?,
        };

        let moved = PgTaskRepo::move_to_in(&txn, ctx, id, column_id, resolved).await?;

        PgTaskActivityRepo::append_in(
            &txn,
            ctx,
            NewTaskActivity {
                task_id: id,
                kind: ActivityKind::Moved,
                payload: ActivityPayload::Moved {
                    from_column_id: before.column_id,
                    to_column_id: column_id,
                },
            },
        )
        .await?;

        PgOutboxRepo::insert_in(
            &txn,
            ctx,
            Some(moved.project_id),
            Some(moved.board_id),
            DomainEvent::TaskMoved(TaskMovedPayload {
                task_id: id,
                from_column_id: before.column_id,
                to_column_id: column_id,
            }),
        )
        .await?;

        enqueue_task_and_its_parent_in(&txn, ctx, id).await?;

        txn.commit().await.map_err(db_err)?;
        Ok(moved)
    }

    /// Soft-deletes a task and records a `Deleted` activity in the same transaction.
    pub async fn delete_task(&self, ctx: &WorkspaceCtx, id: TaskId) -> Result<(), DomainError> {
        let txn = self.conn.begin().await.map_err(db_err)?;

        let row = task::Entity::find_by_id(id.0)
            .filter(task::Column::WorkspaceId.eq(ctx.workspace_id.0))
            .filter(task::Column::DeletedAt.is_null())
            .one(&txn)
            .await
            .map_err(db_err)?
            .ok_or(DomainError::NotFound {
                entity: "task",
                id: id.0,
            })?;

        let task_project_id = ProjectId(row.project_id);
        let task_board_id = BoardId(row.board_id);

        let row_parent_task_id = row.parent_task_id.map(TaskId);

        let retained_draft = comment_attachment_draft::Entity::find()
            .filter(comment_attachment_draft::Column::WorkspaceId.eq(ctx.workspace_id.0))
            .filter(comment_attachment_draft::Column::TaskId.eq(id.0))
            .one(&txn)
            .await
            .map_err(db_err)?;
        if retained_draft.is_some() {
            return Err(DomainError::CommentDraftConflict {
                reason: "task has retained comment draft state".into(),
            });
        }

        PgTaskRepo::soft_delete_in(&txn, ctx, id).await?;

        PgTaskActivityRepo::append_in(
            &txn,
            ctx,
            NewTaskActivity {
                task_id: id,
                kind: ActivityKind::Deleted,
                payload: ActivityPayload::Deleted,
            },
        )
        .await?;

        PgOutboxRepo::insert_in(
            &txn,
            ctx,
            Some(task_project_id),
            Some(task_board_id),
            DomainEvent::TaskDeleted(TaskDeletedPayload { task_id: id }),
        )
        .await?;

        PgSearchIndexQueueRepo::enqueue_task_in(&txn, ctx.workspace_id, id).await?;
        if let Some(parent_id) = row_parent_task_id {
            PgSearchIndexQueueRepo::enqueue_task_in(&txn, ctx.workspace_id, parent_id).await?;
        }

        txn.commit().await.map_err(db_err)?;
        Ok(())
    }

    /// Assigns a user or API key to a task, recording an `Assigned` activity,
    /// all in a single transaction.
    pub async fn assign(
        &self,
        ctx: &WorkspaceCtx,
        task_id: TaskId,
        assignee: AssigneeRef,
    ) -> Result<TaskAssignee, DomainError> {
        let txn = self.conn.begin().await.map_err(db_err)?;

        let row = task::Entity::find_by_id(task_id.0)
            .filter(task::Column::WorkspaceId.eq(ctx.workspace_id.0))
            .filter(task::Column::DeletedAt.is_null())
            .one(&txn)
            .await
            .map_err(db_err)?
            .ok_or(DomainError::NotFound {
                entity: "task",
                id: task_id.0,
            })?;

        let task_project_id = ProjectId(row.project_id);
        let task_board_id = BoardId(row.board_id);

        let result =
            PgTaskAssigneeRepo::add_in(&txn, ctx, NewTaskAssignee { task_id, assignee }).await?;

        PgTaskActivityRepo::append_in(
            &txn,
            ctx,
            NewTaskActivity {
                task_id,
                kind: ActivityKind::Assigned,
                payload: ActivityPayload::Assigned { assignee },
            },
        )
        .await?;

        PgOutboxRepo::insert_in(
            &txn,
            ctx,
            Some(task_project_id),
            Some(task_board_id),
            DomainEvent::TaskUpdated(TaskUpdatedPayload {
                task_id,
                changed_fields: vec!["assignees".into()],
            }),
        )
        .await?;

        txn.commit().await.map_err(db_err)?;
        Ok(result)
    }

    /// Removes an assignee from a task, recording an `Unassigned` activity,
    /// all in a single transaction.
    pub async fn unassign(
        &self,
        ctx: &WorkspaceCtx,
        task_id: TaskId,
        assignee: AssigneeRef,
    ) -> Result<(), DomainError> {
        let txn = self.conn.begin().await.map_err(db_err)?;

        let row = task::Entity::find_by_id(task_id.0)
            .filter(task::Column::WorkspaceId.eq(ctx.workspace_id.0))
            .filter(task::Column::DeletedAt.is_null())
            .one(&txn)
            .await
            .map_err(db_err)?
            .ok_or(DomainError::NotFound {
                entity: "task",
                id: task_id.0,
            })?;

        let task_project_id = ProjectId(row.project_id);
        let task_board_id = BoardId(row.board_id);

        PgTaskAssigneeRepo::remove_in(&txn, ctx, task_id, assignee).await?;

        PgTaskActivityRepo::append_in(
            &txn,
            ctx,
            NewTaskActivity {
                task_id,
                kind: ActivityKind::Unassigned,
                payload: ActivityPayload::Unassigned { assignee },
            },
        )
        .await?;

        PgOutboxRepo::insert_in(
            &txn,
            ctx,
            Some(task_project_id),
            Some(task_board_id),
            DomainEvent::TaskUpdated(TaskUpdatedPayload {
                task_id,
                changed_fields: vec!["assignees".into()],
            }),
        )
        .await?;

        txn.commit().await.map_err(db_err)?;
        Ok(())
    }

    /// Adds a reference to a task, recording a `ReferenceAdded` activity,
    /// all in a single transaction.
    pub async fn add_reference(
        &self,
        ctx: &WorkspaceCtx,
        new: NewTaskReference,
    ) -> Result<TaskReference, DomainError> {
        let txn = self.conn.begin().await.map_err(db_err)?;
        let source_task_id = new.source_task_id;

        let reference = PgTaskReferenceRepo::create_in(&txn, ctx, new).await?;

        PgTaskActivityRepo::append_in(
            &txn,
            ctx,
            NewTaskActivity {
                task_id: source_task_id,
                kind: ActivityKind::ReferenceAdded,
                payload: ActivityPayload::ReferenceAdded {
                    reference_id: reference.id,
                    kind: reference.kind.clone(),
                },
            },
        )
        .await?;

        txn.commit().await.map_err(db_err)?;
        Ok(reference)
    }

    /// Removes a reference by ID, recording a `ReferenceRemoved` activity,
    /// all in a single transaction.
    ///
    /// Loads the stored reference BEFORE deleting it so the activity payload
    /// carries the real `kind`. The scoped load (`source_task_id = task_id`)
    /// doubles as the existence + ownership check, so a missing or cross-task
    /// reference produces `NotFound` without a separate round-trip.
    pub async fn remove_reference(
        &self,
        ctx: &WorkspaceCtx,
        task_id: TaskId,
        reference_id: TaskReferenceId,
    ) -> Result<(), DomainError> {
        use atlas_acta_postgres::entities::boards_tasks::{task_reference, task_reference_from};

        let txn = self.conn.begin().await.map_err(db_err)?;

        let row = task_reference::Entity::find_by_id(reference_id.0)
            .filter(task_reference::Column::WorkspaceId.eq(ctx.workspace_id.0))
            .filter(task_reference::Column::SourceTaskId.eq(task_id.0))
            .one(&txn)
            .await
            .map_err(db_err)?
            .ok_or(DomainError::NotFound {
                entity: "task_reference",
                id: reference_id.0,
            })?;

        let stored = task_reference_from(row).map_err(|m| DomainError::Internal { message: m })?;
        let kind = stored.kind.clone();

        PgTaskReferenceRepo::delete_in(&txn, ctx, task_id, reference_id).await?;

        PgTaskActivityRepo::append_in(
            &txn,
            ctx,
            NewTaskActivity {
                task_id,
                kind: ActivityKind::ReferenceRemoved,
                payload: ActivityPayload::ReferenceRemoved { reference_id, kind },
            },
        )
        .await?;

        txn.commit().await.map_err(db_err)?;
        Ok(())
    }

    /// Adds a checklist item to a task, recording a `ChecklistAdded` activity,
    /// all in a single transaction.
    pub async fn add_checklist_item(
        &self,
        ctx: &WorkspaceCtx,
        new: NewTaskChecklistItem,
    ) -> Result<TaskChecklistItem, DomainError> {
        let txn = self.conn.begin().await.map_err(db_err)?;
        let task_id = new.task_id;
        let title = new.title.clone();

        let item = PgTaskChecklistRepo::add_item_in(&txn, ctx, new).await?;

        PgTaskActivityRepo::append_in(
            &txn,
            ctx,
            NewTaskActivity {
                task_id,
                kind: ActivityKind::ChecklistAdded,
                payload: ActivityPayload::ChecklistAdded {
                    item_id: item.id,
                    title,
                },
            },
        )
        .await?;

        enqueue_task_and_its_parent_in(&txn, ctx, task_id).await?;

        txn.commit().await.map_err(db_err)?;
        Ok(item)
    }

    /// Patches a checklist item, recording a `ChecklistUpdated` activity,
    /// all in a single transaction.
    pub async fn patch_checklist_item(
        &self,
        ctx: &WorkspaceCtx,
        task_id: TaskId,
        item_id: ChecklistItemId,
        patch: TaskChecklistItemPatch,
    ) -> Result<TaskChecklistItem, DomainError> {
        let txn = self.conn.begin().await.map_err(db_err)?;

        let item = PgTaskChecklistRepo::patch_item_in(&txn, ctx, task_id, item_id, patch).await?;

        PgTaskActivityRepo::append_in(
            &txn,
            ctx,
            NewTaskActivity {
                task_id,
                kind: ActivityKind::ChecklistUpdated,
                payload: ActivityPayload::ChecklistUpdated { item_id },
            },
        )
        .await?;

        enqueue_task_and_its_parent_in(&txn, ctx, task_id).await?;

        txn.commit().await.map_err(db_err)?;
        Ok(item)
    }

    /// Soft-deletes a checklist item, recording a `ChecklistRemoved` activity,
    /// all in a single transaction.
    pub async fn remove_checklist_item(
        &self,
        ctx: &WorkspaceCtx,
        task_id: TaskId,
        item_id: ChecklistItemId,
    ) -> Result<(), DomainError> {
        let txn = self.conn.begin().await.map_err(db_err)?;

        PgTaskChecklistRepo::soft_delete_item_in(&txn, ctx, task_id, item_id).await?;

        PgTaskActivityRepo::append_in(
            &txn,
            ctx,
            NewTaskActivity {
                task_id,
                kind: ActivityKind::ChecklistRemoved,
                payload: ActivityPayload::ChecklistRemoved { item_id },
            },
        )
        .await?;

        enqueue_task_and_its_parent_in(&txn, ctx, task_id).await?;

        txn.commit().await.map_err(db_err)?;
        Ok(())
    }

    /// Promotes a checklist item to a full task in a single atomic transaction.
    ///
    /// Steps (all in one txn, full rollback on failure):
    /// 1. Guard: reject if item is already promoted.
    /// 2. Create the child task via `PgTaskRepo::create_in`.
    /// 3. Create a `Parent` reference from child → parent.
    /// 4. Mark the checklist item as promoted.
    /// 5. Append `Created` activity for the new task.
    /// 6. Append `ChecklistPromoted` activity for the parent task.
    pub async fn promote_checklist_item(
        &self,
        ctx: &WorkspaceCtx,
        parent_task_id: TaskId,
        item_id: ChecklistItemId,
        project_id: ProjectId,
        board_id: BoardId,
        column_id: ColumnId,
    ) -> Result<PromotionResult, DomainError> {
        let txn = self.conn.begin().await.map_err(db_err)?;

        // Fetch the item directly by ID so we can read its parent task_id and
        // guard against re-promotion, all within the open transaction. The item
        // must belong to the authorized parent task (intra-workspace IDOR guard).
        let item = {
            task_checklist_item::Entity::find_by_id(item_id.0)
                .filter(task_checklist_item::Column::WorkspaceId.eq(ctx.workspace_id.0))
                .filter(task_checklist_item::Column::TaskId.eq(parent_task_id.0))
                .filter(task_checklist_item::Column::DeletedAt.is_null())
                .lock_exclusive()
                .one(&txn)
                .await
                .map_err(db_err)?
                .ok_or(DomainError::NotFound {
                    entity: "task_checklist_item",
                    id: item_id.0,
                })
                .map(task_checklist_item_from)?
        };

        if item.promoted_task_id.is_some() {
            txn.rollback().await.map_err(db_err)?;
            return Err(DomainError::Forbidden {
                message: "checklist item has already been promoted".into(),
            });
        }

        // The target board+column come from the request body, so verify they
        // live in the caller's workspace, belong to the expected project, and
        // that the column belongs to the target board before writing a task.
        validate_column_in_board(&txn, ctx, board_id, column_id, project_id).await?;

        let child_task = PgTaskRepo::create_in(
            &txn,
            ctx,
            NewTask {
                project_id,
                board_id,
                column_id,
                title: item.title.clone(),
                description: String::new(),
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
            None,
        )
        .await?;

        let parent_ref = PgTaskReferenceRepo::create_in(
            &txn,
            ctx,
            NewTaskReference {
                source_task_id: child_task.id,
                kind: ReferenceKind::Parent,
                target_task_id: Some(parent_task_id),
                target_document_id: None,
            },
        )
        .await?;

        let updated_item = PgTaskChecklistRepo::mark_promoted_in(
            &txn,
            ctx,
            parent_task_id,
            item_id,
            child_task.id,
        )
        .await?;

        PgTaskActivityRepo::append_in(
            &txn,
            ctx,
            NewTaskActivity {
                task_id: child_task.id,
                kind: ActivityKind::Created,
                payload: ActivityPayload::Created,
            },
        )
        .await?;

        PgTaskActivityRepo::append_in(
            &txn,
            ctx,
            NewTaskActivity {
                task_id: parent_task_id,
                kind: ActivityKind::ChecklistPromoted,
                payload: ActivityPayload::ChecklistPromoted {
                    item_id,
                    promoted_task_id: child_task.id,
                },
            },
        )
        .await?;

        PgSearchIndexQueueRepo::enqueue_task_in(&txn, ctx.workspace_id, child_task.id).await?;
        PgSearchIndexQueueRepo::enqueue_task_in(&txn, ctx.workspace_id, parent_task_id).await?;

        txn.commit().await.map_err(db_err)?;

        Ok(PromotionResult {
            task: child_task,
            parent_reference: parent_ref,
            checklist_item: updated_item,
        })
    }

    /// Returns paginated activity entries for a task, newest-first.
    pub async fn list_activity(
        &self,
        ctx: &WorkspaceCtx,
        task_id: TaskId,
        after_id: Option<TaskActivityId>,
        limit: u64,
    ) -> Result<Vec<TaskActivity>, DomainError> {
        let repo = PgTaskActivityRepo::new(self.conn.clone());
        repo.list_for_task(ctx, task_id, after_id, limit).await
    }

    /// Adds a markdown comment to a task.
    ///
    /// Comments are an append-only conversation surface, not part of the task's
    /// structured activity log: no `TaskActivity` entry and no outbox event are
    /// recorded. The transaction is kept anyway for the coordinator convention
    /// and to leave room for future additive activity.
    pub async fn add_comment(
        &self,
        ctx: &WorkspaceCtx,
        task_id: TaskId,
        body: String,
    ) -> Result<Comment, DomainError> {
        self.comments
            .create(ctx, CommentOwner::Task(task_id), body)
            .await
    }

    pub async fn finalize_comment_draft(
        &self,
        ctx: &WorkspaceCtx,
        task_id: TaskId,
        draft_id: CommentDraftId,
        body: String,
    ) -> Result<crate::services::comment_service::FinalizeCommentResult, DomainError> {
        self.comments
            .finalize_draft(ctx, CommentOwner::Task(task_id), draft_id, body)
            .await
    }

    /// Returns paginated comments for a task, oldest-first.
    pub async fn list_comments(
        &self,
        ctx: &WorkspaceCtx,
        task_id: TaskId,
        after_id: Option<CommentId>,
        limit: u64,
    ) -> Result<Vec<Comment>, DomainError> {
        let repo = PgCommentRepo::new(self.conn.clone());
        repo.list_for_owner(ctx, CommentOwner::Task(task_id), after_id, limit)
            .await
    }

    /// Removes a comment from a task.
    ///
    /// The comment's author may always delete their own comment. `can_moderate`
    /// (workspace admin/owner, resolved by the caller from `Authorized::membership`)
    /// allows deleting anyone's comment. Everyone else gets `Forbidden`.
    pub async fn remove_comment(
        &self,
        ctx: &WorkspaceCtx,
        task_id: TaskId,
        comment_id: CommentId,
        can_moderate: bool,
    ) -> Result<(), DomainError> {
        self.comments
            .remove(ctx, CommentOwner::Task(task_id), comment_id, can_moderate)
            .await
    }

    /// Edits the body of a task comment.
    ///
    /// Only the comment's author may edit it: unlike delete, moderation does not
    /// extend to rewriting another person's words, so workspace admins/owners get
    /// `Forbidden` here even though they may delete. Load-then-check-then-update
    /// runs in one transaction, mirroring `remove_comment`.
    pub async fn update_comment(
        &self,
        ctx: &WorkspaceCtx,
        task_id: TaskId,
        comment_id: CommentId,
        body: String,
    ) -> Result<Comment, DomainError> {
        self.comments
            .update(ctx, CommentOwner::Task(task_id), comment_id, body)
            .await
    }
}

/// Verifies that `board_id` lives in the caller's workspace, that the board
/// belongs to `project_id`, and that `column_id` is a live column of that board.
///
/// The project_id check is defense-in-depth: the boards table has no composite
/// FK on (board_id, project_id), so without this assertion a future caller path
/// that regresses on the board constraint could silently write a task row that
/// is inconsistent between its board and its project.
///
/// Returns `NotFound` for an unknown board, and `InvalidInput` (422) when the
/// board's project does not match or the column does not belong to the board.
/// Resolves a move anchor — a task id, as sent by clients — to that task's
/// fractional position key. Returns `None` when the anchor is absent, not a UUID,
/// or refers to no live task, so the move falls back to a boundary/default
/// placement instead of failing. Fractional keys stay server-internal: clients
/// reference neighbours by task id, never by raw position key.
async fn resolve_anchor_key(
    conn: &impl ConnectionTrait,
    ctx: &WorkspaceCtx,
    anchor: Option<&str>,
) -> Result<Option<String>, DomainError> {
    let Some(raw) = anchor else {
        return Ok(None);
    };
    let Ok(task_id) = uuid::Uuid::parse_str(raw) else {
        return Ok(None);
    };

    let row = task::Entity::find_by_id(task_id)
        .filter(task::Column::WorkspaceId.eq(ctx.workspace_id.0))
        .filter(task::Column::DeletedAt.is_null())
        .one(conn)
        .await
        .map_err(db_err)?;

    Ok(row.map(|r| r.position_key))
}

/// Loads a live (non-deleted) task of this workspace, or `NotFound`.
async fn live_task_in(
    conn: &impl ConnectionTrait,
    ctx: &WorkspaceCtx,
    id: TaskId,
) -> Result<task::Model, DomainError> {
    task::Entity::find_by_id(id.0)
        .filter(task::Column::WorkspaceId.eq(ctx.workspace_id.0))
        .filter(task::Column::DeletedAt.is_null())
        .one(conn)
        .await
        .map_err(db_err)?
        .ok_or(DomainError::NotFound {
            entity: "task",
            id: id.0,
        })
}

/// Enqueues the task and, when it is a sub-task, its parent: a sub-task's text
/// and checklist are part of the parent's indexed aggregate.
async fn enqueue_task_and_its_parent_in(
    conn: &impl ConnectionTrait,
    ctx: &WorkspaceCtx,
    task_id: TaskId,
) -> Result<(), DomainError> {
    PgSearchIndexQueueRepo::enqueue_task_in(conn, ctx.workspace_id, task_id).await?;

    let parent_id = task::Entity::find_by_id(task_id.0)
        .filter(task::Column::WorkspaceId.eq(ctx.workspace_id.0))
        .one(conn)
        .await
        .map_err(db_err)?
        .and_then(|row| row.parent_task_id)
        .map(TaskId);

    if let Some(parent_id) = parent_id {
        PgSearchIndexQueueRepo::enqueue_task_in(conn, ctx.workspace_id, parent_id).await?;
    }

    Ok(())
}

/// Maximum parent links walked when checking for a cycle. Deep enough for any
/// real hierarchy, and it keeps the walk terminating even if a cycle already
/// exists in the data.
const MAX_PARENT_DEPTH: usize = 64;

/// Whether `candidate` is `ancestor` itself or sits anywhere below it, walking the
/// parent chain upward from `candidate`.
async fn is_descendant_of(
    conn: &impl ConnectionTrait,
    ctx: &WorkspaceCtx,
    candidate: TaskId,
    ancestor: TaskId,
) -> Result<bool, DomainError> {
    let mut current = Some(candidate);

    for _ in 0..MAX_PARENT_DEPTH {
        let Some(id) = current else { return Ok(false) };
        if id == ancestor {
            return Ok(true);
        }

        current = live_task_in(conn, ctx, id)
            .await?
            .parent_task_id
            .map(TaskId);
    }

    Err(DomainError::InvalidInput {
        message: format!("sub-task nesting exceeds the maximum depth of {MAX_PARENT_DEPTH}"),
    })
}

async fn validate_column_in_board(
    conn: &impl ConnectionTrait,
    ctx: &WorkspaceCtx,
    board_id: BoardId,
    column_id: ColumnId,
    project_id: ProjectId,
) -> Result<(), DomainError> {
    let board = board::Entity::find_by_id(board_id.0)
        .filter(board::Column::WorkspaceId.eq(ctx.workspace_id.0))
        .filter(board::Column::DeletedAt.is_null())
        .one(conn)
        .await
        .map_err(db_err)?
        .ok_or(DomainError::NotFound {
            entity: "board",
            id: board_id.0,
        })?;

    if board.project_id != project_id.0 {
        return Err(DomainError::InvalidInput {
            message: "board does not belong to the expected project".into(),
        });
    }

    let column = board_column::Entity::find_by_id(column_id.0)
        .filter(board_column::Column::WorkspaceId.eq(ctx.workspace_id.0))
        .filter(board_column::Column::DeletedAt.is_null())
        .one(conn)
        .await
        .map_err(db_err)?;

    match column {
        Some(c) if c.board_id == board_id.0 => Ok(()),
        _ => Err(DomainError::InvalidInput {
            message: "column does not belong to the target board".into(),
        }),
    }
}

/// Parses wikilinks out of a task description, resolves each to a live document,
/// and replaces the task's link set — all on `conn`, so it joins the caller's
/// transaction.
///
/// An id-bound link `[[<uuid>|Title]]` resolves by the stable document id; a
/// legacy `[[Title]]` link resolves by title-slug. Mirrors E04's document
/// wikilink flow: a link that resolves to no live document is stored as a
/// pending link (target_document_id NULL), not dropped.
/// This pending-link behavior applies to task description wikilinks (`document_links`)
/// only; typed `task_references` reject non-existent targets outright.
async fn sync_task_description_links(
    conn: &impl ConnectionTrait,
    ctx: &WorkspaceCtx,
    task_id: TaskId,
    description: &str,
) -> Result<(), DomainError> {
    let previous_titles: std::collections::HashSet<String> =
        PgDocumentLinkRepo::list_titles_for_task_source_in(conn, ctx, task_id)
            .await?
            .into_iter()
            .collect();

    let extracted =
        PgDocumentLinkRepo::extract_links_in(conn, ctx, LinkSource::Task(task_id), description)
            .await?;

    let newly_mentioned: Vec<ExtractedLink> = extracted
        .iter()
        .filter(|link| !previous_titles.contains(&link.target_title))
        .cloned()
        .collect();

    PgDocumentLinkRepo::replace_for_task_source_in(conn, ctx, task_id, extracted).await?;

    for link in newly_mentioned {
        PgTaskActivityRepo::append_in(
            conn,
            ctx,
            NewTaskActivity {
                task_id,
                kind: ActivityKind::DocumentMentioned,
                payload: ActivityPayload::DocumentMentioned {
                    document_id: link.target_document_id,
                    title: link.target_title,
                },
            },
        )
        .await?;
    }

    Ok(())
}

fn collect_field_changes(
    before: &atlas_acta::entities::boards_tasks::Task,
    patch: &TaskPatch,
) -> Vec<(String, serde_json::Value, serde_json::Value)> {
    let mut changes = Vec::new();

    if let Some(new_title) = &patch.title
        && new_title != &before.title
    {
        changes.push((
            "title".into(),
            serde_json::json!(before.title),
            serde_json::json!(new_title),
        ));
    }
    if let Some(new_desc) = &patch.description
        && new_desc != &before.description
    {
        changes.push((
            "description".into(),
            serde_json::json!(before.description),
            serde_json::json!(new_desc),
        ));
    }
    if let Some(new_priority) = &patch.priority {
        let old = before.priority.as_ref().map(|p| p.as_str());
        let new = new_priority.as_ref().map(|p| p.as_str());
        if old != new {
            changes.push((
                "priority".into(),
                serde_json::json!(old),
                serde_json::json!(new),
            ));
        }
    }
    if let Some(new_due) = &patch.due_date
        && new_due != &before.due_date
    {
        changes.push((
            "due_date".into(),
            serde_json::json!(before.due_date),
            serde_json::json!(new_due),
        ));
    }
    if let Some(new_est) = &patch.estimate
        && new_est != &before.estimate
    {
        changes.push((
            "estimate".into(),
            serde_json::json!(before.estimate),
            serde_json::json!(new_est),
        ));
    }
    if let Some(new_labels) = &patch.labels
        && new_labels != &before.labels
    {
        changes.push((
            "labels".into(),
            serde_json::json!(before.labels),
            serde_json::json!(new_labels),
        ));
    }

    changes
}

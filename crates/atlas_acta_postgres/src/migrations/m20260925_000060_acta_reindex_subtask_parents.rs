//! Related-title-leaks S3: re-index task aggregates that may contain text from
//! a sub-task on another board or project.
//!
//! Before this change the semantic indexer included every sub-task in a
//! parent's aggregate regardless of board, and neither moving a task nor
//! writing a checklist item re-enqueued the parent. Stored chunks therefore can
//! still hold foreign sub-task text. This migration marks all live task
//! embeddings stale — the search query only reads `stale_at IS NULL`, so they
//! disappear from results immediately — and enqueues them, plus any live
//! parent with a live foreign sub-task that was never indexed. Re-queuing
//! every indexed task, not only today's foreign parents, also covers a parent
//! whose foreign sub-task was later detached, moved away, or deleted: once
//! detached there is no surviving link that identifies it, so the safe
//! superset is every indexed task that could have been a parent.
//!
//! `acta.search_embeddings` exists only when pgvector is available (see
//! `crates/migration/src/m20260708_000039_search_embeddings.rs`); the dynamic
//! branches let the migration succeed without it and still enqueue live
//! foreign parents. `acta.search_index_queue` is independent of pgvector and
//! is always present. The queue write uses the repository's existing upsert
//! semantics. No embedding row is deleted.
//!
//! `down` is a deliberate no-op: the migration records no reversible schema or
//! state. Clearing `stale_at` would make leaked chunks searchable again, and
//! deleting queue rows would drop legitimate writes that arrived after `up`.

use sea_orm_migration::prelude::*;

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m20260925_000060_acta_reindex_subtask_parents"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let conn = manager.get_connection();

        conn.execute_unprepared(
            r#"
            DO $$
            BEGIN
                IF to_regclass('acta.search_embeddings') IS NOT NULL THEN
                    EXECUTE $sql$
                        UPDATE acta.search_embeddings se
                        SET stale_at = now(), updated_at = now()
                        FROM acta.tasks t
                        WHERE t.id = se.resource_id
                          AND t.workspace_id = se.workspace_id
                          AND se.resource_kind = 'task'
                          AND t.deleted_at IS NULL
                          AND se.stale_at IS NULL
                    $sql$;

                    EXECUTE $sql$
                        INSERT INTO acta.search_index_queue (
                            id, workspace_id, resource_kind, resource_id,
                            enqueued_at, attempt_count, next_attempt_at, locked_until, last_error
                        )
                        SELECT gen_random_uuid(), source.workspace_id, 'task', source.resource_id,
                               now(), 0, now(), NULL, NULL
                        FROM (
                            SELECT se.workspace_id, se.resource_id
                            FROM acta.search_embeddings se
                            JOIN acta.tasks indexed_task
                              ON indexed_task.id = se.resource_id
                             AND indexed_task.workspace_id = se.workspace_id
                            WHERE se.resource_kind = 'task'
                              AND indexed_task.deleted_at IS NULL
                            UNION
                            SELECT parent.workspace_id, parent.id
                            FROM acta.tasks parent
                            JOIN acta.tasks child
                              ON child.workspace_id = parent.workspace_id
                             AND child.parent_task_id = parent.id
                             AND child.deleted_at IS NULL
                            WHERE parent.deleted_at IS NULL
                              AND (child.board_id IS DISTINCT FROM parent.board_id
                                   OR child.project_id IS DISTINCT FROM parent.project_id)
                        ) source
                        ON CONFLICT (workspace_id, resource_kind, resource_id)
                        DO UPDATE SET
                            enqueued_at = now(),
                            attempt_count = 0,
                            next_attempt_at = now(),
                            locked_until = NULL,
                            last_error = NULL
                    $sql$;
                ELSE
                    EXECUTE $sql$
                        INSERT INTO acta.search_index_queue (
                            id, workspace_id, resource_kind, resource_id,
                            enqueued_at, attempt_count, next_attempt_at, locked_until, last_error
                        )
                        SELECT gen_random_uuid(), parent.workspace_id, 'task', parent.id,
                               now(), 0, now(), NULL, NULL
                        FROM acta.tasks parent
                        JOIN acta.tasks child
                          ON child.workspace_id = parent.workspace_id
                         AND child.parent_task_id = parent.id
                         AND child.deleted_at IS NULL
                        WHERE parent.deleted_at IS NULL
                          AND (child.board_id IS DISTINCT FROM parent.board_id
                               OR child.project_id IS DISTINCT FROM parent.project_id)
                        ON CONFLICT (workspace_id, resource_kind, resource_id)
                        DO UPDATE SET
                            enqueued_at = now(),
                            attempt_count = 0,
                            next_attempt_at = now(),
                            locked_until = NULL,
                            last_error = NULL
                    $sql$;
                END IF;
            END $$;
            "#,
        )
        .await?;

        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_name_is_stable() {
        assert_eq!(
            Migration.name(),
            "m20260925_000060_acta_reindex_subtask_parents"
        );
    }
}

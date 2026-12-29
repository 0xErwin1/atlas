#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod support;

use std::collections::HashMap;

use atlas_api::dtos::CreateProjectRequest;
use atlas_api::dtos::boards_tasks::{
    CreateBoardRequest, CreateColumnRequest, CreateTaskRequest, TaskPropertiesDto,
    WorkspaceTaskQueryParams,
};
use atlas_api::pagination::{SearchCursor, SortKey};
use atlas_client::ClientError;
use sea_orm::ConnectionTrait;

struct PagingSeed {
    ws_slug: String,
    client: atlas_client::AtlasClient,
    task_ids: Vec<uuid::Uuid>,
}

struct TaskFixture {
    title: &'static str,
    priority: Option<&'static str>,
    due_date: Option<&'static str>,
    estimate: Option<i32>,
    created_at: &'static str,
    updated_at: &'static str,
}

fn fixtures() -> Vec<TaskFixture> {
    vec![
        TaskFixture {
            title: "Alpha",
            priority: Some("urgent"),
            due_date: Some("2026-02-01T00:00:00Z"),
            estimate: Some(3),
            created_at: "2026-01-01T00:00:01.000001Z",
            updated_at: "2026-01-10T00:00:01.000001Z",
        },
        TaskFixture {
            title: "Alpha",
            priority: Some("urgent"),
            due_date: None,
            estimate: None,
            created_at: "2026-01-01T00:00:01.000001Z",
            updated_at: "2026-01-10T00:00:01.000001Z",
        },
        TaskFixture {
            title: "Bravo",
            priority: Some("high"),
            due_date: Some("2026-02-02T00:00:00Z"),
            estimate: Some(1),
            created_at: "2026-01-01T00:00:02.000002Z",
            updated_at: "2026-01-09T00:00:00.000000Z",
        },
        TaskFixture {
            title: "Charlie",
            priority: Some("high"),
            due_date: None,
            estimate: Some(5),
            created_at: "2026-01-01T00:00:02.000002Z",
            updated_at: "2026-01-10T00:00:01.000001Z",
        },
        TaskFixture {
            title: "Delta",
            priority: Some("medium"),
            due_date: Some("2026-02-03T00:00:00Z"),
            estimate: None,
            created_at: "2026-01-01T00:00:03.000003Z",
            updated_at: "2026-01-08T00:00:00.000000Z",
        },
        TaskFixture {
            title: "Echo",
            priority: Some("low"),
            due_date: None,
            estimate: None,
            created_at: "2026-01-01T00:00:03.000003Z",
            updated_at: "2026-01-10T00:00:01.000001Z",
        },
        TaskFixture {
            title: "Echo",
            priority: None,
            due_date: Some("2026-02-04T00:00:00Z"),
            estimate: Some(2),
            created_at: "2026-01-01T00:00:04.000004Z",
            updated_at: "2026-01-07T00:00:00.000000Z",
        },
        TaskFixture {
            title: "Foxtrot",
            priority: None,
            due_date: None,
            estimate: None,
            created_at: "2026-01-01T00:00:04.000004Z",
            updated_at: "2026-01-10T00:00:01.000001Z",
        },
        TaskFixture {
            title: "Golf",
            priority: Some("urgent"),
            due_date: Some("2026-02-05T00:00:00Z"),
            estimate: Some(8),
            created_at: "2026-01-01T00:00:05.000005Z",
            updated_at: "2026-01-06T00:00:00.000000Z",
        },
    ]
}

async fn seed_paging_workspace(
    server: &support::TestServer,
    db: &support::TestDb,
    username: &str,
) -> PagingSeed {
    let (client, ws, _user) = support::login_user_with_workspace(server, db, username).await;

    let project = client
        .acta()
        .create_project(
            &ws.slug,
            CreateProjectRequest {
                name: "Paging project".to_string(),
                slug: format!("{username}-paging"),
                task_prefix: "PG".to_string(),
                visibility: None,
                visibility_role: None,
            },
        )
        .await
        .expect("create project");

    let board = client
        .acta()
        .create_board(
            &ws.slug,
            &project.slug,
            CreateBoardRequest {
                name: "Paging board".to_string(),
                folder_id: None,
            },
        )
        .await
        .expect("create board");

    let column = client
        .acta()
        .create_column(
            &ws.slug,
            board.id,
            CreateColumnRequest {
                name: "Todo".to_string(),
                color: None,
                before: None,
                after: None,
            },
        )
        .await
        .expect("create column");

    let mut task_ids = Vec::new();
    for fixture in fixtures() {
        let properties = if fixture.priority.is_some()
            || fixture.due_date.is_some()
            || fixture.estimate.is_some()
        {
            Some(TaskPropertiesDto {
                priority: fixture.priority.map(str::to_string),
                due_date: fixture.due_date.map(|value| {
                    value
                        .parse::<chrono::DateTime<chrono::Utc>>()
                        .expect("due date")
                }),
                estimate: fixture.estimate,
                labels: Vec::new(),
                custom: None,
            })
        } else {
            None
        };

        let created = client
            .acta()
            .create_task(
                &ws.slug,
                board.id,
                CreateTaskRequest {
                    column_id: column.id,
                    title: fixture.title.to_string(),
                    description: None,
                    properties,
                    before: None,
                    after: None,
                    references: Vec::new(),
                },
            )
            .await
            .expect("create task");

        db.conn()
            .execute_unprepared(&format!(
                "UPDATE acta.tasks SET created_at = '{}'::timestamptz, updated_at = '{}'::timestamptz WHERE id = '{}'",
                fixture.created_at, fixture.updated_at, created.id
            ))
            .await
            .expect("set fixture timestamps");

        task_ids.push(created.id);
    }

    PagingSeed {
        ws_slug: ws.slug,
        client,
        task_ids,
    }
}

fn assert_opaque_base64url(cursor: &str) {
    assert!(!cursor.is_empty(), "cursor must not be empty");
    assert!(
        cursor
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'),
        "cursor must be opaque base64url without padding: {cursor}"
    );
}

async fn list_page(
    seed: &PagingSeed,
    sort: Option<&str>,
    cursor: Option<String>,
    limit: u32,
) -> atlas_api::pagination::Page<atlas_api::dtos::boards_tasks::TaskSummaryDto> {
    seed.client
        .acta()
        .list_workspace_tasks(
            &seed.ws_slug,
            &WorkspaceTaskQueryParams {
                sort: sort.map(str::to_string),
                cursor,
                limit: Some(limit),
                ..Default::default()
            },
        )
        .await
        .expect("list workspace tasks")
}

async fn walk_ids(
    seed: &PagingSeed,
    sort: Option<&str>,
    limit: u32,
) -> (Vec<uuid::Uuid>, Vec<String>) {
    let mut cursor = None;
    let mut ids = Vec::new();
    let mut cursors = Vec::new();

    for _ in 0..100 {
        let page = list_page(seed, sort, cursor, limit).await;
        ids.extend(page.items.iter().map(|item| item.id));
        if !page.has_more {
            assert!(
                page.next_cursor.is_none(),
                "last page must not carry a next_cursor for sort {sort:?} limit {limit}"
            );
            break;
        }
        let next = page
            .next_cursor
            .expect("has_more page must carry a next_cursor");
        assert_opaque_base64url(&next);
        cursors.push(next.clone());
        cursor = Some(next);
    }

    (ids, cursors)
}

fn describe_mismatch(expected: &[uuid::Uuid], walked: &[uuid::Uuid]) -> String {
    let expected_counts: HashMap<uuid::Uuid, usize> =
        expected.iter().fold(HashMap::new(), |mut counts, id| {
            *counts.entry(*id).or_insert(0) += 1;
            counts
        });
    let walked_counts: HashMap<uuid::Uuid, usize> =
        walked.iter().fold(HashMap::new(), |mut counts, id| {
            *counts.entry(*id).or_insert(0) += 1;
            counts
        });
    let skipped: Vec<uuid::Uuid> = expected
        .iter()
        .copied()
        .filter(|id| !walked_counts.contains_key(id))
        .collect();
    let repeated: Vec<uuid::Uuid> = walked
        .iter()
        .copied()
        .filter(|id| walked_counts.get(id).copied().unwrap_or(0) > 1)
        .collect();
    let unexpected: Vec<uuid::Uuid> = walked
        .iter()
        .copied()
        .filter(|id| !expected_counts.contains_key(id))
        .collect();

    format!(
        "expected {} rows, walked {} rows; skipped={skipped:?}; repeated={repeated:?}; unexpected={unexpected:?}; expected_order={expected:?}; walked_order={walked:?}",
        expected.len(),
        walked.len()
    )
}

async fn assert_all_walks_match_unpaged_for_sort(sort: &str) {
    let db = support::TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let seed =
        seed_paging_workspace(&server, &db, &format!("paging-{}", sort.replace('_', "-"))).await;

    let unpaged = list_page(&seed, Some(sort), None, 200).await;
    let expected: Vec<uuid::Uuid> = unpaged.items.iter().map(|item| item.id).collect();
    assert_eq!(
        expected.len(),
        seed.task_ids.len(),
        "unpaged listing for {sort} must include every seeded task"
    );

    let mut failures = Vec::new();
    for limit in [1_u32, 2, 3] {
        let (walked, _) = walk_ids(&seed, Some(sort), limit).await;
        if walked != expected {
            failures.push(format!(
                "sort={sort} limit={limit}: {}",
                describe_mismatch(&expected, &walked)
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "paged walk diverges from unpaged listing:\n{}",
        failures.join("\n")
    );

    db.teardown().await;
}

#[tokio::test]
async fn paged_walk_matches_unpaged_for_updated_at_desc() {
    assert_all_walks_match_unpaged_for_sort("updated_at_desc").await;
}

#[tokio::test]
async fn paged_walk_matches_unpaged_for_updated_at_asc() {
    assert_all_walks_match_unpaged_for_sort("updated_at_asc").await;
}

#[tokio::test]
async fn paged_walk_matches_unpaged_for_created_at_desc() {
    assert_all_walks_match_unpaged_for_sort("created_at_desc").await;
}

#[tokio::test]
async fn paged_walk_matches_unpaged_for_created_at_asc() {
    assert_all_walks_match_unpaged_for_sort("created_at_asc").await;
}

#[tokio::test]
async fn paged_walk_matches_unpaged_for_priority_desc() {
    assert_all_walks_match_unpaged_for_sort("priority_desc").await;
}

#[tokio::test]
async fn paged_walk_matches_unpaged_for_title_asc() {
    assert_all_walks_match_unpaged_for_sort("title_asc").await;
}

#[tokio::test]
async fn legacy_default_sort_cursor_keeps_working() {
    let db = support::TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let seed = seed_paging_workspace(&server, &db, "paging-legacy-cursor").await;

    let unpaged = list_page(&seed, None, None, 200).await;
    let expected: Vec<uuid::Uuid> = unpaged.items.iter().map(|item| item.id).collect();

    let first = list_page(&seed, None, None, 2).await;
    assert_eq!(first.items.len(), 2);
    assert!(first.has_more);

    let last_item = first.items.last().expect("page has items");
    let legacy_cursor = SearchCursor {
        key: SortKey::Updated(last_item.updated_at.timestamp_micros()),
        id: last_item.id,
    }
    .encode();
    assert_opaque_base64url(&legacy_cursor);

    for sort in [None, Some("updated_at_desc")] {
        let second = list_page(&seed, sort, Some(legacy_cursor.clone()), 2).await;
        let second_ids: Vec<uuid::Uuid> = second.items.iter().map(|item| item.id).collect();
        assert_eq!(
            second_ids,
            expected[2..4].to_vec(),
            "legacy cursor must resume the default order for sort {sort:?}"
        );
        assert!(second.has_more);
        let next = second
            .next_cursor
            .expect("second page must carry the next cursor");
        assert_opaque_base64url(&next);

        let mut walked = expected[..2].to_vec();
        walked.extend(second_ids);
        let mut cursor = Some(next);
        while let Some(current) = cursor {
            let page = list_page(&seed, sort, Some(current), 2).await;
            walked.extend(page.items.iter().map(|item| item.id));
            cursor = if page.has_more {
                page.next_cursor
            } else {
                None
            };
        }
        assert_eq!(
            walked, expected,
            "legacy cursor must continue cleanly into new cursors for sort {sort:?}"
        );
    }

    db.teardown().await;
}

#[tokio::test]
async fn cursor_used_with_a_different_sort_is_refused() {
    let db = support::TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let seed = seed_paging_workspace(&server, &db, "paging-cursor-mismatch").await;

    let cases = [
        ("title_asc", Some("updated_at_desc")),
        ("updated_at_desc", Some("title_asc")),
        ("created_at_asc", Some("created_at_desc")),
        ("priority_desc", None),
    ];

    for (issued_sort, used_sort) in cases {
        let first = list_page(&seed, Some(issued_sort), None, 2).await;
        let cursor = first
            .next_cursor
            .expect("first page must carry a cursor for 9 seeded tasks");

        let result = seed
            .client
            .acta()
            .list_workspace_tasks(
                &seed.ws_slug,
                &WorkspaceTaskQueryParams {
                    sort: used_sort.map(str::to_string),
                    cursor: Some(cursor),
                    limit: Some(2),
                    ..Default::default()
                },
            )
            .await;

        assert!(
            matches!(result, Err(ClientError::Api(ref problem)) if problem.status == 422),
            "cursor issued for {issued_sort} used with {used_sort:?} must be refused as invalid input, got {result:?}"
        );
    }

    db.teardown().await;
}

#[tokio::test]
async fn default_sort_preserves_order_and_filters_across_pages() {
    let db = support::TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let seed = seed_paging_workspace(&server, &db, "paging-default-preserve").await;

    let default_page = list_page(&seed, None, None, 200).await;
    let explicit_page = list_page(&seed, Some("updated_at_desc"), None, 200).await;

    let default_ids: Vec<uuid::Uuid> = default_page.items.iter().map(|item| item.id).collect();
    let explicit_ids: Vec<uuid::Uuid> = explicit_page.items.iter().map(|item| item.id).collect();
    assert_eq!(
        default_ids, explicit_ids,
        "default sort must match explicit updated_at_desc"
    );
    let times: Vec<_> = default_page
        .items
        .iter()
        .map(|item| item.updated_at)
        .collect();
    assert!(
        times.windows(2).all(|pair| pair[0] >= pair[1]),
        "default order must be descending updated_at"
    );

    let filtered_unpaged = seed
        .client
        .acta()
        .list_workspace_tasks(
            &seed.ws_slug,
            &WorkspaceTaskQueryParams {
                priorities: vec!["urgent".to_string()],
                limit: Some(200),
                ..Default::default()
            },
        )
        .await
        .expect("filtered unpaged list");
    let expected_filtered: Vec<uuid::Uuid> =
        filtered_unpaged.items.iter().map(|item| item.id).collect();
    assert_eq!(expected_filtered.len(), 3, "urgent fixture count");

    let mut cursor = None;
    let mut walked_filtered = Vec::new();
    loop {
        let page = seed
            .client
            .acta()
            .list_workspace_tasks(
                &seed.ws_slug,
                &WorkspaceTaskQueryParams {
                    priorities: vec!["urgent".to_string()],
                    cursor,
                    limit: Some(1),
                    ..Default::default()
                },
            )
            .await
            .expect("filtered page");
        for item in &page.items {
            assert_eq!(
                item.priority.as_deref(),
                Some("urgent"),
                "filter must still apply to every paged row"
            );
            walked_filtered.push(item.id);
        }
        if !page.has_more {
            break;
        }
        cursor = page.next_cursor;
    }
    assert_eq!(
        walked_filtered, expected_filtered,
        "filtered paged walk must match filtered unpaged list"
    );

    db.teardown().await;
}

#[tokio::test]
async fn cursor_values_postgres_cannot_store_are_refused() {
    use atlas_api::pagination::{TaskListPageCursor, TaskListPageCursorKey as Key};

    let db = support::TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let seed = seed_paging_workspace(&server, &db, "paging-unstorable-cursor").await;
    let before_postgres_min = -210_866_803_200_000_001_i64;

    for key in [
        Key::TitleAsc("a\0b".to_string()),
        Key::UpdatedDesc(before_postgres_min),
        Key::UpdatedAsc(before_postgres_min),
        Key::CreatedDesc(before_postgres_min),
        Key::CreatedAsc(before_postgres_min),
    ] {
        let sort = key.sort_param();
        let cursor = TaskListPageCursor {
            key,
            id: seed.task_ids[0],
        }
        .encode();
        let result = seed
            .client
            .acta()
            .list_workspace_tasks(
                &seed.ws_slug,
                &WorkspaceTaskQueryParams {
                    sort: Some(sort.to_string()),
                    cursor: Some(cursor),
                    limit: Some(2),
                    ..Default::default()
                },
            )
            .await;
        assert!(
            matches!(result, Err(ClientError::Api(ref problem)) if problem.status == 422),
            "unstorable {sort} cursor must be refused, got {result:?}"
        );
    }

    db.teardown().await;
}

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

//! API-key read scopes isolate the document and task families across lists,
//! search modes, references, graphs, activity, comments and attachments.

mod support;

use std::collections::BTreeSet;
use std::sync::Arc;

use atlas_acta::permissions::ResourceRef;
use atlas_acta::semantic_search::{ResourceKind, SemanticIndexChunk, SemanticSearchSource};
use atlas_acta_postgres::repos::semantic_search::PgSemanticIndexWriter;
use atlas_api::dtos::{
    ApiKeyScope, CreatePersonalApiKeyRequest, CreateProjectRequest,
    boards_tasks::{
        CommentFeedEntryDto, CommentLinkTargetDto, CreateBoardRequest, CreateColumnRequest,
        CreateCommentRequest, CreateReferenceRequest, CreateTaskRequest,
    },
    documents::CreateDocumentRequest,
};
use atlas_client::{AtlasClient, ClientError};
use atlas_core::principal::{ApiKeyId, UserId};
use atlas_custos_postgres::repos::permissions::PgPermissionGrantRepo;
use atlas_server::authz::ResourceRole;
use atlas_server::authz::policy::NewPermissionGrant;
use atlas_server::embeddings::DeterministicEmbeddingProvider;
use atlas_server::persistence::repos::PermissionGrantRepo;
use support::{TestDb, TestServer};
use uuid::Uuid;

const DOC_TITLE: &str = "Family needle doc";
const TASK_TITLE: &str = "Family needle task";
const OTHER_TASK_TITLE: &str = "Other needle task";

struct Fixture {
    db: TestDb,
    server: TestServer,
    ws: String,
    workspace_id: atlas_acta::ids::WorkspaceId,
    owner: AtlasClient,
    owner_user_id: UserId,
    project_slug: String,
    board_id: Uuid,
    column_id: Uuid,
    doc_id: Uuid,
    doc_slug: String,
    doc_attachment_id: Uuid,
    task_id: Uuid,
    task_readable: String,
    task_attachment_id: Uuid,
    other_task_id: Uuid,
    other_task_readable: String,
}

impl Fixture {
    async fn create() -> Self {
        let db = TestDb::create().await.expect("TestDb::create");
        let server = TestServer::spawn(&db).await;
        let (owner, ws, owner_user) =
            support::login_user_with_workspace(&server, &db, "family-owner").await;

        let project = owner
            .acta()
            .create_project(
                &ws.slug,
                CreateProjectRequest {
                    name: "Family Project".to_string(),
                    slug: "family-project".to_string(),
                    task_prefix: "FAM".to_string(),
                    visibility: Some("workspace".to_string()),
                    visibility_role: Some("viewer".to_string()),
                },
            )
            .await
            .expect("create project");
        let board = owner
            .acta()
            .create_board(
                &ws.slug,
                &project.slug,
                CreateBoardRequest {
                    name: "Family Board".to_string(),
                    folder_id: None,
                },
            )
            .await
            .expect("create board");
        let column = owner
            .acta()
            .create_column(
                &ws.slug,
                board.id,
                CreateColumnRequest {
                    name: "Todo".to_string(),
                    before: None,
                    after: None,
                    color: None,
                },
            )
            .await
            .expect("create column");
        let document = owner
            .acta()
            .create_document(
                &ws.slug,
                &project.slug,
                CreateDocumentRequest {
                    title: DOC_TITLE.to_string(),
                    folder_id: None,
                    content: Some("needle".to_string()),
                },
            )
            .await
            .expect("create document");
        let task = owner
            .acta()
            .create_task(
                &ws.slug,
                board.id,
                CreateTaskRequest {
                    references: vec![],
                    column_id: column.id,
                    title: TASK_TITLE.to_string(),
                    description: Some("needle".to_string()),
                    properties: None,
                    before: None,
                    after: None,
                },
            )
            .await
            .expect("create task");
        let other_task = owner
            .acta()
            .create_task(
                &ws.slug,
                board.id,
                CreateTaskRequest {
                    references: vec![],
                    column_id: column.id,
                    title: OTHER_TASK_TITLE.to_string(),
                    description: Some("needle".to_string()),
                    properties: None,
                    before: None,
                    after: None,
                },
            )
            .await
            .expect("create second task");
        let doc_attachment = owner
            .acta()
            .upload_attachment(
                &ws.slug,
                document.slug.as_deref().expect("document slug"),
                "family-doc.txt",
                "text/plain",
                b"doc family".to_vec(),
            )
            .await
            .expect("upload document attachment");
        let task_attachment = owner
            .acta()
            .upload_task_attachment(
                &ws.slug,
                &task.readable_id,
                "family-task.txt",
                "text/plain",
                b"task family".to_vec(),
            )
            .await
            .expect("upload task attachment");

        let provider = Arc::new(
            DeterministicEmbeddingProvider::new("atlas-test-embedding", 1536)
                .expect("embedding provider"),
        );
        PgSemanticIndexWriter::new(db.conn().clone(), provider)
            .index_chunks(&[
                SemanticIndexChunk {
                    workspace_id: ws.id,
                    kind: ResourceKind::Document,
                    resource_id: document.id,
                    source: SemanticSearchSource::Content,
                    chunk_ordinal: 0,
                    content_hash: "family doc".to_string(),
                    text: "needle".to_string(),
                    excerpt: "needle".to_string(),
                },
                SemanticIndexChunk {
                    workspace_id: ws.id,
                    kind: ResourceKind::Task,
                    resource_id: task.id,
                    source: SemanticSearchSource::Content,
                    chunk_ordinal: 0,
                    content_hash: "family task".to_string(),
                    text: "needle".to_string(),
                    excerpt: "needle".to_string(),
                },
            ])
            .await
            .expect("index semantic chunks");

        Self {
            db,
            server,
            ws: ws.slug,
            workspace_id: ws.id,
            owner,
            owner_user_id: owner_user.id,
            project_slug: project.slug,
            board_id: board.id,
            column_id: column.id,
            doc_id: document.id,
            doc_slug: document.slug.expect("document slug"),
            doc_attachment_id: doc_attachment.id,
            task_id: task.id,
            task_readable: task.readable_id,
            task_attachment_id: task_attachment.id,
            other_task_id: other_task.id,
            other_task_readable: other_task.readable_id,
        }
    }

    async fn link_task_to_doc(&self, title: &str) -> atlas_api::dtos::boards_tasks::TaskDto {
        self.owner
            .acta()
            .create_task(
                &self.ws,
                self.board_id,
                CreateTaskRequest {
                    references: vec![],
                    column_id: self.column_id,
                    title: title.to_string(),
                    description: Some(format!("[[{}|{}]]", self.doc_id, DOC_TITLE)),
                    properties: None,
                    before: None,
                    after: None,
                },
            )
            .await
            .expect("create task with document link")
    }

    async fn key(&self, scopes: Vec<ApiKeyScope>, full_access: bool) -> AtlasClient {
        let created = self
            .owner
            .custos()
            .create_personal_api_key(CreatePersonalApiKeyRequest {
                name: format!("family-key-{}", Uuid::now_v7()),
                r#type: None,
                expires_at: None,
                initial_grant: None,
                scopes: Some(scopes),
            })
            .await
            .expect("create personal api key");
        if full_access {
            self.owner
                .custos()
                .set_personal_api_key_global(created.id, true)
                .await
                .expect("turn full access on");
        } else {
            PgPermissionGrantRepo {
                conn: self.db.conn().clone(),
            }
            .upsert(NewPermissionGrant {
                workspace_id: atlas_custos::WorkspaceScope(self.workspace_id.0),
                user_id: None,
                api_key_id: Some(ApiKeyId(created.id)),
                group_id: None,
                resource_ref: atlas_acta::permissions::resource_ref_codec::to_core(
                    &ResourceRef::Workspace,
                    self.workspace_id,
                ),
                role: ResourceRole::Viewer,
                created_by_user_id: Some(self.owner_user_id),
                created_by_api_key_id: None,
            })
            .await
            .expect("grant workspace viewer to key");
        }
        AtlasClient::new(self.server.base_url().to_string()).with_token(created.secret)
    }
}

fn status_is(result: &Result<impl Sized, ClientError>, expected: u16) -> bool {
    matches!(result, Err(ClientError::Api(problem)) if problem.status == expected)
}

/// L3 (accepted divergence): V1 forbids a key without the route's family
/// action, while V2 answers the same key not-found, because its ceiling
/// holds no action to ask about.
fn family_denied_status() -> u16 {
    if support::test_enforce_mode() == atlas_server::config::EnforcementMode::On {
        404
    } else {
        403
    }
}

/// L7 (accepted divergence): a key granted only the V1 workspace-viewer row
/// seeded straight into the repository holds no V2 grant, so under
/// enforcement it is denied every route.
fn workspace_grant_key_runs() -> bool {
    support::test_enforce_mode() != atlas_server::config::EnforcementMode::On
}

#[tokio::test]
async fn scoped_keys_see_only_their_family_in_every_list_and_search_mode() {
    let f = Fixture::create().await;
    let doc_ids = BTreeSet::from([f.doc_id]);
    let task_ids = BTreeSet::from([f.task_id, f.other_task_id]);

    for (label, full_access, scopes, docs_expected) in [
        (
            "full-access tasks-only",
            true,
            vec![ApiKeyScope::TasksRead],
            false,
        ),
        (
            "full-access docs-only",
            true,
            vec![ApiKeyScope::DocsRead],
            true,
        ),
        (
            "workspace-grant tasks-only",
            false,
            vec![ApiKeyScope::TasksRead],
            false,
        ),
        (
            "workspace-grant docs-only",
            false,
            vec![ApiKeyScope::DocsRead],
            true,
        ),
    ] {
        if !full_access && !workspace_grant_key_runs() {
            continue;
        }
        let client = f.key(scopes, full_access).await;

        for mode in [None, Some("hybrid"), Some("semantic")] {
            let page = client
                .acta()
                .search(&f.ws, "needle", None, None, None, Some(50), mode)
                .await
                .unwrap_or_else(|error| panic!("{label} search {mode:?}: {error:?}"));
            let ids: BTreeSet<Uuid> = page.items.iter().map(|hit| hit.id).collect();
            if docs_expected {
                assert!(
                    ids.contains(&f.doc_id),
                    "{label} {mode:?}: document family must appear, got {ids:?}"
                );
                assert!(
                    ids.is_disjoint(&task_ids),
                    "{label} {mode:?}: task family leaked, got {ids:?}"
                );
            } else {
                assert!(
                    ids.contains(&f.task_id),
                    "{label} {mode:?}: task family must appear, got {ids:?}"
                );
                assert!(
                    ids.is_disjoint(&doc_ids),
                    "{label} {mode:?}: document family leaked, got {ids:?}"
                );
            }
        }

        let semantic = client
            .acta()
            .semantic_search(&f.ws, "needle", None, None, Some(50))
            .await
            .unwrap_or_else(|error| panic!("{label} semantic-search: {error:?}"));
        let ids: BTreeSet<Uuid> = semantic.items.iter().map(|hit| hit.id).collect();
        if docs_expected {
            assert!(ids.contains(&f.doc_id), "{label}: {ids:?}");
            assert!(ids.is_disjoint(&task_ids), "{label}: {ids:?}");
        } else {
            assert!(ids.contains(&f.task_id), "{label}: {ids:?}");
            assert!(ids.is_disjoint(&doc_ids), "{label}: {ids:?}");
        }

        let attachments = client
            .acta()
            .list_workspace_attachments(&f.ws, None, Some(50))
            .await
            .unwrap_or_else(|error| panic!("{label} attachments: {error:?}"));
        let names: BTreeSet<String> = attachments
            .items
            .iter()
            .map(|item| item.file_name.clone())
            .collect();
        if docs_expected {
            assert!(names.contains("family-doc.txt"), "{label}: {names:?}");
            assert!(
                !names.iter().any(|name| name.ends_with("-task.txt")),
                "{label}: task attachment leaked: {names:?}"
            );
        } else {
            assert!(names.contains("family-task.txt"), "{label}: {names:?}");
            assert!(
                !names.iter().any(|name| name.ends_with("-doc.txt")),
                "{label}: document attachment leaked: {names:?}"
            );
        }

        let document_list = client
            .acta()
            .list_documents(&f.ws, &f.project_slug, None, Some(50))
            .await;
        let task_list = client
            .acta()
            .list_workspace_tasks(&f.ws, &Default::default())
            .await;
        if docs_expected {
            let page =
                document_list.unwrap_or_else(|error| panic!("{label} document list: {error:?}"));
            assert!(page.items.iter().any(|item| item.id == f.doc_id));
            // The workspace task list gate is the handler's own scope check,
            // which enforcement does not replace, so it stays 403.
            assert!(
                status_is(&task_list, 403),
                "{label} workspace task list must require tasks:read: {task_list:?}"
            );
        } else {
            assert!(
                status_is(&document_list, family_denied_status()),
                "{label} document list must require docs:read: {document_list:?}"
            );
            let page = task_list.unwrap_or_else(|error| panic!("{label} task list: {error:?}"));
            assert!(page.items.iter().any(|item| item.id == f.task_id));
        }

        let doc_download = client
            .acta()
            .download_attachment(&f.ws, f.doc_attachment_id)
            .await;
        let task_download = client
            .acta()
            .download_attachment(&f.ws, f.task_attachment_id)
            .await;
        if docs_expected {
            doc_download.unwrap_or_else(|error| panic!("{label} doc download: {error:?}"));
            // The attachment download gate is the handler's own scope check,
            // which enforcement does not replace, so it stays 403.
            assert!(
                status_is(&task_download, 403),
                "{label} task attachment must require tasks:read: {task_download:?}"
            );
        } else {
            task_download.unwrap_or_else(|error| panic!("{label} task download: {error:?}"));
            assert!(
                status_is(&doc_download, 403),
                "{label} document attachment must require docs:read: {doc_download:?}"
            );
        }
    }

    f.db.teardown().await;
}

#[tokio::test]
async fn task_references_and_graph_hide_documents_without_docs_read() {
    let f = Fixture::create().await;
    let source = f.link_task_to_doc("Reference source").await;
    f.owner
        .acta()
        .create_reference(
            &f.ws,
            &source.readable_id,
            CreateReferenceRequest {
                kind: "docs".to_string(),
                target_task_readable_id: None,
                target_document_id: Some(f.doc_id),
            },
        )
        .await
        .expect("create manual document reference");
    f.owner
        .acta()
        .create_reference(
            &f.ws,
            &source.readable_id,
            CreateReferenceRequest {
                kind: "relates".to_string(),
                target_task_readable_id: Some(f.other_task_readable.clone()),
                target_document_id: None,
            },
        )
        .await
        .expect("create manual task reference");

    let owner_refs = f
        .owner
        .acta()
        .list_references(&f.ws, &source.readable_id)
        .await
        .expect("owner references");
    assert!(
        owner_refs
            .iter()
            .any(|reference| reference.target_document_id == Some(f.doc_id)
                && reference.target_title.as_deref() == Some(DOC_TITLE)),
        "owner must keep document references: {owner_refs:?}"
    );
    let owner_graph = f
        .owner
        .acta()
        .get_task_graph(&f.ws, &source.readable_id, Some(2))
        .await
        .expect("owner graph");
    assert!(
        owner_graph.nodes.iter().any(|node| node.id == f.doc_id),
        "owner must keep the document graph node: {owner_graph:?}"
    );

    for full_access in [true, false] {
        if !full_access && !workspace_grant_key_runs() {
            continue;
        }
        let tasks_only = f.key(vec![ApiKeyScope::TasksRead], full_access).await;
        let refs = tasks_only
            .acta()
            .list_references(&f.ws, &source.readable_id)
            .await
            .expect("tasks-only references");
        let json = serde_json::to_string(&refs).expect("serialize references");
        assert!(
            !json.contains(&f.doc_id.to_string()),
            "document id leaked in references: {json}"
        );
        assert!(
            !json.contains(DOC_TITLE) && !json.contains(&f.doc_slug),
            "document title/slug leaked in references: {json}"
        );
        assert!(
            refs.iter().any(|reference| {
                reference.target_task_id == Some(f.other_task_id)
                    && reference.target_title.as_deref() == Some(OTHER_TASK_TITLE)
            }),
            "task reference must remain visible: {refs:?}"
        );

        let graph = tasks_only
            .acta()
            .get_task_graph(&f.ws, &source.readable_id, Some(2))
            .await
            .expect("tasks-only graph");
        let graph_json = serde_json::to_string(&graph).expect("serialize graph");
        assert!(
            !graph_json.contains(&f.doc_id.to_string())
                && !graph_json.contains(DOC_TITLE)
                && !graph_json.contains(&f.doc_slug),
            "document leaked in graph: {graph_json}"
        );
        assert!(graph.nodes.iter().all(|node| node.kind == "task"));
        assert!(
            graph
                .nodes
                .iter()
                .any(|node| node.readable_id.as_deref() == Some(f.other_task_readable.as_str())),
            "task nodes must remain: {graph:?}"
        );

        let docs_only = f.key(vec![ApiKeyScope::DocsRead], full_access).await;
        assert!(
            status_is(
                &docs_only
                    .acta()
                    .list_references(&f.ws, &source.readable_id)
                    .await,
                family_denied_status()
            ),
            "reference list must still require tasks:read"
        );
        assert!(
            status_is(
                &docs_only
                    .acta()
                    .get_task_graph(&f.ws, &source.readable_id, Some(2))
                    .await,
                family_denied_status()
            ),
            "task graph must still require tasks:read"
        );
    }

    // L7 (accepted): under enforcement the V1-only workspace grant gives a
    // key nothing, so the both-scopes leak check runs as the full-access
    // variant of the same scopes.
    let both_full_access = !workspace_grant_key_runs();
    let both = f
        .key(
            vec![ApiKeyScope::DocsRead, ApiKeyScope::TasksRead],
            both_full_access,
        )
        .await;
    let both_refs = both
        .acta()
        .list_references(&f.ws, &source.readable_id)
        .await
        .expect("both-scope references");
    let both_json = serde_json::to_string(&both_refs).expect("serialize references");
    assert!(both_json.contains(&f.doc_id.to_string()));
    assert!(both_json.contains(DOC_TITLE));

    f.db.teardown().await;
}

#[tokio::test]
async fn activity_hides_document_mentions_without_docs_read() {
    let f = Fixture::create().await;
    let source = f.link_task_to_doc("Activity source").await;

    let owner_activity = f
        .owner
        .acta()
        .list_activity(&f.ws, &source.readable_id)
        .await
        .expect("owner activity");
    let owner_json = serde_json::to_string(&owner_activity).expect("serialize owner activity");
    assert!(owner_json.contains(&f.doc_id.to_string()));
    assert!(owner_json.contains(DOC_TITLE));
    let owner_workspace = f
        .owner
        .acta()
        .list_workspace_activity(&f.ws, None, None, None, Some(50))
        .await
        .expect("owner workspace activity");
    let owner_workspace_json =
        serde_json::to_string(&owner_workspace).expect("serialize owner workspace activity");
    assert!(owner_workspace_json.contains(&f.doc_id.to_string()));
    assert!(owner_workspace_json.contains(DOC_TITLE));

    for full_access in [true, false] {
        if !full_access && !workspace_grant_key_runs() {
            continue;
        }
        let tasks_only = f.key(vec![ApiKeyScope::TasksRead], full_access).await;
        let activity = tasks_only
            .acta()
            .list_activity(&f.ws, &source.readable_id)
            .await
            .expect("tasks-only activity");
        let json = serde_json::to_string(&activity).expect("serialize activity");
        assert!(
            !json.contains(&f.doc_id.to_string()) && !json.contains(DOC_TITLE),
            "document metadata leaked in task activity: {json}"
        );
        assert!(
            !activity
                .items
                .iter()
                .any(|entry| entry.kind == "document_mentioned"),
            "document activity must be hidden: {activity:?}"
        );
        assert!(
            activity.items.iter().any(|entry| entry.kind == "created"),
            "task activity must remain: {activity:?}"
        );

        let workspace = tasks_only
            .acta()
            .list_workspace_activity(&f.ws, None, None, None, Some(50))
            .await
            .expect("tasks-only workspace activity");
        let workspace_json =
            serde_json::to_string(&workspace).expect("serialize workspace activity");
        assert!(
            !workspace_json.contains(&f.doc_id.to_string()) && !workspace_json.contains(DOC_TITLE),
            "document metadata leaked in workspace activity: {workspace_json}"
        );
        assert!(
            !workspace
                .items
                .iter()
                .any(|entry| entry.kind == "document_mentioned"),
            "document activity must be hidden in workspace feed: {workspace:?}"
        );
        assert!(
            workspace.items.iter().any(|entry| entry.kind == "created"),
            "task activity must remain in workspace feed: {workspace:?}"
        );

        let docs_only = f.key(vec![ApiKeyScope::DocsRead], full_access).await;
        assert!(
            status_is(
                &docs_only
                    .acta()
                    .list_activity(&f.ws, &source.readable_id)
                    .await,
                family_denied_status()
            ),
            "task activity must require tasks:read"
        );
        // The workspace-activity gate is the handler's own scope check, which
        // enforcement does not replace, so it stays 403.
        assert!(
            status_is(
                &docs_only
                    .acta()
                    .list_workspace_activity(&f.ws, None, None, None, Some(50))
                    .await,
                403
            ),
            "workspace activity must require tasks:read"
        );
    }

    f.db.teardown().await;
}

#[tokio::test]
async fn comments_backlinks_and_attachments_hide_cross_family_metadata() {
    let f = Fixture::create().await;

    let task_doc_comment = f
        .owner
        .acta()
        .add_comment(
            &f.ws,
            &f.task_readable,
            CreateCommentRequest {
                body: format!("See [[note:{}]]", f.doc_slug),
                draft_id: None,
            },
        )
        .await
        .expect("task comment linking document");
    f.owner
        .acta()
        .add_comment(
            &f.ws,
            &f.task_readable,
            CreateCommentRequest {
                body: format!("See [[task:{}]]", f.other_task_readable),
                draft_id: None,
            },
        )
        .await
        .expect("task comment linking task");
    let doc_task_comment = f
        .owner
        .acta()
        .add_document_comment(
            &f.ws,
            &f.doc_slug,
            CreateCommentRequest {
                body: format!("See [[task:{}]]", f.task_readable),
                draft_id: None,
            },
        )
        .await
        .expect("document comment linking task");
    f.owner
        .acta()
        .upload_task_comment_attachment(
            &f.ws,
            &f.task_readable,
            task_doc_comment.id,
            "task-comment.txt",
            "text/plain",
            b"task comment".to_vec(),
        )
        .await
        .expect("upload task comment attachment");
    f.owner
        .acta()
        .upload_document_comment_attachment(
            &f.ws,
            &f.doc_slug,
            doc_task_comment.id,
            "doc-comment.txt",
            "text/plain",
            b"doc comment".to_vec(),
        )
        .await
        .expect("upload document comment attachment");
    let referring_doc = f
        .owner
        .acta()
        .create_document(
            &f.ws,
            &f.project_slug,
            CreateDocumentRequest {
                title: "Referring document".to_string(),
                folder_id: None,
                content: Some(format!("See [[task:{}]]", f.task_readable)),
            },
        )
        .await
        .expect("create document linking task");

    let owner_backlinks = f
        .owner
        .acta()
        .list_backlinks(&f.ws, &f.doc_slug, None, Some(50))
        .await
        .expect("owner document backlinks");
    let owner_backlinks_json =
        serde_json::to_string(&owner_backlinks).expect("serialize owner backlinks");
    assert!(
        owner_backlinks_json.contains(&f.task_readable)
            && owner_backlinks_json.contains(TASK_TITLE),
        "owner must see the task parent of a comment backlink: {owner_backlinks_json}"
    );
    let owner_task_backlinks = f
        .owner
        .acta()
        .list_task_backlinks(&f.ws, &f.task_readable)
        .await
        .expect("owner task backlinks");
    let owner_task_backlinks_json =
        serde_json::to_string(&owner_task_backlinks).expect("serialize owner task backlinks");
    assert!(
        owner_task_backlinks_json.contains(&referring_doc.id.to_string())
            && owner_task_backlinks_json.contains("Referring document"),
        "owner must see the document source backlink: {owner_task_backlinks_json}"
    );

    for full_access in [true, false] {
        if !full_access && !workspace_grant_key_runs() {
            continue;
        }
        let tasks_only = f.key(vec![ApiKeyScope::TasksRead], full_access).await;
        let task_feed = tasks_only
            .acta()
            .list_comment_feed(&f.ws, &f.task_readable, None, Some(50))
            .await
            .expect("tasks-only task feed");
        let mut saw_task_target = false;
        let mut saw_unavailable = false;
        for entry in &task_feed.items {
            if let CommentFeedEntryDto::Comment { links, .. } = entry {
                for link in links {
                    match &link.target {
                        CommentLinkTargetDto::Unavailable { .. } => saw_unavailable = true,
                        CommentLinkTargetDto::Available { id, .. } => {
                            saw_task_target = true;
                            assert_ne!(*id, f.doc_id);
                        }
                    }
                }
            }
        }
        assert!(
            saw_task_target && saw_unavailable,
            "task feed must keep task links and hide document links: {task_feed:?}"
        );

        let task_backlinks = tasks_only
            .acta()
            .list_task_backlinks(&f.ws, &f.task_readable)
            .await
            .expect("tasks-only task backlinks");
        let task_backlinks_json =
            serde_json::to_string(&task_backlinks).expect("serialize task backlinks");
        assert!(
            !task_backlinks_json.contains(&referring_doc.id.to_string())
                && !task_backlinks_json.contains("Referring document"),
            "document backlink leaked to tasks-only key: {task_backlinks_json}"
        );

        let task_comment_attachments = tasks_only
            .acta()
            .list_task_comment_attachments(&f.ws, &f.task_readable, task_doc_comment.id)
            .await
            .expect("tasks-only comment attachment metadata");
        assert!(
            task_comment_attachments
                .iter()
                .any(|attachment| attachment.file_name == "task-comment.txt")
        );
        assert!(
            status_is(
                &tasks_only
                    .acta()
                    .list_document_comment_attachments(&f.ws, &f.doc_slug, doc_task_comment.id)
                    .await,
                family_denied_status()
            ),
            "document comment attachments must require docs:read"
        );

        let docs_only = f.key(vec![ApiKeyScope::DocsRead], full_access).await;
        let document_feed = docs_only
            .acta()
            .list_document_comment_feed(&f.ws, &f.doc_slug, None, Some(50))
            .await
            .expect("docs-only document feed");
        let mut saw_unavailable = false;
        for entry in &document_feed.items {
            if let CommentFeedEntryDto::Comment { links, .. } = entry {
                for link in links {
                    match &link.target {
                        CommentLinkTargetDto::Unavailable { .. } => saw_unavailable = true,
                        CommentLinkTargetDto::Available { id, .. } => {
                            assert_ne!(*id, f.task_id);
                        }
                    }
                }
            }
        }
        assert!(
            saw_unavailable,
            "document feed must hide the task link: {document_feed:?}"
        );

        let document_backlinks = docs_only
            .acta()
            .list_backlinks(&f.ws, &f.doc_slug, None, Some(50))
            .await
            .expect("docs-only document backlinks");
        let document_backlinks_json =
            serde_json::to_string(&document_backlinks).expect("serialize document backlinks");
        assert!(
            !document_backlinks_json.contains(&f.task_readable)
                && !document_backlinks_json.contains(TASK_TITLE),
            "task parent metadata leaked in document backlinks: {document_backlinks_json}"
        );

        let doc_comment_attachments = docs_only
            .acta()
            .list_document_comment_attachments(&f.ws, &f.doc_slug, doc_task_comment.id)
            .await
            .expect("docs-only comment attachment metadata");
        assert!(
            doc_comment_attachments
                .iter()
                .any(|attachment| attachment.file_name == "doc-comment.txt")
        );
        assert!(
            status_is(
                &tasks_only
                    .acta()
                    .list_document_comment_attachments(&f.ws, &f.doc_slug, doc_task_comment.id)
                    .await,
                family_denied_status()
            ),
            "document comment attachments must require docs:read"
        );
    }

    f.db.teardown().await;
}

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

//! Task and document backlinks return exactly the sources the caller can
//! open, for users and API keys, on every page.

mod support;

use std::collections::HashSet;

use atlas_acta::actor::{Actor, WorkspaceCtx};
use atlas_acta::entities::identity::MemberRole;
use atlas_acta_postgres::repos::identity::MembershipRepo;
use atlas_api::dtos::folders::CreateFolderRequest;
use atlas_api::dtos::{
    ApiKeyScope, CreatePersonalApiKeyRequest, CreateProjectRequest, InitialGrantRequest,
    boards_tasks::{
        CreateBoardRequest, CreateColumnRequest, CreateReferenceRequest, CreateTaskRequest,
        TaskBacklinkDto,
    },
    documents::CreateDocumentRequest,
};
use atlas_api::pagination::Page;
use atlas_client::{AtlasClient, ClientError};
use atlas_server::persistence::repos::{NewUser, UserRepo};
use sea_orm::ConnectionTrait;
use support::{TestDb, TestServer};
use uuid::Uuid;

const PASSWORD: &str = "TestPassword1!";

struct TaskRef {
    id: Uuid,
    readable_id: String,
}

struct DocRef {
    id: Uuid,
    slug: String,
}

enum Source {
    Task { id: Uuid, readable_id: String },
    Document { id: Uuid, slug: String },
}

impl Source {
    fn identity(&self) -> String {
        match self {
            Source::Task { id, .. } => format!("task:{id}"),
            Source::Document { id, .. } => format!("document:{id}"),
        }
    }
}

struct Caller {
    name: &'static str,
    token: String,
}

struct World {
    db: TestDb,
    server: TestServer,
    ws: String,
    workspace_id: Uuid,
    owner_id: Uuid,
    owner: AtlasClient,
    next_task: usize,
}

impl World {
    async fn create() -> Self {
        let db = TestDb::create().await.expect("TestDb::create");
        let server = TestServer::spawn(&db).await;
        let (owner, ws, owner_user) =
            support::login_user_with_workspace(&server, &db, "backlink-visibility-owner").await;

        Self {
            db,
            server,
            ws: ws.slug.clone(),
            workspace_id: ws.id.0,
            owner_id: owner_user.id.0,
            owner,
            next_task: 0,
        }
    }

    async fn exec(&self, sql: &str) {
        self.db
            .conn()
            .execute_unprepared(sql)
            .await
            .unwrap_or_else(|error| panic!("seed statement failed: {error}\n{sql}"));
    }

    fn client(&self, token: &str) -> AtlasClient {
        AtlasClient::new(self.server.base_url().to_string()).with_token(token.to_string())
    }

    async fn project(
        &self,
        slug: &str,
        prefix: &str,
        visibility: &str,
        foldered: bool,
    ) -> ProjectFixture {
        let created = self
            .owner
            .acta()
            .create_project(
                &self.ws,
                CreateProjectRequest {
                    name: format!("Project {slug}"),
                    slug: slug.to_string(),
                    task_prefix: prefix.to_string(),
                    visibility: Some(visibility.to_string()),
                    visibility_role: if visibility == "private" {
                        None
                    } else {
                        Some("viewer".to_string())
                    },
                },
            )
            .await
            .expect("create project");

        let folder_id = if foldered {
            Some(
                self.owner
                    .acta()
                    .create_folder(
                        &self.ws,
                        &created.slug,
                        CreateFolderRequest {
                            name: "Shared".to_string(),
                            parent_folder_id: None,
                        },
                    )
                    .await
                    .expect("create folder")
                    .id,
            )
        } else {
            None
        };

        let board = self
            .owner
            .acta()
            .create_board(
                &self.ws,
                &created.slug,
                CreateBoardRequest {
                    folder_id,
                    name: "Board".to_string(),
                },
            )
            .await
            .expect("create board");
        let column = self
            .owner
            .acta()
            .create_column(
                &self.ws,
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

        ProjectFixture {
            id: created.id,
            slug: created.slug,
            board_id: board.id,
            column_id: column.id,
            folder_id,
        }
    }

    async fn task(
        &mut self,
        project: &ProjectFixture,
        title: &str,
        description: Option<String>,
    ) -> TaskRef {
        let created = self
            .owner
            .acta()
            .create_task(
                &self.ws,
                project.board_id,
                CreateTaskRequest {
                    column_id: project.column_id,
                    title: title.to_string(),
                    description,
                    properties: None,
                    before: None,
                    after: None,
                    references: vec![],
                },
            )
            .await
            .expect("create task");
        self.next_task += 1;
        TaskRef {
            id: created.id,
            readable_id: created.readable_id,
        }
    }

    async fn document(
        &self,
        project: &ProjectFixture,
        title: &str,
        content: Option<String>,
    ) -> DocRef {
        let created = self
            .owner
            .acta()
            .create_document(
                &self.ws,
                &project.slug,
                CreateDocumentRequest {
                    title: title.to_string(),
                    folder_id: project.folder_id,
                    content,
                },
            )
            .await
            .expect("create document");
        DocRef {
            id: created.id,
            slug: created.slug.expect("created document has a slug"),
        }
    }

    async fn member_token(&self, username: &str) -> (String, Uuid) {
        let hash = atlas_server::auth::password::hash(PASSWORD.to_string())
            .await
            .expect("hash");
        let user = self
            .db
            .user_repo()
            .create(NewUser {
                username: username.to_string(),
                display_name: username.to_string(),
                email: None,
                password_hash: Some(hash),
                is_root: false,
                is_system_admin: false,
            })
            .await
            .expect("create user");
        support::activate_user_in_db(&self.db, user.id.0).await;

        let ctx = WorkspaceCtx::new(
            atlas_acta::ids::WorkspaceId(self.workspace_id),
            Actor::User(atlas_acta::actor::UserAttributionId(user.id.0)),
        );
        self.db
            .membership_repo()
            .add(&ctx, user.id, MemberRole::Member)
            .await
            .expect("add membership");

        let mut client = AtlasClient::new(self.server.base_url().to_string());
        client
            .login(atlas_api::dtos::LoginRequest {
                username: username.to_string(),
                password: PASSWORD.to_string(),
                reason: None,
            })
            .await
            .expect("login member");
        (
            client.token().expect("logged in member token").to_string(),
            user.id.0,
        )
    }

    async fn grant_user(&self, user_id: Uuid, kind: &str, resource_id: Uuid) {
        self.exec(&format!(
            "INSERT INTO custos.permission_grants (id, workspace_id, user_id, resource_ref, role, created_at, updated_at) \
             VALUES ('{}', '{}', '{user_id}', 'acta::{kind}::{resource_id}', 'viewer', now(), now())",
            Uuid::now_v7(),
            self.workspace_id,
        ))
        .await;
    }

    async fn grant_group(&self, member_id: Uuid, kind: &str, resource_id: Uuid) {
        let group_id = Uuid::now_v7();
        self.exec(&format!(
            "INSERT INTO custos.groups (id, workspace_id, name, created_by, created_at, updated_at) \
             VALUES ('{group_id}', '{}', 'backlink-group-{group_id}', '{}', now(), now()); \
             INSERT INTO custos.group_members (group_id, user_id, created_at) \
             VALUES ('{group_id}', '{member_id}', now()); \
             INSERT INTO custos.permission_grants (id, workspace_id, group_id, resource_ref, role, created_at, updated_at) \
             VALUES ('{}', '{}', '{group_id}', 'acta::{kind}::{resource_id}', 'viewer', now(), now())",
            self.workspace_id,
            self.owner_id,
            Uuid::now_v7(),
            self.workspace_id,
        ))
        .await;
    }

    async fn key(
        &self,
        creator: &AtlasClient,
        name: &str,
        workspace_grant: bool,
    ) -> (String, Uuid) {
        let created = creator
            .custos()
            .create_personal_api_key(CreatePersonalApiKeyRequest {
                name: name.to_string(),
                r#type: None,
                expires_at: None,
                initial_grant: workspace_grant.then(|| InitialGrantRequest {
                    workspace: self.ws.clone(),
                    role: "viewer".to_string(),
                }),
                scopes: Some(vec![ApiKeyScope::TasksRead, ApiKeyScope::DocsRead]),
            })
            .await
            .expect("create api key");
        (created.secret, created.id)
    }

    async fn grant_key(&self, key_id: Uuid, kind: &str, resource_id: Uuid) {
        self.exec(&format!(
            "INSERT INTO custos.permission_grants (id, workspace_id, api_key_id, resource_ref, role, created_at, updated_at) \
             VALUES ('{}', '{}', '{key_id}', 'acta::{kind}::{resource_id}', 'viewer', now(), now())",
            Uuid::now_v7(),
            self.workspace_id,
        ))
        .await;
    }

    async fn make_global(&self, key_id: Uuid) {
        self.exec(&format!(
            "UPDATE custos.api_keys SET is_global = true WHERE id = '{key_id}'; \
             DELETE FROM custos.permission_grants WHERE api_key_id = '{key_id}'"
        ))
        .await;
    }

    async fn opens_task(&self, token: &str, readable_id: &str) -> bool {
        match self
            .client(token)
            .acta()
            .get_task(&self.ws, readable_id)
            .await
        {
            Ok(_) => true,
            Err(ClientError::Api(problem)) if problem.status == 404 => false,
            Err(error) => panic!("GET task {readable_id}: {error:?}"),
        }
    }

    async fn opens_document(&self, token: &str, slug: &str) -> bool {
        match self.client(token).acta().get_document(&self.ws, slug).await {
            Ok(_) => true,
            Err(ClientError::Api(problem)) if problem.status == 404 => false,
            Err(error) => panic!("GET document {slug}: {error:?}"),
        }
    }

    async fn task_backlinks_page(
        &self,
        token: &str,
        readable_id: &str,
        cursor: Option<&str>,
        limit: u32,
    ) -> Page<TaskBacklinkDto> {
        let mut url = support::path::api_url(
            self.server.base_url(),
            "acta",
            &format!(
                "/workspaces/{}/tasks/{readable_id}/backlinks?limit={limit}",
                self.ws
            ),
        );
        if let Some(cursor) = cursor {
            url.push_str("&cursor=");
            url.push_str(cursor);
        }
        let response = self
            .client(token)
            .http_client()
            .get(url)
            .bearer_auth(token)
            .send()
            .await
            .expect("request task backlinks page");
        assert_eq!(response.status().as_u16(), 200);
        response.json().await.expect("decode task backlinks page")
    }
}

struct ProjectFixture {
    id: Uuid,
    slug: String,
    board_id: Uuid,
    column_id: Uuid,
    folder_id: Option<Uuid>,
}

fn task_identity(backlink: &TaskBacklinkDto) -> String {
    if let Some(document) = &backlink.document_source {
        format!("document:{}", document.document_id)
    } else if let Some(comment) = &backlink.comment_source {
        format!("comment:{}", comment.comment_id)
    } else {
        format!("task:{}", backlink.source_task_id)
    }
}

fn document_identity(backlink: &atlas_api::dtos::documents::BacklinkDto) -> String {
    if let Some(comment) = &backlink.comment_source {
        format!("comment:{}", comment.comment_id)
    } else {
        format!("document:{}", backlink.source_document_id)
    }
}

async fn open_identities(world: &World, token: &str, sources: &[Source]) -> HashSet<String> {
    let mut open = HashSet::new();
    for source in sources {
        let is_open = match source {
            Source::Task { readable_id, .. } => world.opens_task(token, readable_id).await,
            Source::Document { slug, .. } => world.opens_document(token, slug).await,
        };
        if is_open {
            open.insert(source.identity());
        }
    }
    open
}

#[tokio::test]
async fn task_backlinks_return_only_sources_the_caller_can_open() {
    let mut world = World::create().await;

    let open = world.project("open", "OPN", "workspace", false).await;
    let target = world.task(&open, "Backlink target", None).await;

    let ref_open = world.task(&open, "Open reference source", None).await;
    let wiki_task_open = world
        .task(
            &open,
            "Open wikilink task source",
            Some(format!("See [[task:{}|target]]", target.readable_id)),
        )
        .await;
    let wiki_doc_open = world
        .document(
            &open,
            "Open wikilink doc source",
            Some(format!("See [[task:{}]]", target.readable_id)),
        )
        .await;

    let grouped = world.project("grouped", "GRP", "private", false).await;
    let ref_group = world.task(&grouped, "Group reference source", None).await;
    let wiki_doc_group = world
        .document(
            &grouped,
            "Group wikilink doc source",
            Some(format!("See [[task:{}]]", target.readable_id)),
        )
        .await;

    let foldered = world.project("foldered", "FLD", "private", true).await;
    let ref_folder = world.task(&foldered, "Folder reference source", None).await;
    let wiki_doc_folder = world
        .document(
            &foldered,
            "Folder wikilink doc source",
            Some(format!("See [[task:{}]]", target.readable_id)),
        )
        .await;

    let hidden = world.project("hidden", "HID", "private", false).await;
    let ref_hidden = world.task(&hidden, "Hidden reference source", None).await;
    let wiki_task_hidden = world
        .task(
            &hidden,
            "Hidden wikilink task source",
            Some(format!("See [[task:{}|target]]", target.readable_id)),
        )
        .await;
    let wiki_doc_hidden = world
        .document(
            &hidden,
            "Hidden wikilink doc source",
            Some(format!("See [[task:{}]]", target.readable_id)),
        )
        .await;

    for (source, kind) in [
        (&ref_open, "relates"),
        (&ref_group, "blocks"),
        (&ref_folder, "relates"),
        (&ref_hidden, "blocks"),
    ] {
        world
            .owner
            .acta()
            .create_reference(
                &world.ws,
                &source.readable_id,
                CreateReferenceRequest {
                    kind: kind.to_string(),
                    target_task_readable_id: Some(target.readable_id.clone()),
                    target_document_id: None,
                },
            )
            .await
            .expect("create task reference");
    }

    let (plain_token, _) = world.member_token("backlink-plain").await;
    let (group_token, group_user) = world.member_token("backlink-group").await;
    let (folder_token, folder_user) = world.member_token("backlink-folder").await;
    world.grant_group(group_user, "project", grouped.id).await;
    let folder_id = foldered.folder_id.expect("foldered project has a folder");
    world.grant_user(folder_user, "folder", folder_id).await;

    let owner_token = world.owner.token().expect("owner token").to_string();
    let (owner_key_token, owner_key_id) = world.key(&world.owner, "owner-key", true).await;
    let (limited_key_token, limited_key_id) = world.key(&world.owner, "owner-limited", false).await;
    world.grant_key(limited_key_id, "project", open.id).await;
    let (global_key_token, global_key_id) = world.key(&world.owner, "owner-global", true).await;
    world.make_global(global_key_id).await;
    let plain_client = world.client(&plain_token);
    let (plain_key_token, _) = world.key(&plain_client, "plain-key", true).await;
    let group_client = world.client(&group_token);
    let (group_key_token, _) = world.key(&group_client, "group-key", true).await;
    assert_ne!(owner_key_token, limited_key_token);
    assert_ne!(owner_key_token, global_key_token);
    assert_ne!(plain_key_token, group_key_token);
    assert_ne!(owner_key_id, global_key_id);

    let callers = vec![
        Caller {
            name: "owner",
            token: owner_token,
        },
        Caller {
            name: "plain member",
            token: plain_token,
        },
        Caller {
            name: "group member",
            token: group_token,
        },
        Caller {
            name: "folder member",
            token: folder_token,
        },
        Caller {
            name: "owner key",
            token: owner_key_token,
        },
        Caller {
            name: "owner limited key",
            token: limited_key_token,
        },
        Caller {
            name: "owner global key",
            token: global_key_token,
        },
        Caller {
            name: "plain member key",
            token: plain_key_token,
        },
        Caller {
            name: "group member key",
            token: group_key_token,
        },
    ];

    let sources = vec![
        Source::Task {
            id: ref_open.id,
            readable_id: ref_open.readable_id.clone(),
        },
        Source::Task {
            id: wiki_task_open.id,
            readable_id: wiki_task_open.readable_id.clone(),
        },
        Source::Document {
            id: wiki_doc_open.id,
            slug: wiki_doc_open.slug.clone(),
        },
        Source::Task {
            id: ref_group.id,
            readable_id: ref_group.readable_id.clone(),
        },
        Source::Document {
            id: wiki_doc_group.id,
            slug: wiki_doc_group.slug.clone(),
        },
        Source::Task {
            id: ref_folder.id,
            readable_id: ref_folder.readable_id.clone(),
        },
        Source::Document {
            id: wiki_doc_folder.id,
            slug: wiki_doc_folder.slug.clone(),
        },
        Source::Task {
            id: ref_hidden.id,
            readable_id: ref_hidden.readable_id.clone(),
        },
        Source::Task {
            id: wiki_task_hidden.id,
            readable_id: wiki_task_hidden.readable_id.clone(),
        },
        Source::Document {
            id: wiki_doc_hidden.id,
            slug: wiki_doc_hidden.slug.clone(),
        },
    ];

    let owner_page = world
        .client(&callers[0].token)
        .acta()
        .list_task_backlinks(&world.ws, &target.readable_id)
        .await
        .expect("owner task backlinks");
    let owner_identities: Vec<String> = owner_page.items.iter().map(task_identity).collect();
    let seeded: HashSet<String> = sources.iter().map(Source::identity).collect();
    assert_eq!(
        owner_identities.iter().cloned().collect::<HashSet<_>>(),
        seeded,
        "owner sees every seeded source"
    );

    for caller in &callers {
        let open = open_identities(&world, &caller.token, &sources).await;
        let expected: Vec<String> = owner_identities
            .iter()
            .filter(|identity| open.contains(*identity))
            .cloned()
            .collect();
        let actual: Vec<String> = world
            .client(&caller.token)
            .acta()
            .list_task_backlinks(&world.ws, &target.readable_id)
            .await
            .expect("list task backlinks")
            .items
            .iter()
            .map(task_identity)
            .collect();
        assert_eq!(actual, expected, "{} task backlinks", caller.name);
    }

    let owner_typed: Vec<String> = owner_page
        .items
        .iter()
        .filter(|item| {
            item.comment_source.is_none()
                && item.document_source.is_none()
                && item.kind != "wikilink"
        })
        .map(task_identity)
        .collect();
    for caller in &callers {
        let open = open_identities(&world, &caller.token, &sources).await;
        let expected_typed: Vec<String> = owner_typed
            .iter()
            .filter(|identity| open.contains(*identity))
            .cloned()
            .collect();
        let mut cursor = None;
        let mut paged = Vec::new();
        loop {
            let page = world
                .task_backlinks_page(&caller.token, &target.readable_id, cursor.as_deref(), 1)
                .await;
            let typed: Vec<String> = page
                .items
                .iter()
                .filter(|item| {
                    item.comment_source.is_none()
                        && item.document_source.is_none()
                        && item.kind != "wikilink"
                })
                .map(task_identity)
                .collect();
            if page.has_more {
                assert_eq!(
                    typed.len(),
                    1,
                    "{} pages fill exact typed ref slots",
                    caller.name
                );
            }
            paged.extend(typed);
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        assert_eq!(
            paged, expected_typed,
            "{} paged typed backlinks",
            caller.name
        );
    }

    world.db.teardown().await;
}

#[tokio::test]
async fn document_backlinks_return_only_sources_the_caller_can_open() {
    let world = World::create().await;

    let open = world.project("open", "OPN", "workspace", false).await;
    let target = world
        .document(&open, "Document backlink target", None)
        .await;
    let open_source = world
        .document(
            &open,
            "Open document source",
            Some(format!("See [[note:{}]]", target.slug)),
        )
        .await;

    let grouped = world.project("grouped", "GRP", "private", false).await;
    let group_source = world
        .document(
            &grouped,
            "Group document source",
            Some(format!("See [[note:{}]]", target.slug)),
        )
        .await;

    let foldered = world.project("foldered", "FLD", "private", true).await;
    let folder_source = world
        .document(
            &foldered,
            "Folder document source",
            Some(format!("See [[note:{}]]", target.slug)),
        )
        .await;

    let hidden = world.project("hidden", "HID", "private", false).await;
    let hidden_source = world
        .document(
            &hidden,
            "Hidden document source",
            Some(format!("See [[note:{}]]", target.slug)),
        )
        .await;

    let (plain_token, _) = world.member_token("doc-backlink-plain").await;
    let (group_token, group_user) = world.member_token("doc-backlink-group").await;
    let (folder_token, folder_user) = world.member_token("doc-backlink-folder").await;
    world.grant_group(group_user, "project", grouped.id).await;
    let folder_id = foldered.folder_id.expect("foldered project has a folder");
    world.grant_user(folder_user, "folder", folder_id).await;

    let owner_token = world.owner.token().expect("owner token").to_string();
    let (owner_key_token, _) = world.key(&world.owner, "doc-owner-key", true).await;
    let (limited_key_token, limited_key_id) = world.key(&world.owner, "doc-limited", false).await;
    world.grant_key(limited_key_id, "project", open.id).await;
    let (global_key_token, global_key_id) = world.key(&world.owner, "doc-global", true).await;
    world.make_global(global_key_id).await;
    let plain_client = world.client(&plain_token);
    let (plain_key_token, _) = world.key(&plain_client, "doc-plain-key", true).await;
    let group_client = world.client(&group_token);
    let (group_key_token, _) = world.key(&group_client, "doc-group-key", true).await;
    assert_ne!(owner_key_token, global_key_token);
    assert_ne!(plain_key_token, group_key_token);

    let callers = vec![
        Caller {
            name: "owner",
            token: owner_token,
        },
        Caller {
            name: "plain member",
            token: plain_token,
        },
        Caller {
            name: "group member",
            token: group_token,
        },
        Caller {
            name: "folder member",
            token: folder_token,
        },
        Caller {
            name: "owner key",
            token: owner_key_token,
        },
        Caller {
            name: "owner limited key",
            token: limited_key_token,
        },
        Caller {
            name: "owner global key",
            token: global_key_token,
        },
        Caller {
            name: "plain member key",
            token: plain_key_token,
        },
        Caller {
            name: "group member key",
            token: group_key_token,
        },
    ];

    let sources = vec![
        Source::Document {
            id: open_source.id,
            slug: open_source.slug.clone(),
        },
        Source::Document {
            id: group_source.id,
            slug: group_source.slug.clone(),
        },
        Source::Document {
            id: folder_source.id,
            slug: folder_source.slug.clone(),
        },
        Source::Document {
            id: hidden_source.id,
            slug: hidden_source.slug.clone(),
        },
    ];

    let owner_page = world
        .client(&callers[0].token)
        .acta()
        .list_backlinks(&world.ws, &target.slug, None, None)
        .await
        .expect("owner document backlinks");
    let owner_identities: Vec<String> = owner_page.items.iter().map(document_identity).collect();
    let seeded: HashSet<String> = sources.iter().map(Source::identity).collect();
    assert_eq!(
        owner_identities.iter().cloned().collect::<HashSet<_>>(),
        seeded,
        "owner sees every seeded source"
    );

    for caller in &callers {
        let open = open_identities(&world, &caller.token, &sources).await;
        let expected: Vec<String> = owner_identities
            .iter()
            .filter(|identity| open.contains(*identity))
            .cloned()
            .collect();
        let actual: Vec<String> = world
            .client(&caller.token)
            .acta()
            .list_backlinks(&world.ws, &target.slug, None, None)
            .await
            .expect("list document backlinks")
            .items
            .iter()
            .map(document_identity)
            .collect();
        assert_eq!(actual, expected, "{} document backlinks", caller.name);

        let mut cursor = None;
        let mut paged = Vec::new();
        loop {
            let page = world
                .client(&caller.token)
                .acta()
                .list_backlinks(&world.ws, &target.slug, cursor.as_deref(), Some(1))
                .await
                .expect("list document backlinks page");
            if page.has_more {
                assert_eq!(
                    page.items.len(),
                    1,
                    "{} pages fill exact slots",
                    caller.name
                );
            }
            paged.extend(page.items.iter().map(document_identity));
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        assert_eq!(paged, expected, "{} paged document backlinks", caller.name);
    }

    world.db.teardown().await;
}

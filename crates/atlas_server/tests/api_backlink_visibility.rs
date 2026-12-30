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
        CreateBoardRequest, CreateColumnRequest, CreateCommentRequest, CreateReferenceRequest,
        CreateTaskRequest, TaskBacklinkDto,
    },
    documents::{CommentBacklinkParentDto, CreateDocumentRequest},
};
use atlas_api::pagination::Page;
use atlas_client::{AtlasClient, ClientError};
use atlas_server::authz::policy::NewPermissionGrant;
use atlas_server::persistence::repos::{NewUser, UserRepo};
use sea_orm::ConnectionTrait;
use serde_json::Value;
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
        self.grant_user_role(user_id, kind, resource_id, "viewer")
            .await;
    }

    async fn grant_user_role(&self, user_id: Uuid, kind: &str, resource_id: Uuid, role: &str) {
        let resource_ref: atlas_core::ids::ResourceRef = format!("acta::{kind}::{resource_id}")
            .parse()
            .expect("valid resource ref");
        let role = match role {
            "viewer" => atlas_server::authz::ResourceRole::Viewer,
            "editor" => atlas_server::authz::ResourceRole::Editor,
            "admin" => atlas_server::authz::ResourceRole::Admin,
            other => panic!("unknown role {other}"),
        };
        support::seed_permission_grant(
            &self.db,
            NewPermissionGrant {
                workspace_id: atlas_custos::WorkspaceScope(self.workspace_id),
                user_id: Some(atlas_core::principal::UserId(user_id)),
                api_key_id: None,
                group_id: None,
                resource_ref,
                role,
                created_by_user_id: Some(atlas_core::principal::UserId(self.owner_id)),
                created_by_api_key_id: None,
            },
        )
        .await;
    }

    async fn grant_group(&self, member_id: Uuid, kind: &str, resource_id: Uuid) {
        self.grant_group_role(member_id, kind, resource_id, "viewer")
            .await;
    }

    async fn grant_group_role(&self, member_id: Uuid, kind: &str, resource_id: Uuid, role: &str) {
        let group_id = Uuid::now_v7();
        self.exec(&format!(
            "INSERT INTO custos.groups (id, workspace_id, name, created_by, created_at, updated_at) \
             VALUES ('{group_id}', '{}', 'backlink-group-{group_id}', '{}', now(), now()); \
             INSERT INTO custos.group_members (group_id, user_id, created_at) \
             VALUES ('{group_id}', '{member_id}', now())",
            self.workspace_id,
            self.owner_id,
        ))
        .await;
        let resource_ref: atlas_core::ids::ResourceRef = format!("acta::{kind}::{resource_id}")
            .parse()
            .expect("valid resource ref");
        let role = match role {
            "viewer" => atlas_server::authz::ResourceRole::Viewer,
            "editor" => atlas_server::authz::ResourceRole::Editor,
            "admin" => atlas_server::authz::ResourceRole::Admin,
            other => panic!("unknown role {other}"),
        };
        support::seed_permission_grant(
            &self.db,
            NewPermissionGrant {
                workspace_id: atlas_custos::WorkspaceScope(self.workspace_id),
                user_id: None,
                api_key_id: None,
                group_id: Some(atlas_core::principal::GroupId(group_id)),
                resource_ref,
                role,
                created_by_user_id: Some(atlas_core::principal::UserId(self.owner_id)),
                created_by_api_key_id: None,
            },
        )
        .await;
    }

    async fn insert_comment_link(&self, comment_id: Uuid, column: &str, target_id: Uuid) {
        self.exec(&format!(
            "INSERT INTO acta.comment_links (id, workspace_id, comment_id, {column}, created_at) \
             VALUES ('{}', '{}', '{comment_id}', '{target_id}', now())",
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
        let resource_ref: atlas_core::ids::ResourceRef = format!("acta::{kind}::{resource_id}")
            .parse()
            .expect("valid resource ref");
        support::seed_permission_grant(
            &self.db,
            NewPermissionGrant {
                workspace_id: atlas_custos::WorkspaceScope(self.workspace_id),
                user_id: None,
                api_key_id: Some(atlas_core::principal::ApiKeyId(key_id)),
                group_id: None,
                resource_ref,
                role: atlas_server::authz::ResourceRole::Viewer,
                created_by_user_id: Some(atlas_core::principal::UserId(self.owner_id)),
                created_by_api_key_id: None,
            },
        )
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

async fn task_backlink_matches_get(world: &World, token: &str, item: &TaskBacklinkDto) -> bool {
    if let Some(document) = &item.document_source {
        return match document.slug.as_deref() {
            Some(slug) => world.opens_document(token, slug).await,
            None => false,
        };
    }
    if let Some(comment) = &item.comment_source {
        return match &comment.parent {
            CommentBacklinkParentDto::Task { readable_id, .. } => {
                world.opens_task(token, readable_id).await
            }
            CommentBacklinkParentDto::Document { slug, .. } => match slug.as_deref() {
                Some(slug) => world.opens_document(token, slug).await,
                None => false,
            },
        };
    }
    world.opens_task(token, &item.source_readable_id).await
}

async fn document_backlink_matches_get(
    world: &World,
    token: &str,
    item: &atlas_api::dtos::documents::BacklinkDto,
) -> bool {
    if let Some(comment) = &item.comment_source {
        return match &comment.parent {
            CommentBacklinkParentDto::Task { readable_id, .. } => {
                world.opens_task(token, readable_id).await
            }
            CommentBacklinkParentDto::Document { slug, .. } => match slug.as_deref() {
                Some(slug) => world.opens_document(token, slug).await,
                None => false,
            },
        };
    }
    match item.source_slug.as_deref() {
        Some(slug) => world.opens_document(token, slug).await,
        None => false,
    }
}

async fn full_feed_json(world: &World, token: &str, path: String) -> (u16, Value) {
    let response = reqwest::Client::new()
        .get(support::path::api_url(
            world.server.base_url(),
            "acta",
            &path,
        ))
        .bearer_auth(token)
        .send()
        .await
        .expect("request full comment feed");
    let status = response.status().as_u16();
    let value = response.json().await.unwrap_or(Value::Null);
    (status, value)
}

fn graph_node_identity(node: &atlas_api::dtos::boards_tasks::TaskGraphNodeDto) -> String {
    format!("{}:{}", node.kind, node.id)
}

async fn graph_node_matches_get(
    world: &World,
    token: &str,
    node: &atlas_api::dtos::boards_tasks::TaskGraphNodeDto,
) -> bool {
    match node.kind.as_str() {
        "task" => match node.readable_id.as_deref() {
            Some(readable_id) => world.opens_task(token, readable_id).await,
            None => false,
        },
        "document" => match node.document_slug.as_deref() {
            Some(slug) => world.opens_document(token, slug).await,
            None => false,
        },
        _ => false,
    }
}

async fn create_reference_to(
    world: &World,
    source: &TaskRef,
    kind: &str,
    target_task: Option<&TaskRef>,
    target_document_id: Option<Uuid>,
) {
    world
        .owner
        .acta()
        .create_reference(
            &world.ws,
            &source.readable_id,
            CreateReferenceRequest {
                kind: kind.to_string(),
                target_task_readable_id: target_task.map(|task| task.readable_id.clone()),
                target_document_id,
            },
        )
        .await
        .expect("create reference");
}

#[tokio::test]
async fn repeated_project_grants_match_get_across_every_batch_projection() {
    let mut world = World::create().await;

    let open = world.project("s7-open", "S7O", "workspace", false).await;
    let target_task = world.task(&open, "S7 backlink target task", None).await;
    let target_doc = world
        .document(&open, "S7 backlink target document", None)
        .await;

    let shared = world.project("s7-shared", "S7S", "private", false).await;
    let shared_task_source = world
        .task(
            &shared,
            "S7 shared task source",
            Some(format!(
                "See [[task:{}|target]] and [[note:{}]]",
                target_task.readable_id, target_doc.slug
            )),
        )
        .await;
    let shared_doc_source = world
        .document(
            &shared,
            "S7 shared doc source",
            Some(format!(
                "See [[task:{}]] and [[note:{}]]",
                target_task.readable_id, target_doc.slug
            )),
        )
        .await;
    let shared_ref_task = world.task(&shared, "S7 shared referenced task", None).await;
    let shared_ref_doc = world
        .document(&shared, "S7 shared referenced document", None)
        .await;

    let hidden = world.project("s7-hidden", "S7H", "private", false).await;
    let hidden_task_source = world
        .task(
            &hidden,
            "S7 hidden task source",
            Some(format!(
                "See [[task:{}|target]] and [[note:{}]]",
                target_task.readable_id, target_doc.slug
            )),
        )
        .await;
    let hidden_doc_source = world
        .document(
            &hidden,
            "S7 hidden doc source",
            Some(format!(
                "See [[task:{}]] and [[note:{}]]",
                target_task.readable_id, target_doc.slug
            )),
        )
        .await;
    let hidden_ref_task = world.task(&hidden, "S7 hidden referenced task", None).await;
    let hidden_ref_doc = world
        .document(&hidden, "S7 hidden referenced document", None)
        .await;

    create_reference_to(
        &world,
        &shared_task_source,
        "relates",
        Some(&target_task),
        None,
    )
    .await;
    create_reference_to(
        &world,
        &hidden_task_source,
        "relates",
        Some(&target_task),
        None,
    )
    .await;
    create_reference_to(
        &world,
        &target_task,
        "relates",
        Some(&shared_ref_task),
        None,
    )
    .await;
    create_reference_to(
        &world,
        &target_task,
        "relates",
        Some(&hidden_ref_task),
        None,
    )
    .await;
    create_reference_to(&world, &target_task, "spec", None, Some(shared_ref_doc.id)).await;
    create_reference_to(&world, &target_task, "spec", None, Some(hidden_ref_doc.id)).await;

    let shared_comment = world
        .owner
        .acta()
        .add_document_comment(
            &world.ws,
            &shared_doc_source.slug,
            CreateCommentRequest {
                body: "S7 shared comment".into(),
                draft_id: None,
            },
        )
        .await
        .expect("add shared source comment");
    world
        .insert_comment_link(shared_comment.id, "target_task_id", target_task.id)
        .await;

    let hidden_comment = world
        .owner
        .acta()
        .add_document_comment(
            &world.ws,
            &hidden_doc_source.slug,
            CreateCommentRequest {
                body: "S7 hidden comment".into(),
                draft_id: None,
            },
        )
        .await
        .expect("add hidden source comment");
    world
        .insert_comment_link(hidden_comment.id, "target_task_id", target_task.id)
        .await;

    let target_task_comment = world
        .owner
        .acta()
        .add_comment(
            &world.ws,
            &target_task.readable_id,
            CreateCommentRequest {
                body: "S7 task feed comment".into(),
                draft_id: None,
            },
        )
        .await
        .expect("add target task comment");
    for (column, target_id) in [
        ("target_task_id", shared_ref_task.id),
        ("target_document_id", shared_ref_doc.id),
        ("target_task_id", hidden_ref_task.id),
        ("target_document_id", hidden_ref_doc.id),
    ] {
        world
            .insert_comment_link(target_task_comment.id, column, target_id)
            .await;
    }

    let target_doc_comment = world
        .owner
        .acta()
        .add_document_comment(
            &world.ws,
            &target_doc.slug,
            CreateCommentRequest {
                body: "S7 document feed comment".into(),
                draft_id: None,
            },
        )
        .await
        .expect("add target document comment");
    for (column, target_id) in [
        ("target_task_id", shared_ref_task.id),
        ("target_document_id", shared_ref_doc.id),
        ("target_task_id", hidden_ref_task.id),
        ("target_document_id", hidden_ref_doc.id),
    ] {
        world
            .insert_comment_link(target_doc_comment.id, column, target_id)
            .await;
    }

    let mut callers = vec![Caller {
        name: "owner",
        token: world.owner.token().expect("owner token").to_string(),
    }];

    let (equal_token, equal_user) = world.member_token("s7-direct-group-equal").await;
    world
        .grant_user_role(equal_user, "project", shared.id, "viewer")
        .await;
    world
        .grant_group_role(equal_user, "project", shared.id, "viewer")
        .await;
    callers.push(Caller {
        name: "direct plus group with equal roles",
        token: equal_token.clone(),
    });

    let (direct_high_token, direct_high_user) = world.member_token("s7-direct-high").await;
    world
        .grant_user_role(direct_high_user, "project", shared.id, "editor")
        .await;
    world
        .grant_group_role(direct_high_user, "project", shared.id, "viewer")
        .await;
    callers.push(Caller {
        name: "direct editor plus group viewer",
        token: direct_high_token,
    });

    let (group_high_token, group_high_user) = world.member_token("s7-group-high").await;
    world
        .grant_user_role(group_high_user, "project", shared.id, "viewer")
        .await;
    world
        .grant_group_role(group_high_user, "project", shared.id, "editor")
        .await;
    callers.push(Caller {
        name: "direct viewer plus group editor",
        token: group_high_token,
    });

    let (two_groups_token, two_groups_user) = world.member_token("s7-two-groups").await;
    world
        .grant_group_role(two_groups_user, "project", shared.id, "viewer")
        .await;
    world
        .grant_group_role(two_groups_user, "project", shared.id, "editor")
        .await;
    callers.push(Caller {
        name: "two groups",
        token: two_groups_token,
    });

    let equal_client = world.client(&equal_token);
    let (global_key_token, global_key_id) = world.key(&equal_client, "s7-global-key", true).await;
    world.make_global(global_key_id).await;
    callers.push(Caller {
        name: "global key of repeated-grant creator",
        token: global_key_token,
    });
    let (scoped_key_token, scoped_key_id) = world.key(&equal_client, "s7-scoped-key", false).await;
    world.grant_key(scoped_key_id, "project", open.id).await;
    world.grant_key(scoped_key_id, "project", shared.id).await;
    callers.push(Caller {
        name: "scoped key of repeated-grant creator",
        token: scoped_key_token,
    });

    let owner_token = callers.first().expect("owner caller").token.clone();
    let owner_task_backlinks = world
        .client(&owner_token)
        .acta()
        .list_task_backlinks(&world.ws, &target_task.readable_id)
        .await
        .expect("owner task backlinks");
    let owner_doc_backlinks = world
        .client(&owner_token)
        .acta()
        .list_backlinks(&world.ws, &target_doc.slug, None, None)
        .await
        .expect("owner document backlinks");
    let owner_references = world
        .client(&owner_token)
        .acta()
        .list_references(&world.ws, &target_task.readable_id)
        .await
        .expect("owner references");
    let owner_graph = world
        .client(&owner_token)
        .acta()
        .get_task_graph(&world.ws, &target_task.readable_id, Some(1))
        .await
        .expect("owner graph");
    assert!(
        owner_graph
            .nodes
            .iter()
            .any(|node| node.id == shared_ref_task.id)
    );
    assert!(
        owner_graph
            .nodes
            .iter()
            .any(|node| node.id == shared_ref_doc.id)
    );

    let (owner_task_feed_status, owner_task_feed) = full_feed_json(
        &world,
        &owner_token,
        format!(
            "/workspaces/{}/tasks/{}/comments?feed=full",
            world.ws, target_task.readable_id
        ),
    )
    .await;
    assert_eq!(owner_task_feed_status, 200);
    let (owner_doc_feed_status, owner_doc_feed) = full_feed_json(
        &world,
        &owner_token,
        format!(
            "/workspaces/{}/documents/{}/comments?feed=full",
            world.ws, target_doc.slug
        ),
    )
    .await;
    assert_eq!(owner_doc_feed_status, 200);

    for caller in &callers {
        assert!(
            world
                .opens_task(&caller.token, &shared_task_source.readable_id)
                .await,
            "{} must open the shared project resource through combined grants",
            caller.name
        );
        if caller.name != "owner" {
            assert!(
                !world
                    .opens_task(&caller.token, &hidden_task_source.readable_id)
                    .await,
                "{} must not open the hidden source",
                caller.name
            );
        }

        let expected_task_backlinks: Vec<String> = {
            let mut expected = Vec::new();
            for item in &owner_task_backlinks.items {
                if task_backlink_matches_get(&world, &caller.token, item).await {
                    expected.push(task_identity(item));
                }
            }
            expected
        };
        let actual_task_backlinks = world
            .client(&caller.token)
            .acta()
            .list_task_backlinks(&world.ws, &target_task.readable_id)
            .await
            .expect("task backlinks must not fail for combined grants");
        assert_eq!(
            actual_task_backlinks
                .items
                .iter()
                .map(task_identity)
                .collect::<Vec<_>>(),
            expected_task_backlinks,
            "{} task backlinks must equal GET-visible sources",
            caller.name
        );

        let expected_doc_backlinks: Vec<String> = {
            let mut expected = Vec::new();
            for item in &owner_doc_backlinks.items {
                if document_backlink_matches_get(&world, &caller.token, item).await {
                    expected.push(document_identity(item));
                }
            }
            expected
        };
        let actual_doc_backlinks = world
            .client(&caller.token)
            .acta()
            .list_backlinks(&world.ws, &target_doc.slug, None, None)
            .await
            .expect("document backlinks must not fail for combined grants");
        assert_eq!(
            actual_doc_backlinks
                .items
                .iter()
                .map(document_identity)
                .collect::<Vec<_>>(),
            expected_doc_backlinks,
            "{} document backlinks must equal GET-visible sources",
            caller.name
        );

        let references = world
            .client(&caller.token)
            .acta()
            .list_references(&world.ws, &target_task.readable_id)
            .await
            .expect("references must not fail for combined grants");
        assert_eq!(references.len(), owner_references.len());
        for reference in &references {
            if let Some(task_id) = reference.target_task_id {
                let readable_id = if task_id == shared_ref_task.id {
                    &shared_ref_task.readable_id
                } else {
                    &hidden_ref_task.readable_id
                };
                let expected_open = world.opens_task(&caller.token, readable_id).await;
                assert_eq!(
                    reference.target_resolved, expected_open,
                    "{} reference task resolution must match GET",
                    caller.name
                );
            }
            if let Some(document_id) = reference.target_document_id {
                let slug = if document_id == shared_ref_doc.id {
                    &shared_ref_doc.slug
                } else {
                    &hidden_ref_doc.slug
                };
                let expected_open = world.opens_document(&caller.token, slug).await;
                assert_eq!(
                    reference.target_resolved, expected_open,
                    "{} reference document resolution must match GET",
                    caller.name
                );
            }
        }

        let expected_graph_nodes: Vec<String> = {
            let mut expected = Vec::new();
            for node in &owner_graph.nodes {
                if graph_node_matches_get(&world, &caller.token, node).await {
                    expected.push(graph_node_identity(node));
                }
            }
            expected
        };
        let caller_graph = world
            .client(&caller.token)
            .acta()
            .get_task_graph(&world.ws, &target_task.readable_id, Some(1))
            .await
            .expect("graph must not fail for combined grants");
        assert_eq!(
            caller_graph
                .nodes
                .iter()
                .map(graph_node_identity)
                .collect::<Vec<_>>(),
            expected_graph_nodes,
            "{} graph nodes must equal GET-visible nodes",
            caller.name
        );

        for (label, owner_feed, path) in [
            (
                "task",
                &owner_task_feed,
                format!(
                    "/workspaces/{}/tasks/{}/comments?feed=full",
                    world.ws, target_task.readable_id
                ),
            ),
            (
                "document",
                &owner_doc_feed,
                format!(
                    "/workspaces/{}/documents/{}/comments?feed=full",
                    world.ws, target_doc.slug
                ),
            ),
        ] {
            let (status, feed) = full_feed_json(&world, &caller.token, path).await;
            assert_eq!(
                status, 200,
                "{} {label} comment projection must not fail for combined grants",
                caller.name
            );
            let owner_links = owner_feed["items"][0]["links"]
                .as_array()
                .expect("owner feed links");
            let links = feed["items"][0]["links"].as_array().expect("feed links");
            assert_eq!(links.len(), owner_links.len());
            for (owner_link, link) in owner_links.iter().zip(links) {
                let target_type = owner_link["target"]["type"]
                    .as_str()
                    .expect("owner target type");
                let target_id = owner_link["target"]["id"]
                    .as_str()
                    .expect("owner target id");
                let opened = match target_type {
                    "task" => {
                        let readable_id = if target_id == shared_ref_task.id.to_string() {
                            &shared_ref_task.readable_id
                        } else {
                            &hidden_ref_task.readable_id
                        };
                        world.opens_task(&caller.token, readable_id).await
                    }
                    "document" => {
                        let slug = if target_id == shared_ref_doc.id.to_string() {
                            &shared_ref_doc.slug
                        } else {
                            &hidden_ref_doc.slug
                        };
                        world.opens_document(&caller.token, slug).await
                    }
                    other => panic!("unexpected comment link type {other}"),
                };
                let expected_status = if opened { "available" } else { "unavailable" };
                assert_eq!(
                    link["target"]["status"].as_str(),
                    Some(expected_status),
                    "{} {label} comment link {target_type}:{target_id} must match GET",
                    caller.name
                );
                if opened {
                    assert_eq!(link["target"]["type"].as_str(), Some(target_type));
                    assert_eq!(link["target"]["id"].as_str(), Some(target_id));
                }
            }
        }
    }

    world.db.teardown().await;
}

async fn single_uuid(world: &World, sql: &str) -> Uuid {
    let row = world
        .db
        .conn()
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            sql.to_string(),
        ))
        .await
        .expect("query link id")
        .expect("link row");
    row.try_get("", "id").expect("link id")
}

#[tokio::test]
async fn cursor_on_a_hidden_source_resumes_after_it() {
    let mut world = World::create().await;
    let open = world
        .project("cursor-open", "CRO", "workspace", false)
        .await;
    let target_task = world.task(&open, "Cursor target task", None).await;
    let target_doc = world.document(&open, "Cursor target document", None).await;

    let before_task = world.task(&open, "Cursor visible before", None).await;
    let after_task = world.task(&open, "Cursor visible after", None).await;
    let hidden = world
        .project("cursor-hidden", "CRH", "private", false)
        .await;
    let hidden_task = world.task(&hidden, "Cursor hidden task", None).await;

    let before_doc = world
        .document(
            &open,
            "Cursor doc before",
            Some(format!("See [[note:{}]]", target_doc.slug)),
        )
        .await;
    let hidden_doc_source = world
        .document(
            &hidden,
            "Cursor hidden doc source",
            Some(format!("See [[note:{}]]", target_doc.slug)),
        )
        .await;
    let after_doc = world
        .document(
            &open,
            "Cursor doc after",
            Some(format!("See [[note:{}]]", target_doc.slug)),
        )
        .await;

    for source in [&before_task, &hidden_task, &after_task] {
        create_reference_to(&world, source, "relates", Some(&target_task), None).await;
    }

    let (plain_token, _) = world.member_token("cursor-plain").await;
    let owner_token = world.owner.token().expect("owner token").to_string();

    let hidden_ref_id = single_uuid(
        &world,
        &format!(
            "SELECT id FROM acta.task_references WHERE source_task_id = '{}' AND target_task_id = '{}'",
            hidden_task.id, target_task.id
        ),
    )
    .await;
    let owner_task_page = world
        .client(&owner_token)
        .acta()
        .list_task_backlinks(&world.ws, &target_task.readable_id)
        .await
        .expect("owner task backlinks");
    let owner_typed: Vec<&TaskBacklinkDto> = owner_task_page
        .items
        .iter()
        .filter(|item| {
            item.kind != "wikilink"
                && item.comment_source.is_none()
                && item.document_source.is_none()
        })
        .collect();
    let hidden_position = owner_typed
        .iter()
        .position(|item| item.source_task_id == hidden_task.id)
        .expect("hidden task backlink exists");
    assert!(hidden_position > 0 && hidden_position + 1 < owner_typed.len());
    let expected_after_hidden: Vec<String> = owner_typed[(hidden_position + 1)..]
        .iter()
        .map(|item| task_identity(item))
        .collect();
    let cursor = atlas_api::pagination::Cursor(hidden_ref_id).encode();
    let task_page = world
        .task_backlinks_page(&plain_token, &target_task.readable_id, Some(&cursor), 50)
        .await;
    let actual_task_typed: Vec<String> = task_page
        .items
        .iter()
        .filter(|item| {
            item.kind != "wikilink"
                && item.comment_source.is_none()
                && item.document_source.is_none()
        })
        .map(task_identity)
        .collect();
    assert_eq!(
        actual_task_typed, expected_after_hidden,
        "a cursor on a hidden task reference must resume after it, not restart"
    );

    let hidden_link_id = single_uuid(
        &world,
        &format!(
            "SELECT id FROM acta.document_links WHERE source_document_id = '{}' AND target_document_id = '{}'",
            hidden_doc_source.id, target_doc.id
        ),
    )
    .await;
    let owner_doc_page = world
        .client(&owner_token)
        .acta()
        .list_backlinks(&world.ws, &target_doc.slug, None, Some(50))
        .await
        .expect("owner document backlinks");
    let hidden_doc_position = owner_doc_page
        .items
        .iter()
        .position(|item| item.source_document_id == hidden_doc_source.id)
        .expect("hidden document backlink exists");
    assert!(hidden_doc_position > 0 && hidden_doc_position + 1 < owner_doc_page.items.len());
    let expected_doc_after_hidden: Vec<String> = owner_doc_page.items[(hidden_doc_position + 1)..]
        .iter()
        .map(document_identity)
        .collect();
    let doc_cursor = atlas_api::pagination::Cursor(hidden_link_id).encode();
    let doc_page = world
        .client(&plain_token)
        .acta()
        .list_backlinks(&world.ws, &target_doc.slug, Some(&doc_cursor), Some(50))
        .await
        .expect("plain document backlinks after hidden cursor");
    assert_eq!(
        doc_page
            .items
            .iter()
            .map(document_identity)
            .collect::<Vec<_>>(),
        expected_doc_after_hidden,
        "a cursor on a hidden document link must resume after it, not restart"
    );
    assert!(
        owner_doc_page
            .items
            .iter()
            .any(|item| item.source_document_id == before_doc.id)
    );
    assert!(
        owner_doc_page
            .items
            .iter()
            .any(|item| item.source_document_id == after_doc.id)
    );

    world.db.teardown().await;
}

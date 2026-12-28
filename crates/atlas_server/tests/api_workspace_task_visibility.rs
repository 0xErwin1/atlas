#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

//! The workspace task list serves exactly the top-level tasks its caller can
//! `GET`, whatever gives the access, on every page.

mod support;

use std::collections::BTreeSet;

use atlas_acta::actor::{Actor, UserAttributionId, WorkspaceCtx};
use atlas_acta::entities::identity::MemberRole;
use atlas_acta_postgres::repos::identity::MembershipRepo;
use atlas_api::dtos::boards_tasks::WorkspaceTaskQueryParams;
use atlas_api::dtos::{ApiKeyScope, CreatePersonalApiKeyRequest, LoginRequest};
use atlas_client::{AtlasClient, ClientError};
use atlas_server::persistence::repos::{NewUser, UserRepo};
use sea_orm::ConnectionTrait;
use support::{TestDb, TestServer};
use uuid::Uuid;

const PASSWORD: &str = "TestPassword1!";

struct Project {
    id: Uuid,
    root_folder: Uuid,
    /// The board outside any folder, then the board filed in a subfolder of
    /// `root_folder`.
    boards: [Uuid; 2],
}

struct World {
    db: TestDb,
    server: TestServer,
    ws: String,
    workspace: Uuid,
    owner: AtlasClient,
    owner_id: Uuid,
    /// Readable ids of the top-level tasks, per board.
    tasks: Vec<(Uuid, Vec<String>)>,
    next_task: usize,
}

struct Caller {
    name: &'static str,
    /// `None` for the workspace owner, whose client the world holds.
    client: Option<AtlasClient>,
    /// The boards whose tasks the caller is expected to see.
    boards: Vec<Uuid>,
}

impl World {
    async fn create() -> Self {
        let db = TestDb::create().await.expect("TestDb::create");
        let server = TestServer::spawn(&db).await;
        let (owner, ws, owner_user) =
            support::login_user_with_workspace(&server, &db, "owner").await;

        Self {
            db,
            server,
            ws: ws.slug.clone(),
            workspace: ws.id.0,
            owner,
            owner_id: owner_user.id.0,
            tasks: Vec::new(),
            next_task: 0,
        }
    }

    async fn exec(&self, sql: String) {
        self.db
            .conn()
            .execute_unprepared(&sql)
            .await
            .unwrap_or_else(|error| panic!("seed statement failed: {error}\n{sql}"));
    }

    async fn project(&mut self, slug: &str, prefix: &str, visibility: &str) -> Project {
        let (workspace, owner) = (self.workspace, self.owner_id);
        let id = Uuid::now_v7();
        let (root_folder, subfolder) = (Uuid::now_v7(), Uuid::now_v7());
        let boards = [Uuid::now_v7(), Uuid::now_v7()];
        let columns = [Uuid::now_v7(), Uuid::now_v7()];
        let role = if visibility == "private" {
            "NULL"
        } else {
            "'viewer'"
        };

        self.exec(format!(
            "INSERT INTO acta.projects (id, workspace_id, name, slug, task_prefix, next_task_number, \
                 visibility, visibility_role, created_by_user_id, created_at, updated_at) \
             VALUES ('{id}', '{workspace}', '{slug}', '{slug}', '{prefix}', 100, '{visibility}', {role}, \
                 '{owner}', now(), now()); \
             INSERT INTO acta.folders (id, workspace_id, project_id, parent_folder_id, name, \
                 created_by_user_id, created_at, updated_at) \
             VALUES ('{root_folder}', '{workspace}', '{id}', NULL, 'Root', '{owner}', now(), now()), \
                    ('{subfolder}', '{workspace}', '{id}', '{root_folder}', 'Sub', '{owner}', now(), now()); \
             INSERT INTO acta.boards (id, workspace_id, project_id, folder_id, name, created_by_user_id, \
                 created_at, updated_at) \
             VALUES ('{b0}', '{workspace}', '{id}', NULL, 'Top', '{owner}', now(), now()), \
                    ('{b1}', '{workspace}', '{id}', '{subfolder}', 'Filed', '{owner}', now(), now()); \
             INSERT INTO acta.board_columns (id, workspace_id, board_id, name, position_key, \
                 created_by_user_id, created_at, updated_at) \
             VALUES ('{c0}', '{workspace}', '{b0}', 'Todo', 'a0', '{owner}', now(), now()), \
                    ('{c1}', '{workspace}', '{b1}', 'Todo', 'a0', '{owner}', now(), now())",
            b0 = boards[0],
            b1 = boards[1],
            c0 = columns[0],
            c1 = columns[1],
        ))
        .await;

        for (index, (board, column)) in boards.iter().zip(columns).enumerate() {
            let readable = self
                .seed_tasks(id, *board, column, &format!("{prefix}-{index}"))
                .await;
            self.tasks.push((*board, readable));
        }

        Project {
            id,
            root_folder,
            boards,
        }
    }

    /// Three top-level tasks, the first and last labelled `x`, and one
    /// sub-task of the first. Creation and update times grow together, so
    /// `created_at_desc` and the default order page alike.
    async fn seed_tasks(
        &mut self,
        project: Uuid,
        board: Uuid,
        column: Uuid,
        prefix: &str,
    ) -> Vec<String> {
        let (workspace, owner) = (self.workspace, self.owner_id);
        let mut top_level = Vec::new();
        let mut parent: Option<Uuid> = None;

        for n in 0..4 {
            self.next_task += 1;
            let task = Uuid::now_v7();
            let number = self.next_task;
            let age = 10_000 - number;
            let readable = format!("{prefix}{n}");
            let parent_value = match (n, parent) {
                (3, Some(parent)) => format!("'{parent}'"),
                _ => "NULL".to_string(),
            };
            let labels = if n == 1 { "{}" } else { "{x}" };
            let priority = ["low", "urgent", "high", "medium"][number % 4];

            self.exec(format!(
                "INSERT INTO acta.tasks (id, workspace_id, project_id, board_id, column_id, parent_task_id, \
                     readable_id, title, position_key, labels, priority, created_by_user_id, created_at, \
                     updated_at) \
                 VALUES ('{task}', '{workspace}', '{project}', '{board}', '{column}', {parent_value}, \
                     '{readable}', 'Task {number:03}', 'a{number:03}', '{labels}', '{priority}', '{owner}', \
                     now() - interval '{age} seconds', now() - interval '{age} seconds')"
            ))
            .await;

            parent.get_or_insert(task);
            if n < 3 {
                top_level.push(readable);
            }
        }

        top_level
    }

    async fn user(&self, username: &str, role: Option<MemberRole>) -> (AtlasClient, Uuid) {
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

        if let Some(role) = role {
            let ctx = WorkspaceCtx::new(
                atlas_acta::ids::WorkspaceId(self.workspace),
                Actor::User(UserAttributionId(user.id.0)),
            );
            self.db
                .membership_repo()
                .add(&ctx, user.id, role)
                .await
                .expect("add membership");
        }

        let mut client = AtlasClient::new(self.server.base_url().to_string());
        client
            .login(LoginRequest {
                username: username.to_string(),
                password: PASSWORD.to_string(),
                reason: None,
            })
            .await
            .expect("login");

        (client, user.id.0)
    }

    async fn key(&self, creator: &AtlasClient) -> (AtlasClient, Uuid) {
        let created = creator
            .custos()
            .create_personal_api_key(CreatePersonalApiKeyRequest {
                name: "agent".to_string(),
                r#type: None,
                expires_at: None,
                initial_grant: None,
                scopes: Some(vec![ApiKeyScope::TasksRead]),
            })
            .await
            .expect("create api key");

        (
            AtlasClient::new(self.server.base_url().to_string()).with_token(created.secret),
            created.id,
        )
    }

    async fn grant(&self, column: &str, subject: Uuid, kind: &str, resource: Uuid) {
        let (id, workspace) = (Uuid::now_v7(), self.workspace);
        self.exec(format!(
            "INSERT INTO custos.permission_grants (id, workspace_id, {column}, resource_ref, role, \
                 created_at, updated_at) \
             VALUES ('{id}', '{workspace}', '{subject}', 'acta::{kind}::{resource}', 'viewer', now(), now())"
        ))
        .await;
    }

    async fn group_grant(&self, member: Uuid, kind: &str, resource: Uuid) -> Uuid {
        let (group, workspace, owner) = (Uuid::now_v7(), self.workspace, self.owner_id);
        self.exec(format!(
            "INSERT INTO custos.groups (id, workspace_id, name, created_by, created_at, updated_at) \
             VALUES ('{group}', '{workspace}', '{group}', '{owner}', now(), now()); \
             INSERT INTO custos.group_members (group_id, user_id, created_at) \
             VALUES ('{group}', '{member}', now())"
        ))
        .await;
        self.grant("group_id", group, kind, resource).await;

        group
    }

    fn all_boards(&self) -> Vec<Uuid> {
        self.tasks.iter().map(|(board, _)| *board).collect()
    }

    fn tasks_of(&self, boards: &[Uuid]) -> BTreeSet<String> {
        self.tasks
            .iter()
            .filter(|(board, _)| boards.contains(board))
            .flat_map(|(_, tasks)| tasks.iter().cloned())
            .collect()
    }
}

/// Every page the list serves `client`, `limit` rows at a time, flattened.
async fn listed(
    client: &AtlasClient,
    ws: &str,
    params: &WorkspaceTaskQueryParams,
    limit: u32,
) -> Vec<String> {
    let mut ids = Vec::new();
    let mut params = params.clone();
    params.limit = Some(limit);

    loop {
        let page = client
            .acta()
            .list_workspace_tasks(ws, &params)
            .await
            .expect("list workspace tasks");
        assert!(page.items.len() <= limit as usize);
        assert_eq!(page.has_more, page.next_cursor.is_some());
        if page.has_more {
            assert_eq!(page.items.len(), limit as usize, "a short page has more");
        }
        ids.extend(page.items.into_iter().map(|task| task.readable_id));
        assert!(ids.len() <= 200, "paging does not terminate");

        match page.next_cursor {
            Some(cursor) => params.cursor = Some(cursor),
            None => return ids,
        }
    }
}

async fn openable(world: &World, client: &AtlasClient) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();

    for readable in world.tasks_of(&world.all_boards()) {
        match client.acta().get_task(&world.ws, &readable).await {
            Ok(_) => {
                ids.insert(readable);
            }
            Err(ClientError::Api(problem)) if problem.status == 404 => {}
            Err(error) => panic!("GET {readable}: {error:?}"),
        }
    }

    ids
}

/// Mismatches between what `caller` is served and what it can open.
async fn check(world: &World, caller: &Caller, mismatches: &mut Vec<String>) {
    let client = caller.client.as_ref().unwrap_or(&world.owner);
    let can_open = openable(world, client).await;
    let expected = world.tasks_of(&caller.boards);
    if can_open != expected {
        mismatches.push(format!(
            "{}: GET opens {can_open:?}, the seed expects {expected:?}",
            caller.name
        ));
    }

    let labelled = WorkspaceTaskQueryParams {
        labels: vec!["x".to_string()],
        ..WorkspaceTaskQueryParams::default()
    };
    let sorted = |sort: &str, labels: &[String]| WorkspaceTaskQueryParams {
        sort: Some(sort.to_string()),
        labels: labels.to_vec(),
        ..WorkspaceTaskQueryParams::default()
    };
    // Paging under the other sorts is not checked: the keyset cursor only
    // follows the update-time order.
    let paged = [
        WorkspaceTaskQueryParams::default(),
        labelled.clone(),
        sorted("created_at_desc", &[]),
        sorted("created_at_desc", &labelled.labels),
    ];
    let single_page = [
        sorted("title_asc", &[]),
        sorted("priority_desc", &labelled.labels),
        sorted("updated_at_asc", &[]),
        sorted("created_at_asc", &[]),
    ];

    for (params, limits) in paged
        .iter()
        .map(|params| (params, &[1, 200][..]))
        .chain(single_page.iter().map(|params| (params, &[200][..])))
    {
        let reference: Vec<String> = listed(&world.owner, &world.ws, params, 200)
            .await
            .into_iter()
            .filter(|id| can_open.contains(id))
            .collect();

        for &limit in limits {
            let served = listed(client, &world.ws, params, limit).await;
            if served != reference {
                mismatches.push(format!(
                    "{} sort {:?} labels {:?} limit {limit}: served {served:?}, can open {reference:?}",
                    caller.name, params.sort, params.labels
                ));
            }
        }
    }
}

async fn run(world: World, callers: Vec<Caller>) {
    let every_task = world.tasks_of(&world.all_boards());
    let owner_list = listed(
        &world.owner,
        &world.ws,
        &WorkspaceTaskQueryParams::default(),
        200,
    )
    .await;
    assert_eq!(
        owner_list.into_iter().collect::<BTreeSet<_>>(),
        every_task,
        "the owner lists every top-level task and no sub-task"
    );

    let mut mismatches = Vec::new();
    for caller in &callers {
        check(&world, caller, &mut mismatches).await;
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));

    world.db.teardown().await;
}

#[tokio::test]
async fn users_list_exactly_the_tasks_they_can_open() {
    let mut world = World::create().await;
    let open = world.project("open", "OPN", "workspace").await;
    let public = world.project("public", "PUB", "public").await;
    let direct = world.project("direct", "DIR", "private").await;
    let boarded = world.project("boarded", "BRD", "private").await;
    let foldered = world.project("foldered", "FLD", "private").await;
    let grouped = world.project("grouped", "GRP", "private").await;
    let gboarded = world.project("gboarded", "GBR", "private").await;
    let gfoldered = world.project("gfoldered", "GFL", "private").await;
    let hidden = world.project("hidden", "HID", "private").await;

    let shared: Vec<Uuid> = [open.boards, public.boards].concat();
    let with = |extra: &[Uuid]| [shared.clone(), extra.to_vec()].concat();
    let every = world.all_boards();
    let mut callers = vec![Caller {
        name: "owner",
        client: None,
        boards: every.clone(),
    }];

    let (client, _) = world.user("admin", Some(MemberRole::Admin)).await;
    callers.push(Caller {
        name: "admin",
        client: Some(client),
        boards: every.clone(),
    });
    callers.push(Caller {
        name: "root",
        client: Some(support::login_root_user(&world.server, &world.db).await),
        boards: every.clone(),
    });
    let (client, _) = support::login_system_admin(&world.server, &world.db).await;
    callers.push(Caller {
        name: "system admin",
        client: Some(client),
        boards: every.clone(),
    });

    let (client, _) = world.user("plain", Some(MemberRole::Member)).await;
    callers.push(Caller {
        name: "plain member",
        client: Some(client),
        boards: shared.clone(),
    });

    let (client, id) = world.user("direct", Some(MemberRole::Member)).await;
    world.grant("user_id", id, "project", direct.id).await;
    callers.push(Caller {
        name: "direct project grant",
        client: Some(client),
        boards: with(&direct.boards),
    });

    let (client, id) = world.user("boarded", Some(MemberRole::Member)).await;
    world.grant("user_id", id, "board", boarded.boards[0]).await;
    callers.push(Caller {
        name: "direct board grant",
        client: Some(client),
        boards: with(&boarded.boards[..1]),
    });

    let (client, id) = world.user("foldered", Some(MemberRole::Member)).await;
    world
        .grant("user_id", id, "folder", foldered.root_folder)
        .await;
    callers.push(Caller {
        name: "direct folder grant",
        client: Some(client),
        boards: with(&foldered.boards[1..]),
    });

    let (client, id) = world.user("wsgrant", Some(MemberRole::Member)).await;
    world
        .grant("user_id", id, "workspace", world.workspace)
        .await;
    callers.push(Caller {
        name: "direct workspace grant",
        client: Some(client),
        boards: every.clone(),
    });

    let (client, id) = world.user("gproject", Some(MemberRole::Member)).await;
    world.group_grant(id, "project", grouped.id).await;
    callers.push(Caller {
        name: "group project grant",
        client: Some(client),
        boards: with(&grouped.boards),
    });

    let (client, id) = world.user("gboard", Some(MemberRole::Member)).await;
    world.group_grant(id, "board", gboarded.boards[0]).await;
    callers.push(Caller {
        name: "group board grant",
        client: Some(client),
        boards: with(&gboarded.boards[..1]),
    });

    let (client, id) = world.user("gfolder", Some(MemberRole::Member)).await;
    world.group_grant(id, "folder", gfoldered.root_folder).await;
    callers.push(Caller {
        name: "group folder grant",
        client: Some(client),
        boards: with(&gfoldered.boards[1..]),
    });

    let (client, id) = world.user("gworkspace", Some(MemberRole::Member)).await;
    world.group_grant(id, "workspace", world.workspace).await;
    callers.push(Caller {
        name: "group workspace grant",
        client: Some(client),
        boards: every.clone(),
    });

    let (client, id) = world.user("deadgroup", Some(MemberRole::Member)).await;
    let group = world.group_grant(id, "project", hidden.id).await;
    world
        .exec(format!(
            "UPDATE custos.groups SET deleted_at = now() WHERE id = '{group}'"
        ))
        .await;
    callers.push(Caller {
        name: "soft-deleted group",
        client: Some(client),
        boards: shared,
    });

    run(world, callers).await;
}

#[tokio::test]
async fn api_keys_list_exactly_the_tasks_they_can_open() {
    let mut world = World::create().await;
    let open = world.project("open", "OPN", "workspace").await;
    let direct = world.project("direct", "DIR", "private").await;
    let boarded = world.project("boarded", "BRD", "private").await;
    let foldered = world.project("foldered", "FLD", "private").await;
    let grouped = world.project("grouped", "GRP", "private").await;
    let every = world.all_boards();

    let (plain, _) = world.user("plain", Some(MemberRole::Member)).await;
    let (member, member_id) = world.user("member", Some(MemberRole::Member)).await;
    world
        .grant("user_id", member_id, "project", direct.id)
        .await;
    world.group_grant(member_id, "project", grouped.id).await;
    let mut callers = Vec::new();

    let (client, key) = world.key(&world.owner).await;
    world
        .grant("api_key_id", key, "board", boarded.boards[0])
        .await;
    callers.push(Caller {
        name: "key with a board grant",
        client: Some(client),
        boards: vec![boarded.boards[0]],
    });

    let (client, key) = world.key(&world.owner).await;
    world
        .grant("api_key_id", key, "folder", foldered.root_folder)
        .await;
    callers.push(Caller {
        name: "key with a folder grant",
        client: Some(client),
        boards: vec![foldered.boards[1]],
    });

    let (client, key) = world.key(&plain).await;
    world
        .grant("api_key_id", key, "workspace", world.workspace)
        .await;
    callers.push(Caller {
        name: "workspace key capped by a plain member",
        client: Some(client),
        boards: open.boards.to_vec(),
    });

    let (client, key) = world.key(&plain).await;
    world.grant("api_key_id", key, "project", direct.id).await;
    callers.push(Caller {
        name: "key granted what its creator cannot open",
        client: Some(client),
        boards: Vec::new(),
    });

    let (client, key) = world.key(&member).await;
    world
        .grant("api_key_id", key, "workspace", world.workspace)
        .await;
    callers.push(Caller {
        name: "key capped by direct and group grants of its creator",
        client: Some(client),
        boards: [open.boards, direct.boards, grouped.boards].concat(),
    });

    for (name, creator, boards) in [
        ("global key of a plain member", &plain, open.boards.to_vec()),
        ("global key of the owner", &world.owner, every),
    ] {
        let (client, key) = world.key(creator).await;
        world
            .exec(format!(
                "UPDATE custos.api_keys SET is_global = true WHERE id = '{key}'"
            ))
            .await;
        callers.push(Caller {
            name,
            client: Some(client),
            boards,
        });
    }

    run(world, callers).await;
}

//! What handlers decide after the extractor, compared with V1
//! (`v2-e7-s5e` S6, S8, S18, S19, S20).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod support;

use std::time::Duration;

use atlas_core::registry::build;
use atlas_server::authz::v2_access::upgrade_membership_roles;
use atlas_server::config::{DenyModeConfig, EnforcementMode};
use atlas_server::live::{LiveEvent, LiveEventHub};
use atlas_server::reg5::{StorageBackend, reg5_component_entries};
use atlas_server::state::AppState;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::{Value, json};
use support::{TestDb, TestServer, login_user};

const MODES: [EnforcementMode; 2] = [EnforcementMode::Off, EnforcementMode::On];

/// The Acta actions of `admin@1` as the previous release wrote them into the
/// membership rows. Frozen: never derive it from the current registry.
const RELEASED_ADMIN_V1: [(&str, &str); 14] = [
    ("attachment", "delete read rename share_link"),
    ("automation_rule", "create delete read update"),
    (
        "board",
        "archive create delete manage_columns move presence read update",
    ),
    ("comment", "delete_own moderate update_own"),
    (
        "document",
        "attach comment copy create delete move presence purge read read_history restore share_link update update_content",
    ),
    (
        "folder",
        "copy create delete move purge read restore update",
    ),
    ("integration_config", "create delete read update"),
    (
        "project",
        "create delete manage_access purge read restore update",
    ),
    ("saved_search", "create delete read update"),
    ("share_link", "create read revoke"),
    (
        "task",
        "assign attach comment create delete manage_checklist move read read_activity reference update",
    ),
    ("task_view", "create delete read update"),
    ("webhook", "create delete read read_deliveries update"),
    (
        "workspace",
        "export import manage_access manage_config manage_members read read_activity subscribe_events update",
    ),
];

struct World {
    server: TestServer,
    hub: LiveEventHub,
    owner: String,
    member: String,
    member_id: String,
    ws: String,
    ws_id: uuid::Uuid,
}

impl World {
    async fn new(db: &TestDb, mode: EnforcementMode, deny: DenyModeConfig) -> Self {
        let state = AppState::for_test(db.conn().clone())
            .await
            .unwrap()
            .with_enforce_mode(mode)
            .with_deny_mode(deny)
            .unwrap();
        let hub = state.live.clone();
        let server = TestServer::spawn_with_state(state).await;
        let (owner, _) = login_user(&server, db, "second-owner").await;
        let ws = owner.acta().create_workspace("Second").await.unwrap();
        let (member, user) = login_user(&server, db, "second-member").await;
        owner
            .acta()
            .add_member(&ws.slug, user.id.0, "member")
            .await
            .unwrap();
        Self {
            hub,
            owner: owner.token().unwrap().to_string(),
            member: member.token().unwrap().to_string(),
            member_id: user.id.0.to_string(),
            ws: ws.slug,
            ws_id: ws.id,
            server,
        }
    }

    /// `path` is relative to the workspace, or absolute when it starts with `!`.
    async fn call(
        &self,
        token: &str,
        method: &str,
        component: &str,
        path: &str,
        body: Value,
    ) -> (u16, Value) {
        let path = match path.strip_prefix('!') {
            Some(absolute) => absolute.to_string(),
            None => format!("/workspaces/{}{path}", self.ws),
        };
        let mut request = reqwest::Client::new()
            .request(
                method.parse().unwrap(),
                format!("{}/api/v2/{component}{path}", self.server.base_url()),
            )
            .bearer_auth(token)
            .header("x-atlas-csrf", "1");
        if !body.is_null() {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let text = response.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn setup(&self, component: &str, path: &str, body: Value) -> Value {
        let (status, value) = self.call(&self.owner, "POST", component, path, body).await;
        assert!(
            (200..300).contains(&status),
            "setup {path}: {status} {value}"
        );
        value
    }

    async fn id(&self, path: &str, body: Value) -> String {
        text(&self.setup("acta", path, body).await["id"])
    }

    /// Project `aaa` (private, the member is its editor) with a board and two
    /// columns; returns `(board id, first column, second column)`.
    async fn project(&self) -> (String, String, String) {
        self.setup(
            "acta",
            "/projects",
            json!({"name": "aaa", "slug": "aaa", "task_prefix": "AAA", "visibility": "private"}),
        )
        .await;
        self.setup(
            "custos",
            "/projects/aaa/grants",
            json!({"principal": {"type": "user", "id": self.member_id}, "role": "editor"}),
        )
        .await;
        let board = self.id("/projects/aaa/boards", json!({"name": "b"})).await;
        let one = self
            .id(&format!("/boards/{board}/columns"), json!({"name": "one"}))
            .await;
        let two = self
            .id(&format!("/boards/{board}/columns"), json!({"name": "two"}))
            .await;
        (board, one, two)
    }

    async fn doc(&self, title: &str, folder: Value) -> Value {
        self.setup(
            "acta",
            "/projects/aaa/documents",
            json!({"title": title, "content": "body", "folder_id": folder}),
        )
        .await
    }

    async fn task(&self, board: &str, column: &str) -> String {
        text(
            &self
                .setup(
                    "acta",
                    &format!("/boards/{board}/tasks"),
                    json!({"column_id": column, "title": "t"}),
                )
                .await["task"]["readable_id"],
        )
    }

    /// The secret of an agent key with `scopes` and editor on the workspace.
    async fn key(&self, scopes: &[&str]) -> String {
        let agent = self
            .setup("custos", "!/agents", json!({"display_name": "a"}))
            .await;
        let key = self
            .setup(
                "custos",
                "!/agent-api-keys",
                json!({"agent_id": agent["id"], "name": "k", "scopes": scopes}),
            )
            .await;
        self.setup(
            "custos",
            "/grants",
            json!({"principal": {"type": "api_key", "id": key["id"]}, "role": "editor"}),
        )
        .await;
        text(&key["secret"])
    }

    fn publish(&self, event_type: &str, board: Option<&str>, document: Option<&str>) {
        self.hub.publish(LiveEvent {
            workspace_id: self.ws_id,
            project_id: None,
            board_id: board.map(|id| id.parse().unwrap()),
            document_id: document.map(|id| id.parse().unwrap()),
            event_type: event_type.to_string(),
            payload: "{}".into(),
        });
    }

    async fn stream(&self, token: &str) -> reqwest::Response {
        let response = reqwest::Client::new()
            .get(format!(
                "{}/api/v2/acta/workspaces/{}/events",
                self.server.base_url(),
                self.ws
            ))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        response
    }
}

fn text(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or_else(|| panic!("not a string: {value}"))
        .to_string()
}

/// Whether `event` arrives before the workspace-level `sentinel`.
async fn arrives(stream: &mut reqwest::Response, event: &str, sentinel: &str) -> bool {
    let mut seen = String::new();
    while !seen.contains(sentinel) {
        let chunk = tokio::time::timeout(Duration::from_secs(5), stream.chunk())
            .await
            .expect("sentinel")
            .unwrap()
            .unwrap();
        seen.push_str(&String::from_utf8_lossy(&chunk));
    }
    seen.contains(event)
}

/// S18: rows exactly as the previous release wrote them.
#[tokio::test]
async fn the_released_owner_and_admin_rows_are_upgraded() {
    let mut wrong = Vec::new();
    let registry = build(reg5_component_entries(StorageBackend::Filesystem)).unwrap();
    for mode in MODES {
        let db = TestDb::create().await.unwrap();
        let w = World::new(&db, mode, DenyModeConfig::Disabled).await;
        let (admin, user) = login_user(&w.server, &db, "second-admin").await;
        w.setup(
            "acta",
            "/members",
            json!({"user_id": user.id.0, "role": "admin"}),
        )
        .await;
        let mut actions: Vec<String> = RELEASED_ADMIN_V1
            .iter()
            .flat_map(|(kind, names)| {
                names
                    .split(' ')
                    .map(move |name| format!("acta::{kind}::{name}"))
            })
            .collect();
        actions.extend(atlas_custos::eval::SHARING_CUSTOS_ACTIONS.map(String::from));
        for (role, extra) in [
            ("acta:workspace-admin", vec![]),
            (
                "acta:workspace-owner",
                vec!["acta::workspace::transfer", "acta::workspace::delete"],
            ),
        ] {
            let mut row = actions.clone();
            row.extend(extra.into_iter().map(String::from));
            row.sort();
            db.conn()
                .execute_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "UPDATE custos.roles SET actions = $1 WHERE name = $2",
                    [row.into(), role.into()],
                ))
                .await
                .unwrap();
        }
        upgrade_membership_roles(db.conn(), &registry)
            .await
            .unwrap();
        for (who, token) in [
            ("owner", w.owner.as_str()),
            ("admin", admin.token().unwrap()),
        ] {
            for (name, version) in [
                ("viewer", 1),
                ("editor", 1),
                ("admin", 1),
                ("editor", 2),
                ("admin", 2),
            ] {
                let (status, _) = w.call(token, "POST", "custos", "!/grants", json!({
                    "subject": {"kind": "principal", "id": w.member_id},
                    "target": {"kind": "ref", "value": format!("acta::workspace::{}", w.ws_id)},
                    "authority": {"kind": "builtin", "name": name, "version": version},
                })).await;
                if status != 201 {
                    wrong.push(format!("{mode:?} {who} grants {name}@{version}: {status}"));
                }
            }
            for (component, path) in [("acta", "/tags"), ("custos", "/grants")] {
                let (status, _) = w.call(token, "GET", component, path, Value::Null).await;
                if status != 200 {
                    wrong.push(format!("{mode:?} {who} GET {path}: {status}"));
                }
            }
        }
        db.teardown().await;
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// S6, S8: owners, admins and root moderate other people's comments.
#[tokio::test]
async fn workspace_administrators_still_moderate_comments() {
    let mut wrong = Vec::new();
    for mode in MODES {
        let db = TestDb::create().await.unwrap();
        let w = World::new(&db, mode, DenyModeConfig::Disabled).await;
        let (board, column, _) = w.project().await;
        let task = format!("/tasks/{}", w.task(&board, &column).await);
        let doc = format!(
            "/documents/{}",
            text(&w.doc("d", Value::Null).await["slug"])
        );
        let (admin, user) = login_user(&w.server, &db, "second-admin").await;
        w.setup(
            "acta",
            "/members",
            json!({"user_id": user.id.0, "role": "admin"}),
        )
        .await;
        let root = support::login_root_user(&w.server, &db).await;
        for (who, token) in [
            ("owner", w.owner.as_str()),
            ("admin", admin.token().unwrap()),
            ("root", root.token().unwrap()),
        ] {
            for parent in [&task, &doc] {
                let (status, comment) = w
                    .call(
                        &w.member,
                        "POST",
                        "acta",
                        &format!("{parent}/comments"),
                        json!({"body": "x"}),
                    )
                    .await;
                assert_eq!(status, 201, "{comment}");
                let (status, _) = w
                    .call(
                        token,
                        "DELETE",
                        "acta",
                        &format!("{parent}/comments/{}", text(&comment["id"])),
                        Value::Null,
                    )
                    .await;
                if status != 204 {
                    wrong.push(format!(
                        "{mode:?} {who} deletes a comment of {parent}: {status}"
                    ));
                }
            }
        }
        db.teardown().await;
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// S11, S20: a second resource needs the creator's and key's role, not a
/// scope V1 never asked for.
#[tokio::test]
async fn a_key_reaches_second_resources_with_the_scope_of_the_route() {
    let mut wrong = Vec::new();
    for mode in MODES {
        let db = TestDb::create().await.unwrap();
        let w = World::new(&db, mode, DenyModeConfig::Disabled).await;
        let (board, one, two) = w.project().await;
        let folder = w.id("/projects/aaa/folders", json!({"name": "f"})).await;
        let other = w.id("/projects/aaa/folders", json!({"name": "g"})).await;
        let task = w.task(&board, &one).await;
        let doc = w.doc("d", Value::Null).await;
        let slug = text(&doc["slug"]);
        for (scope, method, path, body, expected) in [
            (
                "acta::docs::update",
                "PATCH",
                format!("/documents/{slug}/move"),
                json!({"folder_id": folder}),
                200,
            ),
            (
                "acta::docs::create",
                "POST",
                format!("/documents/{slug}/copy"),
                json!({"folder_id": folder}),
                201,
            ),
            (
                "acta::docs::update",
                "POST",
                "/documents/moves/batch".to_string(),
                json!({"moves": [{"source_document": slug, "folder_id": other}]}),
                200,
            ),
            (
                "acta::tasks::update",
                "POST",
                format!("/tasks/{task}/move"),
                json!({"column_id": two}),
                200,
            ),
            (
                "acta::tasks::update",
                "POST",
                format!("/tasks/{task}/references"),
                json!({"kind": "docs", "target_document_id": doc["id"]}),
                201,
            ),
            (
                "acta::folders::update",
                "PATCH",
                format!("/folders/{other}/move"),
                json!({"parent_folder_id": folder}),
                200,
            ),
            (
                "acta::boards::update",
                "PATCH",
                format!("/boards/{board}/move"),
                json!({"folder_id": folder}),
                200,
            ),
        ] {
            let (status, value) = w
                .call(&w.key(&[scope]).await, method, "acta", &path, body)
                .await;
            if status != expected || value[0]["outcome"] == "problem" {
                wrong.push(format!(
                    "{mode:?} {scope}: {method} {path} = {status} {}",
                    value[0]["status"]
                ));
            }
        }
        db.teardown().await;
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// S19: a deny on a folder or on one item of a tree is obeyed.
#[tokio::test]
async fn denies_on_a_destination_folder_or_a_copied_item_are_obeyed() {
    let db = TestDb::create().await.unwrap();
    let w = World::new(&db, EnforcementMode::On, DenyModeConfig::Enforced).await;
    w.project().await;
    let folder = w
        .id("/projects/aaa/folders", json!({"name": "closed"}))
        .await;
    let tree = w.id("/projects/aaa/folders", json!({"name": "tree"})).await;
    let hidden = w.doc("hidden", json!(tree)).await;
    let root = support::login_root_user(&w.server, &db).await;
    for (target, actions) in [
        (
            format!("acta::folder::{folder}"),
            json!([
                "acta::document::create",
                "acta::board::create",
                "acta::folder::create"
            ]),
        ),
        (
            format!("acta::document::{}", text(&hidden["id"])),
            json!([
                "acta::document::read",
                "acta::document::copy",
                "acta::document::delete"
            ]),
        ),
    ] {
        let (status, body) = w.call(root.token().unwrap(), "POST", "custos", "!/denies", json!({
            "subject": {"kind": "principal", "id": w.member_id}, "target": {"kind": "ref", "value": target}, "actions": actions,
        })).await;
        assert_eq!(status, 201, "{body}");
    }
    let (direct, _) = w
        .call(
            &w.member,
            "GET",
            "acta",
            &format!("/documents/{}", text(&hidden["slug"])),
            Value::Null,
        )
        .await;
    assert!(direct >= 400, "the deny hides the document: {direct}");

    let mut wrong = Vec::new();
    for (path, body) in [
        (
            "/projects/aaa/documents",
            json!({"title": "n", "folder_id": folder}),
        ),
        (
            "/projects/aaa/boards",
            json!({"name": "n", "folder_id": folder}),
        ),
        (
            "/projects/aaa/folders",
            json!({"name": "n", "parent_folder_id": folder}),
        ),
    ] {
        let (status, _) = w.call(&w.member, "POST", "acta", path, body).await;
        if status < 400 {
            wrong.push(format!(
                "create in the denied folder through {path}: {status}"
            ));
        }
    }
    let (status, _) = w
        .call(
            &w.member,
            "POST",
            "acta",
            &format!("/folders/{tree}/copy"),
            json!({}),
        )
        .await;
    let (read, copy) = w
        .call(&w.member, "GET", "acta", "/documents/hidden-2", Value::Null)
        .await;
    if read == 200 {
        wrong.push(format!(
            "folder copy ({status}) discloses the denied document: {}",
            copy["content"]
        ));
    }
    let (status, _) = w
        .call(
            &w.member,
            "DELETE",
            "acta",
            &format!("/folders/{tree}"),
            Value::Null,
        )
        .await;
    let (left, _) = w
        .call(
            &w.owner,
            "GET",
            "acta",
            &format!("/documents/{}", text(&hidden["slug"])),
            Value::Null,
        )
        .await;
    if left != 200 {
        wrong.push(format!("folder delete ({status}) removes the document whose delete is denied: owner now gets {left}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    db.teardown().await;
}

/// S8, S20: live events reach whoever V1 sends them to.
#[tokio::test]
async fn live_events_reach_a_scoped_key_and_announce_deletions() {
    let mut wrong = Vec::new();
    for mode in MODES {
        let db = TestDb::create().await.unwrap();
        let w = World::new(&db, mode, DenyModeConfig::Disabled).await;
        let (board, _, _) = w.project().await;
        let mut key = w.stream(&w.key(&["acta::tasks::read"]).await).await;
        w.publish("task.created", Some(&board), None);
        w.publish("task.sentinel", None, None);
        if !arrives(&mut key, "task.created", "task.sentinel").await {
            wrong.push(format!("{mode:?}: a tasks:read key gets no task event"));
        }
        let doc = w.doc("d", Value::Null).await;
        let mut owner = w.stream(&w.owner).await;
        let (status, _) = w
            .call(
                &w.owner,
                "DELETE",
                "acta",
                &format!("/documents/{}", text(&doc["slug"])),
                Value::Null,
            )
            .await;
        assert_eq!(status, 204);
        w.publish("document.deleted", None, Some(&text(&doc["id"])));
        w.publish("task.sentinel", None, None);
        if !arrives(&mut owner, "document.deleted", "task.sentinel").await {
            wrong.push(format!("{mode:?}: the owner is not told of a deletion"));
        }
        db.teardown().await;
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

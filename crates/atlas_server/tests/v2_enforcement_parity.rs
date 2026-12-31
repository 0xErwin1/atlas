//! With the V2 switch on, no route allows more than V1 did or loses what the
//! spec keeps (`v2-e7-s5e` S2, S6, S8, S10, S11, S17).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod support;

use atlas_core::registry::build;
use atlas_server::authz::v2_access::upgrade_membership_roles;
use atlas_server::config::{DenyModeConfig, EnforcementMode};
use atlas_server::reg5::{StorageBackend, reg5_component_entries};
use atlas_server::state::AppState;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::{Value, json};
use support::{TestDb, TestServer, login_user};

struct World {
    server: TestServer,
    owner: String,
    member: String,
    member_id: String,
    ws: String,
    ws_id: String,
}

impl World {
    async fn new(db: &TestDb, mode: EnforcementMode, deny: DenyModeConfig) -> Self {
        let state = AppState::for_test(db.conn().clone())
            .await
            .unwrap()
            .with_enforce_mode(mode)
            .with_deny_mode(deny)
            .unwrap();
        let server = TestServer::spawn_with_state(state).await;
        let (owner, _) = login_user(&server, db, "parity-owner").await;
        let ws = owner.acta().create_workspace("Parity").await.unwrap();
        let (member, user) = login_user(&server, db, "parity-member").await;
        owner
            .acta()
            .add_member(&ws.slug, user.id.0, "member")
            .await
            .unwrap();
        Self {
            owner: owner.token().unwrap().to_string(),
            member: member.token().unwrap().to_string(),
            member_id: user.id.0.to_string(),
            ws: ws.slug,
            ws_id: ws.id.to_string(),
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
        if path.ends_with("/events") {
            return (status, Value::Null);
        }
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

    async fn private_project(&self, slug: &str, prefix: &str) -> Value {
        self.setup(
            "acta",
            "/projects",
            json!({"name": slug, "slug": slug, "task_prefix": prefix, "visibility": "private"}),
        )
        .await
    }

    async fn share(&self, path: &str, kind: &str, id: &str, role: &str) -> Value {
        self.setup(
            "custos",
            path,
            json!({"principal": {"type": kind, "id": id}, "role": role}),
        )
        .await
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

/// S6: admin of one project is not workspace admin at another destination.
#[tokio::test]
async fn a_project_admin_does_not_reach_another_private_project() {
    let db = TestDb::create().await.unwrap();
    let w = World::new(&db, EnforcementMode::On, DenyModeConfig::Disabled).await;
    w.private_project("aaa", "AAA").await;
    w.private_project("bbb", "BBB").await;
    w.share("/projects/aaa/grants", "user", &w.member_id, "admin")
        .await;
    let folder = w
        .setup("acta", "/projects/bbb/folders", json!({"name": "secret"}))
        .await;
    let secret = w
        .setup(
            "acta",
            "/projects/bbb/documents",
            json!({"title": "Secret", "content": "x"}),
        )
        .await;
    let doc = w
        .setup(
            "acta",
            "/projects/aaa/documents",
            json!({"title": "mine", "content": "x"}),
        )
        .await;
    let board = w
        .setup("acta", "/projects/aaa/boards", json!({"name": "b"}))
        .await;
    let board = format!("/boards/{}", text(&board["id"]));
    let column = w
        .setup("acta", &format!("{board}/columns"), json!({"name": "c"}))
        .await;
    let task = w
        .setup(
            "acta",
            &format!("{board}/tasks"),
            json!({"column_id": column["id"], "title": "t"}),
        )
        .await;

    let reference = format!("/tasks/{}/references", text(&task["task"]["readable_id"]));
    let (status, body) = w
        .call(
            &w.member,
            "POST",
            "acta",
            &reference,
            json!({"kind": "docs", "target_document_id": secret["id"]}),
        )
        .await;
    assert_eq!(
        status, 404,
        "a reference must not disclose a private document: {body}"
    );
    let (status, _) = w
        .call(
            &w.member,
            "PATCH",
            "acta",
            &format!("/documents/{}/move", text(&doc["slug"])),
            json!({"folder_id": folder["id"]}),
        )
        .await;
    assert_eq!(status, 404, "a move must not enter a private project");
    db.teardown().await;
}

/// S2: V1 alone never allows a write V2 denies.
#[tokio::test]
async fn destinations_and_batch_moves_obey_v2_denies() {
    let db = TestDb::create().await.unwrap();
    let w = World::new(&db, EnforcementMode::On, DenyModeConfig::Enforced).await;
    w.private_project("aaa", "AAA").await;
    let denied = w.private_project("bbb", "BBB").await;
    for slug in ["aaa", "bbb"] {
        w.share(
            &format!("/projects/{slug}/grants"),
            "user",
            &w.member_id,
            "editor",
        )
        .await;
    }
    let folder = w
        .setup("acta", "/projects/bbb/folders", json!({"name": "f"}))
        .await;
    let inside = w
        .setup(
            "acta",
            "/projects/bbb/documents",
            json!({"title": "inside", "content": "x"}),
        )
        .await;
    let doc = w
        .setup(
            "acta",
            "/projects/aaa/documents",
            json!({"title": "mine", "content": "x"}),
        )
        .await;
    let root = support::login_root_user(&w.server, &db).await;
    let (status, body) = w.call(root.token().unwrap(), "POST", "custos", "!/denies", json!({
        "subject": {"kind": "principal", "id": w.member_id},
        "target": {"kind": "ref", "value": format!("acta::project::{}", text(&denied["id"]))},
        "actions": ["acta::folder::read", "acta::folder::create", "acta::folder::update", "acta::document::read",
                    "acta::document::create", "acta::document::update", "acta::document::move"],
    })).await;
    assert_eq!(status, 201, "{body}");

    let (_, batch) = w
        .call(
            &w.member,
            "POST",
            "acta",
            "/documents/moves/batch",
            json!({"moves": [{"source_document": inside["slug"], "folder_id": folder["id"]}]}),
        )
        .await;
    let (into, _) = w
        .call(
            &w.member,
            "PATCH",
            "acta",
            &format!("/documents/{}/move", text(&doc["slug"])),
            json!({"folder_id": folder["id"]}),
        )
        .await;
    assert!(
        batch[0]["outcome"] != "success" && !(200..300).contains(&into),
        "batch: {batch}; move into the denied project: {into}"
    );
    db.teardown().await;
}

/// S8, S10: reads V1 keeps for admins stay closed to members and viewers.
#[tokio::test]
async fn members_and_viewers_do_not_gain_administration_reads() {
    let db = TestDb::create().await.unwrap();
    let w = World::new(&db, EnforcementMode::On, DenyModeConfig::Disabled).await;
    let mut widened = Vec::new();
    for role in ["member", "viewer"] {
        if role == "viewer" {
            w.share("/grants", "user", &w.member_id, "viewer").await;
        }
        for path in ["/assignable-users", "/semantic-search/reindex"] {
            let (status, _) = w.call(&w.member, "GET", "acta", path, Value::Null).await;
            if status == 200 {
                widened.push(format!("{role} {path}"));
            }
        }
    }
    assert!(widened.is_empty(), "V1 refuses these reads: {widened:?}");
    db.teardown().await;
}

/// S11: the route declarations neither widen nor refuse a key's scopes.
#[tokio::test]
async fn key_scopes_open_exactly_the_routes_they_open_in_v1() {
    let db = TestDb::create().await.unwrap();
    let w = World::new(&db, EnforcementMode::On, DenyModeConfig::Disabled).await;
    let agent = w
        .setup("custos", "!/agents", json!({"display_name": "a"}))
        .await;
    let mut wrong = Vec::new();
    for (scope, method, path, body, allowed) in [
        (
            "acta::boards::create",
            "POST",
            "/tags",
            json!({"name": "t"}),
            false,
        ),
        (
            "acta::boards::create",
            "POST",
            "/semantic-search/reindex",
            json!({}),
            false,
        ),
        ("acta::tasks::read", "GET", "/tags", Value::Null, false),
        ("acta::docs::read", "GET", "/search?q=x", Value::Null, true),
        ("acta::docs::read", "GET", "", Value::Null, true),
        ("acta::docs::read", "GET", "/events", Value::Null, true),
    ] {
        let created = w
            .setup(
                "custos",
                "!/agent-api-keys",
                json!({"agent_id": agent["id"], "name": "k", "scopes": [scope]}),
            )
            .await;
        w.share("/grants", "api_key", text(&created["id"]), "editor")
            .await;
        let (status, _) = w
            .call(text(&created["secret"]), method, "acta", path, body)
            .await;
        if (200..300).contains(&status) != allowed {
            wrong.push(format!("{scope}: {method} {path:?} = {status}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
    db.teardown().await;
}

/// S8: V1 lets a project editor revoke the grants it may create.
#[tokio::test]
async fn a_project_editor_still_revokes_grants() {
    let db = TestDb::create().await.unwrap();
    let w = World::new(&db, EnforcementMode::On, DenyModeConfig::Disabled).await;
    w.private_project("aaa", "AAA").await;
    w.share("/projects/aaa/grants", "user", &w.member_id, "editor")
        .await;
    let (_, other) = login_user(&w.server, &db, "parity-other").await;
    w.setup(
        "acta",
        "/members",
        json!({"user_id": other.id.0, "role": "member"}),
    )
    .await;
    let grant = w
        .share(
            "/projects/aaa/grants",
            "user",
            &other.id.0.to_string(),
            "viewer",
        )
        .await;
    let (status, _) = w
        .call(
            &w.member,
            "DELETE",
            "custos",
            &format!("/projects/aaa/grants/{}", text(&grant["id"])),
            Value::Null,
        )
        .await;
    assert_eq!(status, 204);
    db.teardown().await;
}

/// The Acta actions of `admin@1` as every release up to main wrote them.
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

fn released_admin_v1_actions() -> Vec<String> {
    let mut actions: Vec<String> = RELEASED_ADMIN_V1
        .iter()
        .flat_map(|(kind, names)| {
            names
                .split(' ')
                .map(move |name| format!("acta::{kind}::{name}"))
        })
        .chain(
            atlas_custos::eval::SHARING_CUSTOS_ACTIONS
                .iter()
                .map(|action| (*action).to_string()),
        )
        .collect();
    actions.sort();
    actions
}

/// S18: the owner row the previous release wrote (literal admin@1 Acta
/// actions, the seven sharing actions and the two owner-only ones) is brought
/// to the current set.
#[tokio::test]
async fn the_previous_release_owner_role_row_is_upgraded_at_startup() {
    let registry = build(reg5_component_entries(StorageBackend::Filesystem)).unwrap();
    let mut previous = released_admin_v1_actions();
    previous.extend(["acta::workspace::transfer", "acta::workspace::delete"].map(String::from));
    previous.sort();
    previous.dedup();

    for mode in [EnforcementMode::Off, EnforcementMode::On] {
        let db = TestDb::create().await.unwrap();
        let w = World::new(&db, mode, DenyModeConfig::Disabled).await;
        db.conn()
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE custos.roles SET actions = $1 WHERE name = 'acta:workspace-owner'",
                [previous.clone().into()],
            ))
            .await
            .unwrap();
        upgrade_membership_roles(db.conn(), &registry)
            .await
            .unwrap();

        let (v2, _) = w
            .call(
                &w.owner,
                "POST",
                "custos",
                "!/grants",
                json!({
                    "subject": {"kind": "principal", "id": w.member_id},
                    "target": {"kind": "ref", "value": format!("acta::workspace::{}", w.ws_id)},
                    "authority": {"kind": "builtin", "name": "editor", "version": 2},
                }),
            )
            .await;
        let (v1, _) = w
            .call(
                &w.owner,
                "POST",
                "custos",
                "/grants",
                json!({"principal": {"type": "user", "id": w.member_id}, "role": "viewer"}),
            )
            .await;
        assert_eq!(
            (v2, v1),
            (201, 201),
            "{mode:?}: the owner still shares the current roles"
        );
        db.teardown().await;
    }
}

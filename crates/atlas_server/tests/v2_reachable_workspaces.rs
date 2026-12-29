#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

//! V2 workspace reachability (E7-S5 slice C, S1-S7): the workspaces a caller
//! reaches come from the `members` set (`acta.workspace_memberships`) and from
//! every readable Acta kind the V2 visibility predicate permits in a live
//! row. API keys are intersected with their creator's reach; root sees every
//! live workspace; a system admin has no implicit reach.

mod support;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use atlas_acta_postgres::repos::identity::{NewWorkspace, PgWorkspaceRepo, WorkspaceRepo};
use atlas_core::ids::{ActionId, ResourceRef};
use atlas_core::principal::UserId;
use atlas_custos::WorkspaceScope;
use atlas_custos::authorize::{ActorContext, AuthorizationService};
use atlas_custos::capability::Capability;
use atlas_custos::entities::authorization::{
    DenyRuleId, GrantAuthority, GrantId, NewDenyRecord, NewGrantRecord, SubjectRecord, TargetRecord,
};
use atlas_custos::entities::groups::NewGroup;
use atlas_custos::entities::identity::{ApiKeyKind, ApiKeyType, NewApiKey, NewUser};
use atlas_custos::eval::{Ceiling, Decision, LimitingPrincipal};
use atlas_custos::ids::PrincipalId;
use atlas_custos::ports::authorization::{DenyRuleRepo, GrantV2Repo};
use atlas_custos::ports::group_repo::GroupRepo;
use atlas_custos_postgres::repos::authorization::{PgDenyRuleRepo, PgGrantV2Repo};
use atlas_custos_postgres::repos::identity::{PgApiKeyRepo, PgUserRepo, UserRepo};
use atlas_custos_postgres::repos::permissions::PgGroupRepo;
use atlas_server::auth::middleware::Principal;
use atlas_server::authz::v2_ceiling::api_key_ceiling;
use atlas_server::authz::v2_reachable_workspaces::reachable_workspaces;
use atlas_server::config::DenyModeConfig;
use atlas_server::error::ApiError;
use atlas_server::persistence::repos::api_key_principal;
use atlas_server::state::AppState;
use sea_orm::ConnectionTrait;
use support::TestDb;
use uuid::Uuid;

fn action(raw: &str) -> ActionId {
    raw.parse().expect("valid action id")
}

fn builtin(name: &str) -> GrantAuthority {
    GrantAuthority::Builtin {
        name: name.to_string(),
        version: 1,
    }
}

async fn exec(db: &TestDb, sql: String) {
    db.conn()
        .execute_unprepared(&sql)
        .await
        .unwrap_or_else(|error| panic!("seed statement failed: {error}\n{sql}"));
}

async fn seed_workspace(db: &TestDb, slug: &str) -> Uuid {
    let workspace = Uuid::now_v7();
    PgWorkspaceRepo {
        conn: db.conn().clone(),
    }
    .create(NewWorkspace {
        id: atlas_acta::ids::WorkspaceId(workspace),
        name: slug.to_string(),
        slug: slug.to_string(),
    })
    .await
    .expect("seed workspace");
    workspace
}

async fn soft_delete_workspace(db: &TestDb, workspace: Uuid) {
    PgWorkspaceRepo {
        conn: db.conn().clone(),
    }
    .soft_delete(atlas_acta::ids::WorkspaceId(workspace))
    .await
    .expect("soft delete workspace");
}

async fn seed_user(db: &TestDb, username: &str, is_root: bool, is_system_admin: bool) -> Uuid {
    PgUserRepo {
        conn: db.conn().clone(),
    }
    .create(NewUser {
        username: username.to_string(),
        display_name: username.to_string(),
        email: None,
        password_hash: None,
        is_root,
        is_system_admin,
    })
    .await
    .expect("seed user")
    .id
    .0
}

async fn add_member(db: &TestDb, workspace: Uuid, user: Uuid, role: &str) {
    exec(
        db,
        format!(
            "INSERT INTO acta.workspace_memberships (id, workspace_id, user_id, role, created_at, updated_at) \
             VALUES ('{}', '{workspace}', '{user}', '{role}', now(), now())",
            Uuid::now_v7()
        ),
    )
    .await;
}

async fn grant(
    db: &TestDb,
    subject: SubjectRecord,
    target: TargetRecord,
    authority: GrantAuthority,
) {
    PgGrantV2Repo {
        conn: db.conn().clone(),
    }
    .create(NewGrantRecord {
        id: GrantId::new(),
        subject,
        target,
        authority,
        created_by: PrincipalId::new(),
    })
    .await
    .expect("seed V2 grant");
}

async fn deny(db: &TestDb, subject: SubjectRecord, target: TargetRecord, actions: Vec<ActionId>) {
    PgDenyRuleRepo {
        conn: db.conn().clone(),
    }
    .create(NewDenyRecord {
        id: DenyRuleId::new(),
        subject,
        target,
        actions,
        created_by: PrincipalId::new(),
    })
    .await
    .expect("seed deny rule");
}

fn ref_target(raw: &str) -> TargetRecord {
    TargetRecord::Ref(raw.parse().expect("valid ref target"))
}

struct Resources {
    project: Uuid,
    folder: Uuid,
    document: Uuid,
    board: Uuid,
    task: Uuid,
}

async fn seed_resources(db: &TestDb, workspace: Uuid, owner: Uuid, prefix: &str) -> Resources {
    let project = Uuid::now_v7();
    let folder = Uuid::now_v7();
    let document = Uuid::now_v7();
    let board = Uuid::now_v7();
    let column = Uuid::now_v7();
    let task = Uuid::now_v7();

    exec(
        db,
        format!(
            "INSERT INTO acta.projects (id, workspace_id, name, slug, task_prefix, next_task_number, \
                 visibility, created_by_user_id, created_at, updated_at) \
             VALUES ('{project}', '{workspace}', '{prefix}', '{prefix}', '{prefix}', 10, 'private', \
                 '{owner}', now(), now()); \
             INSERT INTO acta.folders (id, workspace_id, project_id, parent_folder_id, name, \
                 created_by_user_id, created_at, updated_at) \
             VALUES ('{folder}', '{workspace}', '{project}', NULL, 'Folder', '{owner}', now(), now()); \
             INSERT INTO acta.documents (id, workspace_id, project_id, folder_id, title, \
                 created_by_user_id, created_at, updated_at) \
             VALUES ('{document}', '{workspace}', '{project}', '{folder}', 'Doc', '{owner}', now(), now()); \
             INSERT INTO acta.boards (id, workspace_id, project_id, folder_id, name, created_by_user_id, \
                 created_at, updated_at) \
             VALUES ('{board}', '{workspace}', '{project}', NULL, 'Board', '{owner}', now(), now()); \
             INSERT INTO acta.board_columns (id, workspace_id, board_id, name, position_key, \
                 created_by_user_id, created_at, updated_at) \
             VALUES ('{column}', '{workspace}', '{board}', 'Todo', 'a0', '{owner}', now(), now()); \
             INSERT INTO acta.tasks (id, workspace_id, project_id, board_id, column_id, \
                 parent_task_id, readable_id, title, position_key, created_by_user_id, \
                 created_at, updated_at) \
             VALUES ('{task}', '{workspace}', '{project}', '{board}', '{column}', NULL, \
                 '{prefix}-1', 'Task', 'a0', '{owner}', now(), now())"
        ),
    )
    .await;

    Resources {
        project,
        folder,
        document,
        board,
        task,
    }
}

async fn insert_document(
    db: &TestDb,
    workspace: Uuid,
    project: Option<Uuid>,
    folder: Option<Uuid>,
    owner: Uuid,
    deleted: bool,
) -> Uuid {
    let id = Uuid::now_v7();
    let project_value = project.map_or_else(|| "NULL".to_string(), |id| format!("'{id}'"));
    let folder_value = folder.map_or_else(|| "NULL".to_string(), |id| format!("'{id}'"));
    let deleted_value = if deleted { "now()" } else { "NULL" };
    exec(
        db,
        format!(
            "INSERT INTO acta.documents (id, workspace_id, project_id, folder_id, title, \
                 created_by_user_id, created_at, updated_at, deleted_at) \
             VALUES ('{id}', '{workspace}', {project_value}, {folder_value}, 'Doc {id}', \
                 '{owner}', now(), now(), {deleted_value})"
        ),
    )
    .await;
    id
}

async fn insert_saved_search(db: &TestDb, workspace: Uuid, owner: Uuid, name: &str) -> Uuid {
    let id = Uuid::now_v7();
    exec(
        db,
        format!(
            "INSERT INTO acta.saved_searches (id, workspace_id, name, query, owner_user_id, \
                 created_at, updated_at) \
             VALUES ('{id}', '{workspace}', '{name}', 'text', '{owner}', now(), now())"
        ),
    )
    .await;
    id
}

async fn insert_task_view(db: &TestDb, workspace: Uuid, owner: Uuid, name: &str) -> Uuid {
    let id = Uuid::now_v7();
    exec(
        db,
        format!(
            "INSERT INTO acta.task_views (id, workspace_id, name, filters, owner_user_id, \
                 created_at, updated_at) \
             VALUES ('{id}', '{workspace}', '{name}', '{{}}', '{owner}', now(), now())"
        ),
    )
    .await;
    id
}

async fn insert_attachment(
    db: &TestDb,
    workspace: Uuid,
    document: Option<Uuid>,
    comment: Option<Uuid>,
    owner: Uuid,
) -> Uuid {
    let id = Uuid::now_v7();
    let document_value = document.map_or_else(|| "NULL".to_string(), |id| format!("'{id}'"));
    let comment_value = comment.map_or_else(|| "NULL".to_string(), |id| format!("'{id}'"));
    exec(
        db,
        format!(
            "INSERT INTO acta.attachments (id, workspace_id, document_id, comment_id, file_name, \
                 content_type, size_bytes, sha256, created_by_user_id, created_at, updated_at) \
             VALUES ('{id}', '{workspace}', {document_value}, {comment_value}, 'file.txt', \
                 'text/plain', 3, 'abc', '{owner}', now(), now())"
        ),
    )
    .await;
    id
}

async fn insert_document_comment(
    db: &TestDb,
    workspace: Uuid,
    document: Uuid,
    owner: Uuid,
) -> Uuid {
    let id = Uuid::now_v7();
    exec(
        db,
        format!(
            "INSERT INTO acta.comments (id, workspace_id, document_id, body, created_by_user_id, \
                 created_at, updated_at) \
             VALUES ('{id}', '{workspace}', '{document}', 'body', '{owner}', now(), now())"
        ),
    )
    .await;
    id
}

async fn seed_key(
    db: &TestDb,
    creator: Uuid,
    kind: ApiKeyKind,
    name: &str,
) -> (atlas_core::principal::ApiKeyId, PrincipalId) {
    let key = PgApiKeyRepo::create_for_user_in_with_kind(
        db.conn(),
        UserId(creator),
        kind,
        NewApiKey {
            name: name.to_string(),
            token_hash: format!("hash-{}", Uuid::now_v7()),
            type_: ApiKeyType::Agent,
            expires_at: None,
            scopes: Capability::ALL.to_vec(),
        },
    )
    .await
    .expect("seed api key");
    let principal = api_key_principal(db.conn(), key.id)
        .await
        .expect("key principal query")
        .expect("key principal");

    (key.id, principal)
}

async fn reachable(state: &AppState, principal: Principal) -> Vec<Uuid> {
    let mut ids: Vec<Uuid> = reachable_workspaces(state, principal)
        .await
        .expect("reachable workspaces")
        .into_iter()
        .map(|workspace| workspace.id.0)
        .collect();
    ids.sort();
    ids
}

async fn v1_list(client: &atlas_client::AtlasClient) -> Vec<Uuid> {
    let workspaces = client
        .acta()
        .list_workspaces()
        .await
        .expect("V1 list_workspaces");
    sorted(workspaces.into_iter().map(|workspace| workspace.id))
}

fn sorted(ids: impl IntoIterator<Item = Uuid>) -> Vec<Uuid> {
    let mut ids: Vec<Uuid> = ids.into_iter().collect();
    ids.sort();
    ids
}

fn lcg_next(state: &mut u64) -> usize {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    (*state >> 33) as usize
}

#[tokio::test]
async fn membership_roles_and_root_reach_while_system_admin_has_no_implicit_reach() {
    let db = TestDb::create().await.expect("TestDb::create");
    let state = AppState::for_test(db.conn().clone()).await.expect("state");
    let ws_one = seed_workspace(&db, "reach-ws-one").await;
    let ws_two = seed_workspace(&db, "reach-ws-two").await;
    let deleted = seed_workspace(&db, "reach-ws-deleted").await;
    soft_delete_workspace(&db, deleted).await;

    let member = seed_user(&db, "member", false, false).await;
    let owner = seed_user(&db, "owner", false, false).await;
    let admin = seed_user(&db, "admin", false, false).await;
    let root = seed_user(&db, "root", true, false).await;
    let sysadmin = seed_user(&db, "sysadmin", false, true).await;

    add_member(&db, ws_one, member, "member").await;
    add_member(&db, ws_one, owner, "owner").await;
    add_member(&db, ws_one, admin, "admin").await;
    add_member(&db, ws_two, sysadmin, "member").await;

    // S7: the projection is not read; a projection row without a membership
    // must not list a workspace, and a missing projection row must not hide one.
    exec(
        &db,
        format!(
            "INSERT INTO acta.workspace_members (workspace_id, principal_id, role, source, updated_at) \
             VALUES ('{ws_two}', '{member}', 'member', 'test', now())"
        ),
    )
    .await;

    assert_eq!(
        reachable(&state, Principal::User(UserId(member))).await,
        vec![ws_one]
    );
    assert_eq!(
        reachable(&state, Principal::User(UserId(owner))).await,
        vec![ws_one]
    );
    assert_eq!(
        reachable(&state, Principal::User(UserId(admin))).await,
        vec![ws_one]
    );
    assert_eq!(
        reachable(&state, Principal::User(UserId(root))).await,
        sorted([ws_one, ws_two])
    );
    assert_eq!(
        reachable(&state, Principal::User(UserId(sysadmin))).await,
        vec![ws_two],
        "a system admin gets no implicit reach, only its membership"
    );
}

#[tokio::test]
async fn guest_grants_inside_a_workspace_reach_it_and_live_rows_decide_targets() {
    let db = TestDb::create().await.expect("TestDb::create");
    let state = AppState::for_test(db.conn().clone()).await.expect("state");
    let workspace = seed_workspace(&db, "reach-grants").await;
    let other = seed_workspace(&db, "reach-other").await;
    let owner = seed_user(&db, "grant-owner", false, false).await;
    let resources = seed_resources(&db, workspace, owner, "RG").await;

    let direct = [
        (format!("acta::workspace::{workspace}"), workspace),
        (
            format!("acta::project::{}", resources.project),
            resources.project,
        ),
        (
            format!("acta::folder::{}", resources.folder),
            resources.folder,
        ),
        (
            format!("acta::document::{}", resources.document),
            resources.document,
        ),
        (format!("acta::board::{}", resources.board), resources.board),
        (format!("acta::task::{}", resources.task), resources.task),
    ];
    for (index, (target, _)) in direct.iter().enumerate() {
        let guest = seed_user(&db, &format!("direct-guest-{index}"), false, false).await;
        grant(
            &db,
            SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(guest))),
            ref_target(target),
            builtin("viewer"),
        )
        .await;
        assert_eq!(
            reachable(&state, Principal::User(UserId(guest))).await,
            vec![workspace],
            "direct grant on {target}"
        );
    }

    let grouped = seed_user(&db, "grouped-guest", false, false).await;
    let group = PgGroupRepo {
        conn: db.conn().clone(),
    }
    .create(NewGroup {
        workspace_id: WorkspaceScope(workspace),
        name: "readers".to_string(),
        created_by: UserId(owner),
    })
    .await
    .expect("seed group");
    exec(
        &db,
        format!(
            "INSERT INTO custos.group_members (group_id, user_id, created_at) \
             VALUES ('{}', '{grouped}', now())",
            group.id.0
        ),
    )
    .await;
    grant(
        &db,
        SubjectRecord::Group(group.id),
        ref_target(&format!("acta::folder::{}", resources.folder)),
        builtin("viewer"),
    )
    .await;
    assert_eq!(
        reachable(&state, Principal::User(UserId(grouped))).await,
        vec![workspace],
        "group grant reaches through confirmed membership"
    );

    let no_read = seed_user(&db, "update-only-guest", false, false).await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(no_read))),
        ref_target(&format!("acta::document::{}", resources.document)),
        GrantAuthority::Actions(vec![action("acta::document::update")]),
    )
    .await;
    assert!(
        reachable(&state, Principal::User(UserId(no_read)))
            .await
            .is_empty(),
        "a grant that confers no read action lists no workspace"
    );

    let path_guest = seed_user(&db, "path-guest", false, false).await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(path_guest))),
        TargetRecord::Path(
            format!(
                "acta::workspace::{workspace}/project::{}",
                resources.project
            )
            .parse()
            .expect("path"),
        ),
        builtin("viewer"),
    )
    .await;
    assert_eq!(
        reachable(&state, Principal::User(UserId(path_guest))).await,
        vec![workspace],
        "a path grant on a live project reaches its workspace"
    );

    let selector_guest = seed_user(&db, "selector-guest", false, false).await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(
            selector_guest,
        ))),
        TargetRecord::Selector(
            format!(
                "acta::workspace::{workspace}/project::{}/folder::{}/**",
                resources.project, resources.folder
            )
            .parse()
            .expect("selector"),
        ),
        builtin("viewer"),
    )
    .await;
    assert_eq!(
        reachable(&state, Principal::User(UserId(selector_guest))).await,
        vec![workspace],
        "a selector grant matching live descendants reaches its workspace"
    );

    let deleted_guest = seed_user(&db, "deleted-guest", false, false).await;
    let deleted_doc =
        insert_document(&db, workspace, Some(resources.project), None, owner, true).await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(
            deleted_guest,
        ))),
        ref_target(&format!("acta::document::{deleted_doc}")),
        builtin("viewer"),
    )
    .await;
    assert!(
        reachable(&state, Principal::User(UserId(deleted_guest)))
            .await
            .is_empty(),
        "a grant on a deleted resource lists no workspace"
    );

    let moved_guest = seed_user(&db, "moved-guest", false, false).await;
    let other_owner = seed_user(&db, "other-owner", false, false).await;
    let other_resources = seed_resources(&db, other, other_owner, "RO").await;
    let moved_doc =
        insert_document(&db, workspace, Some(resources.project), None, owner, false).await;
    exec(
        &db,
        format!(
            "UPDATE acta.documents SET workspace_id = '{other}', project_id = '{}', folder_id = NULL \
             WHERE id = '{moved_doc}'",
            other_resources.project
        ),
    )
    .await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(
            moved_guest,
        ))),
        ref_target(&format!("acta::document::{moved_doc}")),
        builtin("viewer"),
    )
    .await;
    assert_eq!(
        reachable(&state, Principal::User(UserId(moved_guest))).await,
        vec![other],
        "a ref grant follows a moved resource to its live workspace"
    );

    let stale_path_guest = seed_user(&db, "stale-path-guest", false, false).await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(
            stale_path_guest,
        ))),
        TargetRecord::Path(
            format!(
                "acta::workspace::{workspace}/project::{}/document::{moved_doc}",
                resources.project
            )
            .parse()
            .expect("path"),
        ),
        builtin("viewer"),
    )
    .await;
    assert!(
        reachable(&state, Principal::User(UserId(stale_path_guest)))
            .await
            .is_empty(),
        "a path grant matching no live current path lists no workspace"
    );
}

#[tokio::test]
async fn enforced_denies_remove_workspaces() {
    let db = TestDb::create().await.expect("TestDb::create");
    let state = AppState::for_test(db.conn().clone())
        .await
        .expect("state")
        .with_deny_mode(DenyModeConfig::Enforced)
        .expect("enforced state");
    let denied_ws = seed_workspace(&db, "deny-ws").await;
    let open_ws = seed_workspace(&db, "open-ws").await;
    let owner = seed_user(&db, "deny-owner", false, false).await;
    let member = seed_user(&db, "deny-member", false, false).await;
    add_member(&db, denied_ws, member, "member").await;
    add_member(&db, open_ws, member, "member").await;
    deny(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(member))),
        ref_target(&format!("acta::workspace::{denied_ws}")),
        vec![action("acta::workspace::read")],
    )
    .await;
    assert_eq!(
        reachable(&state, Principal::User(UserId(member))).await,
        vec![open_ws],
        "an enforced deny on the workspace removes it even from membership"
    );

    let guest = seed_user(&db, "deny-guest", false, false).await;
    let resources = seed_resources(&db, denied_ws, owner, "DG").await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(guest))),
        ref_target(&format!("acta::document::{}", resources.document)),
        builtin("viewer"),
    )
    .await;
    deny(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(guest))),
        ref_target(&format!("acta::document::{}", resources.document)),
        vec![action("acta::document::read")],
    )
    .await;
    assert!(
        reachable(&state, Principal::User(UserId(guest)))
            .await
            .is_empty(),
        "an enforced deny removes the only readable resource"
    );
}

#[tokio::test]
async fn denies_of_other_readable_kinds_keep_membership_but_workspace_read_deny_removes_it() {
    let db = TestDb::create().await.expect("TestDb::create");
    let state = AppState::for_test(db.conn().clone())
        .await
        .expect("state")
        .with_deny_mode(DenyModeConfig::Enforced)
        .expect("enforced state");
    let webhook_ws = seed_workspace(&db, "deny-webhook-ws").await;
    let task_ws = seed_workspace(&db, "deny-task-ws").await;
    let workspace_ws = seed_workspace(&db, "deny-workspace-ws").await;
    let project_ws = seed_workspace(&db, "deny-project-ws").await;
    let owner = seed_user(&db, "deny-kind-owner", false, false).await;
    let member = seed_user(&db, "deny-kind-member", false, false).await;
    add_member(&db, webhook_ws, member, "member").await;
    add_member(&db, task_ws, member, "member").await;
    add_member(&db, workspace_ws, member, "member").await;
    deny(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(member))),
        ref_target(&format!("acta::workspace::{webhook_ws}")),
        vec![action("acta::webhook::read")],
    )
    .await;
    deny(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(member))),
        ref_target(&format!("acta::workspace::{task_ws}")),
        vec![action("acta::task::read")],
    )
    .await;
    deny(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(member))),
        ref_target(&format!("acta::workspace::{workspace_ws}")),
        vec![action("acta::workspace::read")],
    )
    .await;
    assert_eq!(
        reachable(&state, Principal::User(UserId(member))).await,
        sorted([webhook_ws, task_ws]),
        "denies of other readable kinds do not remove membership; workspace::read does"
    );

    let granted = seed_user(&db, "deny-kind-granted", false, false).await;
    let resources = seed_resources(&db, project_ws, owner, "DP").await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(granted))),
        ref_target(&format!("acta::project::{}", resources.project)),
        builtin("viewer"),
    )
    .await;
    deny(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(granted))),
        ref_target(&format!("acta::workspace::{project_ws}")),
        vec![action("acta::workspace::read")],
    )
    .await;
    assert_eq!(
        reachable(&state, Principal::User(UserId(granted))).await,
        vec![project_ws],
        "a workspace::read deny does not remove a project-grant branch"
    );
}

#[tokio::test]
async fn disabled_and_missing_users_answer_unauthorized() {
    let db = TestDb::create().await.expect("TestDb::create");
    let state = AppState::for_test(db.conn().clone()).await.expect("state");
    let disabled = seed_user(&db, "disabled-caller", false, false).await;
    exec(
        &db,
        format!("UPDATE custos.users SET disabled_at = now() WHERE id = '{disabled}'"),
    )
    .await;

    assert!(matches!(
        reachable_workspaces(&state, Principal::User(UserId(disabled))).await,
        Err(ApiError::Unauthorized)
    ));
    assert!(matches!(
        reachable_workspaces(&state, Principal::User(UserId(Uuid::now_v7()))).await,
        Err(ApiError::Unauthorized)
    ));
}

#[tokio::test]
async fn api_keys_intersect_their_principal_with_the_creator_state() {
    let db = TestDb::create().await.expect("TestDb::create");
    let state = AppState::for_test(db.conn().clone()).await.expect("state");

    let ws_disjoint = seed_workspace(&db, "key-disjoint").await;
    let ws_key_only = seed_workspace(&db, "key-only").await;
    let ws_creator_only = seed_workspace(&db, "creator-only").await;
    let owner = seed_user(&db, "key-resource-owner", false, false).await;
    let key_project = seed_resources(&db, ws_disjoint, owner, "KD").await;
    let creator_project = seed_resources(&db, ws_disjoint, owner, "CD").await;
    let key_only = seed_resources(&db, ws_key_only, owner, "KO").await;

    let creator = seed_user(&db, "key-creator", false, false).await;
    add_member(&db, ws_creator_only, creator, "member").await;

    let (agent_key, agent_principal) = seed_key(&db, creator, ApiKeyKind::Agent, "agent-key").await;
    grant(
        &db,
        SubjectRecord::Principal(agent_principal),
        ref_target(&format!("acta::project::{}", key_project.project)),
        builtin("viewer"),
    )
    .await;
    grant(
        &db,
        SubjectRecord::Principal(agent_principal),
        ref_target(&format!("acta::project::{}", key_only.project)),
        builtin("viewer"),
    )
    .await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(creator))),
        ref_target(&format!("acta::project::{}", creator_project.project)),
        builtin("viewer"),
    )
    .await;
    assert!(
        reachable(&state, Principal::ApiKey(agent_key))
            .await
            .is_empty(),
        "disjoint resources in one workspace are not jointly readable"
    );
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(creator))),
        ref_target(&format!("acta::project::{}", key_project.project)),
        builtin("viewer"),
    )
    .await;
    assert_eq!(
        reachable(&state, Principal::ApiKey(agent_key)).await,
        vec![ws_disjoint],
        "a resource both the key principal and its creator read lists the workspace"
    );

    exec(
        &db,
        format!("UPDATE custos.users SET disabled_at = now() WHERE id = '{creator}'"),
    )
    .await;
    assert!(
        reachable(&state, Principal::ApiKey(agent_key))
            .await
            .is_empty(),
        "a disabled creator leaves the key with nothing"
    );

    let missing_creator = seed_user(&db, "missing-key-creator", false, false).await;
    let missing_ws = seed_workspace(&db, "missing-creator-ws").await;
    let missing_resources = seed_resources(&db, missing_ws, owner, "MC").await;
    let (missing_key, missing_principal) =
        seed_key(&db, missing_creator, ApiKeyKind::Agent, "missing-key").await;
    grant(
        &db,
        SubjectRecord::Principal(missing_principal),
        ref_target(&format!("acta::project::{}", missing_resources.project)),
        builtin("viewer"),
    )
    .await;
    exec(
        &db,
        "ALTER TABLE custos.api_keys DROP CONSTRAINT IF EXISTS api_keys_created_by_user_id_fkey"
            .to_string(),
    )
    .await;
    exec(
        &db,
        format!(
            "UPDATE custos.api_keys SET created_by_user_id = '{}' WHERE id = '{}'",
            Uuid::now_v7(),
            missing_key.0
        ),
    )
    .await;
    assert!(
        reachable(&state, Principal::ApiKey(missing_key))
            .await
            .is_empty(),
        "a missing creator leaves the key with nothing"
    );

    let root_creator = seed_user(&db, "root-creator", true, false).await;
    let root_ws = seed_workspace(&db, "root-creator-ws").await;
    let root_resources = seed_resources(&db, root_ws, owner, "RC").await;
    let (root_key, root_principal) =
        seed_key(&db, root_creator, ApiKeyKind::Agent, "root-agent-key").await;
    grant(
        &db,
        SubjectRecord::Principal(root_principal),
        ref_target(&format!("acta::project::{}", root_resources.project)),
        builtin("viewer"),
    )
    .await;
    assert_eq!(
        reachable(&state, Principal::ApiKey(root_key)).await,
        vec![root_ws],
        "a root creator does not limit the key"
    );
    let root_membership_ws = seed_workspace(&db, "root-membership-ws").await;
    add_member(&db, root_membership_ws, root_creator, "member").await;
    let (root_personal_key, _) =
        seed_key(&db, root_creator, ApiKeyKind::Personal, "root-personal-key").await;
    assert_eq!(
        reachable(&state, Principal::ApiKey(root_personal_key)).await,
        vec![root_membership_ws],
        "a root user's personal key is not root; it keeps only its own membership reach"
    );

    let sysadmin_creator = seed_user(&db, "sysadmin-creator", false, true).await;
    let sysadmin_ws = seed_workspace(&db, "sysadmin-creator-ws").await;
    let sysadmin_resources = seed_resources(&db, sysadmin_ws, owner, "SA").await;
    let (sysadmin_key, sysadmin_principal) = seed_key(
        &db,
        sysadmin_creator,
        ApiKeyKind::Agent,
        "sysadmin-agent-key",
    )
    .await;
    grant(
        &db,
        SubjectRecord::Principal(sysadmin_principal),
        ref_target(&format!("acta::project::{}", sysadmin_resources.project)),
        builtin("viewer"),
    )
    .await;
    assert!(
        reachable(&state, Principal::ApiKey(sysadmin_key))
            .await
            .is_empty(),
        "a system-admin creator has no implicit reach to bound the key with"
    );
    add_member(&db, sysadmin_ws, sysadmin_creator, "member").await;
    assert!(
        reachable(&state, Principal::ApiKey(sysadmin_key))
            .await
            .is_empty(),
        "a system-admin creator's membership alone is not a jointly readable resource"
    );
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(
            sysadmin_creator,
        ))),
        ref_target(&format!("acta::project::{}", sysadmin_resources.project)),
        builtin("viewer"),
    )
    .await;
    assert_eq!(
        reachable(&state, Principal::ApiKey(sysadmin_key)).await,
        vec![sysadmin_ws],
        "a system-admin creator limits the key to a jointly readable resource"
    );

    let personal_user = seed_user(&db, "personal-owner", false, false).await;
    let member_ws = seed_workspace(&db, "personal-member-ws").await;
    let grant_ws = seed_workspace(&db, "personal-grant-ws").await;
    let grant_resources = seed_resources(&db, grant_ws, owner, "PG").await;
    add_member(&db, member_ws, personal_user, "member").await;
    let (personal_key, personal_principal) =
        seed_key(&db, personal_user, ApiKeyKind::Personal, "personal-key").await;
    assert_eq!(personal_principal.0, personal_user);
    grant(
        &db,
        SubjectRecord::Principal(personal_principal),
        ref_target(&format!("acta::project::{}", grant_resources.project)),
        builtin("viewer"),
    )
    .await;
    assert_eq!(
        reachable(&state, Principal::ApiKey(personal_key)).await,
        sorted([member_ws, grant_ws]),
        "a personal key reaches its member and granted workspaces"
    );
    exec(
        &db,
        format!(
            "DELETE FROM acta.workspace_memberships \
             WHERE workspace_id = '{member_ws}' AND user_id = '{personal_user}'"
        ),
    )
    .await;
    assert_eq!(
        reachable(&state, Principal::ApiKey(personal_key)).await,
        vec![grant_ws],
        "a personal key whose user lost membership loses the membership workspace"
    );
    add_member(&db, member_ws, personal_user, "member").await;
    exec(
        &db,
        format!("UPDATE custos.users SET disabled_at = now() WHERE id = '{personal_user}'"),
    )
    .await;
    assert!(
        reachable(&state, Principal::ApiKey(personal_key))
            .await
            .is_empty(),
        "a disabled personal-key creator leaves it with nothing"
    );

    let missing_personal_user = seed_user(&db, "missing-personal-owner", false, false).await;
    let missing_personal_ws = seed_workspace(&db, "missing-personal-ws").await;
    add_member(&db, missing_personal_ws, missing_personal_user, "member").await;
    let (missing_personal_key, _) = seed_key(
        &db,
        missing_personal_user,
        ApiKeyKind::Personal,
        "missing-personal",
    )
    .await;
    assert_eq!(
        reachable(&state, Principal::ApiKey(missing_personal_key)).await,
        vec![missing_personal_ws]
    );
    exec(
        &db,
        format!(
            "UPDATE custos.api_keys SET created_by_user_id = '{}' WHERE id = '{}'",
            Uuid::now_v7(),
            missing_personal_key.0
        ),
    )
    .await;
    assert!(
        reachable(&state, Principal::ApiKey(missing_personal_key))
            .await
            .is_empty(),
        "a missing personal-key creator leaves it with nothing"
    );

    let admin_personal_user = seed_user(&db, "sysadmin-personal", false, true).await;
    let admin_personal_ws = seed_workspace(&db, "sysadmin-personal-ws").await;
    add_member(&db, admin_personal_ws, admin_personal_user, "member").await;
    let (admin_personal_key, _) = seed_key(
        &db,
        admin_personal_user,
        ApiKeyKind::Personal,
        "sysadmin-personal-key",
    )
    .await;
    assert_eq!(
        reachable(&state, Principal::ApiKey(admin_personal_key)).await,
        vec![admin_personal_ws],
        "a system-admin personal key gets only its own membership reach"
    );
}

#[tokio::test]
async fn reachable_workspaces_matches_per_resource_evaluation_over_seeded_worlds() {
    let db = TestDb::create().await.expect("TestDb::create");
    let state = AppState::for_test(db.conn().clone())
        .await
        .expect("state")
        .with_deny_mode(DenyModeConfig::Enforced)
        .expect("enforced state");

    let ws_one = seed_workspace(&db, "s3-world-one").await;
    let ws_two = seed_workspace(&db, "s3-world-two").await;
    let owner = seed_user(&db, "s3-owner", false, false).await;
    let ws_key = seed_workspace(&db, "s3-world-key").await;
    let r1 = seed_resources(&db, ws_one, owner, "S3A").await;
    let r2 = seed_resources(&db, ws_two, owner, "S3B").await;
    let key_project = seed_resources(&db, ws_key, owner, "S3C").await;
    let creator_project = seed_resources(&db, ws_key, owner, "S3D").await;
    let saved = insert_saved_search(&db, ws_one, owner, "saved").await;
    let view = insert_task_view(&db, ws_two, owner, "view").await;
    let attachment = insert_attachment(&db, ws_one, Some(r1.document), None, owner).await;
    let comment = insert_document_comment(&db, ws_one, r1.document, owner).await;
    let comment_attachment = insert_attachment(&db, ws_one, None, Some(comment), owner).await;

    let member = seed_user(&db, "s3-member", false, false).await;
    add_member(&db, ws_one, member, "member").await;
    deny(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(member))),
        ref_target(&format!("acta::workspace::{ws_one}")),
        vec![action("acta::webhook::read"), action("acta::task::read")],
    )
    .await;
    let guest = seed_user(&db, "s3-guest", false, false).await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(guest))),
        ref_target(&format!("acta::project::{}", r2.project)),
        builtin("viewer"),
    )
    .await;
    deny(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(guest))),
        ref_target(&format!("acta::workspace::{ws_two}")),
        vec![action("acta::webhook::read"), action("acta::task::read")],
    )
    .await;
    let workspace_deny_member = seed_user(&db, "s3-workspace-deny-member", false, false).await;
    add_member(&db, ws_one, workspace_deny_member, "member").await;
    deny(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(
            workspace_deny_member,
        ))),
        ref_target(&format!("acta::workspace::{ws_one}")),
        vec![action("acta::workspace::read")],
    )
    .await;
    let workspace_deny_granted = seed_user(&db, "s3-workspace-deny-granted", false, false).await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(
            workspace_deny_granted,
        ))),
        ref_target(&format!("acta::project::{}", r1.project)),
        builtin("viewer"),
    )
    .await;
    deny(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(
            workspace_deny_granted,
        ))),
        ref_target(&format!("acta::workspace::{ws_one}")),
        vec![action("acta::workspace::read")],
    )
    .await;
    let grouped = seed_user(&db, "s3-grouped", false, false).await;
    let group = PgGroupRepo {
        conn: db.conn().clone(),
    }
    .create(NewGroup {
        workspace_id: WorkspaceScope(ws_one),
        name: "s3-readers".to_string(),
        created_by: UserId(owner),
    })
    .await
    .expect("seed group");
    exec(
        &db,
        format!(
            "INSERT INTO custos.group_members (group_id, user_id, created_at) \
             VALUES ('{}', '{grouped}', now())",
            group.id.0
        ),
    )
    .await;
    grant(
        &db,
        SubjectRecord::Group(group.id),
        ref_target(&format!("acta::board::{}", r1.board)),
        builtin("viewer"),
    )
    .await;
    let selector_user = seed_user(&db, "s3-selector", false, false).await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(
            selector_user,
        ))),
        TargetRecord::Selector(
            format!("acta::workspace::{ws_two}/project::{}/**", r2.project)
                .parse()
                .expect("selector"),
        ),
        builtin("viewer"),
    )
    .await;
    let denied = seed_user(&db, "s3-denied", false, false).await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(denied))),
        ref_target(&format!("acta::document::{}", r1.document)),
        builtin("viewer"),
    )
    .await;
    deny(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(denied))),
        ref_target(&format!("acta::document::{}", r1.document)),
        vec![action("acta::document::read")],
    )
    .await;
    let child_attachment_user = seed_user(&db, "s3-attachment", false, false).await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(
            child_attachment_user,
        ))),
        ref_target(&format!("acta::attachment::{attachment}")),
        builtin("viewer"),
    )
    .await;
    let comment_attachment_user = seed_user(&db, "s3-comment-attachment", false, false).await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(
            comment_attachment_user,
        ))),
        ref_target(&format!("acta::attachment::{comment_attachment}")),
        builtin("viewer"),
    )
    .await;
    let blocked_attachment_user = seed_user(&db, "s3-blocked-attachment", false, false).await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(
            blocked_attachment_user,
        ))),
        ref_target(&format!("acta::comment::{comment}")),
        builtin("viewer"),
    )
    .await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(
            blocked_attachment_user,
        ))),
        ref_target(&format!("acta::attachment::{comment_attachment}")),
        GrantAuthority::Actions(vec![action("acta::document::update")]),
    )
    .await;
    let saved_user = seed_user(&db, "s3-saved", false, false).await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(saved_user))),
        ref_target(&format!("acta::saved_search::{saved}")),
        builtin("viewer"),
    )
    .await;
    let view_user = seed_user(&db, "s3-view", false, false).await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(view_user))),
        ref_target(&format!("acta::task_view::{view}")),
        builtin("viewer"),
    )
    .await;
    let root = seed_user(&db, "s3-root", true, false).await;
    let sysadmin = seed_user(&db, "s3-sysadmin", false, true).await;
    let key_creator = seed_user(&db, "s3-key-creator", false, false).await;
    let (disjoint_key, disjoint_principal) =
        seed_key(&db, key_creator, ApiKeyKind::Agent, "s3-disjoint-key").await;
    grant(
        &db,
        SubjectRecord::Principal(disjoint_principal),
        ref_target(&format!("acta::project::{}", key_project.project)),
        builtin("viewer"),
    )
    .await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(
            key_creator,
        ))),
        ref_target(&format!("acta::project::{}", creator_project.project)),
        builtin("viewer"),
    )
    .await;
    let shared_creator = seed_user(&db, "s3-shared-creator", false, false).await;
    let (shared_key, shared_principal) =
        seed_key(&db, shared_creator, ApiKeyKind::Agent, "s3-shared-key").await;
    grant(
        &db,
        SubjectRecord::Principal(shared_principal),
        ref_target(&format!("acta::project::{}", key_project.project)),
        builtin("viewer"),
    )
    .await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(
            shared_creator,
        ))),
        ref_target(&format!("acta::project::{}", key_project.project)),
        builtin("viewer"),
    )
    .await;

    let resources = vec![
        (
            format!("acta::workspace::{ws_one}"),
            action("acta::workspace::read"),
            ws_one,
        ),
        (
            format!("acta::workspace::{ws_two}"),
            action("acta::workspace::read"),
            ws_two,
        ),
        (
            format!("acta::workspace::{ws_key}"),
            action("acta::workspace::read"),
            ws_key,
        ),
        (
            format!("acta::project::{}", key_project.project),
            action("acta::project::read"),
            ws_key,
        ),
        (
            format!("acta::project::{}", creator_project.project),
            action("acta::project::read"),
            ws_key,
        ),
        (
            format!("acta::project::{}", r1.project),
            action("acta::project::read"),
            ws_one,
        ),
        (
            format!("acta::folder::{}", r1.folder),
            action("acta::folder::read"),
            ws_one,
        ),
        (
            format!("acta::document::{}", r1.document),
            action("acta::document::read"),
            ws_one,
        ),
        (
            format!("acta::board::{}", r1.board),
            action("acta::board::read"),
            ws_one,
        ),
        (
            format!("acta::task::{}", r1.task),
            action("acta::task::read"),
            ws_one,
        ),
        (
            format!("acta::saved_search::{saved}"),
            action("acta::saved_search::read"),
            ws_one,
        ),
        (
            format!("acta::attachment::{attachment}"),
            action("acta::attachment::read"),
            ws_one,
        ),
        (
            format!("acta::attachment::{comment_attachment}"),
            action("acta::attachment::read"),
            ws_one,
        ),
        (
            format!("acta::project::{}", r2.project),
            action("acta::project::read"),
            ws_two,
        ),
        (
            format!("acta::folder::{}", r2.folder),
            action("acta::folder::read"),
            ws_two,
        ),
        (
            format!("acta::document::{}", r2.document),
            action("acta::document::read"),
            ws_two,
        ),
        (
            format!("acta::board::{}", r2.board),
            action("acta::board::read"),
            ws_two,
        ),
        (
            format!("acta::task::{}", r2.task),
            action("acta::task::read"),
            ws_two,
        ),
        (
            format!("acta::task_view::{view}"),
            action("acta::task_view::read"),
            ws_two,
        ),
    ];

    let user_context = |user: Uuid, is_root: bool| ActorContext {
        principal: PrincipalId::from(UserId(user)),
        is_root,
        ceiling: Ceiling::Unrestricted,
        limit: None,
        full_authority: false,
    };
    let active_limit = |user: Uuid| {
        Some(LimitingPrincipal::Active {
            principal: PrincipalId::from(UserId(user)),
            is_root: false,
        })
    };
    let key_ceiling = api_key_ceiling(&Capability::ALL);
    let actors: Vec<(&str, ActorContext, Principal)> = vec![
        (
            "member",
            user_context(member, false),
            Principal::User(UserId(member)),
        ),
        (
            "guest",
            user_context(guest, false),
            Principal::User(UserId(guest)),
        ),
        (
            "grouped",
            user_context(grouped, false),
            Principal::User(UserId(grouped)),
        ),
        (
            "selector",
            user_context(selector_user, false),
            Principal::User(UserId(selector_user)),
        ),
        (
            "denied",
            user_context(denied, false),
            Principal::User(UserId(denied)),
        ),
        (
            "workspace-deny-member",
            user_context(workspace_deny_member, false),
            Principal::User(UserId(workspace_deny_member)),
        ),
        (
            "workspace-deny-granted",
            user_context(workspace_deny_granted, false),
            Principal::User(UserId(workspace_deny_granted)),
        ),
        (
            "child-attachment",
            user_context(child_attachment_user, false),
            Principal::User(UserId(child_attachment_user)),
        ),
        (
            "comment-attachment",
            user_context(comment_attachment_user, false),
            Principal::User(UserId(comment_attachment_user)),
        ),
        (
            "blocked-attachment",
            user_context(blocked_attachment_user, false),
            Principal::User(UserId(blocked_attachment_user)),
        ),
        (
            "saved",
            user_context(saved_user, false),
            Principal::User(UserId(saved_user)),
        ),
        (
            "view",
            user_context(view_user, false),
            Principal::User(UserId(view_user)),
        ),
        (
            "root",
            user_context(root, true),
            Principal::User(UserId(root)),
        ),
        (
            "sysadmin",
            user_context(sysadmin, false),
            Principal::User(UserId(sysadmin)),
        ),
        (
            "disjoint-key",
            ActorContext {
                principal: disjoint_principal,
                is_root: false,
                ceiling: key_ceiling.clone(),
                limit: active_limit(key_creator),
                full_authority: false,
            },
            Principal::ApiKey(disjoint_key),
        ),
        (
            "shared-key",
            ActorContext {
                principal: shared_principal,
                is_root: false,
                ceiling: key_ceiling,
                limit: active_limit(shared_creator),
                full_authority: false,
            },
            Principal::ApiKey(shared_key),
        ),
    ];
    let expected_membership = |name: &str| -> Vec<Uuid> {
        match name {
            "member" => vec![ws_one],
            "root" => sorted([ws_one, ws_two, ws_key]),
            _ => Vec::new(),
        }
    };

    for (name, actor, principal) in actors {
        let mut expected: BTreeSet<Uuid> = expected_membership(name).into_iter().collect();
        if actor.is_root {
            expected.extend([ws_one, ws_two, ws_key]);
        } else {
            for (target, read_action, workspace) in &resources {
                let resource: ResourceRef = target.parse().expect("resource ref");
                let evaluated = AuthorizationService::authorize(
                    &state.authorization,
                    &actor,
                    read_action,
                    &resource,
                )
                .await
                .expect("authorize");
                if evaluated.decision == Decision::Allowed {
                    expected.insert(*workspace);
                }
            }
        }
        let actual: BTreeSet<Uuid> = reachable(&state, principal).await.into_iter().collect();
        assert_eq!(actual, expected, "S3 consistency for {name}");
    }

    let target_pool: Vec<TargetRecord> = vec![
        ref_target(&format!("acta::workspace::{ws_one}")),
        ref_target(&format!("acta::workspace::{ws_two}")),
        ref_target(&format!("acta::project::{}", r1.project)),
        ref_target(&format!("acta::project::{}", r2.project)),
        ref_target(&format!("acta::folder::{}", r1.folder)),
        ref_target(&format!("acta::document::{}", r1.document)),
        ref_target(&format!("acta::board::{}", r1.board)),
        ref_target(&format!("acta::task::{}", r1.task)),
        ref_target(&format!("acta::saved_search::{saved}")),
        ref_target(&format!("acta::task_view::{view}")),
        ref_target(&format!("acta::attachment::{attachment}")),
        ref_target(&format!("acta::attachment::{comment_attachment}")),
        ref_target(&format!("acta::comment::{comment}")),
        TargetRecord::Path(
            format!(
                "acta::workspace::{ws_one}/project::{}/folder::{}",
                r1.project, r1.folder
            )
            .parse()
            .expect("path target"),
        ),
        TargetRecord::Path(
            format!("acta::workspace::{ws_two}/project::{}", r2.project)
                .parse()
                .expect("path target"),
        ),
        TargetRecord::Selector(
            format!("acta::workspace::{ws_one}/project::{}/**", r1.project)
                .parse()
                .expect("selector target"),
        ),
        TargetRecord::Selector("acta::**".parse().expect("selector target")),
        TargetRecord::Selector("acta::*".parse().expect("selector target")),
    ];
    let mut random_state = 0x5e2_u64;
    for index in 0..6 {
        let user = seed_user(&db, &format!("s3-random-{index}"), false, false).await;
        let is_member = lcg_next(&mut random_state).is_multiple_of(2);
        if is_member {
            add_member(&db, ws_one, user, "member").await;
        }
        let grants = 1 + lcg_next(&mut random_state) % 4;
        for _ in 0..grants {
            let allow = &target_pool[lcg_next(&mut random_state) % target_pool.len()];
            grant(
                &db,
                SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(user))),
                allow.clone(),
                builtin("viewer"),
            )
            .await;
            if lcg_next(&mut random_state).is_multiple_of(3) {
                let block = &target_pool[lcg_next(&mut random_state) % target_pool.len()];
                grant(
                    &db,
                    SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(
                        user,
                    ))),
                    block.clone(),
                    GrantAuthority::Actions(vec![action("acta::document::update")]),
                )
                .await;
            }
        }
        if lcg_next(&mut random_state).is_multiple_of(3) {
            let denied = &target_pool[lcg_next(&mut random_state) % target_pool.len()];
            deny(
                &db,
                SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(user))),
                denied.clone(),
                vec![action("acta::document::read")],
            )
            .await;
        }
        let actor = user_context(user, false);
        let mut expected: BTreeSet<Uuid> = BTreeSet::new();
        if is_member {
            expected.insert(ws_one);
        }
        for (target, read_action, workspace) in &resources {
            let resource: ResourceRef = target.parse().expect("resource ref");
            let evaluated = AuthorizationService::authorize(
                &state.authorization,
                &actor,
                read_action,
                &resource,
            )
            .await
            .expect("authorize");
            if evaluated.decision == Decision::Allowed {
                expected.insert(*workspace);
            }
        }
        let actual: BTreeSet<Uuid> = reachable(&state, Principal::User(UserId(user)))
            .await
            .into_iter()
            .collect();
        assert_eq!(actual, expected, "S3 consistency for random actor {index}");
    }
}

#[tokio::test]
async fn v1_parity_names_the_system_admin_and_grant_only_guest_differences() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let state = AppState::for_test(db.conn().clone()).await.expect("state");

    let (owner_client, ws_one, owner) =
        support::login_user_with_workspace(&server, &db, "parity-owner").await;
    let ws_two = seed_workspace(&db, "parity-ws-two").await;
    let owner_id = owner.id.0;
    let project_two = seed_resources(&db, ws_two, owner_id, "PT").await.project;

    let (member_client, member) = support::login_user(&server, &db, "parity-member").await;
    add_member(&db, ws_one.id.0, member.id.0, "member").await;
    let (guest_client, guest) = support::login_user(&server, &db, "parity-guest").await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(guest.id)),
        ref_target(&format!("acta::project::{project_two}")),
        builtin("viewer"),
    )
    .await;
    let (sysadmin_client, sysadmin) = support::login_system_admin(&server, &db).await;
    let root_client = support::login_root_user(&server, &db).await;
    let root_id = {
        let rows = db
            .conn()
            .query_all_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT id FROM custos.users WHERE is_root = true",
            ))
            .await
            .expect("root id query");
        rows.first()
            .expect("root row")
            .try_get::<Uuid>("", "id")
            .expect("root id")
    };

    let v1_owner = v1_list(&owner_client).await;
    let v1_member = v1_list(&member_client).await;
    let v1_guest = v1_list(&guest_client).await;
    let v1_sysadmin = v1_list(&sysadmin_client).await;
    let v1_root = v1_list(&root_client).await;

    let v2_owner = reachable(&state, Principal::User(owner.id)).await;
    let v2_member = reachable(&state, Principal::User(member.id)).await;
    let v2_guest = reachable(&state, Principal::User(guest.id)).await;
    let v2_sysadmin = reachable(&state, Principal::User(sysadmin.id)).await;
    let v2_root = reachable(&state, Principal::User(UserId(root_id))).await;

    let both = sorted([ws_one.id.0, ws_two]);
    assert_eq!(v1_owner, vec![ws_one.id.0]);
    assert_eq!(v2_owner, v1_owner);
    assert_eq!(v1_member, vec![ws_one.id.0]);
    assert_eq!(v2_member, v1_member);
    assert_eq!(v1_guest, Vec::<Uuid>::new());
    assert_eq!(v2_guest, vec![ws_two]);
    assert_eq!(v1_root, both);
    assert_eq!(v2_root, v1_root);

    let differences = vec![
        (
            "system_admin_no_implicit_reach",
            v1_sysadmin.clone(),
            v2_sysadmin.clone(),
        ),
        (
            "grant_only_guest_listed_by_v2",
            v1_guest.clone(),
            v2_guest.clone(),
        ),
    ];
    assert_eq!(
        differences,
        vec![
            (
                "system_admin_no_implicit_reach",
                both.clone(),
                Vec::<Uuid>::new()
            ),
            (
                "grant_only_guest_listed_by_v2",
                Vec::<Uuid>::new(),
                vec![ws_two]
            ),
        ],
        "every V1/V2 workspace-list difference is named with its exact ids"
    );
}

#[tokio::test]
async fn reachable_workspaces_executes_a_fixed_number_of_statements() {
    let db = TestDb::create().await.expect("TestDb::create");
    let mut measured = db.conn().clone();
    let statements = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&statements);
    measured.set_metric_callback(move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
    });
    let state = AppState::for_test(measured).await.expect("state");

    let first_ws = seed_workspace(&db, "fixed-stmt-one").await;
    let user = seed_user(&db, "fixed-stmt-user", false, false).await;
    add_member(&db, first_ws, user, "member").await;
    let owner = seed_user(&db, "fixed-stmt-owner", false, false).await;
    let first_resources = seed_resources(&db, first_ws, owner, "FS").await;
    grant(
        &db,
        SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(user))),
        ref_target(&format!("acta::project::{}", first_resources.project)),
        builtin("viewer"),
    )
    .await;

    statements.store(0, Ordering::SeqCst);
    let first = reachable(&state, Principal::User(UserId(user))).await;
    let first_count = statements.load(Ordering::SeqCst);
    assert_eq!(first, vec![first_ws]);
    assert!(first_count > 0, "no statements measured");

    for index in 0..6 {
        let extra = seed_workspace(&db, &format!("fixed-stmt-extra-{index}")).await;
        add_member(&db, extra, user, "member").await;
        let resources = seed_resources(&db, extra, owner, &format!("F{index}")).await;
        grant(
            &db,
            SubjectRecord::Principal(PrincipalId::from(atlas_core::principal::UserId(user))),
            ref_target(&format!("acta::project::{}", resources.project)),
            builtin("viewer"),
        )
        .await;
    }

    statements.store(0, Ordering::SeqCst);
    let second = reachable(&state, Principal::User(UserId(user))).await;
    let second_count = statements.load(Ordering::SeqCst);
    assert_eq!(second.len(), 7);
    assert_eq!(
        second_count, first_count,
        "statements must not grow with the number of workspaces"
    );
}

async fn assert_listed_iff_readable(
    db: &TestDb,
    state: &AppState,
    name: &str,
    kind: &str,
    id: Uuid,
) {
    let guest = seed_user(db, name, false, false).await;
    let target = format!("acta::{kind}::{id}");
    grant(
        db,
        SubjectRecord::Principal(PrincipalId::from(UserId(guest))),
        ref_target(&target),
        builtin("viewer"),
    )
    .await;
    let actor = ActorContext {
        principal: PrincipalId::from(UserId(guest)),
        is_root: false,
        ceiling: Ceiling::Unrestricted,
        limit: None,
        full_authority: false,
    };
    let resource: ResourceRef = target.parse().expect("resource ref");
    let decision = AuthorizationService::authorize(
        &state.authorization,
        &actor,
        &action(&format!("acta::{kind}::read")),
        &resource,
    )
    .await
    .expect("authorize")
    .decision;
    let listed = !reachable(state, Principal::User(UserId(guest)))
        .await
        .is_empty();
    assert_eq!(listed, decision == Decision::Allowed, "{name}: {kind}");
}

#[tokio::test]
async fn a_folder_moved_across_projects_is_listed_only_while_readable() {
    for (slug, delete_old) in [("drift-old", true), ("drift-new", false)] {
        let db = TestDb::create().await.expect("TestDb::create");
        let state = AppState::for_test(db.conn().clone()).await.expect("state");
        let owner = seed_user(&db, "drift-owner", false, false).await;
        let ws = seed_workspace(&db, slug).await;
        let old = seed_resources(&db, ws, owner, "OL").await;
        let new = seed_resources(&db, ws, owner, "NE").await;
        let attachment = insert_attachment(&db, ws, Some(old.document), None, owner).await;
        let gone = if delete_old { old.project } else { new.project };
        exec(
            &db,
            format!(
                "UPDATE acta.folders SET parent_folder_id = '{}' WHERE id = '{}'; \
                 UPDATE acta.projects SET deleted_at = now() WHERE id = '{gone}'",
                new.folder, old.folder
            ),
        )
        .await;
        for (kind, id) in [
            ("folder", old.folder),
            ("document", old.document),
            ("board", old.board),
            ("task", old.task),
            ("attachment", attachment),
        ] {
            assert_listed_iff_readable(&db, &state, &format!("{slug}-{kind}"), kind, id).await;
        }
        db.teardown().await;
    }
}

#[tokio::test]
async fn an_attachment_under_a_document_without_a_path_lists_nothing() {
    let db = TestDb::create().await.expect("TestDb::create");
    let state = AppState::for_test(db.conn().clone()).await.expect("state");
    let owner = seed_user(&db, "deep-owner", false, false).await;
    let ws = seed_workspace(&db, "deep").await;
    let r = seed_resources(&db, ws, owner, "DE").await;
    let mut parent = r.folder;
    for _ in 0..69 {
        let id = Uuid::now_v7();
        exec(
            &db,
            format!(
                "INSERT INTO acta.folders (id, workspace_id, project_id, parent_folder_id, name, \
                     created_by_user_id, created_at, updated_at) \
                 VALUES ('{id}', '{ws}', '{}', '{parent}', 'F', '{owner}', now(), now())",
                r.project
            ),
        )
        .await;
        parent = id;
    }
    let document = insert_document(&db, ws, Some(r.project), Some(parent), owner, false).await;
    let attachment = insert_attachment(&db, ws, Some(document), None, owner).await;
    assert_listed_iff_readable(&db, &state, "deep-doc", "document", document).await;
    assert_listed_iff_readable(&db, &state, "deep-att", "attachment", attachment).await;

    db.teardown().await;
}

#[tokio::test]
async fn members_visibility_grants_do_not_add_statements_per_workspace() {
    let db = TestDb::create().await.expect("TestDb::create");
    let mut measured = db.conn().clone();
    let statements = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&statements);
    measured.set_metric_callback(move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
    });
    let state = AppState::for_test(measured).await.expect("state");
    let user = seed_user(&db, "set-user", false, false).await;
    let owner = seed_user(&db, "set-owner", false, false).await;
    let mut counts = Vec::new();
    for index in 0..6 {
        let ws = seed_workspace(&db, &format!("set-{index}")).await;
        add_member(&db, ws, user, "member").await;
        let r = seed_resources(&db, ws, owner, &format!("S{index}")).await;
        let set = format!("acta::workspace::{ws}::members")
            .parse()
            .expect("members set");
        grant(
            &db,
            SubjectRecord::PrincipalSet(set),
            ref_target(&format!("acta::project::{}", r.project)),
            builtin("viewer"),
        )
        .await;
        statements.store(0, Ordering::SeqCst);
        assert_eq!(
            reachable(&state, Principal::User(UserId(user))).await.len(),
            index + 1
        );
        counts.push(statements.load(Ordering::SeqCst));
    }
    assert!(counts.iter().all(|count| *count == counts[0]), "{counts:?}");

    db.teardown().await;
}

#[tokio::test]
async fn v1_parity_names_the_api_key_differences() {
    let db = TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let state = AppState::for_test(db.conn().clone()).await.expect("state");
    let creator = seed_user(&db, "parity-creator", false, false).await;
    let ws = seed_workspace(&db, "parity-keys").await;
    add_member(&db, ws, creator, "member").await;
    let cases = [
        (
            "global_agent_keeps_creator_membership",
            ApiKeyKind::Agent,
            true,
            vec![ws],
            vec![ws],
        ),
        (
            "agent_without_grants",
            ApiKeyKind::Agent,
            false,
            vec![],
            vec![],
        ),
        (
            "personal_key_gains_membership",
            ApiKeyKind::Personal,
            false,
            vec![],
            vec![ws],
        ),
        (
            "global_personal_key",
            ApiKeyKind::Personal,
            true,
            vec![ws],
            vec![ws],
        ),
    ];
    for (name, kind, global, v1, v2) in cases {
        let (id, _) = seed_key(&db, creator, kind, name).await;
        let token = format!(
            "atlas_{}{}",
            Uuid::now_v7().simple(),
            Uuid::now_v7().simple()
        );
        let hash = atlas_server::auth::tokens::hash_token(&token);
        exec(
            &db,
            format!(
                "UPDATE custos.api_keys SET is_global = {global}, token_hash = '{hash}' \
                 WHERE id = '{}'",
                id.0
            ),
        )
        .await;
        assert_eq!(
            v1_list(&server.client().with_token(token)).await,
            v1,
            "V1 {name}"
        );
        assert_eq!(
            reachable(&state, Principal::ApiKey(id)).await,
            v2,
            "V2 {name}"
        );
    }

    db.teardown().await;
}

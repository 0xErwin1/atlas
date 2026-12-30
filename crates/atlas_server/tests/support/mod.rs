#![allow(dead_code)]

pub(crate) mod client_routes;
pub(crate) mod path;
pub(crate) mod route_matrix;
pub(crate) mod scan;
pub(crate) mod source_walk;

use atlas_acta::actor::Actor;
use atlas_acta::actor::WorkspaceCtx;
use atlas_acta::ids::WorkspaceId;
use atlas_acta_postgres::repos::boards_tasks::{PgBoardRepo, PgTaskRepo};
use atlas_acta_postgres::repos::documents::PgDocumentRepo;
use atlas_acta_postgres::repos::identity::{
    MembershipRepo, NewWorkspace, PgMembershipRepo, PgWorkspaceRepo, Workspace, WorkspaceRepo,
};
use atlas_acta_postgres::repos::workspace_core::PgPropertyDefinitionRepo;
use atlas_client::AtlasClient;
use atlas_core::error::DomainError;
use atlas_custos::entities::authorization::SubjectRecord;
use atlas_custos::entities::permissions::PermissionGrant;
use atlas_custos_postgres::repos::identity::{
    PgActivationTokenRepo, PgApiKeyRepo, PgSessionRepo, PgUserRepo,
};
use atlas_custos_postgres::repos::permissions::PgPermissionGrantRepo;
use atlas_server::{
    authz::v2_access,
    config::EnforcementMode,
    persistence::repos::{
        ApiKeyRepo, NewUser, PgFolderRepo, PgProjectRepo, User, UserRepo, api_key_principal,
    },
    state::AppState,
};
use atlas_test_db::TestDb as DatabaseFixture;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbErr, TransactionTrait};
use tokio::task::AbortHandle;

pub(crate) struct TestDb {
    fixture: DatabaseFixture,
}

impl TestDb {
    pub(crate) async fn create() -> Result<Self, DbErr> {
        Self::create_with_migration_steps(None).await
    }

    /// Creates a fresh test database and applies only the first `steps`
    /// migrations (in `Migrator::migrations()` order), or all of them when
    /// `steps` is `None`. Used to reproduce a database mid-migration, e.g. to
    /// assert a later migration's back-fill behavior against a row shaped like
    /// it existed before that migration ran.
    pub(crate) async fn create_with_migration_steps(steps: Option<u32>) -> Result<Self, DbErr> {
        let fixture = DatabaseFixture::create_with_migration_steps(steps).await?;

        Ok(Self { fixture })
    }

    /// Applies any migrations still pending against this database.
    pub(crate) async fn run_remaining_migrations(&self) -> Result<(), DbErr> {
        self.fixture.run_remaining_migrations().await
    }

    pub(crate) fn conn(&self) -> &DatabaseConnection {
        self.fixture.conn()
    }

    pub(crate) fn user_repo(&self) -> PgUserRepo {
        PgUserRepo {
            conn: self.conn().clone(),
        }
    }

    pub(crate) fn workspace_repo(&self) -> PgWorkspaceRepo {
        PgWorkspaceRepo {
            conn: self.conn().clone(),
        }
    }

    pub(crate) fn session_repo(&self) -> PgSessionRepo {
        PgSessionRepo {
            conn: self.conn().clone(),
        }
    }

    pub(crate) fn api_key_repo(&self) -> PgApiKeyRepo {
        PgApiKeyRepo {
            conn: self.conn().clone(),
        }
    }

    pub(crate) fn activation_token_repo(&self) -> PgActivationTokenRepo {
        PgActivationTokenRepo {
            conn: self.conn().clone(),
        }
    }

    pub(crate) fn membership_repo(&self) -> TestMembershipRepo {
        TestMembershipRepo {
            inner: PgMembershipRepo {
                conn: self.conn().clone(),
            },
            conn: self.conn().clone(),
        }
    }

    pub(crate) fn project_repo(&self) -> PgProjectRepo {
        PgProjectRepo {
            conn: self.conn().clone(),
        }
    }

    pub(crate) fn folder_repo(&self) -> PgFolderRepo {
        PgFolderRepo {
            conn: self.conn().clone(),
        }
    }

    pub(crate) fn doc_repo(&self) -> PgDocumentRepo {
        PgDocumentRepo::new(self.conn().clone(), 25)
    }

    pub(crate) fn property_definition_repo(&self) -> PgPropertyDefinitionRepo {
        PgPropertyDefinitionRepo {
            conn: self.conn().clone(),
        }
    }

    pub(crate) fn board_repo(&self) -> PgBoardRepo {
        PgBoardRepo::new(self.conn().clone())
    }

    pub(crate) fn task_repo(&self) -> PgTaskRepo {
        PgTaskRepo::new(self.conn().clone())
    }

    pub(crate) async fn teardown(self) {
        if let Err(error) = self.fixture.teardown().await {
            tracing::warn!(%error, "test database teardown failed");
        }
    }
}

/// Test-side membership repository: when the suite runs with the V2
/// switch on (`ATLAS_TEST_ENFORCE_AUTHORIZE=on`), test seeding writes the
/// same V2 rows the production dual-write writes, so the enforced suites run
/// on databases whose V2 rows come from the dual-write.
pub(crate) struct TestMembershipRepo {
    inner: PgMembershipRepo,
    conn: DatabaseConnection,
}

fn test_v2_registry() -> atlas_core::registry::Registry {
    atlas_core::registry::build(atlas_server::reg5::reg5_component_entries(
        atlas_server::reg5::StorageBackend::Filesystem,
    ))
    .expect("REG-5 entries build")
}

fn test_enforce_enabled() -> bool {
    std::env::var("ATLAS_TEST_ENFORCE_AUTHORIZE")
        .map(|value| value == "on")
        .unwrap_or(false)
}

pub(crate) fn test_enforce_mode() -> EnforcementMode {
    if test_enforce_enabled() {
        EnforcementMode::On
    } else {
        EnforcementMode::Off
    }
}

/// Writes the V2 members-set visibility grant a project's V1 visibility
/// stands for, when a test seeds the project directly.
pub(crate) async fn seed_project_visibility(
    db: &TestDb,
    workspace_id: atlas_acta::ids::WorkspaceId,
    project_id: atlas_acta::ids::ProjectId,
    visibility: &atlas_acta::permissions::Visibility,
    created_by: atlas_core::principal::UserId,
) {
    if test_enforce_enabled() {
        let project_ref = atlas_acta::permissions::resource_ref_codec::to_core(
            &atlas_acta::permissions::ResourceRef::Project(project_id),
            workspace_id,
        );
        v2_access::visibility_written(
            db.conn(),
            workspace_id,
            project_ref,
            visibility,
            atlas_custos::ids::PrincipalId::from(created_by),
        )
        .await
        .expect("seed project visibility grant");
    }
}

/// Writes the V2 workspace-viewer visibility grant a test-seeded visible
/// project stands for.
pub(crate) async fn seed_project_visibility_grant(
    db: &TestDb,
    workspace_id: atlas_acta::ids::WorkspaceId,
    project_id: atlas_acta::ids::ProjectId,
    created_by: atlas_core::principal::UserId,
) {
    seed_project_visibility(
        db,
        workspace_id,
        project_id,
        &atlas_acta::permissions::Visibility::Workspace(
            atlas_acta::permissions::VisibilityRole::Viewer,
        ),
        created_by,
    )
    .await;
}

async fn seed_workspace_members_grant(
    db: &TestDb,
    workspace_id: atlas_acta::ids::WorkspaceId,
    created_by: atlas_core::principal::UserId,
) {
    v2_access::workspace_members_grant_written(
        db.conn(),
        workspace_id,
        atlas_custos::ids::PrincipalId::from(created_by),
    )
    .await
    .expect("seed workspace members grant");
}

fn dual_write_error(error: atlas_server::error::ApiError) -> DomainError {
    DomainError::Internal {
        message: format!("test V2 dual-write failed: {error:?}"),
    }
}

#[async_trait::async_trait]
impl MembershipRepo for TestMembershipRepo {
    async fn add(
        &self,
        ctx: &WorkspaceCtx,
        user_id: atlas_core::principal::UserId,
        role: atlas_acta::entities::identity::MemberRole,
    ) -> Result<atlas_acta::entities::identity::WorkspaceMembership, DomainError> {
        let membership = MembershipRepo::add(&self.inner, ctx, user_id, role.clone()).await?;
        if test_enforce_enabled() {
            let registry = test_v2_registry();
            v2_access::membership_written(
                &self.conn,
                &registry,
                ctx.workspace_id,
                user_id,
                role,
                atlas_custos::ids::PrincipalId::from(user_id),
            )
            .await
            .map_err(dual_write_error)?;
        }
        Ok(membership)
    }

    async fn find(
        &self,
        ctx: &WorkspaceCtx,
        user_id: atlas_core::principal::UserId,
    ) -> Result<Option<atlas_acta::entities::identity::WorkspaceMembership>, DomainError> {
        MembershipRepo::find(&self.inner, ctx, user_id).await
    }

    async fn list(
        &self,
        ctx: &WorkspaceCtx,
    ) -> Result<Vec<atlas_acta::entities::identity::WorkspaceMembership>, DomainError> {
        MembershipRepo::list(&self.inner, ctx).await
    }

    async fn remove(
        &self,
        ctx: &WorkspaceCtx,
        user_id: atlas_core::principal::UserId,
    ) -> Result<(), DomainError> {
        MembershipRepo::remove(&self.inner, ctx, user_id).await?;
        if test_enforce_enabled() {
            v2_access::membership_removed(&self.conn, ctx.workspace_id, user_id)
                .await
                .map_err(dual_write_error)?;
        }
        Ok(())
    }

    async fn update_role(
        &self,
        ctx: &WorkspaceCtx,
        user_id: atlas_core::principal::UserId,
        role: atlas_acta::entities::identity::MemberRole,
    ) -> Result<atlas_acta::entities::identity::WorkspaceMembership, DomainError> {
        let membership =
            MembershipRepo::update_role(&self.inner, ctx, user_id, role.clone()).await?;
        if test_enforce_enabled() {
            let registry = test_v2_registry();
            v2_access::membership_written(
                &self.conn,
                &registry,
                ctx.workspace_id,
                user_id,
                role,
                atlas_custos::ids::PrincipalId::from(user_id),
            )
            .await
            .map_err(dual_write_error)?;
        }
        Ok(membership)
    }
}

/// Seeds one V1 permission grant and, when the enforced suites run, the same
/// V2 twin the production dual-write writes, in one transaction. Every suite
/// that seeds a V1 grant directly goes through this helper.
pub(crate) async fn seed_permission_grant(
    db: &TestDb,
    grant: atlas_server::authz::policy::NewPermissionGrant,
) -> PermissionGrant {
    let twin = grant.clone();
    let txn = db
        .conn()
        .begin()
        .await
        .expect("begin seed grant transaction");
    let stored = PgPermissionGrantRepo::upsert_in(&txn, grant)
        .await
        .expect("seed V1 permission grant");

    if test_enforce_enabled() {
        let subject = match (twin.user_id, twin.api_key_id, twin.group_id) {
            (Some(user), _, _) => Some(SubjectRecord::Principal(
                atlas_custos::ids::PrincipalId::from(user),
            )),
            (_, Some(key), _) => match db.api_key_repo().get_by_id(key).await.expect("load key") {
                Some(row)
                    if row.principal_kind
                        == atlas_custos::entities::principals::PrincipalKind::Agent =>
                {
                    api_key_principal(db.conn(), key)
                        .await
                        .expect("key principal")
                        .map(SubjectRecord::Principal)
                }
                _ => None,
            },
            (_, _, Some(group)) => Some(SubjectRecord::Group(group)),
            (None, None, None) => None,
        };
        let created_by = match (twin.created_by_user_id, twin.created_by_api_key_id) {
            (Some(user), _) => Some(atlas_custos::ids::PrincipalId::from(user)),
            (_, Some(key)) => api_key_principal(db.conn(), key)
                .await
                .expect("key principal"),
            (None, None) => twin.user_id.map(atlas_custos::ids::PrincipalId::from),
        }
        .or_else(|| {
            twin.group_id
                .map(|group| atlas_custos::ids::PrincipalId(group.0))
        })
        .unwrap_or_else(atlas_custos::ids::PrincipalId::new);
        if let Some(subject) = subject {
            v2_access::grant_written(&txn, subject, twin.resource_ref, twin.role, created_by)
                .await
                .expect("seed V2 grant twin");
        }
    }

    txn.commit().await.expect("commit seed grant transaction");
    stored
}

/// Marks a user as activated in the database. Test helpers use this after
/// creating a user that needs to be able to log in during a test.
pub(crate) async fn activate_user_in_db(db: &TestDb, user_id: uuid::Uuid) {
    db.conn()
        .execute_unprepared(&format!(
            "UPDATE custos.users SET activated_at = now() WHERE id = '{user_id}'"
        ))
        .await
        .expect("activate user");
}

pub(crate) async fn seed_workspace(db: &TestDb, username: &str) -> (Workspace, User) {
    use atlas_acta::entities::identity::MemberRole;

    let user_repo = db.user_repo();
    let ws_repo = db.workspace_repo();
    let membership_repo = db.membership_repo();

    let user = user_repo
        .create(NewUser {
            username: username.to_string(),
            display_name: username.to_string(),
            email: None,
            password_hash: Some("$argon2id$v=19$m=19456,t=2,p=1$test$hash".into()),
            is_root: false,
            is_system_admin: false,
        })
        .await
        .expect("seed user");

    activate_user_in_db(db, user.id.0).await;

    let slug = format!("ws-{username}");
    let ws_id = WorkspaceId::new();
    let ws = ws_repo
        .create(NewWorkspace {
            id: ws_id,
            name: format!("Workspace {username}"),
            slug: slug.clone(),
        })
        .await
        .expect("seed workspace");

    let ctx = WorkspaceCtx::new(
        ws_id,
        Actor::User(atlas_acta::actor::UserAttributionId(user.id.0)),
    );
    membership_repo
        .add(&ctx, user.id, MemberRole::Owner)
        .await
        .expect("seed membership");
    seed_workspace_members_grant(db, ws.id, user.id).await;

    (ws, user)
}

pub(crate) fn ctx(ws: &Workspace, user: &User) -> WorkspaceCtx {
    WorkspaceCtx::new(
        ws.id,
        Actor::User(atlas_acta::actor::UserAttributionId(user.id.0)),
    )
}

/// A live test server bound to a random port on 127.0.0.1.
///
/// The server task is aborted when `TestServer` is dropped.
pub(crate) struct TestServer {
    base_url: String,
    _abort: AbortHandle,
}

impl TestServer {
    /// Spawns the application on a random available port using the test database.
    pub(crate) async fn spawn(db: &TestDb) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test port");
        let addr = listener.local_addr().expect("local addr");
        let base_url = format!("http://{addr}");

        use std::net::SocketAddr;
        let state = AppState::for_test(db.conn().clone())
            .await
            .expect("AppState::for_test")
            .with_enforce_mode(test_enforce_mode());
        let app = atlas_server::app(state).into_make_service_with_connect_info::<SocketAddr>();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        Self {
            base_url,
            _abort: handle.abort_handle(),
        }
    }

    /// Spawns the application using a pre-built `AppState`, allowing tests to
    /// customise fields such as `max_attachment_bytes`.
    pub(crate) async fn spawn_with_state(state: atlas_server::state::AppState) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test port");
        let addr = listener.local_addr().expect("local addr");
        let base_url = format!("http://{addr}");

        use std::net::SocketAddr;
        let app = atlas_server::app(state).into_make_service_with_connect_info::<SocketAddr>();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        Self {
            base_url,
            _abort: handle.abort_handle(),
        }
    }

    /// Returns an unauthenticated `AtlasClient` pointed at this server.
    pub(crate) fn client(&self) -> AtlasClient {
        AtlasClient::new(self.base_url.clone())
    }

    pub(crate) fn base_url(&self) -> &str {
        &self.base_url
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self._abort.abort();
    }
}

/// Creates a user with a real password hash, starts the server login flow, and
/// returns an authenticated client plus the created user record.
pub(crate) async fn login_user(
    server: &TestServer,
    db: &TestDb,
    username: &str,
) -> (AtlasClient, User) {
    use atlas_api::dtos::LoginRequest;
    use atlas_server::auth::password;

    let password_plaintext = "TestPassword1!";
    let password_hash = password::hash(password_plaintext.to_string())
        .await
        .expect("hash password");

    let user_repo = db.user_repo();
    let user = user_repo
        .create(NewUser {
            username: username.to_string(),
            display_name: username.to_string(),
            email: None,
            password_hash: Some(password_hash),
            is_root: false,
            is_system_admin: false,
        })
        .await
        .expect("create user");

    activate_user_in_db(db, user.id.0).await;

    let mut client = AtlasClient::new(server.base_url().to_string());
    client
        .login(LoginRequest {
            username: username.to_string(),
            password: password_plaintext.to_string(),
            reason: None,
        })
        .await
        .expect("login");

    (client, user)
}

/// Seeds a workspace+membership for `username`, then logs in via the test server.
///
/// Returns (authenticated client, workspace, user). Unlike `login_user`, this
/// helper guarantees the user is a workspace owner, making it suitable for tests
/// that exercise workspace-scoped extractors.
pub(crate) async fn login_user_with_workspace(
    server: &TestServer,
    db: &TestDb,
    username: &str,
) -> (AtlasClient, Workspace, User) {
    use atlas_api::dtos::LoginRequest;
    use atlas_server::auth::password;

    let password_plaintext = "TestPassword1!";
    let password_hash = password::hash(password_plaintext.to_string())
        .await
        .expect("hash password");

    let user_repo = db.user_repo();
    let ws_repo = db.workspace_repo();
    let membership_repo = db.membership_repo();

    let user = user_repo
        .create(NewUser {
            username: username.to_string(),
            display_name: username.to_string(),
            email: None,
            password_hash: Some(password_hash),
            is_root: false,
            is_system_admin: false,
        })
        .await
        .expect("create user");

    activate_user_in_db(db, user.id.0).await;

    let ws_id = WorkspaceId::new();
    let ws_slug = format!("ws-{username}");
    let ws = ws_repo
        .create(NewWorkspace {
            id: ws_id,
            name: format!("Workspace {username}"),
            slug: ws_slug,
        })
        .await
        .expect("create workspace");

    let ctx = WorkspaceCtx::new(
        ws_id,
        Actor::User(atlas_acta::actor::UserAttributionId(user.id.0)),
    );
    membership_repo
        .add(
            &ctx,
            user.id,
            atlas_acta::entities::identity::MemberRole::Owner,
        )
        .await
        .expect("seed membership");
    seed_workspace_members_grant(db, ws.id, user.id).await;

    let mut client = AtlasClient::new(server.base_url().to_string());
    client
        .login(LoginRequest {
            username: username.to_string(),
            password: password_plaintext.to_string(),
            reason: None,
        })
        .await
        .expect("login");

    (client, ws, user)
}

/// Creates a root user, hashes their password, and logs in via the test server.
///
/// Returns an authenticated `AtlasClient` with root privileges.
pub(crate) async fn login_root_user(server: &TestServer, db: &TestDb) -> AtlasClient {
    use atlas_api::dtos::LoginRequest;
    use atlas_server::auth::password;

    let username = format!("root-{}", uuid::Uuid::now_v7().as_simple());
    let password_plaintext = "RootPassword1!";
    let password_hash = password::hash(password_plaintext.to_string())
        .await
        .expect("hash password");

    let user_repo = db.user_repo();
    let root = user_repo
        .create(NewUser {
            username: username.clone(),
            display_name: "Root".to_string(),
            email: None,
            password_hash: Some(password_hash),
            is_root: true,
            is_system_admin: false,
        })
        .await
        .expect("create root user");

    activate_user_in_db(db, root.id.0).await;

    let mut client = AtlasClient::new(server.base_url().to_string());
    client
        .login(LoginRequest {
            username,
            password: password_plaintext.to_string(),
            // A root login is break-glass and must state a reason; test seeds
            // use a fixed one so audit-row assertions stay deterministic.
            reason: Some("test break-glass seed".to_string()),
        })
        .await
        .expect("root login");

    client
}

/// Creates an activated `is_system_admin` (non-root) user with a real
/// password hash and logs it in. Unlike [`login_root_user`], any number of
/// these can coexist in one database (`users_single_root_uq` allows exactly
/// one root), so a test that needs several platform admins, or an admin
/// after some other fixture already claimed root, uses this one.
pub(crate) async fn login_system_admin(server: &TestServer, db: &TestDb) -> (AtlasClient, User) {
    use atlas_api::dtos::LoginRequest;
    use atlas_server::auth::password;

    let username = format!("sysadmin-{}", uuid::Uuid::now_v7().as_simple());
    let password_plaintext = "AdminPassword1!";
    let password_hash = password::hash(password_plaintext.to_string())
        .await
        .expect("hash password");

    let user_repo = db.user_repo();
    let admin = user_repo
        .create(NewUser {
            username: username.clone(),
            display_name: "System Admin".to_string(),
            email: None,
            password_hash: Some(password_hash),
            is_root: false,
            is_system_admin: true,
        })
        .await
        .expect("create system admin");

    activate_user_in_db(db, admin.id.0).await;

    let mut client = AtlasClient::new(server.base_url().to_string());
    client
        .login(LoginRequest {
            username,
            password: password_plaintext.to_string(),
            reason: None,
        })
        .await
        .expect("system admin login");

    (client, admin)
}

/// Expires all sessions in the test database immediately.
pub(crate) async fn expire_all_sessions(db: &TestDb) {
    db.conn()
        .execute_unprepared("UPDATE custos.sessions SET expires_at = now() - interval '1 second'")
        .await
        .expect("expire sessions");
}

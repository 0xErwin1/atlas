//! `POST /api/v2/custos/authorize` and `POST /api/v2/custos/authorize/batch`
//! (EVAL-1, EVAL-4, AVAIL-1): any authenticated principal asks about its
//! own authority and gets `allow`, `deny` or `not_found` per target, with no
//! reason or evidence. Every evaluation failure is an opaque 503 for a
//! single target; in a batch an unavailable target is `not_found`.
//!
//! Targets are real `custos.groups` and `custos.grants_v2` rows: the Custos
//! provider answers existence from storage.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use atlas_api::dtos::authorization::{
    AuthorizeBatchRequest, AuthorizeBatchResult, AuthorizeDecision, AuthorizeRequest,
};
use atlas_client::{AtlasClient, ClientError};
use atlas_core::capabilities::{CapabilityError, ProviderCatalog, ResourceFacts, ResourceProvider};
use atlas_core::ids::{ActionId, PrincipalSetId, ResourceRef};
use atlas_custos::WorkspaceScope;
use atlas_custos::authorize::{AuthorizationService, AuthorizationSettings, ProviderSet};
use atlas_custos::capability::Capability;
use atlas_custos::entities::authorization::{
    DenyRuleId, GrantAuthority, GrantId, NewDenyRecord, NewGrantRecord, SubjectRecord, TargetRecord,
};
use atlas_custos::entities::groups::NewGroup;
use atlas_custos::entities::identity::{ApiKeyType, NewApiKey};
use atlas_custos::eval::DenyMode;
use atlas_custos::ids::PrincipalId;
use atlas_custos::ports::authorization::{DenyRuleRepo, GrantV2Repo};
use atlas_custos::ports::group_repo::GroupRepo;
use atlas_custos_postgres::repos::authorization::{PgDenyRuleRepo, PgGrantV2Repo};
use atlas_custos_postgres::repos::authorize::{PgAuthorizationFactsStore, PgGroupMembershipSource};
use atlas_custos_postgres::repos::identity::{ApiKeyRepo, PgApiKeyRepo};
use atlas_custos_postgres::repos::permissions::PgGroupRepo;
use atlas_server::auth::tokens::{generate_api_key, hash_token};
use atlas_server::authz::v2_service::{TokioSleeper, validation_catalog};
use atlas_server::config::DenyModeConfig;
use atlas_server::state::AppState;
use sea_orm::{ConnectionTrait, DatabaseBackend, FromQueryResult, Statement};

const GROUP_READ: &str = "custos::group::read";
const GROUP_UPDATE: &str = "custos::group::update";
const GRANT_READ: &str = "custos::grant::read";
const GRANT_DELETE: &str = "custos::grant::delete";

fn action(raw: &str) -> ActionId {
    raw.parse().expect("valid action id")
}

fn group_ref(group_id: uuid::Uuid) -> String {
    format!("custos::group::{group_id}")
}

/// A real `custos.groups` row, the resource the Custos provider reports as
/// existing.
async fn seed_group(db: &support::TestDb, name: &str) -> uuid::Uuid {
    let (ws, owner) = support::seed_workspace(db, &format!("{name}-owner")).await;

    PgGroupRepo {
        conn: db.conn().clone(),
    }
    .create(NewGroup {
        workspace_id: WorkspaceScope(ws.id.0),
        name: name.to_string(),
        created_by: owner.id,
    })
    .await
    .expect("seed group")
    .id
    .0
}

/// Seeds a grant of explicit `actions` on `target` for `principal`, the way
/// a platform admin would have created it; returns the grant row's id.
async fn seed_grant(
    db: &support::TestDb,
    principal: PrincipalId,
    target: &str,
    actions: &[&str],
) -> uuid::Uuid {
    PgGrantV2Repo {
        conn: db.conn().clone(),
    }
    .create(NewGrantRecord {
        id: GrantId::new(),
        subject: SubjectRecord::Principal(principal),
        target: TargetRecord::Ref(target.parse().expect("valid target ref")),
        authority: GrantAuthority::Actions(actions.iter().map(|raw| action(raw)).collect()),
        created_by: PrincipalId::new(),
    })
    .await
    .expect("seed grant")
    .id
    .0
}

async fn seed_deny(db: &support::TestDb, principal: PrincipalId, target: &str, actions: &[&str]) {
    PgDenyRuleRepo {
        conn: db.conn().clone(),
    }
    .create(NewDenyRecord {
        id: DenyRuleId::new(),
        subject: SubjectRecord::Principal(principal),
        target: TargetRecord::Ref(target.parse().expect("valid target ref")),
        actions: actions.iter().map(|raw| action(raw)).collect(),
        created_by: PrincipalId::new(),
    })
    .await
    .expect("seed deny");
}

#[derive(Debug, FromQueryResult)]
struct KeyPrincipal {
    principal_id: uuid::Uuid,
}

/// An agent API key with `scopes`, presented as a bearer token, and the
/// agent principal it acts as.
async fn api_key_client(
    server: &support::TestServer,
    db: &support::TestDb,
    scopes: Vec<Capability>,
) -> (
    AtlasClient,
    PrincipalId,
    atlas_server::persistence::repos::User,
) {
    let (ws, owner) = support::seed_workspace(db, "authorize-key-owner").await;
    let (client, principal) =
        api_key_client_for(server, db, &ws, &owner, scopes, "authorize-key").await;

    (client, principal, owner)
}

async fn api_key_client_for(
    server: &support::TestServer,
    db: &support::TestDb,
    ws: &atlas_acta_postgres::repos::identity::Workspace,
    creator: &atlas_server::persistence::repos::User,
    scopes: Vec<Capability>,
    name: &str,
) -> (AtlasClient, PrincipalId) {
    let raw_token = generate_api_key();
    let ctx = support::ctx(ws, creator);

    let key = PgApiKeyRepo {
        conn: db.conn().clone(),
    }
    .create(
        WorkspaceScope(ctx.workspace_id.0),
        &ctx.actor,
        NewApiKey {
            name: name.to_string(),
            token_hash: hash_token(&raw_token),
            type_: ApiKeyType::Agent,
            expires_at: None,
            scopes,
        },
    )
    .await
    .expect("create api key");

    let principal = KeyPrincipal::find_by_statement(Statement::from_string(
        DatabaseBackend::Postgres,
        format!(
            "SELECT principal_id FROM custos.api_keys WHERE id = '{}'",
            key.id.0
        ),
    ))
    .one(db.conn())
    .await
    .expect("query key principal")
    .expect("key row")
    .principal_id;

    (
        AtlasClient::new(server.base_url().to_string()).with_token(raw_token),
        PrincipalId(principal),
    )
}

fn problem_of(err: ClientError) -> atlas_api::problem::ProblemDetails {
    match err {
        ClientError::Api(problem) => problem,
        other => panic!("expected an API problem, got {other:?}"),
    }
}

fn question(action_raw: &str, target: &str) -> AuthorizeRequest {
    AuthorizeRequest {
        action: action_raw.to_string(),
        target: target.to_string(),
    }
}

async fn decide(client: &AtlasClient, action_raw: &str, target: &str) -> AuthorizeDecision {
    client
        .custos()
        .authorize(&question(action_raw, target))
        .await
        .expect("authorize answers")
        .decision
}

#[tokio::test]
async fn an_unauthenticated_caller_is_401_on_both_routes() {
    let db = support::TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let anonymous = server.client();
    let target = group_ref(uuid::Uuid::now_v7());

    let single = anonymous
        .custos()
        .authorize(&question(GROUP_READ, &target))
        .await
        .expect_err("unauthenticated");
    let batch = anonymous
        .custos()
        .authorize_batch(&AuthorizeBatchRequest {
            action: GROUP_READ.to_string(),
            targets: vec![target],
        })
        .await
        .expect_err("unauthenticated");

    assert_eq!(problem_of(single).status, 401);
    assert_eq!(problem_of(batch).status, 401);

    db.teardown().await;
}

#[tokio::test]
async fn a_principal_gets_allow_deny_or_not_found_for_its_own_authority() {
    let db = support::TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let (client, user) = support::login_user(&server, &db, "authorize-delegate").await;
    let granted = seed_group(&db, "authorize-granted").await;
    let other = seed_group(&db, "authorize-other").await;
    seed_grant(
        &db,
        PrincipalId::from(user.id),
        &group_ref(granted),
        &[GROUP_READ],
    )
    .await;

    assert_eq!(
        decide(&client, GROUP_READ, &group_ref(granted)).await,
        AuthorizeDecision::Allow
    );
    assert_eq!(
        decide(&client, GROUP_UPDATE, &group_ref(granted)).await,
        AuthorizeDecision::Deny
    );
    assert_eq!(
        decide(&client, GROUP_READ, &group_ref(other)).await,
        AuthorizeDecision::NotFound
    );
    assert_eq!(
        decide(&client, GROUP_READ, &group_ref(uuid::Uuid::now_v7())).await,
        AuthorizeDecision::NotFound
    );

    db.teardown().await;
}

#[tokio::test]
async fn root_is_allowed_only_on_a_target_that_exists() {
    let db = support::TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let root = support::login_root_user(&server, &db).await;
    let group = seed_group(&db, "authorize-root").await;

    assert_eq!(
        decide(&root, GROUP_UPDATE, &group_ref(group)).await,
        AuthorizeDecision::Allow
    );
    assert_eq!(
        decide(&root, GROUP_UPDATE, &group_ref(uuid::Uuid::now_v7())).await,
        AuthorizeDecision::NotFound
    );

    db.teardown().await;
}

#[tokio::test]
async fn a_batch_answers_every_target_in_request_order() {
    let db = support::TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let (client, user) = support::login_user(&server, &db, "authorize-batch").await;
    let granted = seed_group(&db, "authorize-batch-granted").await;
    let other = seed_group(&db, "authorize-batch-other").await;
    seed_grant(
        &db,
        PrincipalId::from(user.id),
        &group_ref(granted),
        &[GROUP_READ],
    )
    .await;
    let alias = format!(
        "custos::group::{}",
        granted.hyphenated().to_string().to_uppercase()
    );
    let targets = vec![
        group_ref(uuid::Uuid::now_v7()),
        group_ref(granted),
        alias,
        group_ref(other),
    ];

    let response = client
        .custos()
        .authorize_batch(&AuthorizeBatchRequest {
            action: GROUP_READ.to_string(),
            targets: targets.clone(),
        })
        .await
        .expect("batch answers");

    assert_eq!(
        response.results,
        targets
            .into_iter()
            .zip([
                AuthorizeDecision::NotFound,
                AuthorizeDecision::Allow,
                AuthorizeDecision::NotFound,
                AuthorizeDecision::NotFound,
            ])
            .map(|(target, decision)| AuthorizeBatchResult { target, decision })
            .collect::<Vec<_>>()
    );

    db.teardown().await;
}

#[tokio::test]
async fn an_alias_spelling_of_an_existing_id_is_not_found() {
    let db = support::TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let (client, user) = support::login_user(&server, &db, "authorize-alias").await;
    let group = seed_group(&db, "authorize-alias").await;
    seed_grant(
        &db,
        PrincipalId::from(user.id),
        &group_ref(group),
        &[GROUP_READ],
    )
    .await;

    for alias in [
        group.hyphenated().to_string().to_uppercase(),
        group.simple().to_string(),
    ] {
        assert_eq!(
            decide(&client, GROUP_READ, &format!("custos::group::{alias}")).await,
            AuthorizeDecision::NotFound,
            "{alias}"
        );
    }

    db.teardown().await;
}

#[tokio::test]
async fn an_api_key_is_bounded_by_its_credential_ceiling() {
    let db = support::TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let (key_client, key_principal, creator) =
        api_key_client(&server, &db, Capability::ALL.to_vec()).await;
    let (session_client, user) = support::login_user(&server, &db, "authorize-ceiling").await;
    let group = seed_group(&db, "authorize-ceiling").await;
    let grant_row = seed_grant(
        &db,
        PrincipalId::from(user.id),
        &group_ref(group),
        &[GROUP_READ],
    )
    .await;
    let target = format!("custos::grant::{grant_row}");

    for principal in [
        key_principal,
        PrincipalId::from(user.id),
        PrincipalId::from(creator.id),
    ] {
        seed_grant(&db, principal, &target, &[GRANT_READ, GRANT_DELETE]).await;
    }

    assert_eq!(
        decide(&key_client, GRANT_READ, &target).await,
        AuthorizeDecision::Allow
    );
    assert_eq!(
        decide(&key_client, GRANT_DELETE, &target).await,
        AuthorizeDecision::Deny,
        "no key scope translates to custos::grant::delete"
    );
    assert_eq!(
        decide(&session_client, GRANT_DELETE, &target).await,
        AuthorizeDecision::Allow,
        "a session holding the same grant is not bounded"
    );

    db.teardown().await;
}

#[tokio::test]
async fn malformed_questions_are_400_and_unpublished_products_are_422() {
    let db = support::TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let (client, _user) = support::login_user(&server, &db, "authorize-invalid").await;
    let group = group_ref(uuid::Uuid::now_v7());

    for (action_raw, target) in [
        ("custos::group", group.as_str()),
        (GROUP_READ, "custos::group"),
        (GROUP_READ, "custos::workspace::w1/group::g1"),
    ] {
        let problem = problem_of(
            client
                .custos()
                .authorize(&question(action_raw, target))
                .await
                .expect_err("malformed"),
        );

        assert_eq!(problem.status, 400, "{action_raw} on {target}");
    }

    // `platform` declares no V2 resource kinds, so it is the product without
    // a published catalog (Acta publishes one since v2-e7-s1a).
    for (action_raw, target) in [
        ("platform::thing::read", "platform::thing::t1"),
        (GROUP_READ, "platform::thing::t1"),
    ] {
        let problem = problem_of(
            client
                .custos()
                .authorize(&question(action_raw, target))
                .await
                .expect_err("unpublished product"),
        );

        assert_eq!(problem.status, 422, "{action_raw} on {target}");
    }

    let batch = problem_of(
        client
            .custos()
            .authorize_batch(&AuthorizeBatchRequest {
                action: GROUP_READ.to_string(),
                targets: vec![group, "not a ref".to_string()],
            })
            .await
            .expect_err("one malformed target"),
    );
    assert_eq!(batch.status, 400);

    db.teardown().await;
}

/// A Custos provider that never answers: the request must end on the
/// configured timeout, never hang and never allow.
struct HangingProvider;

#[async_trait]
impl ResourceProvider for HangingProvider {
    async fn validate_ref(&self, _resource: &ResourceRef) -> Result<bool, CapabilityError> {
        std::future::pending().await
    }

    async fn path_of(&self, _resource: &ResourceRef) -> Result<Vec<ResourceRef>, CapabilityError> {
        std::future::pending().await
    }

    async fn ancestors(
        &self,
        _resource: &ResourceRef,
    ) -> Result<Vec<ResourceRef>, CapabilityError> {
        std::future::pending().await
    }

    async fn members_of(
        &self,
        _set: &PrincipalSetId,
    ) -> Result<Vec<atlas_core::ids::PrincipalId>, CapabilityError> {
        std::future::pending().await
    }

    async fn catalog(&self) -> Result<ProviderCatalog, CapabilityError> {
        std::future::pending().await
    }

    async fn resource_facts(
        &self,
        _resources: &[ResourceRef],
    ) -> Result<Vec<ResourceFacts>, CapabilityError> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn a_hanging_provider_is_503_for_one_target_and_not_found_in_a_batch() {
    let db = support::TestDb::create().await.expect("TestDb::create");
    let state = AppState::for_test(db.conn().clone())
        .await
        .expect("AppState::for_test");
    let settings = AuthorizationSettings {
        catalog: validation_catalog(&state.registry).expect("catalog"),
        deny_mode: DenyMode::Disabled,
        provider_timeout: Duration::from_millis(200),
    };
    let hanging = AuthorizationService::new(
        ProviderSet::new().with("custos", Arc::new(HangingProvider)),
        PgAuthorizationFactsStore {
            conn: db.conn().clone(),
        },
        PgGroupMembershipSource {
            conn: db.conn().clone(),
        },
        Arc::new(TokioSleeper),
        settings,
    );
    let server =
        support::TestServer::spawn_with_state(state.with_authorization_service(Arc::new(hanging)))
            .await;
    let (client, user) = support::login_user(&server, &db, "authorize-timeout").await;
    let group = seed_group(&db, "authorize-timeout").await;
    seed_grant(
        &db,
        PrincipalId::from(user.id),
        &group_ref(group),
        &[GROUP_READ],
    )
    .await;

    let started = std::time::Instant::now();
    let single = problem_of(
        client
            .custos()
            .authorize(&question(GROUP_READ, &group_ref(group)))
            .await
            .expect_err("facts are unavailable"),
    );
    let batch = client
        .custos()
        .authorize_batch(&AuthorizeBatchRequest {
            action: GROUP_READ.to_string(),
            targets: vec![group_ref(group)],
        })
        .await
        .expect("a batch answers per target");
    let elapsed = started.elapsed();

    assert_eq!(single.status, 503);
    assert_eq!(single.r#type, "urn:atlas:error:authorization-unavailable");
    assert!(single.detail.is_none(), "no cause leaves the server");
    assert_eq!(
        batch.results,
        vec![AuthorizeBatchResult {
            target: group_ref(group),
            decision: AuthorizeDecision::NotFound,
        }]
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "both requests must end on the timeout, took {elapsed:?}"
    );

    db.teardown().await;
}

/// Lowercase deny-mode name usable inside a workspace slug.
fn mode_slug(mode: DenyModeConfig) -> &'static str {
    match mode {
        DenyModeConfig::Disabled => "disabled",
        DenyModeConfig::Audit => "audit",
        DenyModeConfig::Enforced => "enforced",
    }
}

#[tokio::test]
async fn stored_denies_never_block_in_audit_or_disabled_mode() {
    let db = support::TestDb::create().await.expect("TestDb::create");

    for mode in [DenyModeConfig::Disabled, DenyModeConfig::Audit] {
        let state = AppState::for_test(db.conn().clone())
            .await
            .expect("AppState::for_test")
            .with_deny_mode(mode)
            .expect("deny mode");
        let server = support::TestServer::spawn_with_state(state).await;
        let (client, user) =
            support::login_user(&server, &db, &format!("authorize-{}", mode_slug(mode))).await;
        let group = seed_group(&db, &format!("authorize-deny-{}", mode_slug(mode))).await;
        let principal = PrincipalId::from(user.id);
        seed_grant(
            &db,
            principal,
            &group_ref(group),
            &[GROUP_READ, GROUP_UPDATE],
        )
        .await;
        seed_deny(&db, principal, &group_ref(group), &[GROUP_READ]).await;

        assert_eq!(
            decide(&client, GROUP_READ, &group_ref(group)).await,
            AuthorizeDecision::Allow,
            "{mode:?}"
        );
    }

    db.teardown().await;
}

#[tokio::test]
async fn an_agent_key_never_exceeds_its_creator_on_single_and_batch_authorize() {
    let db = support::TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let (key_client, key_principal, creator) =
        api_key_client(&server, &db, Capability::ALL.to_vec()).await;
    let group = seed_group(&db, "creator-limit-anchor").await;
    let first = seed_grant(&db, PrincipalId::new(), &group_ref(group), &[GROUP_READ]).await;
    let second = seed_grant(&db, PrincipalId::new(), &group_ref(group), &[GROUP_READ]).await;
    let granted = format!("custos::grant::{first}");
    let other = format!("custos::grant::{second}");
    seed_grant(&db, key_principal, &granted, &[GRANT_READ]).await;
    seed_grant(&db, key_principal, &other, &[GRANT_READ]).await;

    async fn batch_decide(
        client: &AtlasClient,
        action_raw: &str,
        targets: Vec<String>,
    ) -> Vec<AuthorizeDecision> {
        client
            .custos()
            .authorize_batch(&AuthorizeBatchRequest {
                action: action_raw.to_string(),
                targets,
            })
            .await
            .expect("batch answers")
            .results
            .into_iter()
            .map(|result| result.decision)
            .collect()
    }

    assert_eq!(
        decide(&key_client, GRANT_READ, &granted).await,
        AuthorizeDecision::NotFound
    );
    assert_eq!(
        batch_decide(
            &key_client,
            GRANT_READ,
            vec![granted.clone(), other.clone()],
        )
        .await,
        [AuthorizeDecision::NotFound, AuthorizeDecision::NotFound]
    );

    seed_grant(&db, PrincipalId::from(creator.id), &granted, &[GRANT_READ]).await;
    assert_eq!(
        decide(&key_client, GRANT_READ, &granted).await,
        AuthorizeDecision::Allow
    );
    assert_eq!(
        decide(&key_client, GRANT_READ, &other).await,
        AuthorizeDecision::NotFound
    );
    assert_eq!(
        batch_decide(
            &key_client,
            GRANT_READ,
            vec![granted.clone(), other.clone()]
        )
        .await,
        [AuthorizeDecision::Allow, AuthorizeDecision::NotFound]
    );

    db.conn()
        .execute_unprepared(&format!(
            "UPDATE custos.users SET disabled_at = now() WHERE id = '{}'",
            creator.id.0
        ))
        .await
        .expect("disable creator");
    let single = key_client
        .custos()
        .authorize(&question(GRANT_READ, &granted))
        .await
        .expect_err("a key with a disabled creator is unauthorized");
    assert_eq!(problem_of(single).status, 401);
    let batch = key_client
        .custos()
        .authorize_batch(&AuthorizeBatchRequest {
            action: GRANT_READ.to_string(),
            targets: vec![granted, other],
        })
        .await
        .expect_err("a key with a disabled creator is unauthorized");
    assert_eq!(problem_of(batch).status, 401);

    db.teardown().await;
}

#[tokio::test]
async fn a_system_admin_creator_gets_only_its_own_grants() {
    let db = support::TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let (_admin_client, sysadmin) = support::login_system_admin(&server, &db).await;
    let (ws, _owner) = support::seed_workspace(&db, "sysadmin-creator-ws").await;
    let (key_client, key_principal) = api_key_client_for(
        &server,
        &db,
        &ws,
        &sysadmin,
        Capability::ALL.to_vec(),
        "sysadmin-key",
    )
    .await;
    let group = seed_group(&db, "sysadmin-creator-target").await;
    let anchor = seed_grant(&db, PrincipalId::new(), &group_ref(group), &[GROUP_READ]).await;
    let target = format!("custos::grant::{anchor}");
    seed_grant(&db, key_principal, &target, &[GRANT_READ]).await;

    assert_eq!(
        decide(&key_client, GRANT_READ, &target).await,
        AuthorizeDecision::NotFound,
        "a system admin creator has no implicit V2 authority"
    );

    seed_grant(&db, PrincipalId::from(sysadmin.id), &target, &[GRANT_READ]).await;
    assert_eq!(
        decide(&key_client, GRANT_READ, &target).await,
        AuthorizeDecision::Allow
    );

    db.teardown().await;
}

/// A creator row that cannot be read is an unavailable evaluation, never an
/// internal error.
#[tokio::test]
async fn a_failed_creator_lookup_is_unavailable_not_an_internal_error() {
    let db = support::TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let (key_client, key_principal, creator) =
        api_key_client(&server, &db, Capability::ALL.to_vec()).await;
    let group = seed_group(&db, "creator-lookup").await;
    let anchor = seed_grant(&db, PrincipalId::new(), &group_ref(group), &[GROUP_READ]).await;
    let target = format!("custos::grant::{anchor}");
    for principal in [key_principal, PrincipalId::from(creator.id)] {
        seed_grant(&db, principal, &target, &[GRANT_READ]).await;
    }
    // Key authentication never reads this column; the creator lookup does.
    db.conn()
        .execute_unprepared("ALTER TABLE custos.users RENAME COLUMN email TO email_x")
        .await
        .expect("break the creator lookup");

    let single = key_client
        .custos()
        .authorize(&question(GRANT_READ, &target))
        .await
        .expect_err("refused");
    let batch = key_client
        .custos()
        .authorize_batch(&AuthorizeBatchRequest {
            action: GRANT_READ.to_string(),
            targets: vec![target],
        })
        .await
        .expect_err("refused");
    assert_eq!(problem_of(single).status, 503);
    assert_eq!(problem_of(batch).status, 503);

    db.teardown().await;
}

/// The limit is the key's creator, not the agent's owner.
#[tokio::test]
async fn the_limit_follows_the_creator_not_the_agent_owner() {
    let db = support::TestDb::create().await.expect("TestDb::create");
    let server = support::TestServer::spawn(&db).await;
    let (key_client, key_principal, creator) =
        api_key_client(&server, &db, Capability::ALL.to_vec()).await;
    let (_client, owner) = support::login_user(&server, &db, "agent-owner").await;
    db.conn()
        .execute_unprepared(&format!(
            "UPDATE custos.principals SET owner_user_id = '{}' WHERE id = '{}'",
            owner.id.0, key_principal.0
        ))
        .await
        .expect("reassign owner");
    let group = seed_group(&db, "owner-vs-creator").await;
    let anchor = seed_grant(&db, PrincipalId::new(), &group_ref(group), &[GROUP_READ]).await;
    let target = format!("custos::grant::{anchor}");
    for principal in [key_principal, PrincipalId::from(owner.id)] {
        seed_grant(&db, principal, &target, &[GRANT_READ]).await;
    }
    assert_eq!(
        decide(&key_client, GRANT_READ, &target).await,
        AuthorizeDecision::NotFound
    );

    seed_grant(&db, PrincipalId::from(creator.id), &target, &[GRANT_READ]).await;
    assert_eq!(
        decide(&key_client, GRANT_READ, &target).await,
        AuthorizeDecision::Allow
    );

    db.teardown().await;
}

async fn seed_builtin_grant(
    db: &support::TestDb,
    principal: PrincipalId,
    target: &str,
    name: &str,
    version: u32,
) -> uuid::Uuid {
    PgGrantV2Repo {
        conn: db.conn().clone(),
    }
    .create(NewGrantRecord {
        id: GrantId::new(),
        subject: SubjectRecord::Principal(principal),
        target: TargetRecord::Ref(target.parse().expect("valid target ref")),
        authority: GrantAuthority::Builtin {
            name: name.to_string(),
            version,
        },
        created_by: PrincipalId::new(),
    })
    .await
    .expect("seed builtin grant")
    .id
    .0
}

/// A database written by the previous release carries grants of
/// `viewer@1` and `editor@1`; the current catalog keeps those definitions
/// available so the server boots and still authorizes them.
#[tokio::test]
async fn older_builtin_role_versions_still_start_and_authorize() {
    use atlas_api::dtos::LoginRequest;
    use atlas_server::auth::password;
    use atlas_server::persistence::repos::{NewUser, UserRepo};

    let db = support::TestDb::create().await.expect("TestDb::create");
    let hash = password::hash("TestPassword1!".to_string())
        .await
        .expect("hash");
    let user = db
        .user_repo()
        .create(NewUser {
            username: "old-builtin-user".to_string(),
            display_name: "Old Builtin User".to_string(),
            email: None,
            password_hash: Some(hash),
            is_root: false,
            is_system_admin: false,
        })
        .await
        .expect("create user");
    support::activate_user_in_db(&db, user.id.0).await;
    let (ws, _) = support::seed_workspace(&db, "old-builtin-editor-owner").await;
    let (viewer_ws, _) = support::seed_workspace(&db, "old-builtin-viewer-owner").await;
    let editor_target = format!("acta::workspace::{}", ws.id.0);
    let viewer_target = format!("acta::workspace::{}", viewer_ws.id.0);
    seed_builtin_grant(&db, PrincipalId::from(user.id), &editor_target, "editor", 1).await;
    seed_builtin_grant(&db, PrincipalId::from(user.id), &viewer_target, "viewer", 1).await;

    // Boot: a fresh state publishes the current catalog against the rows above.
    let server = support::TestServer::spawn(&db).await;
    let mut client = AtlasClient::new(server.base_url().to_string());
    client
        .login(LoginRequest {
            username: "old-builtin-user".to_string(),
            password: "TestPassword1!".to_string(),
            reason: None,
        })
        .await
        .expect("login");

    assert_eq!(
        decide(&client, "acta::workspace::read", &editor_target).await,
        AuthorizeDecision::Allow,
        "the stored editor@1 grant keeps its old action"
    );
    assert_eq!(
        decide(&client, "acta::project::create", &editor_target).await,
        AuthorizeDecision::Deny,
        "a new editor@2 action is not silently added to editor@1"
    );
    assert_eq!(
        decide(&client, "acta::workspace::read", &viewer_target).await,
        AuthorizeDecision::Allow,
        "the stored viewer@1 grant keeps authorizing"
    );

    // Startup's role maintenance runs on the old database without failing.
    let registry = atlas_core::registry::build(atlas_server::reg5::reg5_component_entries(
        atlas_server::reg5::StorageBackend::Filesystem,
    ))
    .expect("registry");
    atlas_server::authz::v2_access::upgrade_membership_roles(db.conn(), &registry)
        .await
        .expect("startup role upgrade on the old database");
    assert_eq!(
        decide(&client, "acta::workspace::read", &editor_target).await,
        AuthorizeDecision::Allow
    );

    db.teardown().await;
}

/// An API-key evaluation whose registry has no Acta editor role fails closed
/// as 503, never as an empty cap that merely narrows the result.
#[tokio::test]
async fn a_missing_editor_role_is_503_for_an_api_key_caller() {
    use atlas_core::registry::build;
    use atlas_server::reg5::{StorageBackend, reg5_component_entries};

    let db = support::TestDb::create().await.expect("TestDb::create");
    let mut entries = reg5_component_entries(StorageBackend::Filesystem);
    for entry in &mut entries {
        if entry.identity.stable_id.as_str() == "acta" {
            entry
                .authorization
                .role_definitions_v2
                .retain(|role| role.name != "editor");
        }
    }
    let registry = build(entries).expect("registry without editor");
    let mut state = AppState::for_test(db.conn().clone())
        .await
        .expect("AppState::for_test");
    state.registry = Arc::new(registry);
    let server = support::TestServer::spawn_with_state(state).await;
    let (key_client, _principal, _creator) =
        api_key_client(&server, &db, Capability::ALL.to_vec()).await;
    let group = seed_group(&db, "missing-editor").await;

    let result = key_client
        .custos()
        .authorize(&question(GROUP_READ, &group_ref(group)))
        .await;
    let problem = problem_of(result.expect_err("missing editor cap is unavailable"));
    assert_eq!(problem.status, 503);
    assert_eq!(problem.r#type, "urn:atlas:error:authorization-unavailable");

    db.teardown().await;
}

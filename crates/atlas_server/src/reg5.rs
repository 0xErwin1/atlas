//! REG-5 component entries for the initial V2-E3 release set (SHELL-REG-5).
//!
//! Populates the `atlas_core::registry` shape E1 built with the real data for
//! this release: `platform`, `custos`, `acta`, and the four capability
//! Modules. `platform`/`custos`/`acta`'s `api.routes` describe the live
//! `atlas_server` router exactly as `lib.rs::app()` serves it today — no
//! route, path, or URL is added, removed, moved, or renamed by this module.
//! Router derivation from these declarations (`router = registry`) and the
//! `/api/v2/{component}` mount are later V2-E3 slices, not this one.
//!
//! Route ownership (which of the 36 `routes/mod.rs` modules maps to which
//! component) is grounded in `docs/registry-route-ownership.md`, which is the
//! reviewable artifact this file's `api.routes` lists are generated from.
//!
//! `RouteDeclaration.path` here is deliberately the full, absolute path the
//! server serves today (e.g. `/api/workspaces/{ws}/tasks/{readable_id}`),
//! not a namespace-relative path as `entry.rs`'s own illustrative fixture
//! shows (`/tasks/{task_id}`). Making it namespace-relative belongs to
//! router derivation (S2/S3), which decides how a namespace-relative path
//! maps back onto the current mount; declaring it here would already be a
//! guess this slice is not allowed to make. See the ownership artifact for
//! the full rationale.

use atlas_core::ids::ActionId;
use atlas_core::registry::{
    Api, Authorization, Capabilities, CapabilityId, ComponentEntry, ComponentId, ComponentKind,
    ConfigDeclaration, ContractVersion, Dependency, Diagnostics, Experience, HttpMethod, Identity,
    Persistence, RoleDeclaration, RouteDeclaration, RoutePath, SchemaContractId, SchemaId,
    TargetSource, V2Target, WorkerDeclaration, WorkerId,
};

/// Selects which storage backend Module contributes the mandatory
/// `storage.blob` capability to the entry set `reg5_component_entries`
/// returns.
///
/// `storage.filesystem` and `storage.s3` both provide `storage.blob`, and
/// `atlas_core::registry::build()` rejects two providers of the same
/// mandatory capability (`MandatoryCapabilityAmbiguous`). Exactly one backend
/// is active per process, selected by configuration — this is the same
/// startup composition decision documented on the pre-existing
/// `shell_reg_5_valid_entries()` workspace-test fixture in
/// `atlas_core::registry` (which excludes `storage.s3` for the same reason).
/// PR2 wires the real selection from `atlas_server` config; this slice only
/// proves both backends are independently valid REG-5 Module entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageBackend {
    Filesystem,
    S3,
}

// Every literal passed through the six helpers below is a fixed string
// written in this file, not runtime input: `ComponentId`/`CapabilityId`/
// `SchemaId`/`SchemaContractId`/`ActionId`/`RoutePath`/`ConfigDeclaration`
// only reject shapes (empty segments, reserved characters, leading slash,
// braces) that none of these literals contain. The workspace test in this
// PR (`reg5_registry_build.rs`) exercises every one of them, so a typo here
// fails CI immediately rather than surfacing as a runtime panic.

#[allow(clippy::expect_used)]
fn component(value: &str) -> ComponentId {
    ComponentId::new(value).expect("valid component id")
}

#[allow(clippy::expect_used)]
fn capability(value: &str) -> CapabilityId {
    CapabilityId::new(value).expect("valid capability id")
}

#[allow(clippy::expect_used)]
fn schema(value: &str) -> SchemaId {
    SchemaId::new(value).expect("valid schema id")
}

#[allow(clippy::expect_used)]
fn contract(value: &str) -> SchemaContractId {
    SchemaContractId::new(value).expect("valid schema contract id")
}

#[allow(clippy::expect_used)]
fn action(value: &str) -> ActionId {
    value.parse().expect("valid action id")
}

#[allow(clippy::expect_used)]
fn config(struct_name: &str, env_prefix: &str) -> ConfigDeclaration {
    config_with_mandatory(struct_name, env_prefix, true)
}

#[allow(clippy::expect_used)]
fn config_with_mandatory(
    struct_name: &str,
    env_prefix: &str,
    mandatory: bool,
) -> ConfigDeclaration {
    ConfigDeclaration::new(struct_name, env_prefix, mandatory).expect("valid config declaration")
}

#[allow(clippy::expect_used)]
fn route_path(value: &str) -> RoutePath {
    RoutePath::new(value).expect("valid route path")
}

#[allow(clippy::expect_used)]
fn worker(value: &str) -> WorkerId {
    WorkerId::new(value).expect("valid worker id")
}

/// Platform: health/ready/version, server meta, self-service UI state, and
/// the OpenAPI document endpoint. No declared actions: none of its routes
/// enforce an `Authorized<T>` capability gate.
fn platform_entry() -> ComponentEntry {
    ComponentEntry {
        identity: Identity {
            stable_id: component("platform"),
            kind: ComponentKind::PlatformService,
            contract_version: ContractVersion::new(1),
        },
        dependencies: vec![],
        capabilities: Capabilities {
            provided: vec![],
            required_mandatory: vec![],
            required_optional: vec![],
        },
        api: Api {
            namespace: Some("platform".to_string()),
            routes: vec![
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/me/ui-state"),
                    operation_id: "get_ui_state".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Put,
                    path: route_path("/me/ui-state"),
                    operation_id: "set_ui_state".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/meta"),
                    operation_id: "meta".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                // E11-S3b design D6.1: platform admin or root only
                // (`RequireUserAdmin`), no new Custos action — matching
                // `admin/status-templates`'s own `action: None` exemption
                // pattern.
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/doctor"),
                    operation_id: "doctor".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/health"),
                    operation_id: "health".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: true,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/ready"),
                    operation_id: "ready".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: true,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/version"),
                    operation_id: "version".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: true,
                },
                // `v2-e3-s4` D3: representable now that `RoutePath` accepts
                // one interior dot in the final segment. Mount location is
                // unaffected (`routes::acta::public::router`, unchanged) —
                // only the registry ownership entry follows
                // `docs/registry-route-ownership.md`'s existing conceptual
                // assignment to `platform`.
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/openapi.json"),
                    operation_id: "openapi_json".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: true,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/scalar"),
                    operation_id: "scalar".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: true,
                },
            ],
            dto_owner: Some(component("platform")),
        },
        authorization: Authorization {
            resource_kinds: vec![],
            actions: vec![],
            role_definitions: vec![],
            role_definitions_v2: vec![],
            principal_sets: vec![],
            provider: false,
        },
        diagnostics: Diagnostics {
            health: true,
            readiness: true,
            doctor: true,
        },
        experience: Experience {
            navigation_providers: vec![],
            context_providers: vec![],
        },
        persistence: Some(Persistence {
            schema: schema("platform"),
            migration_owner: component("platform"),
            schema_contracts_provided: vec![contract("platform.core")],
            schema_contracts_required: vec![],
        }),
        config: Some(config("PlatformConfig", "ATLAS_PLATFORM_")),
        workers: vec![],
        satellites: vec![],
    }
}

/// Custos: identity, auth, API keys, groups, and the authorization surface
/// (grants, audit). Depends on `platform`.
fn custos_entry() -> ComponentEntry {
    ComponentEntry {
        identity: Identity {
            stable_id: component("custos"),
            kind: ComponentKind::PlatformService,
            contract_version: ContractVersion::new(1),
        },
        dependencies: vec![Dependency {
            component: component("platform"),
            min_contract: ContractVersion::new(1),
        }],
        capabilities: Capabilities {
            provided: vec![],
            required_mandatory: vec![],
            required_optional: vec![],
        },
        api: Api {
            namespace: Some("custos".to_string()),
            routes: vec![
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/auth/logout"),
                    operation_id: "logout".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/auth/me"),
                    operation_id: "me".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/auth/change-password"),
                    operation_id: "change_password".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                // v2-e4-s3a-sessions: self-service session management for the
                // authenticated user. `idempotent` stays false on all three:
                // the flag is the Idempotency-Key replay bit (every non-POST
                // entry is mechanically false, T4.10), not HTTP semantics.
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/sessions"),
                    operation_id: "list_sessions".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/sessions/{session_id}"),
                    operation_id: "revoke_session".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/sessions"),
                    operation_id: "revoke_other_sessions".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/users/me"),
                    operation_id: "update_me".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/users"),
                    operation_id: "create_user".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/users"),
                    operation_id: "list_users".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/users/{user_id}/disable"),
                    operation_id: "disable_user".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/users/{user_id}/enable"),
                    operation_id: "enable_user".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/users/{user_id}/reset-password"),
                    operation_id: "reset_password".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/users/{user_id}/activation-link"),
                    operation_id: "regenerate_activation_link".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/users/{user_id}/system-admin"),
                    operation_id: "set_system_admin".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/users/{user_id}/memberships"),
                    operation_id: "list_user_memberships".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/admin/audit"),
                    operation_id: "list_platform_audit".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                // v2-e4-s3b-key-families: the single `/api-keys` family split
                // into `/personal-api-keys` (the key acts as its owner) and
                // `/agent-api-keys` (the key binds to an existing agent
                // principal). Both creates are ordinary retried creates with
                // no one-shot secret semantics (the secret is returned once,
                // but a 5xx retry re-executing is acceptable, exactly like
                // `create_agent`), so both are wired to the Idempotency-Key
                // middleware and declared `idempotent: true`.
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/personal-api-keys"),
                    operation_id: "create_personal_api_key".to_string(),
                    action: None,
                    v2: None,
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/personal-api-keys"),
                    operation_id: "list_personal_api_keys".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/personal-api-keys/{key_id}"),
                    operation_id: "revoke_personal_api_key".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/personal-api-keys/{key_id}"),
                    operation_id: "update_personal_api_key".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/personal-api-keys/{key_id}/grants"),
                    operation_id: "list_personal_api_key_grants".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/personal-api-keys/{key_id}/grants/{grant_id}"),
                    operation_id: "delete_personal_api_key_grant".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/agent-api-keys"),
                    operation_id: "create_agent_api_key".to_string(),
                    action: None,
                    v2: None,
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/agent-api-keys"),
                    operation_id: "list_agent_api_keys".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/agent-api-keys/{key_id}"),
                    operation_id: "revoke_agent_api_key".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/agent-api-keys/{key_id}"),
                    operation_id: "update_agent_api_key".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/agent-api-keys/{key_id}/grants"),
                    operation_id: "list_agent_api_key_grants".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/agent-api-keys/{key_id}/grants/{grant_id}"),
                    operation_id: "delete_agent_api_key_grant".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                // v2-e4-s3a-agents: first-class agent principals owned by the
                // calling user. `create_agent` is an ordinary retried create
                // with no one-shot secret, so it is wired to the
                // Idempotency-Key middleware and declared `idempotent: true`
                // (wired/declared sets move together per T4.15). The flag is
                // the Idempotency-Key replay bit, not HTTP semantics.
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/agents"),
                    operation_id: "create_agent".to_string(),
                    action: None,
                    v2: None,
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/agents"),
                    operation_id: "list_agents".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/agents/{agent_id}"),
                    operation_id: "get_agent".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/agents/{agent_id}/deactivate"),
                    operation_id: "deactivate_agent".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/agents/{agent_id}/reactivate"),
                    operation_id: "reactivate_agent".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/projects/{project_slug}/grants"),
                    operation_id: "create_project_grant".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "project",
                        action: action("custos::grant::create"),
                        target: TargetSource::Project,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/projects/{project_slug}/grants"),
                    operation_id: "list_project_grants".to_string(),
                    action: Some(action("custos::grants::read")),
                    v2: Some(V2Target {
                        kind: "project",
                        action: action("acta::project::read_grants"),
                        target: TargetSource::Project,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/projects/{project_slug}/grants/{grant_id}"),
                    operation_id: "delete_project_grant".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "project",
                        action: action("custos::grant::delete"),
                        target: TargetSource::Project,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/grants"),
                    operation_id: "create_workspace_grant".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("custos::grant::create"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/grants"),
                    operation_id: "list_workspace_grants".to_string(),
                    action: Some(action("custos::grants::read")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::read_grants"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/grants/{grant_id}"),
                    operation_id: "delete_workspace_grant".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("custos::grant::delete"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/groups"),
                    operation_id: "create_group".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("custos::group::create"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/groups"),
                    operation_id: "list_groups".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::manage_members"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/groups/{group_id}"),
                    operation_id: "delete_group".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("custos::group::delete"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/groups/{group_id}/members"),
                    operation_id: "add_group_member".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("custos::group::add_member"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/groups/{group_id}/members"),
                    operation_id: "list_group_members".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::manage_members"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/groups/{group_id}/members/{user_id}"),
                    operation_id: "remove_group_member".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("custos::group::remove_member"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/audit"),
                    operation_id: "list_workspace_audit".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::manage_access"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                // E11-S8 design D5: self-service discovery — any
                // authenticated principal, no capability action (same shape
                // as `/auth/me`). `idempotent: false` is the
                // Idempotency-Key replay flag, not HTTP semantics (spec
                // reconciliation F5) — this is still a pure, side-effect-free
                // GET (INV-DISCOVER-PURE).
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/discover"),
                    operation_id: "discover".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/auth/login"),
                    operation_id: "login".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: true,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/activate/{token}"),
                    operation_id: "get_activation_info".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: true,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/activate/{token}"),
                    operation_id: "post_activate".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: true,
                },
                // v2-e5-s4-authz-routes: platform-admin administration of V2
                // custom roles, grants and deny rules. Every handler gates on
                // a platform admin/root session in its body (`action: None`,
                // like agents/sessions). The three POST creates carry the
                // Idempotency-Key replay bit; every other entry is
                // mechanically `false` (T4.10).
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/roles"),
                    operation_id: "list_roles".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/roles"),
                    operation_id: "create_role".to_string(),
                    action: None,
                    v2: None,
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/roles/{role_id}"),
                    operation_id: "update_role".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/roles/{role_id}"),
                    operation_id: "delete_role".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/grants"),
                    operation_id: "list_grants_v2".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/grants"),
                    operation_id: "create_grant_v2".to_string(),
                    action: None,
                    v2: None,
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/grants/{grant_id}"),
                    operation_id: "delete_grant_v2".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/denies"),
                    operation_id: "list_denies".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/denies"),
                    operation_id: "create_deny".to_string(),
                    action: None,
                    v2: None,
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/denies/{deny_id}"),
                    operation_id: "delete_deny".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                // v2-e5-s6b-authorize-route: any authenticated principal asks
                // the V2 authorization service about its own authority.
                // Reads carried by POST (like `search_content`), so not
                // idempotent; `action: None` because the service enforces
                // the caller's ceiling itself.
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/authorize"),
                    operation_id: "authorize".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/authorize/batch"),
                    operation_id: "authorize_batch".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                // E11-S3a design D2: custos's own health/ready probe,
                // namespaced (`/api/v2/custos/health|ready`) —
                // unreinterpreted, unlike root `/ready`'s aggregate.
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/health"),
                    operation_id: "custos_health".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: true,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/ready"),
                    operation_id: "custos_ready".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: true,
                },
            ],
            dto_owner: Some(component("custos")),
        },
        authorization: Authorization {
            // v2-e5-s4-authz-routes: the Custos V2 resource/action catalog
            // (requirements §4, singular kinds per D-S2-1). The registry is
            // the product's catalog declaration; the validation `Catalog`
            // the authorization routes use is built from it. Custos declares
            // no built-in roles and no principal sets in this release:
            // Custos administration is platform-admin/root, not role-based.
            resource_kinds: vec![
                "user".to_string(),
                "agent".to_string(),
                "session".to_string(),
                "personal_api_key".to_string(),
                "agent_api_key".to_string(),
                "role".to_string(),
                "grant".to_string(),
                "group".to_string(),
                "deny".to_string(),
                "share_link_credential".to_string(),
                "audit".to_string(),
                "platform".to_string(),
            ],
            actions: vec![
                // V1 route/scope vocabulary (plural family), kept untouched
                // beside the V2 catalog; it is not of a declared V2 kind and
                // is filtered out when the validation catalog is built.
                action("custos::grants::read"),
                action("custos::user::read"),
                action("custos::user::create"),
                action("custos::user::update_self"),
                action("custos::user::update"),
                action("custos::user::deactivate"),
                action("custos::user::reactivate"),
                action("custos::user::reset_password"),
                action("custos::user::set_platform_admin"),
                action("custos::user::regenerate_activation"),
                action("custos::user::list_memberships"),
                action("custos::agent::read"),
                action("custos::agent::create"),
                action("custos::agent::update"),
                action("custos::agent::deactivate"),
                action("custos::agent::reactivate"),
                action("custos::agent::transfer_owner"),
                action("custos::session::create"),
                action("custos::session::revoke_own"),
                action("custos::session::revoke"),
                action("custos::personal_api_key::read_own"),
                action("custos::personal_api_key::create_own"),
                action("custos::personal_api_key::update_own"),
                action("custos::personal_api_key::revoke_own"),
                action("custos::personal_api_key::read"),
                action("custos::personal_api_key::revoke"),
                action("custos::agent_api_key::read"),
                action("custos::agent_api_key::create"),
                action("custos::agent_api_key::update"),
                action("custos::agent_api_key::revoke"),
                action("custos::role::read"),
                action("custos::role::create"),
                action("custos::role::update"),
                action("custos::role::delete"),
                action("custos::grant::read"),
                action("custos::grant::create"),
                action("custos::grant::delete"),
                action("custos::group::read"),
                action("custos::group::create"),
                action("custos::group::update"),
                action("custos::group::delete"),
                action("custos::group::add_member"),
                action("custos::group::remove_member"),
                action("custos::deny::read"),
                action("custos::deny::create"),
                action("custos::deny::delete"),
                action("custos::share_link_credential::issue"),
                action("custos::share_link_credential::validate"),
                action("custos::share_link_credential::revoke"),
                action("custos::audit::read_workspace_scope"),
                action("custos::audit::read_platform"),
                action("custos::platform::administer"),
                action("custos::platform::break_glass"),
            ],
            role_definitions: vec![],
            role_definitions_v2: vec![],
            principal_sets: vec![],
            provider: true,
        },
        diagnostics: Diagnostics {
            health: true,
            readiness: true,
            doctor: true,
        },
        experience: Experience {
            navigation_providers: vec!["custos.admin".to_string()],
            context_providers: vec![],
        },
        persistence: Some(Persistence {
            schema: schema("custos"),
            migration_owner: component("custos"),
            schema_contracts_provided: vec![contract("custos.principals")],
            schema_contracts_required: vec![contract("platform.core")],
        }),
        config: Some(config("CustosConfig", "ATLAS_CUSTOS_")),
        workers: vec![],
        satellites: vec![],
    }
}

/// Acta: workspaces, projects, documents, boards, tasks, search, webhooks,
/// automations, and every workspace-scoped surface (see the ownership
/// artifact for the full module list, including the A1-A8 resolutions and
/// the `workspaces`/`members` schema-ownership findings). Depends on
/// `platform` and `custos`; requires `storage.blob` mandatorily and
/// `search.semantic` optionally.
fn acta_entry() -> ComponentEntry {
    ComponentEntry {
        identity: Identity {
            stable_id: component("acta"),
            kind: ComponentKind::Product,
            contract_version: ContractVersion::new(1),
        },
        dependencies: vec![
            Dependency {
                component: component("platform"),
                min_contract: ContractVersion::new(1),
            },
            Dependency {
                component: component("custos"),
                min_contract: ContractVersion::new(1),
            },
        ],
        capabilities: Capabilities {
            provided: vec![],
            required_mandatory: vec![capability("storage.blob")],
            required_optional: vec![capability("search.semantic")],
        },
        api: Api {
            namespace: Some("acta".to_string()),
            routes: vec![
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/admin/trash"),
                    operation_id: "list_trash".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/admin/trash/restore"),
                    operation_id: "restore_trash".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/admin/trash/purge"),
                    operation_id: "purge_trash".to_string(),
                    action: None,
                    v2: None,
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/admin/trash/purges/{operation_id}"),
                    operation_id: "get_purge_status".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces"),
                    operation_id: "list_workspaces".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces"),
                    operation_id: "create_workspace".to_string(),
                    action: None,
                    v2: None,
                    idempotent: true,
                    is_public: false,
                },
                // v2-e7-s2: every workspace-scoped route declares its V2
                // question (`v2`). Convention for lists: a kind-specific
                // list declares `<child>::read` on its container (documents
                // under a project ask `document::read` on the project,
                // saved searches ask `saved_search::read` on the workspace);
                // creation declares `<child>::create` on the container.
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}"),
                    operation_id: "get_workspace".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}"),
                    operation_id: "update_workspace".to_string(),
                    action: Some(action("acta::config::update")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::update"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/admin/workspaces"),
                    operation_id: "admin_list_workspaces".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/admin/workspaces/{ws}"),
                    operation_id: "admin_update_workspace".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/admin/workspaces/{ws}"),
                    operation_id: "admin_delete_workspace".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/admin/status-templates"),
                    operation_id: "list_platform_status_templates".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/admin/status-templates"),
                    operation_id: "create_platform_status_template".to_string(),
                    action: None,
                    v2: None,
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/admin/status-templates/{template_id}"),
                    operation_id: "update_platform_status_template".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/admin/status-templates/{template_id}"),
                    operation_id: "delete_platform_status_template".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/projects"),
                    operation_id: "create_project".to_string(),
                    action: Some(action("acta::projects::create")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::project::create"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/projects"),
                    operation_id: "list_projects".to_string(),
                    action: Some(action("acta::projects::read")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/projects/{project_slug}"),
                    operation_id: "get_project".to_string(),
                    action: Some(action("acta::projects::read")),
                    v2: Some(V2Target {
                        kind: "project",
                        action: action("acta::project::read"),
                        target: TargetSource::Project,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/projects/{project_slug}"),
                    operation_id: "update_project".to_string(),
                    action: Some(action("acta::projects::update")),
                    v2: Some(V2Target {
                        kind: "project",
                        action: action("acta::project::update"),
                        target: TargetSource::Project,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/projects/{project_slug}"),
                    operation_id: "delete_project".to_string(),
                    action: Some(action("acta::projects::delete")),
                    v2: Some(V2Target {
                        kind: "project",
                        action: action("acta::project::delete"),
                        target: TargetSource::Project,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/members"),
                    operation_id: "list_workspace_members".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/members"),
                    operation_id: "add_member".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::manage_members"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/assignable-users"),
                    operation_id: "list_assignable_users".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/members/{user_id}"),
                    operation_id: "update_member_role".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::manage_members"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/members/{user_id}"),
                    operation_id: "remove_member".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::manage_members"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/tags"),
                    operation_id: "list_tags".to_string(),
                    action: Some(action("acta::config::read")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/tags"),
                    operation_id: "create_tag".to_string(),
                    action: Some(action("acta::config::create")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::manage_config"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/tags/used"),
                    operation_id: "list_used_labels".to_string(),
                    action: Some(action("acta::config::read")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/tags/{tag_id}"),
                    operation_id: "patch_tag".to_string(),
                    action: Some(action("acta::config::update")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::manage_config"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/tags/{tag_id}"),
                    operation_id: "delete_tag".to_string(),
                    action: Some(action("acta::config::delete")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::manage_config"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/status-templates"),
                    operation_id: "list_status_templates".to_string(),
                    action: Some(action("acta::boards::read")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/status-templates"),
                    operation_id: "create_status_template".to_string(),
                    action: Some(action("acta::boards::create")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::manage_config"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/status-templates/{template_id}"),
                    operation_id: "update_status_template".to_string(),
                    action: Some(action("acta::boards::update")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::manage_config"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/status-templates/{template_id}"),
                    operation_id: "delete_status_template".to_string(),
                    action: Some(action("acta::boards::delete")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::manage_config"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/boards/{board_id}/apply-status-templates"),
                    operation_id: "apply_status_templates".to_string(),
                    action: Some(action("acta::boards::update")),
                    v2: Some(V2Target {
                        kind: "board",
                        action: action("acta::board::manage_columns"),
                        target: TargetSource::Board,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/property-definitions"),
                    operation_id: "list_property_definitions".to_string(),
                    action: Some(action("acta::config::read")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/property-definitions"),
                    operation_id: "create_property_definition".to_string(),
                    action: Some(action("acta::config::create")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::manage_config"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path(
                        "/workspaces/{ws}/property-definitions/{property_definition_id}",
                    ),
                    operation_id: "delete_property_definition".to_string(),
                    action: Some(action("acta::config::delete")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::manage_config"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/saved-searches"),
                    operation_id: "list_saved_searches".to_string(),
                    action: Some(action("acta::saved_searches::read")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::saved_search::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/saved-searches"),
                    operation_id: "create_saved_search".to_string(),
                    action: Some(action("acta::saved_searches::create")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::saved_search::create"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/saved-searches/{id}"),
                    operation_id: "rename_saved_search".to_string(),
                    action: Some(action("acta::saved_searches::update")),
                    v2: Some(V2Target {
                        kind: "saved_search",
                        action: action("acta::saved_search::update"),
                        target: TargetSource::WorkspaceChild {
                            kind: "saved_search",
                            param: "id",
                        },
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/saved-searches/{id}"),
                    operation_id: "delete_saved_search".to_string(),
                    action: Some(action("acta::saved_searches::delete")),
                    v2: Some(V2Target {
                        kind: "saved_search",
                        action: action("acta::saved_search::delete"),
                        target: TargetSource::WorkspaceChild {
                            kind: "saved_search",
                            param: "id",
                        },
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/task-views"),
                    operation_id: "list_task_views".to_string(),
                    action: Some(action("acta::task_views::read")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::task_view::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/task-views"),
                    operation_id: "create_task_view".to_string(),
                    action: Some(action("acta::task_views::create")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::task_view::create"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/task-views/{id}"),
                    operation_id: "get_task_view".to_string(),
                    action: Some(action("acta::task_views::read")),
                    v2: Some(V2Target {
                        kind: "task_view",
                        action: action("acta::task_view::read"),
                        target: TargetSource::WorkspaceChild {
                            kind: "task_view",
                            param: "id",
                        },
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/task-views/{id}"),
                    operation_id: "update_task_view".to_string(),
                    action: Some(action("acta::task_views::update")),
                    v2: Some(V2Target {
                        kind: "task_view",
                        action: action("acta::task_view::update"),
                        target: TargetSource::WorkspaceChild {
                            kind: "task_view",
                            param: "id",
                        },
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/task-views/{id}"),
                    operation_id: "delete_task_view".to_string(),
                    action: Some(action("acta::task_views::delete")),
                    v2: Some(V2Target {
                        kind: "task_view",
                        action: action("acta::task_view::delete"),
                        target: TargetSource::WorkspaceChild {
                            kind: "task_view",
                            param: "id",
                        },
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/projects/{project_slug}/boards"),
                    operation_id: "create_board".to_string(),
                    action: Some(action("acta::boards::create")),
                    v2: Some(V2Target {
                        kind: "project",
                        action: action("acta::board::create"),
                        target: TargetSource::Project,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/projects/{project_slug}/boards"),
                    operation_id: "list_boards".to_string(),
                    action: Some(action("acta::boards::read")),
                    v2: Some(V2Target {
                        kind: "project",
                        action: action("acta::board::read"),
                        target: TargetSource::Project,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/boards/{board_id}"),
                    operation_id: "get_board".to_string(),
                    action: Some(action("acta::boards::read")),
                    v2: Some(V2Target {
                        kind: "board",
                        action: action("acta::board::read"),
                        target: TargetSource::Board,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/boards/{board_id}"),
                    operation_id: "update_board".to_string(),
                    action: Some(action("acta::boards::update")),
                    v2: Some(V2Target {
                        kind: "board",
                        action: action("acta::board::update"),
                        target: TargetSource::Board,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/boards/{board_id}"),
                    operation_id: "delete_board".to_string(),
                    action: Some(action("acta::boards::delete")),
                    v2: Some(V2Target {
                        kind: "board",
                        action: action("acta::board::delete"),
                        target: TargetSource::Board,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/boards/{board_id}/move"),
                    operation_id: "move_board".to_string(),
                    action: Some(action("acta::boards::update")),
                    v2: Some(V2Target {
                        kind: "board",
                        action: action("acta::board::move"),
                        target: TargetSource::Board,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/boards/{board_id}/archive"),
                    operation_id: "archive_board".to_string(),
                    action: Some(action("acta::boards::update")),
                    v2: Some(V2Target {
                        kind: "board",
                        action: action("acta::board::archive"),
                        target: TargetSource::Board,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/boards/{board_id}/unarchive"),
                    operation_id: "unarchive_board".to_string(),
                    action: Some(action("acta::boards::update")),
                    v2: Some(V2Target {
                        kind: "board",
                        action: action("acta::board::archive"),
                        target: TargetSource::Board,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/boards/{board_id}/columns"),
                    operation_id: "create_column".to_string(),
                    action: Some(action("acta::boards::update")),
                    v2: Some(V2Target {
                        kind: "board",
                        action: action("acta::board::manage_columns"),
                        target: TargetSource::Board,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/boards/{board_id}/columns"),
                    operation_id: "list_columns".to_string(),
                    action: Some(action("acta::boards::read")),
                    v2: Some(V2Target {
                        kind: "board",
                        action: action("acta::board::read"),
                        target: TargetSource::Board,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/boards/{board_id}/columns/{column_id}"),
                    operation_id: "update_column".to_string(),
                    action: Some(action("acta::boards::update")),
                    v2: Some(V2Target {
                        kind: "board",
                        action: action("acta::board::manage_columns"),
                        target: TargetSource::Board,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/boards/{board_id}/columns/{column_id}"),
                    operation_id: "delete_column".to_string(),
                    action: Some(action("acta::boards::update")),
                    v2: Some(V2Target {
                        kind: "board",
                        action: action("acta::board::manage_columns"),
                        target: TargetSource::Board,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/boards/{board_id}/tasks"),
                    operation_id: "create_task".to_string(),
                    action: Some(action("acta::tasks::create")),
                    v2: Some(V2Target {
                        kind: "board",
                        action: action("acta::task::create"),
                        target: TargetSource::Board,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/boards/{board_id}/tasks"),
                    operation_id: "list_tasks".to_string(),
                    action: Some(action("acta::tasks::read")),
                    v2: Some(V2Target {
                        kind: "board",
                        action: action("acta::task::read"),
                        target: TargetSource::Board,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/boards/{board_id}/presence"),
                    operation_id: "heartbeat".to_string(),
                    action: Some(action("acta::boards::read")),
                    v2: Some(V2Target {
                        kind: "board",
                        action: action("acta::board::presence"),
                        target: TargetSource::Board,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/boards/{board_id}/presence"),
                    operation_id: "leave".to_string(),
                    action: Some(action("acta::boards::read")),
                    v2: Some(V2Target {
                        kind: "board",
                        action: action("acta::board::presence"),
                        target: TargetSource::Board,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/documents/{slug}/presence"),
                    operation_id: "document_heartbeat".to_string(),
                    action: Some(action("acta::docs::read")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::presence"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/documents/{slug}/presence"),
                    operation_id: "document_leave".to_string(),
                    action: Some(action("acta::docs::read")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::presence"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/tasks"),
                    operation_id: "list_workspace_tasks".to_string(),
                    action: Some(action("acta::tasks::read")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}"),
                    operation_id: "get_task".to_string(),
                    action: Some(action("acta::tasks::read")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::read"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}"),
                    operation_id: "update_task".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::update"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}"),
                    operation_id: "delete_task".to_string(),
                    action: Some(action("acta::tasks::delete")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::delete"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/move"),
                    operation_id: "move_task".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::move"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/assignees"),
                    operation_id: "list_assignees".to_string(),
                    action: Some(action("acta::tasks::read")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::read"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/assignees"),
                    operation_id: "add_assignee".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::assign"),
                        target: TargetSource::Task,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path(
                        "/workspaces/{ws}/tasks/{readable_id}/assignees/{assignee_ref}",
                    ),
                    operation_id: "remove_assignee".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::assign"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/references"),
                    operation_id: "list_references".to_string(),
                    action: Some(action("acta::tasks::read")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::read"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/references"),
                    operation_id: "create_reference".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::reference"),
                        target: TargetSource::Task,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/references/batch"),
                    operation_id: "create_references_batch".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::reference"),
                        target: TargetSource::Task,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path(
                        "/workspaces/{ws}/tasks/{readable_id}/references/{reference_id}",
                    ),
                    operation_id: "delete_reference".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::reference"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/attachments"),
                    operation_id: "upload_task_attachment".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::attach"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/attachments"),
                    operation_id: "list_task_attachments".to_string(),
                    action: Some(action("acta::tasks::read")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::read"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path(
                        "/workspaces/{ws}/tasks/{readable_id}/attachments/{attachment_id}/content",
                    ),
                    operation_id: "download_task_attachment".to_string(),
                    action: Some(action("acta::tasks::read")),
                    v2: Some(V2Target {
                        kind: "attachment",
                        action: action("acta::attachment::read"),
                        target: TargetSource::Attachment,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path(
                        "/workspaces/{ws}/tasks/{readable_id}/attachments/{attachment_id}",
                    ),
                    operation_id: "rename_task_attachment".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "attachment",
                        action: action("acta::attachment::rename"),
                        target: TargetSource::Attachment,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path(
                        "/workspaces/{ws}/tasks/{readable_id}/attachments/{attachment_id}",
                    ),
                    operation_id: "delete_task_attachment".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "attachment",
                        action: action("acta::attachment::delete"),
                        target: TargetSource::Attachment,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path(
                        "/workspaces/{ws}/tasks/{readable_id}/comments/{comment_id}/attachments",
                    ),
                    operation_id: "upload_task_comment_attachment".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::attach"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path(
                        "/workspaces/{ws}/tasks/{readable_id}/comments/{comment_id}/attachments",
                    ),
                    operation_id: "list_task_comment_attachments".to_string(),
                    action: Some(action("acta::tasks::read")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::read"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/comment-drafts"),
                    operation_id: "create_task_comment_draft".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::comment"),
                        target: TargetSource::Task,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path(
                        "/workspaces/{ws}/tasks/{readable_id}/comment-drafts/{draft_id}",
                    ),
                    operation_id: "cancel_task_comment_draft".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::comment"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path(
                        "/workspaces/{ws}/tasks/{readable_id}/comment-drafts/{draft_id}/attachments",
                    ),
                    operation_id: "upload_task_comment_draft_attachment".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::attach"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path(
                        "/workspaces/{ws}/tasks/{readable_id}/comments/{comment_id}/attachments/{attachment_id}/content",
                    ),
                    operation_id: "download_task_comment_attachment".to_string(),
                    action: Some(action("acta::tasks::read")),
                    v2: Some(V2Target {
                        kind: "attachment",
                        action: action("acta::attachment::read"),
                        target: TargetSource::Attachment,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path(
                        "/workspaces/{ws}/tasks/{readable_id}/comments/{comment_id}/attachments/{attachment_id}",
                    ),
                    operation_id: "delete_task_comment_attachment".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "attachment",
                        action: action("acta::attachment::delete"),
                        target: TargetSource::Attachment,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/backlinks"),
                    operation_id: "list_task_backlinks".to_string(),
                    action: Some(action("acta::tasks::read")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::read"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/graph"),
                    operation_id: "get_task_graph".to_string(),
                    action: Some(action("acta::tasks::read")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::read"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/checklist"),
                    operation_id: "list_checklist".to_string(),
                    action: Some(action("acta::tasks::read")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::read"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/checklist"),
                    operation_id: "create_checklist_item".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::manage_checklist"),
                        target: TargetSource::Task,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/checklist/{item_id}"),
                    operation_id: "update_checklist_item".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::manage_checklist"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/checklist/{item_id}"),
                    operation_id: "delete_checklist_item".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::manage_checklist"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path(
                        "/workspaces/{ws}/tasks/{readable_id}/checklist/{item_id}/promote",
                    ),
                    operation_id: "promote_checklist_item".to_string(),
                    action: Some(action("acta::tasks::create")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::manage_checklist"),
                        target: TargetSource::Task,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/subtasks"),
                    operation_id: "list_subtasks".to_string(),
                    action: Some(action("acta::tasks::read")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::read"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/subtasks"),
                    operation_id: "create_subtask".to_string(),
                    action: Some(action("acta::tasks::create")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::create"),
                        target: TargetSource::Task,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/promote"),
                    operation_id: "promote_subtask".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::move"),
                        target: TargetSource::Task,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/parent"),
                    operation_id: "set_task_parent".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::move"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/activity"),
                    operation_id: "list_activity".to_string(),
                    action: Some(action("acta::tasks::read")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::read_activity"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/comments"),
                    operation_id: "list_comments".to_string(),
                    action: Some(action("acta::tasks::read")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::read"),
                        target: TargetSource::Task,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/comments"),
                    operation_id: "create_task_comment".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "task",
                        action: action("acta::task::comment"),
                        target: TargetSource::Task,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/comments/{comment_id}"),
                    operation_id: "update_comment".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "comment",
                        action: action("acta::comment::update_own"),
                        target: TargetSource::Comment,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/tasks/{readable_id}/comments/{comment_id}"),
                    operation_id: "delete_comment".to_string(),
                    action: Some(action("acta::tasks::update")),
                    v2: Some(V2Target {
                        kind: "comment",
                        action: action("acta::comment::delete_own"),
                        target: TargetSource::Comment,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/activity"),
                    operation_id: "list_workspace_activity".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::read_activity"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/projects/{project_slug}/documents"),
                    operation_id: "create_document".to_string(),
                    action: Some(action("acta::docs::create")),
                    v2: Some(V2Target {
                        kind: "project",
                        action: action("acta::document::create"),
                        target: TargetSource::Project,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/projects/{project_slug}/documents"),
                    operation_id: "list_documents".to_string(),
                    action: Some(action("acta::docs::read")),
                    v2: Some(V2Target {
                        kind: "project",
                        action: action("acta::document::read"),
                        target: TargetSource::Project,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/documents/{slug}"),
                    operation_id: "get_document".to_string(),
                    action: Some(action("acta::docs::read")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::read"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/documents/{slug}"),
                    operation_id: "update_document".to_string(),
                    action: Some(action("acta::docs::update")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::update"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/documents/{slug}"),
                    operation_id: "delete_document".to_string(),
                    action: Some(action("acta::docs::delete")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::delete"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Put,
                    path: route_path("/workspaces/{ws}/documents/{slug}/content"),
                    operation_id: "update_content".to_string(),
                    action: Some(action("acta::docs::update")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::update_content"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/documents/{slug}/compact"),
                    operation_id: "get_document_compact".to_string(),
                    action: Some(action("acta::docs::read")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::read"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/documents/{slug}/content/range"),
                    operation_id: "get_content_range".to_string(),
                    action: Some(action("acta::docs::read")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::read"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/documents/{slug}/content/range"),
                    operation_id: "edit_content_range".to_string(),
                    action: Some(action("acta::docs::update")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::update_content"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/documents/{slug}/content/search"),
                    operation_id: "search_content".to_string(),
                    action: Some(action("acta::docs::read")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::read"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/documents/{slug}/history"),
                    operation_id: "list_history".to_string(),
                    action: Some(action("acta::docs::read")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::read_history"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/documents/{slug}/revisions/{seq}"),
                    operation_id: "get_revision_content".to_string(),
                    action: Some(action("acta::docs::read")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::read_history"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/documents/{slug}/backlinks"),
                    operation_id: "list_backlinks".to_string(),
                    action: Some(action("acta::docs::read")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::read"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/documents/{slug}/frontmatter"),
                    operation_id: "get_frontmatter".to_string(),
                    action: Some(action("acta::docs::read")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::read"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/documents/{slug}/attachments"),
                    operation_id: "upload_attachment".to_string(),
                    action: Some(action("acta::docs::update")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::attach"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/documents/{slug}/attachments"),
                    operation_id: "list_attachments".to_string(),
                    action: Some(action("acta::docs::read")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::read"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/attachments"),
                    operation_id: "list_workspace_attachments".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/attachments/{attachment_id}"),
                    operation_id: "download_attachment".to_string(),
                    action: Some(action("acta::docs::read")),
                    v2: Some(V2Target {
                        kind: "attachment",
                        action: action("acta::attachment::read"),
                        target: TargetSource::Attachment,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/attachments/{attachment_id}"),
                    operation_id: "rename_workspace_attachment".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "attachment",
                        action: action("acta::attachment::rename"),
                        target: TargetSource::Attachment,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/attachments/{attachment_id}"),
                    operation_id: "delete_attachment".to_string(),
                    action: Some(action("acta::docs::update")),
                    v2: Some(V2Target {
                        kind: "attachment",
                        action: action("acta::attachment::delete"),
                        target: TargetSource::Attachment,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path(
                        "/workspaces/{ws}/documents/{slug}/comments/{comment_id}/attachments",
                    ),
                    operation_id: "upload_document_comment_attachment".to_string(),
                    action: Some(action("acta::docs::update")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::attach"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path(
                        "/workspaces/{ws}/documents/{slug}/comments/{comment_id}/attachments",
                    ),
                    operation_id: "list_document_comment_attachments".to_string(),
                    action: Some(action("acta::docs::read")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::read"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/documents/{slug}/comment-drafts"),
                    operation_id: "create_document_comment_draft".to_string(),
                    action: Some(action("acta::docs::update")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::comment"),
                        target: TargetSource::Document,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/documents/{slug}/comment-drafts/{draft_id}"),
                    operation_id: "cancel_document_comment_draft".to_string(),
                    action: Some(action("acta::docs::update")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::comment"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path(
                        "/workspaces/{ws}/documents/{slug}/comment-drafts/{draft_id}/attachments",
                    ),
                    operation_id: "upload_document_comment_draft_attachment".to_string(),
                    action: Some(action("acta::docs::update")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::attach"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path(
                        "/workspaces/{ws}/documents/{slug}/comments/{comment_id}/attachments/{attachment_id}",
                    ),
                    operation_id: "download_document_comment_attachment".to_string(),
                    action: Some(action("acta::docs::read")),
                    v2: Some(V2Target {
                        kind: "attachment",
                        action: action("acta::attachment::read"),
                        target: TargetSource::Attachment,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path(
                        "/workspaces/{ws}/documents/{slug}/comments/{comment_id}/attachments/{attachment_id}",
                    ),
                    operation_id: "delete_document_comment_attachment".to_string(),
                    action: Some(action("acta::docs::update")),
                    v2: Some(V2Target {
                        kind: "attachment",
                        action: action("acta::attachment::delete"),
                        target: TargetSource::Attachment,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/documents/{slug}/move"),
                    operation_id: "move_document".to_string(),
                    action: Some(action("acta::docs::update")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::move"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/documents/moves/batch"),
                    operation_id: "move_documents_batch".to_string(),
                    action: Some(action("acta::docs::update")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/documents/{slug}/copy"),
                    operation_id: "copy_document".to_string(),
                    action: Some(action("acta::docs::create")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::copy"),
                        target: TargetSource::Document,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/documents/{slug}/comments"),
                    operation_id: "list_document_comments".to_string(),
                    action: Some(action("acta::docs::read")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::read"),
                        target: TargetSource::Document,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/documents/{slug}/comments"),
                    operation_id: "create_document_comment".to_string(),
                    action: Some(action("acta::docs::update")),
                    v2: Some(V2Target {
                        kind: "document",
                        action: action("acta::document::comment"),
                        target: TargetSource::Document,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/documents/{slug}/comments/{comment_id}"),
                    operation_id: "update_document_comment".to_string(),
                    action: Some(action("acta::docs::update")),
                    v2: Some(V2Target {
                        kind: "comment",
                        action: action("acta::comment::update_own"),
                        target: TargetSource::Comment,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/documents/{slug}/comments/{comment_id}"),
                    operation_id: "delete_document_comment".to_string(),
                    action: Some(action("acta::docs::update")),
                    v2: Some(V2Target {
                        kind: "comment",
                        action: action("acta::comment::delete_own"),
                        target: TargetSource::Comment,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/projects/{project_slug}/folders"),
                    operation_id: "create_folder".to_string(),
                    action: Some(action("acta::folders::create")),
                    v2: Some(V2Target {
                        kind: "project",
                        action: action("acta::folder::create"),
                        target: TargetSource::Project,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/projects/{project_slug}/folders"),
                    operation_id: "list_folders".to_string(),
                    action: Some(action("acta::folders::read")),
                    v2: Some(V2Target {
                        kind: "project",
                        action: action("acta::folder::read"),
                        target: TargetSource::Project,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/folders/{folder_id}"),
                    operation_id: "get_folder".to_string(),
                    action: Some(action("acta::folders::read")),
                    v2: Some(V2Target {
                        kind: "folder",
                        action: action("acta::folder::read"),
                        target: TargetSource::Folder,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/folders/{folder_id}"),
                    operation_id: "rename_folder".to_string(),
                    action: Some(action("acta::folders::update")),
                    v2: Some(V2Target {
                        kind: "folder",
                        action: action("acta::folder::update"),
                        target: TargetSource::Folder,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/folders/{folder_id}"),
                    operation_id: "delete_folder".to_string(),
                    action: Some(action("acta::folders::delete")),
                    v2: Some(V2Target {
                        kind: "folder",
                        action: action("acta::folder::delete"),
                        target: TargetSource::Folder,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/folders/{folder_id}/move"),
                    operation_id: "move_folder".to_string(),
                    action: Some(action("acta::folders::update")),
                    v2: Some(V2Target {
                        kind: "folder",
                        action: action("acta::folder::move"),
                        target: TargetSource::Folder,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/folders/{folder_id}/copy"),
                    operation_id: "copy_folder".to_string(),
                    action: Some(action("acta::folders::create")),
                    v2: Some(V2Target {
                        kind: "folder",
                        action: action("acta::folder::copy"),
                        target: TargetSource::Folder,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/webhooks"),
                    operation_id: "create_webhook".to_string(),
                    action: Some(action("acta::webhooks::create")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::webhook::create"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/webhooks"),
                    operation_id: "list_webhooks".to_string(),
                    action: Some(action("acta::webhooks::read")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::webhook::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/webhooks/{webhook_id}"),
                    operation_id: "get_webhook".to_string(),
                    action: Some(action("acta::webhooks::read")),
                    v2: Some(V2Target {
                        kind: "webhook",
                        action: action("acta::webhook::read"),
                        target: TargetSource::WorkspaceChild {
                            kind: "webhook",
                            param: "webhook_id",
                        },
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/webhooks/{webhook_id}"),
                    operation_id: "update_webhook".to_string(),
                    action: Some(action("acta::webhooks::update")),
                    v2: Some(V2Target {
                        kind: "webhook",
                        action: action("acta::webhook::update"),
                        target: TargetSource::WorkspaceChild {
                            kind: "webhook",
                            param: "webhook_id",
                        },
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/webhooks/{webhook_id}"),
                    operation_id: "delete_webhook".to_string(),
                    action: Some(action("acta::webhooks::delete")),
                    v2: Some(V2Target {
                        kind: "webhook",
                        action: action("acta::webhook::delete"),
                        target: TargetSource::WorkspaceChild {
                            kind: "webhook",
                            param: "webhook_id",
                        },
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/webhooks/{webhook_id}/deliveries"),
                    operation_id: "list_webhook_deliveries".to_string(),
                    action: Some(action("acta::webhooks::read")),
                    v2: Some(V2Target {
                        kind: "webhook",
                        action: action("acta::webhook::read_deliveries"),
                        target: TargetSource::WorkspaceChild {
                            kind: "webhook",
                            param: "webhook_id",
                        },
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/integration-configs"),
                    operation_id: "create_integration_config".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::integration_config::create"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/integration-configs"),
                    operation_id: "list_integration_configs".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::integration_config::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/integration-configs/{config_id}"),
                    operation_id: "get_integration_config".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "integration_config",
                        action: action("acta::integration_config::read"),
                        target: TargetSource::WorkspaceChild {
                            kind: "integration_config",
                            param: "config_id",
                        },
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/integration-configs/{config_id}"),
                    operation_id: "patch_integration_config".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "integration_config",
                        action: action("acta::integration_config::update"),
                        target: TargetSource::WorkspaceChild {
                            kind: "integration_config",
                            param: "config_id",
                        },
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/integration-configs/{config_id}"),
                    operation_id: "delete_integration_config".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "integration_config",
                        action: action("acta::integration_config::delete"),
                        target: TargetSource::WorkspaceChild {
                            kind: "integration_config",
                            param: "config_id",
                        },
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/automation-rules"),
                    operation_id: "create_automation_rule".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::automation_rule::create"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/automation-rules"),
                    operation_id: "list_automation_rules".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::automation_rule::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/automation-rules/{rule_id}"),
                    operation_id: "get_automation_rule".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "automation_rule",
                        action: action("acta::automation_rule::read"),
                        target: TargetSource::WorkspaceChild {
                            kind: "automation_rule",
                            param: "rule_id",
                        },
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Patch,
                    path: route_path("/workspaces/{ws}/automation-rules/{rule_id}"),
                    operation_id: "patch_automation_rule".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "automation_rule",
                        action: action("acta::automation_rule::update"),
                        target: TargetSource::WorkspaceChild {
                            kind: "automation_rule",
                            param: "rule_id",
                        },
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Delete,
                    path: route_path("/workspaces/{ws}/automation-rules/{rule_id}"),
                    operation_id: "delete_automation_rule".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "automation_rule",
                        action: action("acta::automation_rule::delete"),
                        target: TargetSource::WorkspaceChild {
                            kind: "automation_rule",
                            param: "rule_id",
                        },
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/events"),
                    operation_id: "stream_events".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::subscribe_events"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/search"),
                    operation_id: "search".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/semantic-search"),
                    operation_id: "semantic_search".to_string(),
                    action: None,
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/workspaces/{ws}/semantic-search/reindex"),
                    operation_id: "semantic_reindex_plan".to_string(),
                    action: Some(action("acta::config::read")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::read"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: false,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/semantic-search/reindex"),
                    operation_id: "semantic_reindex_start".to_string(),
                    action: Some(action("acta::config::update")),
                    v2: Some(V2Target {
                        kind: "workspace",
                        action: action("acta::workspace::manage_config"),
                        target: TargetSource::Workspace,
                    }),
                    idempotent: true,
                    is_public: false,
                },
                RouteDeclaration {
                    method: HttpMethod::Post,
                    path: route_path("/workspaces/{ws}/integrations/{integration}/events"),
                    operation_id: "ingest_github_event".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: true,
                },
                // E11-S3a design D2: acta's own health/ready probe,
                // namespaced (`/api/v2/acta/health|ready`) — unreinterpreted,
                // unlike root `/ready`'s aggregate.
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/health"),
                    operation_id: "acta_health".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: true,
                },
                RouteDeclaration {
                    method: HttpMethod::Get,
                    path: route_path("/ready"),
                    operation_id: "acta_ready".to_string(),
                    action: None,
                    v2: None,
                    idempotent: false,
                    is_public: true,
                },
            ],
            dto_owner: Some(component("acta")),
        },
        authorization: Authorization {
            // v2-e7-s1a-acta-catalog: Acta's V2 authorization catalog
            // (requirements §2 kinds, §3 actions, §4.2 roles), singular kinds
            // per D-S2-1. The registry is the product's catalog declaration;
            // the validation catalog and the Acta provider read it from here.
            resource_kinds: vec![
                "workspace".to_string(),
                "project".to_string(),
                "folder".to_string(),
                "document".to_string(),
                "board".to_string(),
                "column".to_string(),
                "task".to_string(),
                "comment".to_string(),
                "attachment".to_string(),
                "checklist_item".to_string(),
                "saved_search".to_string(),
                "task_view".to_string(),
                "tag".to_string(),
                "property_definition".to_string(),
                "status_template".to_string(),
                "share_link".to_string(),
                "webhook".to_string(),
                "automation_rule".to_string(),
                "integration_config".to_string(),
            ],
            actions: vec![
                // V1 route/scope vocabulary (plural families), kept beside the
                // V2 catalog while E7 runs: V1 route declarations and the
                // API-key `Capability` ceiling still use them. They are not
                // of a declared V2 kind, so the validation catalog filters
                // them out.
                action("acta::boards::create"),
                action("acta::boards::delete"),
                action("acta::boards::read"),
                action("acta::boards::update"),
                action("acta::config::create"),
                action("acta::config::delete"),
                action("acta::config::read"),
                action("acta::config::update"),
                action("acta::docs::create"),
                action("acta::docs::delete"),
                action("acta::docs::read"),
                action("acta::docs::update"),
                action("acta::folders::create"),
                action("acta::folders::delete"),
                action("acta::folders::read"),
                action("acta::folders::update"),
                action("acta::projects::create"),
                action("acta::projects::delete"),
                action("acta::projects::read"),
                action("acta::projects::update"),
                action("acta::saved_searches::create"),
                action("acta::saved_searches::delete"),
                action("acta::saved_searches::read"),
                action("acta::saved_searches::update"),
                action("acta::task_views::create"),
                action("acta::task_views::delete"),
                action("acta::task_views::read"),
                action("acta::task_views::update"),
                action("acta::tasks::create"),
                action("acta::tasks::delete"),
                action("acta::tasks::read"),
                action("acta::tasks::update"),
                action("acta::webhooks::create"),
                action("acta::webhooks::delete"),
                action("acta::webhooks::read"),
                action("acta::webhooks::update"),
                // V2 catalog actions (§3). Config surfaces (tag,
                // property_definition, status_template, column,
                // checklist_item) declare no actions of their own: they
                // authorize through `workspace::manage_config`/`read` or their
                // parent.
                action("acta::workspace::read"),
                action("acta::workspace::update"),
                action("acta::workspace::delete"),
                action("acta::workspace::transfer"),
                action("acta::workspace::manage_access"),
                action("acta::workspace::read_grants"),
                action("acta::workspace::manage_members"),
                action("acta::workspace::manage_config"),
                action("acta::workspace::read_activity"),
                action("acta::workspace::subscribe_events"),
                action("acta::workspace::export"),
                action("acta::workspace::import"),
                action("acta::project::read"),
                action("acta::project::create"),
                action("acta::project::update"),
                action("acta::project::delete"),
                action("acta::project::restore"),
                action("acta::project::purge"),
                action("acta::project::manage_access"),
                action("acta::project::read_grants"),
                action("acta::folder::read"),
                action("acta::folder::create"),
                action("acta::folder::update"),
                action("acta::folder::move"),
                action("acta::folder::copy"),
                action("acta::folder::delete"),
                action("acta::folder::restore"),
                action("acta::folder::purge"),
                action("acta::document::read"),
                action("acta::document::create"),
                action("acta::document::update"),
                action("acta::document::update_content"),
                action("acta::document::move"),
                action("acta::document::copy"),
                action("acta::document::delete"),
                action("acta::document::restore"),
                action("acta::document::purge"),
                action("acta::document::read_history"),
                action("acta::document::comment"),
                action("acta::document::attach"),
                action("acta::document::share_link"),
                action("acta::document::presence"),
                action("acta::board::read"),
                action("acta::board::create"),
                action("acta::board::update"),
                action("acta::board::move"),
                action("acta::board::archive"),
                action("acta::board::delete"),
                action("acta::board::manage_columns"),
                action("acta::board::presence"),
                action("acta::task::read"),
                action("acta::task::create"),
                action("acta::task::update"),
                action("acta::task::move"),
                action("acta::task::delete"),
                action("acta::task::assign"),
                action("acta::task::reference"),
                action("acta::task::comment"),
                action("acta::task::attach"),
                action("acta::task::read_activity"),
                action("acta::task::manage_checklist"),
                action("acta::comment::update_own"),
                action("acta::comment::delete_own"),
                action("acta::comment::moderate"),
                action("acta::attachment::read"),
                action("acta::attachment::rename"),
                action("acta::attachment::delete"),
                action("acta::attachment::share_link"),
                action("acta::saved_search::read"),
                action("acta::saved_search::create"),
                action("acta::saved_search::update"),
                action("acta::saved_search::delete"),
                action("acta::task_view::read"),
                action("acta::task_view::create"),
                action("acta::task_view::update"),
                action("acta::task_view::delete"),
                action("acta::share_link::create"),
                action("acta::share_link::read"),
                action("acta::share_link::revoke"),
                action("acta::webhook::read"),
                action("acta::webhook::create"),
                action("acta::webhook::update"),
                action("acta::webhook::delete"),
                action("acta::webhook::read_deliveries"),
                action("acta::automation_rule::read"),
                action("acta::automation_rule::create"),
                action("acta::automation_rule::update"),
                action("acta::automation_rule::delete"),
                action("acta::integration_config::read"),
                action("acta::integration_config::create"),
                action("acta::integration_config::update"),
                action("acta::integration_config::delete"),
            ],
            role_definitions: vec![
                "viewer".to_string(),
                "editor".to_string(),
                "admin".to_string(),
            ],
            // §4.2 built-in roles, version 1, expanded per kind (D-E7-3):
            // viewer = every read-like action; editor = viewer + the
            // mutating actions on content plus the delegation action
            // `custos::grant::create` (share up to own role, enforced by
            // `can_delegate`); admin = editor + restore/purge/manage_*/
            // subscribe/export/import/moderate/share_link, the integration
            // surfaces, `custos::grant::delete` and the group delegation
            // actions. `workspace::delete` and `workspace::transfer` are
            // owner-only and belong to the seeded `acta:workspace-owner`
            // custom role, not to a built-in role.
            role_definitions_v2: vec![
                RoleDeclaration {
                    name: "viewer".to_string(),
                    version: 1,
                    actions: vec![
                        action("acta::workspace::read"),
                        action("acta::workspace::read_activity"),
                        action("acta::project::read"),
                        action("acta::folder::read"),
                        action("acta::document::read"),
                        action("acta::document::read_history"),
                        action("acta::document::presence"),
                        action("acta::board::read"),
                        action("acta::board::presence"),
                        action("acta::task::read"),
                        action("acta::task::read_activity"),
                        action("acta::attachment::read"),
                        action("acta::saved_search::read"),
                        action("acta::task_view::read"),
                        action("acta::share_link::read"),
                        action("acta::webhook::read"),
                        action("acta::webhook::read_deliveries"),
                        action("acta::automation_rule::read"),
                        action("acta::integration_config::read"),
                    ],
                },
                RoleDeclaration {
                    name: "editor".to_string(),
                    version: 1,
                    actions: vec![
                        action("acta::workspace::read"),
                        action("acta::workspace::read_activity"),
                        action("acta::workspace::update"),
                        action("acta::workspace::manage_config"),
                        action("acta::workspace::read_grants"),
                        action("acta::project::read"),
                        action("acta::project::read_grants"),
                        action("acta::project::create"),
                        action("acta::project::update"),
                        action("acta::project::delete"),
                        action("acta::folder::read"),
                        action("acta::document::read"),
                        action("acta::document::read_history"),
                        action("acta::document::presence"),
                        action("acta::board::read"),
                        action("acta::board::presence"),
                        action("acta::task::read"),
                        action("acta::task::read_activity"),
                        action("acta::attachment::read"),
                        action("acta::saved_search::read"),
                        action("acta::task_view::read"),
                        action("acta::share_link::read"),
                        action("acta::webhook::read"),
                        action("acta::webhook::read_deliveries"),
                        action("acta::automation_rule::read"),
                        action("acta::integration_config::read"),
                        action("acta::folder::create"),
                        action("acta::folder::update"),
                        action("acta::folder::move"),
                        action("acta::folder::copy"),
                        action("acta::folder::delete"),
                        action("acta::document::create"),
                        action("acta::document::update"),
                        action("acta::document::update_content"),
                        action("acta::document::move"),
                        action("acta::document::copy"),
                        action("acta::document::delete"),
                        action("acta::document::comment"),
                        action("acta::document::attach"),
                        action("acta::board::create"),
                        action("acta::board::update"),
                        action("acta::board::move"),
                        action("acta::board::archive"),
                        action("acta::board::delete"),
                        action("acta::board::manage_columns"),
                        action("acta::task::create"),
                        action("acta::task::update"),
                        action("acta::task::move"),
                        action("acta::task::delete"),
                        action("acta::task::assign"),
                        action("acta::task::reference"),
                        action("acta::task::comment"),
                        action("acta::task::attach"),
                        action("acta::task::manage_checklist"),
                        action("acta::attachment::delete"),
                        action("acta::saved_search::create"),
                        action("acta::saved_search::update"),
                        action("acta::saved_search::delete"),
                        action("acta::task_view::create"),
                        action("acta::task_view::update"),
                        action("acta::task_view::delete"),
                        action("acta::share_link::create"),
                        action("acta::comment::update_own"),
                        action("acta::comment::delete_own"),
                        action("acta::attachment::rename"),
                        action("custos::grant::create"),
                    ],
                },
                RoleDeclaration {
                    name: "admin".to_string(),
                    version: 1,
                    actions: vec![
                        action("acta::workspace::read"),
                        action("acta::workspace::read_activity"),
                        action("acta::workspace::read_grants"),
                        action("acta::project::read"),
                        action("acta::project::read_grants"),
                        action("acta::folder::read"),
                        action("acta::document::read"),
                        action("acta::document::read_history"),
                        action("acta::document::presence"),
                        action("acta::board::read"),
                        action("acta::board::presence"),
                        action("acta::task::read"),
                        action("acta::task::read_activity"),
                        action("acta::attachment::read"),
                        action("acta::saved_search::read"),
                        action("acta::task_view::read"),
                        action("acta::share_link::read"),
                        action("acta::webhook::read"),
                        action("acta::webhook::read_deliveries"),
                        action("acta::automation_rule::read"),
                        action("acta::integration_config::read"),
                        action("acta::workspace::update"),
                        action("acta::project::create"),
                        action("acta::project::update"),
                        action("acta::project::delete"),
                        action("acta::folder::create"),
                        action("acta::folder::update"),
                        action("acta::folder::move"),
                        action("acta::folder::copy"),
                        action("acta::folder::delete"),
                        action("acta::document::create"),
                        action("acta::document::update"),
                        action("acta::document::update_content"),
                        action("acta::document::move"),
                        action("acta::document::copy"),
                        action("acta::document::delete"),
                        action("acta::document::comment"),
                        action("acta::document::attach"),
                        action("acta::board::create"),
                        action("acta::board::update"),
                        action("acta::board::move"),
                        action("acta::board::archive"),
                        action("acta::board::delete"),
                        action("acta::board::manage_columns"),
                        action("acta::task::create"),
                        action("acta::task::update"),
                        action("acta::task::move"),
                        action("acta::task::delete"),
                        action("acta::task::assign"),
                        action("acta::task::reference"),
                        action("acta::task::comment"),
                        action("acta::task::attach"),
                        action("acta::task::manage_checklist"),
                        action("acta::attachment::delete"),
                        action("acta::saved_search::create"),
                        action("acta::saved_search::update"),
                        action("acta::saved_search::delete"),
                        action("acta::task_view::create"),
                        action("acta::task_view::update"),
                        action("acta::task_view::delete"),
                        action("acta::share_link::create"),
                        action("acta::comment::update_own"),
                        action("acta::comment::delete_own"),
                        action("custos::grant::create"),
                        action("acta::workspace::manage_access"),
                        action("acta::workspace::manage_members"),
                        action("acta::workspace::manage_config"),
                        action("acta::workspace::subscribe_events"),
                        action("acta::workspace::export"),
                        action("acta::workspace::import"),
                        action("acta::project::restore"),
                        action("acta::project::purge"),
                        action("acta::project::manage_access"),
                        action("acta::folder::restore"),
                        action("acta::folder::purge"),
                        action("acta::document::restore"),
                        action("acta::document::purge"),
                        action("acta::document::share_link"),
                        action("acta::comment::moderate"),
                        action("acta::attachment::rename"),
                        action("acta::attachment::share_link"),
                        action("acta::share_link::revoke"),
                        action("acta::webhook::create"),
                        action("acta::webhook::update"),
                        action("acta::webhook::delete"),
                        action("acta::automation_rule::create"),
                        action("acta::automation_rule::update"),
                        action("acta::automation_rule::delete"),
                        action("acta::integration_config::create"),
                        action("acta::integration_config::update"),
                        action("acta::integration_config::delete"),
                        action("custos::grant::delete"),
                        action("custos::group::create"),
                        action("custos::group::update"),
                        action("custos::group::delete"),
                        action("custos::group::add_member"),
                        action("custos::group::remove_member"),
                    ],
                },
            ],
            principal_sets: vec!["members".to_string()],
            provider: true,
        },
        diagnostics: Diagnostics {
            health: true,
            readiness: true,
            doctor: true,
        },
        experience: Experience {
            navigation_providers: vec!["acta.workspace".to_string()],
            context_providers: vec![],
        },
        persistence: Some(Persistence {
            schema: schema("acta"),
            migration_owner: component("acta"),
            schema_contracts_provided: vec![],
            schema_contracts_required: vec![
                contract("platform.core"),
                contract("custos.principals"),
            ],
        }),
        config: Some(config("ActaConfig", "ATLAS_ACTA_")),
        workers: vec![
            WorkerDeclaration {
                id: worker("acta.webhook_dispatcher"),
                critical: false,
            },
            WorkerDeclaration {
                id: worker("acta.attachment_reconciler"),
                critical: false,
            },
            WorkerDeclaration {
                id: worker("acta.live_listener"),
                critical: false,
            },
            WorkerDeclaration {
                id: worker("acta.presence_sweeper"),
                critical: false,
            },
            WorkerDeclaration {
                id: worker("acta.presence_agent"),
                critical: false,
            },
        ],
        satellites: vec![],
    }
}

/// `storage.filesystem`: mandatory `storage.blob` provider, local-disk
/// backend. No HTTP surface (Module, SHELL-REG-5).
fn storage_filesystem_entry() -> ComponentEntry {
    minimal_module(
        "storage.filesystem",
        vec![capability("storage.blob")],
        Some(config("StorageConfig", "ATLAS_STORAGE_")),
        vec![],
    )
}

/// `storage.s3`: mandatory `storage.blob` provider, S3-compatible backend.
/// No HTTP surface (Module, SHELL-REG-5). Mutually exclusive with
/// `storage.filesystem` in a single `build()` call; see `StorageBackend`.
fn storage_s3_entry() -> ComponentEntry {
    minimal_module(
        "storage.s3",
        vec![capability("storage.blob")],
        Some(config("StorageConfig", "ATLAS_STORAGE_")),
        vec![],
    )
}

/// `search.postgres_fts`: lexical search provider. No HTTP surface (Module,
/// SHELL-REG-5).
fn search_postgres_fts_entry() -> ComponentEntry {
    minimal_module(
        "search.postgres_fts",
        vec![capability("search.lexical")],
        Some(config("SearchLexicalConfig", "ATLAS_SEARCH_")),
        vec![],
    )
}

/// `search.pgvector_embeddings`: optional-capability semantic search
/// provider (spec scenario "search.pgvector_embeddings is optional"). No
/// HTTP surface (Module, SHELL-REG-5). `mandatory: false` matches
/// SHELL-REG-5's "optional": the Module is present in this release, but no
/// startup gate requires its variables to be set.
/// Declares the one search worker (E11-S2 PR1).
fn search_pgvector_embeddings_entry() -> ComponentEntry {
    minimal_module(
        "search.pgvector_embeddings",
        vec![capability("search.semantic")],
        Some(config_with_mandatory(
            "SearchSemanticConfig",
            "ATLAS_EMBEDDINGS_",
            false,
        )),
        vec![WorkerDeclaration {
            id: worker("search.pgvector_embeddings.index_worker"),
            critical: false,
        }],
    )
}

/// Shared shape for a capability/persistence-only Module: no HTTP surface,
/// no persistence, no authorization (mirrors `entry.rs`'s own
/// `minimal_module_entry()` fixture, which this spec's Module requirement is
/// grounded in). `config` is a parameter since the four Module entries
/// above each declare their own `ConfigDeclaration`; `workers` is threaded
/// through so only `search.pgvector_embeddings` declares one.
fn minimal_module(
    stable_id: &str,
    provided: Vec<CapabilityId>,
    config: Option<ConfigDeclaration>,
    workers: Vec<WorkerDeclaration>,
) -> ComponentEntry {
    ComponentEntry {
        identity: Identity {
            stable_id: component(stable_id),
            kind: ComponentKind::Module,
            contract_version: ContractVersion::new(1),
        },
        dependencies: vec![],
        capabilities: Capabilities {
            provided,
            required_mandatory: vec![],
            required_optional: vec![],
        },
        api: Api {
            namespace: None,
            routes: vec![],
            dto_owner: None,
        },
        authorization: Authorization {
            resource_kinds: vec![],
            actions: vec![],
            role_definitions: vec![],
            role_definitions_v2: vec![],
            principal_sets: vec![],
            provider: false,
        },
        diagnostics: Diagnostics {
            health: false,
            readiness: false,
            doctor: true,
        },
        experience: Experience {
            navigation_providers: vec![],
            context_providers: vec![],
        },
        persistence: None,
        config,
        workers,
        satellites: vec![],
    }
}

/// Builds the REG-5 component entry set (SHELL-REG-5): `platform`, `custos`,
/// `acta`, and the storage/search Modules. Used by the workspace build test
/// (this PR) and by `atlas_server` startup validation (PR2) — both call this
/// one constructor so the entries a passing test proves and the entries the
/// server boots with never drift apart.
pub fn reg5_component_entries(storage_backend: StorageBackend) -> Vec<ComponentEntry> {
    let storage_entry = match storage_backend {
        StorageBackend::Filesystem => storage_filesystem_entry(),
        StorageBackend::S3 => storage_s3_entry(),
    };

    vec![
        platform_entry(),
        custos_entry(),
        acta_entry(),
        storage_entry,
        search_postgres_fts_entry(),
        search_pgvector_embeddings_entry(),
    ]
}

/// Resolves the active `StorageBackend` from `ATLAS_ATTACHMENT_BACKEND`, the
/// same environment variable `state::build_attachment_store` reads to
/// construct the live attachment store, so the startup registry gate and the
/// attachment store always agree on which backend is active.
pub fn storage_backend_from_env(
    source: &dyn atlas_core::config::EnvSource,
) -> Result<StorageBackend, String> {
    let value = crate::config::env_var_nonempty(source, "ATLAS_ATTACHMENT_BACKEND");
    storage_backend_from_value(value.as_deref())
}

/// Pure mapping from an `ATLAS_ATTACHMENT_BACKEND` value to a
/// `StorageBackend`, split out from `storage_backend_from_env` so the
/// mapping itself is testable without mutating process-global environment
/// state. `None` (the variable unset) defaults to `disk`, mirroring
/// `state::build_attachment_store`'s own default.
fn storage_backend_from_value(value: Option<&str>) -> Result<StorageBackend, String> {
    match value.unwrap_or("disk") {
        "disk" => Ok(StorageBackend::Filesystem),
        "s3" => Ok(StorageBackend::S3),
        other => Err(format!(
            "unknown ATLAS_ATTACHMENT_BACKEND '{other}'; expected 'disk' or 's3'"
        )),
    }
}

#[cfg(test)]
mod storage_backend_from_value_tests {
    use super::*;

    #[test]
    fn defaults_to_filesystem_when_unset() {
        assert_eq!(
            storage_backend_from_value(None),
            Ok(StorageBackend::Filesystem)
        );
    }

    #[test]
    fn maps_disk_to_filesystem() {
        assert_eq!(
            storage_backend_from_value(Some("disk")),
            Ok(StorageBackend::Filesystem)
        );
    }

    #[test]
    fn maps_s3_to_s3() {
        assert_eq!(
            storage_backend_from_value(Some("s3")),
            Ok(StorageBackend::S3)
        );
    }

    #[test]
    fn rejects_an_unrecognised_value_without_defaulting_silently() {
        let error =
            storage_backend_from_value(Some("azure")).expect_err("azure is not a known backend");
        assert!(error.contains("azure"));
    }
}

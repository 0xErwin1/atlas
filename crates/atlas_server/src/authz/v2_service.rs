//! Composition of the V2 `AuthorizationService` (`v2-e5-s5b-grant-authority`):
//! the Custos resource provider over Postgres, the stored-facts load, the V1
//! group-membership source, the Tokio-backed timer the provider timeout
//! races against, and the validation catalog every product's registry
//! declaration contributes to.
//!
//! The registry is the product catalog declaration: a product enters the
//! catalog only once it declares V2 resource kinds, only its actions of a
//! declared (singular, V2) kind are taken, so a V1 plural scope such as
//! `custos::grants::read` never becomes a grantable action, and its
//! versioned built-in roles come from `role_definitions_v2` verbatim.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use sea_orm::{ConnectionTrait, DatabaseConnection};

use atlas_acta::provider::ActaResourceProvider;
use atlas_acta_postgres::repos::resource_store::PgActaResourceStore;
use atlas_core::ids::ActionId;
use atlas_core::registry::{ComponentId, Registry};
use atlas_custos::authorize::{AuthorizationService, AuthorizationSettings, ProviderSet, Sleeper};
use atlas_custos::entities::authorization::{CustomRole, GrantAuthority, GrantRecord};
use atlas_custos::eval::{
    ActionSet, Catalog, CatalogError, DenyMode, ProductSpec, RoleSpec, grant_spec,
};
use atlas_custos::provider::CustosResourceProvider;
use atlas_custos_postgres::repos::authorization::PgRoleRepo;
use atlas_custos_postgres::repos::authorize::{
    PgAuthorizationFactsStore, PgCustosResourceStore, PgGroupMembershipSource,
};

use crate::config::DenyModeConfig;
use crate::error::ApiError;

/// The service the server composes: Postgres-backed facts and membership.
pub type ServerAuthorizationService =
    AuthorizationService<PgAuthorizationFactsStore, PgGroupMembershipSource>;

/// The provider timeout timer, backed by the Tokio runtime the server runs
/// on.
pub struct TokioSleeper;

#[async_trait]
impl Sleeper for TokioSleeper {
    async fn sleep(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }
}

/// The catalog data of every product that has published V2 resource kinds.
pub fn product_specs(registry: &Registry) -> Vec<ProductSpec> {
    registry
        .entries()
        .iter()
        .filter(|entry| !entry.authorization.resource_kinds.is_empty())
        .map(|entry| {
            let kinds = entry.authorization.resource_kinds.clone();
            let actions = entry
                .authorization
                .actions
                .iter()
                .filter(|action| kinds.iter().any(|kind| kind == action.kind()))
                .cloned()
                .collect();

            let roles = entry
                .authorization
                .role_definitions_v2
                .iter()
                .map(|role| RoleSpec {
                    name: role.name.clone(),
                    version: role.version,
                    actions: role.actions.clone(),
                })
                .collect();

            ProductSpec {
                product: entry.identity.stable_id.as_str().to_string(),
                kinds,
                actions,
                roles,
                principal_sets: entry.authorization.principal_sets.clone(),
            }
        })
        .collect()
}

/// The validation catalog built from [`product_specs`].
pub fn validation_catalog(registry: &Registry) -> Result<Catalog, CatalogError> {
    Catalog::new(product_specs(registry))
}

/// The action set of Acta's latest built-in `editor` role plus the
/// editor-floor webhook actions (whose human floor is admin): the cap every
/// API key and every agent share recipient is bounded by. A missing or
/// unusable role is logged and fails closed as 503.
pub(crate) fn agent_editor_cap(registry: &Registry) -> Result<ActionSet, ApiError> {
    let unavailable = |message: String| {
        tracing::error!(target: "authz.v2_caller", "{message}");
        ApiError::AuthorizationUnavailable
    };
    let component = ComponentId::new("acta")
        .map_err(|error| unavailable(format!("invalid acta component id: {error}")))?;
    let entry = registry.get(&component).ok_or_else(|| {
        unavailable("the registry declares no acta component for the editor cap".into())
    })?;
    let role = entry
        .authorization
        .role_definitions_v2
        .iter()
        .filter(|role| role.name == "editor")
        .max_by_key(|role| role.version)
        .ok_or_else(|| {
            unavailable("the registry declares no acta editor role for the editor cap".into())
        })?;
    let mut actions: BTreeSet<ActionId> = role.actions.iter().cloned().collect();
    for raw in [
        "acta::webhook::create",
        "acta::webhook::update",
        "acta::webhook::delete",
    ] {
        let action = raw
            .parse::<ActionId>()
            .map_err(|error| unavailable(format!("invalid editor cap action `{raw}`: {error}")))?;
        actions.insert(action);
    }

    ActionSet::new(actions).map_err(|error| {
        unavailable(format!(
            "the editor cap does not form an action set: {error}"
        ))
    })
}

/// Resolves `candidate` through `catalog` exactly as the evaluator would
/// (`eval::records::grant_spec`): declared product and kinds, a declared
/// principal set, and one authority whose actions exist and match the
/// target's product. A custom-role authority is read from its stored row.
/// `catalog_error` maps a catalog refusal to the caller's error.
pub(crate) async fn resolve_grant_actions<C: ConnectionTrait>(
    conn: &C,
    catalog: &Catalog,
    candidate: &GrantRecord,
    catalog_error: impl Fn(CatalogError) -> ApiError,
) -> Result<ActionSet, ApiError> {
    let custom_roles: Vec<CustomRole> = match &candidate.authority {
        GrantAuthority::CustomRole(role_id) => PgRoleRepo::get_in(conn, *role_id)
            .await
            .map_err(ApiError::Domain)?
            .into_iter()
            .collect(),
        GrantAuthority::Builtin { .. } | GrantAuthority::Actions(_) => Vec::new(),
    };

    let spec = grant_spec(candidate, catalog, &custom_roles).map_err(&catalog_error)?;

    catalog
        .resolve_grant(spec)
        .map(|grant| grant.actions().clone())
        .map_err(catalog_error)
}

/// The evaluator's deny mode for the configured one. `Enforced` is refused
/// at configuration load until E7, so it never reaches here in practice.
pub fn deny_mode(config: DenyModeConfig) -> DenyMode {
    match config {
        DenyModeConfig::Disabled => DenyMode::Disabled,
        DenyModeConfig::Audit => DenyMode::Audit,
        DenyModeConfig::Enforced => DenyMode::Enforced,
    }
}

/// Builds the server's authorization service: the Custos provider publishes
/// the registry's Custos `Authorization`, the Acta provider joins when the
/// registry declares Acta, facts and memberships come from
/// Postgres, and every provider call is bounded by `provider_timeout`.
pub fn build_authorization_service(
    registry: &Registry,
    db: DatabaseConnection,
    deny_mode_config: DenyModeConfig,
    provider_timeout: Duration,
) -> Result<ServerAuthorizationService, anyhow::Error> {
    let custos = ComponentId::new("custos")
        .ok()
        .and_then(|id| registry.get(&id))
        .ok_or_else(|| anyhow::anyhow!("the registry declares no custos component"))?;
    let provider = CustosResourceProvider::new(
        PgCustosResourceStore { conn: db.clone() },
        &custos.authorization,
    );
    let catalog = validation_catalog(registry).map_err(|e| {
        anyhow::anyhow!("registry authorization declarations do not form a catalog: {e}")
    })?;

    let settings = AuthorizationSettings {
        catalog,
        deny_mode: deny_mode(deny_mode_config),
        provider_timeout,
    };

    let mut providers = ProviderSet::new().with("custos", Arc::new(provider));
    if let Some(acta) = ComponentId::new("acta")
        .ok()
        .and_then(|id| registry.get(&id))
    {
        let acta_provider = ActaResourceProvider::new(
            PgActaResourceStore { conn: db.clone() },
            &acta.authorization,
        );
        providers = providers.with("acta", Arc::new(acta_provider));
    }

    Ok(AuthorizationService::new(
        providers,
        PgAuthorizationFactsStore { conn: db.clone() },
        PgGroupMembershipSource { conn: db },
        Arc::new(TokioSleeper),
        settings,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_tokio_sleeper_waits_for_the_requested_duration() {
        let started = tokio::time::Instant::now();

        TokioSleeper.sleep(Duration::from_millis(20)).await;

        assert!(started.elapsed() >= Duration::from_millis(20));
    }

    #[test]
    fn product_specs_carry_the_declared_versioned_roles() {
        let registry = atlas_core::registry::build(crate::reg5::reg5_component_entries(
            crate::reg5::StorageBackend::Filesystem,
        ))
        .expect("REG-5 entries build");

        let specs = product_specs(&registry);
        let acta = specs
            .iter()
            .find(|spec| spec.product == "acta")
            .expect("acta publishes a catalog");
        let names: Vec<(&str, u32)> = acta
            .roles
            .iter()
            .map(|role| (role.name.as_str(), role.version))
            .collect();
        assert_eq!(
            names,
            [
                ("viewer", 1),
                ("viewer", 2),
                ("editor", 1),
                ("editor", 2),
                ("admin", 1),
                ("admin", 2),
            ]
        );

        let editor = &acta.roles[3];
        assert!(
            editor
                .actions
                .iter()
                .any(|action| action.to_string() == "custos::grant::create"),
            "editor carries the delegation action"
        );

        let custos = specs
            .iter()
            .find(|spec| spec.product == "custos")
            .expect("custos publishes a catalog");
        assert!(custos.roles.is_empty(), "custos declares no built-in roles");
        assert!(
            custos
                .actions
                .iter()
                .all(|action| action.kind() != "grants"),
            "the plural V1 family never enters the catalog"
        );
    }

    #[test]
    fn the_configured_deny_mode_maps_onto_the_evaluators() {
        assert_eq!(deny_mode(DenyModeConfig::Disabled), DenyMode::Disabled);
        assert_eq!(deny_mode(DenyModeConfig::Audit), DenyMode::Audit);
        assert_eq!(deny_mode(DenyModeConfig::Enforced), DenyMode::Enforced);
    }
}

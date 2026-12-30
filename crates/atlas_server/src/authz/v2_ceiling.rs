//! The V2 credential ceiling (`v2-e5-s5b-grant-authority`, D-S5b-3;
//! `v2-e7-s2`, ACTA-AUTHZ-7): what a credential may exercise at most,
//! before any grant is considered.
//!
//! A human session is unrestricted: the session carries the user's whole
//! authority. An API key is restricted to its V1 `scopes`, translated into
//! the V2 vocabulary through the explicit table below: each plural V1
//! family/action stands for the singular V2 actions of the kind it names.
//! `grants:read` translates to the Acta workspace and project grant-listing
//! actions its V1 routes now ask, and keeps the Custos grant read action it
//! always stood for. No capability maps to `custos::grant::create`, so a key
//! can never delegate (GRANT-4, S7).

use atlas_core::ids::ActionId;
use atlas_custos::capability::{Capability, CapabilityAction, CapabilityFamily};
use atlas_custos::eval::Ceiling;

/// The ceiling of a human session: the user's authority is not narrowed by
/// the credential.
pub fn session_ceiling() -> Ceiling {
    Ceiling::Unrestricted
}

/// The ceiling of an API key with `scopes`: exactly the V2 actions the
/// scopes translate to, which never include `custos::grant::create`.
pub fn api_key_ceiling(scopes: &[Capability]) -> Ceiling {
    let mut actions: std::collections::BTreeSet<ActionId> = scopes
        .iter()
        .flat_map(|capability| {
            v2_actions_for(capability).into_iter().chain(
                legacy_key_actions(capability)
                    .iter()
                    .copied()
                    .filter_map(|raw| raw.parse::<ActionId>().ok()),
            )
        })
        .collect();
    if !scopes.is_empty() {
        actions.extend(open_route_actions());
    }
    Ceiling::Restricted(actions.into_iter().collect())
}

/// The ceiling of an API key with `scopes`, intersected with the actions
/// an API key capped at the built-in editor role may exercise at evaluation.
/// The cap is applied on every evaluation, so a role edited after the grant
/// can never lift the key above editor.
pub fn capped_api_key_ceiling(
    scopes: &[Capability],
    editor_cap: &std::collections::HashSet<ActionId>,
) -> Ceiling {
    let mut actions: std::collections::BTreeSet<ActionId> = scopes
        .iter()
        .flat_map(|capability| {
            v2_actions_for(capability).into_iter().chain(
                legacy_key_actions(capability)
                    .iter()
                    .copied()
                    .filter_map(|raw| raw.parse::<ActionId>().ok()),
            )
        })
        .filter(|action| action.product() != "acta" || editor_cap.contains(action))
        .collect();
    if !scopes.is_empty() {
        actions.extend(open_route_actions());
    }
    Ceiling::Restricted(actions.into_iter().collect())
}

/// Actions of routes V1 opens to any API key regardless of its scopes; the
/// handlers still filter results by the key's scopes. Every non-empty key
/// ceiling includes these so such routes are not refused by the V2 question.
pub fn open_route_actions() -> Vec<ActionId> {
    ["acta::workspace::read", "acta::workspace::subscribe_events"]
        .iter()
        .filter_map(|raw| raw.parse::<ActionId>().ok())
        .collect()
}

/// Actions a V1 scope stands for outside the route-declaration table: the
/// Custos grant read action `grants:read` already carried before grant
/// listings moved to Acta actions.
fn legacy_key_actions(capability: &Capability) -> &'static [&'static str] {
    match (capability.family, capability.action) {
        (CapabilityFamily::Grants, CapabilityAction::Read) => &["custos::grant::read"],
        _ => &[],
    }
}

/// The V2 actions one V1 capability stands for. The table is deliberately
/// explicit per family and action; an entry absent here translates to
/// nothing, never to a guessed action.
pub fn v2_actions_for(capability: &Capability) -> Vec<ActionId> {
    use CapabilityAction::{Create, Delete, Read, Update};
    use CapabilityFamily as F;

    let actions: &[&str] = match (capability.family, capability.action) {
        (F::Tasks, Read) => &[
            "acta::task::read",
            "acta::task::read_activity",
            "acta::attachment::read",
            "acta::workspace::read_activity",
        ],
        (F::Tasks, Create) => &["acta::task::create", "acta::task::manage_checklist"],
        (F::Tasks, Update) => &[
            "acta::task::read",
            "acta::task::update",
            "acta::task::move",
            "acta::task::assign",
            "acta::task::reference",
            "acta::task::comment",
            "acta::task::attach",
            "acta::task::manage_checklist",
            "acta::attachment::delete",
            "acta::attachment::rename",
            "acta::comment::update_own",
            "acta::comment::delete_own",
        ],
        (F::Tasks, Delete) => &["acta::task::delete"],
        (F::Docs, Read) => &[
            "acta::document::read",
            "acta::document::read_history",
            "acta::document::presence",
            "acta::attachment::read",
        ],
        (F::Docs, Create) => &["acta::document::create", "acta::document::copy"],
        (F::Docs, Update) => &[
            "acta::document::read",
            "acta::document::update",
            "acta::document::update_content",
            "acta::document::move",
            "acta::document::comment",
            "acta::document::attach",
            "acta::attachment::delete",
            "acta::attachment::rename",
            "acta::comment::update_own",
            "acta::comment::delete_own",
        ],
        (F::Docs, Delete) => &["acta::document::delete"],
        (F::Boards, Read) => &["acta::board::read", "acta::board::presence"],
        (F::Boards, Create) => &["acta::board::create"],
        (F::Boards, Update) => &[
            "acta::board::update",
            "acta::board::move",
            "acta::board::archive",
            "acta::board::manage_columns",
        ],
        (F::Boards, Delete) => &["acta::board::delete"],
        (F::Folders, Read) => &["acta::folder::read"],
        (F::Folders, Create) => &["acta::folder::create", "acta::folder::copy"],
        (F::Folders, Update) => &["acta::folder::update", "acta::folder::move"],
        (F::Folders, Delete) => &["acta::folder::delete"],
        (F::Projects, Read) => &["acta::project::read"],
        (F::Projects, Create) => &["acta::project::create"],
        (F::Projects, Update) => &["acta::project::update"],
        (F::Projects, Delete) => &["acta::project::delete"],
        (F::Webhooks, Read) => &["acta::webhook::read", "acta::webhook::read_deliveries"],
        (F::Webhooks, Create) => &["acta::webhook::create"],
        (F::Webhooks, Update) => &["acta::webhook::update"],
        (F::Webhooks, Delete) => &["acta::webhook::delete"],
        (F::Config, Read) => &["acta::workspace::read_config"],
        (F::Config, Create | Delete) => &["acta::workspace::manage_config"],
        (F::Config, Update) => &["acta::workspace::manage_config", "acta::workspace::update"],
        (F::Grants, Read) => &["acta::workspace::read_grants", "acta::project::read_grants"],
        (F::Grants, Create | Update | Delete) => &[],
        (F::SavedSearches, Read) => &["acta::saved_search::read"],
        (F::SavedSearches, Create) => &["acta::saved_search::create"],
        (F::SavedSearches, Update) => &["acta::saved_search::update"],
        (F::SavedSearches, Delete) => &["acta::saved_search::delete"],
        (F::TaskViews, Read) => &["acta::task_view::read"],
        (F::TaskViews, Create) => &["acta::task_view::create"],
        (F::TaskViews, Update) => &["acta::task_view::update"],
        (F::TaskViews, Delete) => &["acta::task_view::delete"],
    };

    actions
        .iter()
        .filter_map(|raw| raw.parse::<ActionId>().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::authz::v2_service::product_specs;
    use crate::reg5::{StorageBackend, reg5_component_entries};

    fn action(raw: &str) -> ActionId {
        raw.parse().expect("valid action id")
    }

    fn catalog_actions() -> HashSet<ActionId> {
        let registry =
            atlas_core::registry::build(reg5_component_entries(StorageBackend::Filesystem))
                .expect("REG-5 entries build");

        product_specs(&registry)
            .into_iter()
            .flat_map(|spec| spec.actions)
            .collect()
    }

    #[test]
    fn a_session_is_unrestricted() {
        assert_eq!(session_ceiling(), Ceiling::Unrestricted);
    }

    #[test]
    fn grants_read_translates_to_the_grant_listing_actions() {
        let ceiling = api_key_ceiling(&[Capability {
            family: CapabilityFamily::Grants,
            action: CapabilityAction::Read,
        }]);

        assert!(ceiling.permits(&action("acta::workspace::read_grants")));
        assert!(ceiling.permits(&action("acta::project::read_grants")));
        assert!(!ceiling.permits(&action("custos::grant::delete")));
        assert!(!ceiling.permits(&action("custos::grant::create")));
    }

    #[test]
    fn a_key_with_every_scope_still_lacks_grant_create() {
        let ceiling = api_key_ceiling(&Capability::ALL);

        assert!(!ceiling.permits(&action("custos::grant::create")));
        assert!(!ceiling.permits(&action("custos::grant::delete")));
        assert!(ceiling.permits(&action("acta::workspace::read_grants")));
        assert!(ceiling.permits(&action("acta::project::read_grants")));
        assert!(
            !ceiling.permits(&action("custos::group::read")),
            "no V1 capability stands for a Custos group action"
        );
        assert!(ceiling.permits(&action("acta::document::read")));
        assert!(
            !ceiling.permits(&action("acta::workspace::manage_members")),
            "no key scope stands for member management"
        );
    }

    #[test]
    fn a_key_without_scopes_permits_nothing() {
        let ceiling = api_key_ceiling(&[]);

        assert!(!ceiling.permits(&action("custos::grant::read")));
        assert!(!ceiling.permits(&action("acta::document::read")));
        assert!(ceiling != Ceiling::Unrestricted);
    }

    /// ACTA-AUTHZ-7: every one of the 37 capabilities translates, every
    /// translated action is declared in a published catalog, and none is
    /// the delegation action.
    #[test]
    fn every_capability_maps_onto_declared_catalog_actions() {
        let declared = catalog_actions();
        let grant_create = action("custos::grant::create");

        for capability in Capability::ALL {
            let mapped = v2_actions_for(&capability);
            assert!(
                !mapped.is_empty(),
                "{} translates to at least one V2 action",
                capability.as_str()
            );
            for mapped_action in &mapped {
                assert!(
                    declared.contains(mapped_action),
                    "{} maps to `{mapped_action}`, which no published catalog declares",
                    capability.as_str()
                );
                assert_ne!(*mapped_action, grant_create);
            }
        }
    }

    #[test]
    fn the_plural_families_stand_for_their_singular_kinds() {
        let docs_update = v2_actions_for(&Capability {
            family: CapabilityFamily::Docs,
            action: CapabilityAction::Update,
        });

        assert!(docs_update.contains(&action("acta::document::update_content")));
        assert!(!docs_update.contains(&action("acta::document::delete")));

        let config_delete = v2_actions_for(&Capability {
            family: CapabilityFamily::Config,
            action: CapabilityAction::Delete,
        });
        assert_eq!(
            config_delete,
            vec![action("acta::workspace::manage_config")]
        );
    }

    /// S20: a scope ceiling holds only actions of what the scope names.
    /// Routes with a V1 scope ask an action of that scope (or a universal
    /// open-route action), administration-closed reads are explicitly not
    /// mapped, and the shared-workspace actions are no longer copied into
    /// every family.
    #[test]
    fn every_scope_ceiling_matches_the_declared_routes_it_opens() {
        use std::collections::{BTreeMap, BTreeSet};

        use crate::reg5::{StorageBackend, reg5_component_entries};

        let registry =
            atlas_core::registry::build(reg5_component_entries(StorageBackend::Filesystem))
                .expect("REG-5 entries build");
        let open: BTreeSet<ActionId> = open_route_actions().into_iter().collect();
        let mut asked: BTreeMap<String, BTreeSet<ActionId>> = BTreeMap::new();

        for entry in registry.entries() {
            for route in &entry.api.routes {
                let (Some(scope), Some(v2)) = (&route.action, &route.v2) else {
                    continue;
                };
                let capability: Capability = scope
                    .to_string()
                    .parse()
                    .unwrap_or_else(|e| panic!("{}: unknown capability: {e}", route.operation_id));
                if open.contains(&v2.action) {
                    continue;
                }
                // S21 closes these reads to a workspace administration action
                // even though V1's route scope is config:read.
                if route.operation_id == "semantic_reindex_plan" {
                    assert_eq!(v2.action, action("acta::workspace::manage_access"));
                    continue;
                }
                asked
                    .entry(capability.as_str().to_string())
                    .or_default()
                    .insert(v2.action.clone());
            }
        }

        // Routes whose V1 scope gate lives in the handler rather than in a
        // `RequiredScope` marker: the walk records them beside the registry.
        for (capability, raw_action) in [
            ("acta::tasks::read", "acta::workspace::read_activity"),
            ("acta::docs::update", "acta::attachment::rename"),
        ] {
            asked
                .entry(capability.to_string())
                .or_default()
                .insert(action(raw_action));
        }

        for capability in Capability::ALL {
            let declared: BTreeSet<ActionId> =
                asked.get(capability.as_str()).cloned().unwrap_or_default();
            let mapped: BTreeSet<ActionId> = v2_actions_for(&capability).into_iter().collect();
            assert_eq!(
                mapped,
                declared,
                "{} ceiling drifted from the routes it opens",
                capability.as_str()
            );
        }

        let tasks_read: BTreeSet<ActionId> = v2_actions_for(&Capability {
            family: CapabilityFamily::Tasks,
            action: CapabilityAction::Read,
        })
        .into_iter()
        .collect();
        assert!(!tasks_read.contains(&action("acta::workspace::read")));
        assert!(tasks_read.contains(&action("acta::workspace::read_activity")));
        let boards_create: BTreeSet<ActionId> = v2_actions_for(&Capability {
            family: CapabilityFamily::Boards,
            action: CapabilityAction::Create,
        })
        .into_iter()
        .collect();
        assert_eq!(
            boards_create,
            BTreeSet::from([action("acta::board::create")])
        );
        let config_read: BTreeSet<ActionId> = v2_actions_for(&Capability {
            family: CapabilityFamily::Config,
            action: CapabilityAction::Read,
        })
        .into_iter()
        .collect();
        assert_eq!(
            config_read,
            BTreeSet::from([action("acta::workspace::read_config")])
        );
        let projects_read: BTreeSet<ActionId> = v2_actions_for(&Capability {
            family: CapabilityFamily::Projects,
            action: CapabilityAction::Read,
        })
        .into_iter()
        .collect();
        assert_eq!(
            projects_read,
            BTreeSet::from([action("acta::project::read")])
        );
    }

    /// S20: every scope against every route, with the switch off and on.
    /// Table-driven over the registry: V1 gates a scoped route by its exact
    /// declared scope (or opens it to any key when no scope is declared); the
    /// enforced path additionally requires the route's V2 action to be in the
    /// key ceiling (or a universal open-route action). The S21
    /// administration-closed reindex read is the one explicit exception.
    #[test]
    fn every_scope_against_every_route_agrees_off_and_on() {
        use crate::config::EnforcementMode;
        use crate::reg5::{StorageBackend, reg5_component_entries};

        let registry =
            atlas_core::registry::build(reg5_component_entries(StorageBackend::Filesystem))
                .expect("REG-5 entries build");
        let open_paths = [
            "/workspaces/{ws}",
            "/workspaces/{ws}/members",
            "/workspaces/{ws}/events",
            "/workspaces/{ws}/search",
            "/workspaces/{ws}/semantic-search",
            "/workspaces/{ws}/tasks",
            "/workspaces/{ws}/projects",
            "/workspaces/{ws}/attachments",
        ];
        let is_open = |route: &atlas_core::registry::RouteDeclaration| {
            matches!(route.method, atlas_core::registry::HttpMethod::Get)
                && route.action.is_none()
                && open_paths.contains(&route.path.as_str())
        };

        for mode in [EnforcementMode::Off, EnforcementMode::On] {
            for capability in Capability::ALL {
                let ceiling = api_key_ceiling(&[capability]);
                for entry in registry.entries() {
                    for route in &entry.api.routes {
                        let Some(v2) = &route.v2 else {
                            continue;
                        };
                        let open_route = is_open(route);
                        let scoped_route = route
                            .action
                            .as_ref()
                            .is_some_and(|required| required.to_string() == capability.as_str());
                        if !open_route && !scoped_route {
                            continue;
                        }
                        let v1_allows = open_route || scoped_route;
                        let action_permitted = ceiling.permits(&v2.action);
                        let administration_closed = route.operation_id == "semantic_reindex_plan";
                        let v2_allows = v1_allows && action_permitted && !administration_closed;
                        match mode {
                            EnforcementMode::Off => {
                                assert!(
                                    v1_allows,
                                    "V1 scope {} opens {:?} {}",
                                    capability.as_str(),
                                    route.method,
                                    route.path.as_str()
                                );
                            }
                            EnforcementMode::On => {
                                if administration_closed {
                                    assert!(
                                        !v2_allows,
                                        "the S21 administration-closed read is refused to keys"
                                    );
                                } else {
                                    assert_eq!(
                                        v2_allows,
                                        v1_allows,
                                        "{} ({}): scope {} off/on mismatch for action {}",
                                        route.operation_id,
                                        route.path.as_str(),
                                        capability.as_str(),
                                        v2.action
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

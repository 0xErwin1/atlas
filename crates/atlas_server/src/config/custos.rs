//! `custos` component configuration (registry declaration:
//! `ConfigDeclaration::new("CustosConfig", "ATLAS_CUSTOS_", true)`,
//! `reg5.rs`).

use std::time::Duration;

use atlas_core::config::{ComponentConfig, ConfigError, EnvSource, Secret};

use super::env_var_nonempty;

const EXPLICIT_DENY_MODE_VAR: &str = "ATLAS_EXPLICIT_DENY_MODE";
const AUTHORIZE_TIMEOUT_VAR: &str = "ATLAS_CUSTOS_AUTHORIZE_TIMEOUT_MS";
const SHADOW_AUTHORIZE_VAR: &str = "ATLAS_CUSTOS_SHADOW_AUTHORIZE";
const ENFORCE_AUTHORIZE_VAR: &str = "ATLAS_CUSTOS_ENFORCE_AUTHORIZE";

/// Whether V1 decisions on declared Acta routes are shadowed by the V2
/// authorization service (`ATLAS_CUSTOS_SHADOW_AUTHORIZE`). `off` costs
/// nothing; `log` records one structured line per comparison; `metrics`
/// also counts them. The V1 decision is never changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShadowMode {
    #[default]
    Off,
    Log,
    Metrics,
}

impl std::str::FromStr for ShadowMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "off" => Ok(ShadowMode::Off),
            "log" => Ok(ShadowMode::Log),
            "metrics" => Ok(ShadowMode::Metrics),
            other => Err(format!("unknown shadow mode: {other}")),
        }
    }
}

/// Whether V2 decisions replace V1 on every route behind the shadowed
/// extractors (`ATLAS_CUSTOS_ENFORCE_AUTHORIZE`). Off by default. `On` is
/// recognized but refused at configuration load until slice F moves lists,
/// search and the other V1 filters to V2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EnforcementMode {
    #[default]
    Off,
    On,
}

impl std::str::FromStr for EnforcementMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "off" => Ok(EnforcementMode::Off),
            "on" => Ok(EnforcementMode::On),
            other => Err(format!("unknown enforcement mode: {other}")),
        }
    }
}

const DEFAULT_AUTHORIZE_TIMEOUT: Duration = Duration::from_millis(2000);

/// How explicit deny rules take part in authorization
/// (`ATLAS_EXPLICIT_DENY_MODE`). Deny rows persist regardless of the mode.
///
/// `Enforced` is a recognized spelling but not an accepted configuration:
/// the runtime does not evaluate deny rules until E7, so loading it fails
/// rather than silently running without the enforcement it promises.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DenyModeConfig {
    #[default]
    Disabled,
    Audit,
    Enforced,
}

impl std::str::FromStr for DenyModeConfig {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "disabled" => Ok(DenyModeConfig::Disabled),
            "audit" => Ok(DenyModeConfig::Audit),
            "enforced" => Ok(DenyModeConfig::Enforced),
            other => Err(format!("unknown deny mode: {other}")),
        }
    }
}

/// Typed configuration owned by the `custos` component.
#[derive(Debug)] // safe: `root_password` is `Secret<String>`.
pub struct CustosConfig {
    /// First-boot root password (`ATLAS_ROOT_PASSWORD`). `None` when bootstrap
    /// should not create a root user from this variable.
    pub root_password: Option<Secret<String>>,
    /// Explicit deny mode (`ATLAS_EXPLICIT_DENY_MODE`), `disabled` when unset.
    pub explicit_deny_mode: DenyModeConfig,
    /// Bound on every V2 resource-provider call the authorization service
    /// makes (`ATLAS_CUSTOS_AUTHORIZE_TIMEOUT_MS`, whole milliseconds, at
    /// least 1), 2000 ms when unset.
    pub authorize_timeout: Duration,
    /// Shadow authorization mode (`ATLAS_CUSTOS_SHADOW_AUTHORIZE`), `off`
    /// when unset.
    pub shadow_authorize: ShadowMode,
    /// V2 enforcement mode (`ATLAS_CUSTOS_ENFORCE_AUTHORIZE`), `off` when
    /// unset; `on` is refused at load until slice F.
    pub enforce_authorize: EnforcementMode,
}

impl ComponentConfig for CustosConfig {
    fn from_env(source: &dyn EnvSource) -> Result<Self, ConfigError> {
        Ok(Self {
            root_password: env_var_nonempty(source, "ATLAS_ROOT_PASSWORD").map(Secret::new),
            explicit_deny_mode: read_explicit_deny_mode(source)?,
            authorize_timeout: read_authorize_timeout(source)?,
            shadow_authorize: read_shadow_mode(source)?,
            enforce_authorize: read_enforcement_mode(source)?,
        })
    }
}

fn read_authorize_timeout(source: &dyn EnvSource) -> Result<Duration, ConfigError> {
    let Some(raw) = env_var_nonempty(source, AUTHORIZE_TIMEOUT_VAR) else {
        return Ok(DEFAULT_AUTHORIZE_TIMEOUT);
    };

    match raw.parse::<u64>() {
        Ok(millis) if millis > 0 => Ok(Duration::from_millis(millis)),
        _ => Err(ConfigError::invalid(
            AUTHORIZE_TIMEOUT_VAR,
            "must be a whole number of milliseconds greater than zero",
        )),
    }
}

fn read_shadow_mode(source: &dyn EnvSource) -> Result<ShadowMode, ConfigError> {
    let Some(raw) = env_var_nonempty(source, SHADOW_AUTHORIZE_VAR) else {
        return Ok(ShadowMode::default());
    };

    raw.parse::<ShadowMode>().map_err(|_| {
        ConfigError::invalid(SHADOW_AUTHORIZE_VAR, "must be 'off', 'log' or 'metrics'")
    })
}

fn read_enforcement_mode(source: &dyn EnvSource) -> Result<EnforcementMode, ConfigError> {
    let Some(raw) = env_var_nonempty(source, ENFORCE_AUTHORIZE_VAR) else {
        return Ok(EnforcementMode::default());
    };

    let mode = raw
        .parse::<EnforcementMode>()
        .map_err(|_| ConfigError::invalid(ENFORCE_AUTHORIZE_VAR, "must be 'off' or 'on'"))?;

    if mode == EnforcementMode::On {
        return Err(ConfigError::invalid(
            ENFORCE_AUTHORIZE_VAR,
            "V2 authorization cannot decide requests while lists and search still filter with \
             V1; enforcement stays off until slice F moves them",
        ));
    }

    Ok(mode)
}

fn read_explicit_deny_mode(source: &dyn EnvSource) -> Result<DenyModeConfig, ConfigError> {
    let Some(raw) = env_var_nonempty(source, EXPLICIT_DENY_MODE_VAR) else {
        return Ok(DenyModeConfig::default());
    };

    let mode = raw.parse::<DenyModeConfig>().map_err(|_| {
        ConfigError::invalid(
            EXPLICIT_DENY_MODE_VAR,
            "must be 'disabled', 'audit' or 'enforced'",
        )
    })?;

    if mode == DenyModeConfig::Enforced {
        return Err(ConfigError::invalid(
            EXPLICIT_DENY_MODE_VAR,
            "the runtime does not enforce explicit deny rules until E7; \
             only 'disabled' or 'audit' are accepted until then",
        ));
    }

    Ok(mode)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl EnvSource {
        move |key: &str| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    #[test]
    fn from_env_binds_root_password() {
        let cfg = CustosConfig::from_env(&env(&[("ATLAS_ROOT_PASSWORD", "s3cr3t")]))
            .expect("expected Ok");

        assert_eq!(
            cfg.root_password.map(|s| s.expose().clone()),
            Some("s3cr3t".to_string())
        );
    }

    #[test]
    fn from_env_defaults_to_none_when_unset() {
        let cfg = CustosConfig::from_env(&env(&[])).expect("expected Ok");

        assert!(cfg.root_password.is_none());
    }

    #[test]
    fn deny_mode_defaults_to_disabled_when_unset() {
        let cfg = CustosConfig::from_env(&env(&[])).expect("expected Ok");

        assert_eq!(cfg.explicit_deny_mode, DenyModeConfig::Disabled);
    }

    #[test]
    fn deny_mode_parses_disabled_and_audit() {
        let disabled = CustosConfig::from_env(&env(&[("ATLAS_EXPLICIT_DENY_MODE", "disabled")]))
            .expect("expected Ok");
        assert_eq!(disabled.explicit_deny_mode, DenyModeConfig::Disabled);

        let audit = CustosConfig::from_env(&env(&[("ATLAS_EXPLICIT_DENY_MODE", "audit")]))
            .expect("expected Ok");
        assert_eq!(audit.explicit_deny_mode, DenyModeConfig::Audit);
    }

    #[test]
    fn deny_mode_enforced_is_rejected_until_e7() {
        let error = CustosConfig::from_env(&env(&[("ATLAS_EXPLICIT_DENY_MODE", "enforced")]))
            .expect_err("enforced must not load");

        assert!(
            matches!(&error, ConfigError::Invalid { name, .. } if name == "ATLAS_EXPLICIT_DENY_MODE"),
            "got: {error:?}"
        );
        assert!(error.to_string().contains("E7"), "got: {error}");
    }

    #[test]
    fn deny_mode_garbage_is_rejected() {
        let error = CustosConfig::from_env(&env(&[("ATLAS_EXPLICIT_DENY_MODE", "sometimes")]))
            .expect_err("garbage must not load");

        assert!(
            matches!(&error, ConfigError::Invalid { name, .. } if name == "ATLAS_EXPLICIT_DENY_MODE"),
            "got: {error:?}"
        );
        assert!(!error.to_string().contains("sometimes"), "got: {error}");
    }

    #[test]
    fn deny_mode_from_str_recognizes_every_spelling() {
        assert_eq!(
            "disabled".parse::<DenyModeConfig>().unwrap(),
            DenyModeConfig::Disabled
        );
        assert_eq!(
            "audit".parse::<DenyModeConfig>().unwrap(),
            DenyModeConfig::Audit
        );
        assert_eq!(
            "enforced".parse::<DenyModeConfig>().unwrap(),
            DenyModeConfig::Enforced
        );
        assert!("Enforced".parse::<DenyModeConfig>().is_err());
    }

    #[test]
    fn shadow_mode_defaults_to_off_and_parses_every_spelling() {
        let unset = CustosConfig::from_env(&env(&[])).expect("expected Ok");
        assert_eq!(unset.shadow_authorize, ShadowMode::Off);

        let cases: [(&'static [(&'static str, &'static str)], ShadowMode); 3] = [
            (&[("ATLAS_CUSTOS_SHADOW_AUTHORIZE", "off")], ShadowMode::Off),
            (&[("ATLAS_CUSTOS_SHADOW_AUTHORIZE", "log")], ShadowMode::Log),
            (
                &[("ATLAS_CUSTOS_SHADOW_AUTHORIZE", "metrics")],
                ShadowMode::Metrics,
            ),
        ];
        for (pairs, expected) in cases {
            let cfg = CustosConfig::from_env(&env(pairs)).expect("expected Ok");
            assert_eq!(cfg.shadow_authorize, expected, "{pairs:?}");
        }
    }

    #[test]
    fn shadow_mode_garbage_is_rejected_without_echoing_the_value() {
        let error = CustosConfig::from_env(&env(&[("ATLAS_CUSTOS_SHADOW_AUTHORIZE", "sometimes")]))
            .expect_err("garbage must not load");

        assert!(
            matches!(&error, ConfigError::Invalid { name, .. } if name == "ATLAS_CUSTOS_SHADOW_AUTHORIZE"),
            "got: {error:?}"
        );
        assert!(!error.to_string().contains("sometimes"), "got: {error}");
    }

    #[test]
    fn authorize_timeout_defaults_to_two_seconds_when_unset() {
        let cfg = CustosConfig::from_env(&env(&[])).expect("expected Ok");

        assert_eq!(
            cfg.authorize_timeout,
            std::time::Duration::from_millis(2000)
        );
    }

    #[test]
    fn authorize_timeout_binds_milliseconds() {
        let cfg = CustosConfig::from_env(&env(&[("ATLAS_CUSTOS_AUTHORIZE_TIMEOUT_MS", "500")]))
            .expect("expected Ok");

        assert_eq!(cfg.authorize_timeout, std::time::Duration::from_millis(500));
    }

    #[test]
    fn authorize_timeout_rejects_zero_and_garbage() {
        let cases: [&'static [(&'static str, &'static str)]; 4] = [
            &[("ATLAS_CUSTOS_AUTHORIZE_TIMEOUT_MS", "0")],
            &[("ATLAS_CUSTOS_AUTHORIZE_TIMEOUT_MS", "soon")],
            &[("ATLAS_CUSTOS_AUTHORIZE_TIMEOUT_MS", "-5")],
            &[("ATLAS_CUSTOS_AUTHORIZE_TIMEOUT_MS", "1.5")],
        ];

        for pairs in cases {
            let error =
                CustosConfig::from_env(&env(pairs)).expect_err("invalid timeout must not load");

            assert!(
                matches!(&error, ConfigError::Invalid { name, .. } if name == "ATLAS_CUSTOS_AUTHORIZE_TIMEOUT_MS"),
                "case {pairs:?}: got {error:?}"
            );
            assert!(
                !error.to_string().contains(pairs[0].1),
                "case {pairs:?}: the message must not echo the value: {error}"
            );
        }
    }
    #[test]
    fn enforcement_mode_defaults_to_off_and_parses_every_spelling() {
        let unset = CustosConfig::from_env(&env(&[])).expect("expected Ok");
        assert_eq!(unset.enforce_authorize, EnforcementMode::Off);

        let off = CustosConfig::from_env(&env(&[("ATLAS_CUSTOS_ENFORCE_AUTHORIZE", "off")]))
            .expect("expected Ok");
        assert_eq!(off.enforce_authorize, EnforcementMode::Off);
        assert_eq!(
            "on".parse::<EnforcementMode>().unwrap(),
            EnforcementMode::On
        );
        assert!("yes".parse::<EnforcementMode>().is_err());
    }

    #[test]
    fn enforcement_mode_on_is_refused_at_load_with_the_reason() {
        let error = CustosConfig::from_env(&env(&[("ATLAS_CUSTOS_ENFORCE_AUTHORIZE", "on")]))
            .expect_err("enforcement on must not load");

        assert!(
            matches!(&error, ConfigError::Invalid { name, .. } if name == "ATLAS_CUSTOS_ENFORCE_AUTHORIZE"),
            "got: {error:?}"
        );
        assert!(
            error.to_string().contains("lists and search"),
            "the refusal must say why: {error}"
        );
    }

    #[test]
    fn enforcement_mode_garbage_is_rejected_without_echoing_the_value() {
        let error =
            CustosConfig::from_env(&env(&[("ATLAS_CUSTOS_ENFORCE_AUTHORIZE", "sometimes")]))
                .expect_err("garbage must not load");

        assert!(
            matches!(&error, ConfigError::Invalid { name, .. } if name == "ATLAS_CUSTOS_ENFORCE_AUTHORIZE"),
            "got: {error:?}"
        );
        assert!(!error.to_string().contains("sometimes"), "got: {error}");
    }
}

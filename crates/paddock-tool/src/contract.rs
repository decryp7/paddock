//! The tool contract, version 1.0 (`CONTRACT.md`): the version rule and the environment a plugin is started with.

use crate::error::ToolError;

/// The contract this host speaks.
pub const CONTRACT: Contract = Contract { major: 1, minor: 0 };

/// Environment variable names of the contract: the single list both sides read.
pub mod var {
    /// The contract version the host speaks.
    pub const CONTRACT: &str = "DEVKIT_CONTRACT";
    /// The correlation id of the run.
    pub const RUN_ID: &str = "DEVKIT_RUN_ID";
    /// The terminal level (`quiet`, `info`, `debug`).
    pub const LOG_LEVEL: &str = "DEVKIT_LOG_LEVEL";
    /// The folder of the log files.
    pub const LOG_DIR: &str = "DEVKIT_LOG_DIR";
    /// `1` when standard output is one JSON object, else `0`.
    pub const JSON: &str = "DEVKIT_JSON";
    /// The project root.
    pub const ROOT: &str = "DEVKIT_ROOT";
    /// The config file, when there is one.
    pub const CONFIG: &str = "DEVKIT_CONFIG";
    /// Names (comma separated) of variables whose values are never printed.
    pub const MASK: &str = "DEVKIT_MASK";
}

/// A contract version: `<major>.<minor>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Contract {
    /// A different major is refused.
    pub major: u16,
    /// A plugin's minor must be at most the host's.
    pub minor: u16,
}

impl Contract {
    /// Reads `1.0`; anything else (a sign, a third part, a space, an empty part, a number past `u16`) is an error.
    pub fn parse(text: &str) -> Result<Contract, ToolError> {
        let bad = || ToolError::ContractText(text.chars().take(32).collect());
        let (a, b) = text.split_once('.').ok_or_else(bad)?;
        let num = |s: &str| {
            if s.is_empty() || s.len() > 5 || !s.bytes().all(|c| c.is_ascii_digit()) {
                return Err(bad());
            }
            s.parse::<u16>().map_err(|_| bad())
        };
        Ok(Contract {
            major: num(a)?,
            minor: num(b)?,
        })
    }

    /// The compatibility rule (the one of `paddock_ipc`'s protocol version): same major, and the plugin's minor at most the host's.
    pub fn accepts(self, plugin: Contract) -> bool {
        self.major == plugin.major && plugin.minor <= self.minor
    }
}

impl std::fmt::Display for Contract {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// Refuses a plugin of an incompatible contract before it runs.
pub fn check(name: &str, plugin: &str) -> Result<(), ToolError> {
    let declared = Contract::parse(plugin)?;
    if CONTRACT.accepts(declared) {
        Ok(())
    } else {
        Err(ToolError::ContractMismatch {
            name: name.into(),
            plugin: plugin.into(),
            host: CONTRACT.to_string(),
        })
    }
}

/// For a plugin written with this crate: refuses to run under a host whose `DEVKIT_CONTRACT` this plugin cannot speak (another major,
/// or a minor older than the plugin's). A missing variable is fine: the plugin was started by hand.
pub fn plugin_check(name: &str, get: impl Fn(&str) -> Option<String>) -> Result<(), ToolError> {
    let Some(host) = get(var::CONTRACT) else {
        return Ok(());
    };
    if Contract::parse(&host)?.accepts(CONTRACT) {
        Ok(())
    } else {
        Err(ToolError::ContractMismatch {
            name: name.into(),
            plugin: CONTRACT.to_string(),
            host,
        })
    }
}

/// What the host tells a plugin through its environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginEnv {
    /// Correlation id (reused when the caller set one).
    pub run_id: String,
    /// Terminal level.
    pub log_level: String,
    /// Log folder.
    pub log_dir: Option<String>,
    /// JSON mode.
    pub json: bool,
    /// Project root.
    pub root: String,
    /// Config file.
    pub config: Option<String>,
    /// Names whose values are masked.
    pub mask: Vec<String>,
}

impl PluginEnv {
    /// The variables to set on the plugin, in a fixed order. `CI` and the runner's variables are not here: they pass through.
    pub fn vars(&self) -> Vec<(&'static str, String)> {
        let mut v = vec![
            (var::CONTRACT, CONTRACT.to_string()),
            (var::RUN_ID, self.run_id.clone()),
            (var::LOG_LEVEL, self.log_level.clone()),
            (var::JSON, if self.json { "1" } else { "0" }.to_string()),
            (var::ROOT, self.root.clone()),
            (var::MASK, self.mask.join(",")),
        ];
        if let Some(d) = &self.log_dir {
            v.push((var::LOG_DIR, d.clone()));
        }
        if let Some(c) = &self.config {
            v.push((var::CONFIG, c.clone()));
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_two_plain_numbers() {
        assert_eq!(Contract::parse("1.0"), Ok(Contract { major: 1, minor: 0 }));
        for bad in [
            "",
            "1",
            "1.",
            ".1",
            "1.0.0",
            "+1.0",
            "1.-0",
            " 1.0",
            "a.b",
            "1.99999999",
            "70000.0",
        ] {
            assert!(Contract::parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            Contract::parse("1.2").map(|c| c.to_string()),
            Ok("1.2".to_string())
        );
    }

    #[test]
    fn the_same_major_and_a_minor_not_newer_than_the_hosts_is_accepted() {
        let host = Contract { major: 1, minor: 2 };
        assert!(host.accepts(Contract { major: 1, minor: 2 }));
        assert!(host.accepts(Contract { major: 1, minor: 0 }));
        assert!(!host.accepts(Contract { major: 1, minor: 3 }));
        assert!(!host.accepts(Contract { major: 2, minor: 0 }));
        assert!(!host.accepts(Contract { major: 0, minor: 0 }));
    }

    #[test]
    fn a_different_major_is_refused_before_the_plugin_runs_and_names_both_sides() {
        assert_eq!(check("x", "1.0"), Ok(()));
        let e = check("x", "2.0").unwrap_err();
        assert!(
            e.to_string()
                .contains("plugin x speaks contract 2.0, this tool speaks 1.0"),
            "{e}"
        );
        assert!(matches!(
            check("x", "oops"),
            Err(ToolError::ContractText(_))
        ));
    }

    #[test]
    fn a_plugin_refuses_a_host_it_cannot_speak_with_and_runs_by_hand_without_one() {
        assert_eq!(plugin_check("p", |_| None), Ok(()));
        assert_eq!(plugin_check("p", |_| Some("1.0".into())), Ok(()));
        assert_eq!(plugin_check("p", |_| Some("1.7".into())), Ok(()));
        assert!(plugin_check("p", |_| Some("2.0".into())).is_err());
        assert!(plugin_check("p", |_| Some("garbage".into())).is_err());
    }

    #[test]
    fn the_environment_of_a_plugin_has_every_contract_variable_in_a_fixed_order() {
        let mut e = PluginEnv {
            run_id: "r1".into(),
            log_level: "info".into(),
            log_dir: None,
            json: true,
            root: "/p".into(),
            config: None,
            mask: vec!["A".into(), "B".into()],
        };
        let names = |e: &PluginEnv| e.vars().iter().map(|(k, _)| *k).collect::<Vec<_>>();
        assert_eq!(
            names(&e),
            [
                "DEVKIT_CONTRACT",
                "DEVKIT_RUN_ID",
                "DEVKIT_LOG_LEVEL",
                "DEVKIT_JSON",
                "DEVKIT_ROOT",
                "DEVKIT_MASK"
            ]
        );
        assert!(
            e.vars().contains(&("DEVKIT_JSON", "1".to_string()))
                && e.vars().contains(&("DEVKIT_MASK", "A,B".to_string()))
        );
        e.log_dir = Some("/l".into());
        e.config = Some("/p/devkit.toml".into());
        assert_eq!(names(&e).len(), 8);
    }
}

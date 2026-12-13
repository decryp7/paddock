//! Log set-up (ADR 0022 G.5): one file per run of a tool, written at debug whatever the terminal shows, through `paddock-log`
//! (no second logger, ER-22). `<tool>.<day>.log`, and `<tool>-<plugin>.<day>.log` for a plugin; `DEVKIT_LOG_DIR` or `--log-file`'s
//! folder overrides the default folder.

use crate::contract::{CONTRACT, var};
use crate::mask::Masker;
use paddock_env::AppId;
use paddock_log::{LogConfig, LogLevel, LogSettings};
use std::path::{Path, PathBuf};

/// Who is logging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The tool (`devkit`).
    pub tool: String,
    /// The plugin, when one runs (its file is `<tool>-<plugin>`).
    pub plugin: Option<String>,
    /// The folder of the log files.
    pub dir: PathBuf,
}

impl Plan {
    /// The folder: `DEVKIT_LOG_DIR` when set and not empty, else `<default>` (the per-OS log folder of the tool from `paddock-env`).
    pub fn new(
        tool: &str,
        plugin: Option<&str>,
        get: impl Fn(&str) -> Option<String>,
        default: &Path,
    ) -> Plan {
        let dir = get(var::LOG_DIR)
            .filter(|d| !d.is_empty())
            .map_or_else(|| default.to_path_buf(), PathBuf::from);
        Plan {
            tool: tool.into(),
            plugin: plugin.map(str::to_string),
            dir,
        }
    }

    /// The log config at debug (the file always holds what a diagnosis needs), with the file prefix the plan names.
    pub fn config(&self, version: &str, commit: &str) -> Result<LogConfig, paddock_env::EnvError> {
        let app = AppId::new(&self.tool, &self.tool)?;
        let process = self.plugin.as_deref().unwrap_or("app");
        let settings = LogSettings {
            level: LogLevel::Debug,
            ..LogSettings::default()
        };
        Ok(LogConfig::new(&app, process, version)
            .with_log_dir(&self.dir)
            .with_settings(settings)
            .with_commit(commit)
            .with_stdout(false))
    }
}

/// The correlation id of a run: the caller's `DEVKIT_RUN_ID` when set (a plugin, or a CI step that sets it per job), else `fresh`.
pub fn run_id(get: impl Fn(&str) -> Option<String>, fresh: impl FnOnce() -> String) -> String {
    get(var::RUN_ID)
        .filter(|v| !v.is_empty() && v.len() <= 64 && v.bytes().all(|c| c.is_ascii_graphic()))
        .unwrap_or_else(fresh)
}

/// What the run is, for the first log line.
#[derive(Debug, Clone)]
pub struct Start<'a> {
    /// Tool name and version.
    pub tool: &'a str,
    /// Its version.
    pub version: &'a str,
    /// Its commit.
    pub commit: &'a str,
    /// The OS name and version.
    pub os: &'a str,
    /// The arguments as given.
    pub args: &'a [String],
    /// The working folder.
    pub cwd: &'a Path,
    /// The project root, when there is one.
    pub root: Option<&'a Path>,
    /// The config file, when there is one.
    pub config: Option<&'a Path>,
    /// Whether the run is CI.
    pub ci: bool,
    /// The run id.
    pub run_id: &'a str,
}

/// The first line of a log: tool, version, commit, OS, the arguments (masked), the folders, the contract and CI or not.
pub fn first_line(s: &Start<'_>, mask: &Masker) -> String {
    let shown = |p: Option<&Path>| p.map_or("none".to_string(), |p| p.display().to_string());
    mask.apply(&format!(
        "{} {} ({}) on {}; run {}; contract {}; ci={}; cwd {}; root {}; config {}; args {:?}",
        s.tool,
        s.version,
        s.commit,
        s.os,
        s.run_id,
        CONTRACT,
        s.ci,
        s.cwd.display(),
        shown(s.root),
        shown(s.config),
        s.args
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_the_variable_when_set_else_the_default_and_a_plugin_has_its_own_file() {
        let d = Path::new("/default");
        assert_eq!(Plan::new("devkit", None, |_| None, d).dir, d);
        assert_eq!(Plan::new("devkit", None, |_| Some(String::new()), d).dir, d);
        assert_eq!(
            Plan::new("devkit", None, |_| Some("/over".into()), d).dir,
            Path::new("/over")
        );
        let p = Plan::new("devkit", Some("foo"), |_| None, d);
        assert_eq!(p.plugin.as_deref(), Some("foo"));
        assert!(
            Plan::new("Bad Name", None, |_| None, d)
                .config("1", "c")
                .is_err(),
            "a tool name is an app id: refused, not written"
        );
    }

    #[test]
    fn a_run_writes_its_file_at_debug_under_the_tools_name() {
        let t = tempfile::tempdir().unwrap();
        let plan = Plan::new("devkit", Some("foo"), |_| None, t.path());
        let handle = plan.config("0.1.0", "abc").unwrap();
        paddock_log::Logging::new(handle).scoped(|h| {
            assert_eq!(h.level(), LogLevel::Debug);
            log::debug!("one line");
            let f = h.active_file().expect("a file is open");
            assert!(
                f.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("devkit-foo."),
                "{f:?}"
            );
        });
    }

    #[test]
    fn the_run_id_is_reused_when_it_is_a_plain_token_else_generated() {
        assert_eq!(run_id(|_| Some("job-7".into()), || "new".into()), "job-7");
        for bad in ["", "has space", &"x".repeat(65)] {
            assert_eq!(
                run_id(|_| Some(bad.to_string()), || "new".into()),
                "new",
                "{bad:?}"
            );
        }
        assert_eq!(run_id(|_| None, || "new".into()), "new");
    }

    #[test]
    fn the_first_line_names_the_run_and_hides_masked_values_in_the_arguments() {
        let args = vec!["--token".to_string(), "hunter22".to_string()];
        let m = Masker::from_names("T", |_| Some("hunter22".into()));
        let l = first_line(
            &Start {
                tool: "devkit",
                version: "0.1.0",
                commit: "abc",
                os: "macOS 15",
                args: &args,
                cwd: Path::new("/w"),
                root: Some(Path::new("/r")),
                config: None,
                ci: true,
                run_id: "r1",
            },
            &m,
        );
        assert!(
            l.contains("devkit 0.1.0 (abc) on macOS 15")
                && l.contains("contract 1.0")
                && l.contains("ci=true")
                && l.contains("config none"),
            "{l}"
        );
        assert!(!l.contains("hunter22") && l.contains("***"), "{l}");
    }
}

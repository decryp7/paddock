//! Settings, from the environment and the command line. Names: `THROTTLE_*`. A value that does not parse is reported and the default used
//! (fail soft, say why).

use crate::places::{self, Host};
use std::path::PathBuf;
use std::time::Duration;

/// Everything a run needs to know.
#[derive(Debug, Clone)]
pub struct Config {
    /// The state folder: the logs, the history and the entries of running steps.
    pub root: PathBuf,
    /// The lock folder this one moved from ([`places::moved_from`]: `THROTTLE_MOVED_FROM`, else `<dev-targets>/throttle` or the legacy
    /// `/private/tmp/claude-501` when it holds a history). Its history file is read once ([`crate::history::History::of`]). None: nothing moved, nothing else is read.
    pub moved_from: Option<PathBuf>,
    /// The troubleshooting log file (None: the default under `root`).
    pub log_file: Option<PathBuf>,
    /// Echo every log event to stderr.
    pub verbose: bool,
    /// Keep the tail of the command's stderr for the failure report (stderr then is a pipe).
    pub stderr_tail: bool,
    /// The command inherits throttle's standard input (`THROTTLE_STDIN=inherit`, an explicit opt-in); by default it reads `/dev/null`.
    pub stdin_inherit: bool,
    /// Allow a build folder inside the home folder (ER-14 override).
    pub allow_home_target: bool,
    /// How long to wait for the command's output pipes to close after the command exited (a background process may hold them).
    pub drain: Duration,
    /// The folder of the run logs (`crate::capture`): `<dev-targets>/runs`, resolved by the program at its edge; `None` is
    /// `<root>/runs` ([`Config::runs_dir`]).
    pub runs: Option<PathBuf>,
    /// Whether the run log keeps the command's output (`--no-copy` or `THROTTLE_NO_COPY=1` turns it off).
    pub copy: bool,
    /// Whether the command's programs are recorded beside the run log ([`crate::launch::Observer`]). Off until the program turns it on at its
    /// edge: on a developer's machine, never in CI ([`crate::boot::config`]).
    pub record: bool,
    /// The values the run log masks; the program reads them at its edge ([`crate::boot::config`]).
    pub secrets: crate::mask::Secrets,
    /// The hang detector's setting (`THROTTLE_STALL`, seconds; `--stall` wins): the class default unless set, 0 turns it off ([`crate::quiet`]).
    pub stall: crate::quiet::Stall,
    /// The queue status file of the caller's row (`THROTTLE_STATUS_FILE`, [`crate::status`]): every run appends its queued, admitted
    /// and done events to it. `None`: nothing is written.
    pub status_file: Option<PathBuf>,
    /// The file the caller wants the run's end record in (`THROTTLE_END_FILE`, [`crate::capture::END_FILE_VAR`]); `None`: none.
    pub end_file: Option<PathBuf>,
}

/// Problems found while reading settings (shown once, then the default is used).
pub type Warnings = Vec<String>;

fn secs(
    get: &dyn Fn(&str) -> Option<String>,
    names: &[&str],
    default: f64,
    min: f64,
    w: &mut Warnings,
) -> f64 {
    for n in names {
        if let Some(v) = get(n) {
            return match v.trim().parse::<f64>() {
                Ok(x) if x.is_finite() && x >= min => x,
                _ => {
                    w.push(format!(
                        "{n}={v:?} is not a number of seconds >= {min}; using {default}"
                    ));
                    default
                }
            };
        }
    }
    default
}

/// Settings of the queue, which is gone: one that is still set is named and has no effect.
const WITHOUT_EFFECT: &[&str] = &[
    "THROTTLE_QUEUE",
    "THROTTLE_SLOTS",
    "THROTTLE_CPUS",
    "THROTTLE_POLL",
    "THROTTLE_WAIT_LOG",
    "THROTTLE_GATE_LOAD",
    "THROTTLE_GATE_POLL",
    "THROTTLE_PRIORITY",
    "THROTTLE_PRIORITY_MAX",
    "THROTTLE_CI_MAX",
    "THROTTLE_UNREADABLE_LIMIT",
];

/// Why a run with these variables set does not start: names of tools that are gone (`plock`, `heavy`) would else be settings that nobody
/// reads. `HEAVY_HELD` is not one: a throttle of an older tree gives it to what it starts.
pub fn ended_names(names: impl IntoIterator<Item = String>) -> Option<String> {
    let old =
        |n: &String| (n.starts_with("HEAVY_") && n != "HEAVY_HELD") || n.starts_with("PLOCK_");
    let mut set: Vec<String> = names.into_iter().filter(old).collect();
    set.sort();
    (!set.is_empty()).then(|| {
        format!(
            "{} no longer work: the tool is `throttle`, and its settings begin with THROTTLE_",
            set.join(", ")
        )
    })
}

fn first(get: &dyn Fn(&str) -> Option<String>, names: &[&str]) -> Option<String> {
    names.iter().find_map(|n| get(n).filter(|v| !v.is_empty()))
}

impl Config {
    /// Settings from an environment lookup (`std::env::var` in the program, a map in tests).
    pub fn from_env(get: &dyn Fn(&str) -> Option<String>, host: &Host<'_>) -> (Config, Warnings) {
        let mut w = Warnings::new();
        let useless: Vec<&str> = WITHOUT_EFFECT
            .iter()
            .copied()
            .filter(|k| get(k).is_some_and(|v| !v.is_empty()))
            .collect();
        if !useless.is_empty() {
            w.push(format!(
                "{} has no effect: steps no longer queue",
                useless.join(", ")
            ));
        }
        let (root, source) = places::resolve_root(get, host, &mut w);
        let flag = |n: &str| get(n).is_some_and(|v| v == "1");
        let cfg = Config {
            root: root.clone(),
            // The old lock folder with a history, named by places::moved_from (ER-22: no caller repeats it).
            moved_from: places::moved_from(get, host, &root, &source),
            log_file: first(get, &["THROTTLE_LOG_FILE"]).map(PathBuf::from),
            verbose: flag("THROTTLE_VERBOSE"),
            stderr_tail: get("THROTTLE_STDERR_TAIL").is_none_or(|v| v != "0"),
            stdin_inherit: get("THROTTLE_STDIN").is_some_and(|v| v == "inherit"),
            allow_home_target: flag("THROTTLE_ALLOW_HOME_TARGET"),
            drain: Duration::from_millis(
                secs(get, &["THROTTLE_DRAIN_MS"], 500.0, 0.0, &mut w) as u64
            ),
            runs: None,
            copy: !flag("THROTTLE_NO_COPY"),
            record: false,
            secrets: crate::mask::Secrets::default(),
            status_file: first(get, &[crate::status::STATUS_FILE_VAR]).map(PathBuf::from),
            end_file: first(get, &[crate::capture::END_FILE_VAR]).map(PathBuf::from),
            stall: match first(get, &["THROTTLE_STALL"]) {
                None => crate::quiet::Stall::Default,
                Some(v) => match v.trim().parse::<f64>() {
                    Ok(0.0) => crate::quiet::Stall::Off,
                    Ok(x) if x.is_finite() && x > 0.0 => {
                        crate::quiet::Stall::After(Duration::from_secs_f64(x))
                    }
                    _ => {
                        w.push(format!(
                            "THROTTLE_STALL={v:?} is not a number of seconds (0 turns the hang detector off); the class default applies"
                        ));
                        crate::quiet::Stall::Default
                    }
                },
            },
        };
        (cfg, w)
    }

    /// The folder of the run logs: the one resolved at the edge, else `<root>/runs`.
    pub fn runs_dir(&self) -> PathBuf {
        self.runs.clone().unwrap_or_else(|| self.root.join("runs"))
    }

    /// The log file for a day: `--log-file`, else `<root>/throttle-logs/throttle.<day>.log`.
    pub fn log_path(&self, day: &str) -> PathBuf {
        self.log_file.clone().unwrap_or_else(|| {
            self.root
                .join("throttle-logs")
                .join(format!("throttle.{day}.log"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use paddock_testkit::path::abs;

    /// A path's text for an environment value (the invented folders are valid UTF-8).
    fn txt(p: &std::path::Path) -> &str {
        p.to_str().expect("an invented folder is UTF-8")
    }

    fn cfg(pairs: &[(&str, &str)]) -> (Config, Warnings) {
        let m: std::collections::HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect();
        Config::from_env(&|k| m.get(k).cloned(), &Host::none())
    }

    #[test]
    fn the_hang_detector_uses_the_class_default_unless_set_and_zero_turns_it_off() {
        use crate::quiet::Stall;
        assert_eq!(cfg(&[]).0.stall, Stall::Default);
        assert_eq!(
            cfg(&[("THROTTLE_STALL", "900")]).0.stall,
            Stall::After(Duration::from_secs(900))
        );
        let (c, w) = cfg(&[("THROTTLE_STALL", "0")]);
        assert_eq!((c.stall, w.len()), (Stall::Off, 0));
        let (c, w) = cfg(&[("THROTTLE_STALL", "soon")]);
        assert_eq!((c.stall, w.len()), (Stall::Default, 1));
        let l = abs(["l"]);
        let (c, _) = cfg(&[("THROTTLE_DIR", txt(&l))]);
        assert_eq!(c.runs_dir(), l.join("runs"));
    }

    #[test]
    fn stdin_inherit_is_an_explicit_opt_in() {
        assert!(!cfg(&[]).0.stdin_inherit);
        assert!(!cfg(&[("THROTTLE_STDIN", "1")]).0.stdin_inherit);
        assert!(cfg(&[("THROTTLE_STDIN", "inherit")]).0.stdin_inherit);
    }

    #[test]
    fn a_setting_of_the_queue_is_named_and_changes_nothing() {
        let l = abs(["l"]);
        let (c, w) = cfg(&[
            ("THROTTLE_QUEUE", "1"),
            ("THROTTLE_SLOTS", "3"),
            ("THROTTLE_DIR", txt(&l)),
        ]);
        assert_eq!(c.root, l);
        assert_eq!(
            w,
            ["THROTTLE_QUEUE, THROTTLE_SLOTS has no effect: steps no longer queue"]
        );
        assert!(cfg(&[("THROTTLE_DIR", txt(&l))]).1.is_empty(), "control");
    }

    #[test]
    fn a_name_of_a_tool_that_is_gone_stops_the_run_and_the_marker_of_an_old_tree_does_not() {
        let of = |n: &[&str]| ended_names(n.iter().map(|n| (*n).to_string()));
        let why = of(&["PATH", "PLOCK_DIR", "HEAVY_STALL"]).expect("two old names");
        assert!(
            why.starts_with("HEAVY_STALL, PLOCK_DIR no longer work"),
            "{why}"
        );
        assert_eq!(of(&["PATH", "THROTTLE_DIR", "HEAVY_HELD"]), None);
    }

    #[test]
    fn defaults() {
        let get = |k: &str| match k {
            "HOME" => Some("/Users/u".to_string()),
            _ => None,
        };
        let host = Host {
            os: paddock_env::Os::MacOs,
            ..Host::none()
        };
        let (c, _) = Config::from_env(&get, &host);
        // conformance: abs-path — the expected macOS default of a modelled macOS host (Os::MacOs, HOME=/Users/u), compared as path text
        let expected = PathBuf::from("/Users/u/Library/Application Support/throttle");
        assert_eq!(c.root, expected);
        assert!(
            c.log_path("2026-10-31")
                .ends_with("throttle-logs/throttle.2026-10-31.log")
        );
    }
}

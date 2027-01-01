//! Settings, from the environment and the command line. Names: `DEVKIT_RUN_*`. A value that does not parse is reported and the default used
//! (fail soft, say why). It puts the folders together that `run` is told or finds, and creates nothing.

use crate::capture::OWN_LOG;
use crate::places::{self, Host};
use std::path::PathBuf;

/// Everything a run needs to know.
#[derive(Debug, Clone)]
pub struct Config {
    /// The state folder: the logs, the history and the entries of running steps.
    pub root: PathBuf,
    /// Earlier state folders, whose history goes on in this one ([`places::earlier`]).
    pub earlier: Vec<PathBuf>,
    /// The troubleshooting log file (None: the default under `root`).
    pub log_file: Option<PathBuf>,
    /// Echo every log event to stderr.
    pub verbose: bool,
    /// Keep the tail of the command's stderr for the failure report (stderr then is a pipe).
    pub stderr_tail: bool,
    /// The command inherits `run`'s standard input (`DEVKIT_RUN_STDIN=inherit`, an explicit opt-in); by default it reads `/dev/null`.
    pub stdin_inherit: bool,
    /// Allow a build folder inside the home folder (ER-14 override).
    pub allow_home_target: bool,
    /// How long a small write into the state folder is waited for ([`crate::disk`]).
    pub disk_wait: std::time::Duration,
    /// The folder of the run logs ([`crate::capture`]): `DEVKIT_RUN_LOGS`, else the one of the program around it; `None` is `<root>/runs`
    /// ([`Config::runs_dir`]).
    pub runs: Option<PathBuf>,
    /// Whether the run log keeps the command's output (`--no-copy` or `DEVKIT_RUN_NO_COPY=1` turns it off).
    pub copy: bool,
    /// Whether the command's programs are recorded beside the run log ([`crate::launch::Record`]). Off until the program turns it on at its
    /// edge: on a developer's machine, never in CI ([`crate::boot::config`]).
    pub record: bool,
    /// The values the run log masks; the program reads them at its edge ([`crate::boot::config`]).
    pub secrets: crate::mask::Secrets,
    /// The hang detector's setting (`DEVKIT_RUN_STALL`, read as `--stall`, which wins): the usual limit unless set, 0 turns it off ([`crate::quiet`]).
    pub stall: crate::quiet::Stall,
    /// When a step counts as stuck ([`crate::program::Around::judge`]).
    pub judge: crate::launch::Limits,
    /// Whether a CI system runs this ([`crate::runner::ci`]).
    pub ci: bool,
    /// The step that this run is started by ([`crate::launch::parent`]).
    pub parent: Option<crate::programs::Span>,
    /// What the environment says of the run, for its record.
    pub about: crate::programs::About,
    /// When a step waits for room on the machine, and how long ([`crate::room`]).
    pub wait: crate::room::Limits,
    /// Whether what started this run has waited already ([`crate::room::PASSED_VAR`]).
    pub waited: bool,
    /// Variables the command gets on top of the caller's own ([`crate::program::Around::set`]).
    pub set: Vec<(String, std::ffi::OsString)>,
}

/// Problems found while reading settings (shown once, then the default is used).
pub type Warnings = Vec<String>;

/// Variables by which a run of an older tree speaks to what it starts: they are no settings of a person.
const OF_AN_OLDER_RUN: &[&str] = &[
    "HEAVY_HELD",
    "THROTTLE_HELD",
    "THROTTLE_ROW",
    "THROTTLE_STATUS_FILE",
    "THROTTLE_END_FILE",
    "THROTTLE_NO_COPY",
];

/// Settings of the wait for room that are gone with the line of those who waited.
const NO_LONGER: &[&str] = &[
    "DEVKIT_RUN_FIRST",
    "DEVKIT_RUN_WAIT_APART",
    "DEVKIT_RUN_WAIT_MEMORY_GB",
];

/// What to say about settings that nobody reads any more: they change nothing and stop nothing. `None` when none is set.
pub fn former_names(names: impl IntoIterator<Item = String>) -> Option<String> {
    let old = |n: &String| {
        let begins = |p: &&str| n.starts_with(*p);
        NO_LONGER.contains(&n.as_str())
            || ["THROTTLE_", "HEAVY_", "PLOCK_"].iter().any(begins)
                && !OF_AN_OLDER_RUN.contains(&n.as_str())
    };
    let mut set: Vec<String> = names.into_iter().filter(old).collect();
    set.sort();
    (!set.is_empty()).then(|| {
        format!(
            "{}: no effect, unset them; the settings are in the README of paddock-run",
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
        let (root, source) = places::resolve_root(get, host, &mut w);
        let flag = |n: &str| get(n).is_some_and(|v| v == "1");
        let cfg = Config {
            root: root.clone(),
            earlier: places::earlier(host, &root, &source),
            log_file: first(get, &["DEVKIT_RUN_LOG_FILE"]).map(PathBuf::from),
            verbose: flag("DEVKIT_RUN_VERBOSE"),
            stderr_tail: get("DEVKIT_RUN_STDERR_TAIL").is_none_or(|v| v != "0"),
            stdin_inherit: get("DEVKIT_RUN_STDIN").is_some_and(|v| v == "inherit"),
            allow_home_target: flag("DEVKIT_RUN_ALLOW_HOME_TARGET"),
            disk_wait: crate::disk::wait(
                cfg!(feature = "test-support"),
                get(crate::disk::WAIT_VAR).as_deref(),
            )
            .unwrap_or_else(|why| {
                w.push(format!(
                    "{}: {why}; the usual wait applies",
                    crate::disk::WAIT_VAR
                ));
                crate::disk::MOMENT
            }),
            runs: first(get, &["DEVKIT_RUN_LOGS"])
                .map(PathBuf::from)
                .or_else(|| host.runs.clone()),
            // An older tree says it by the old name; its secret is one all the same.
            copy: !flag("DEVKIT_RUN_NO_COPY") && !flag("THROTTLE_NO_COPY"),
            record: false,
            secrets: crate::mask::Secrets::default(),
            ci: false,
            parent: None,
            about: crate::programs::About::default(),
            wait: crate::room::Limits::default(),
            waited: crate::room::passed(get),
            set: Vec::new(),
            judge: crate::launch::Limits::default(),
            stall: match first(get, &["DEVKIT_RUN_STALL"]) {
                None => crate::quiet::Stall::Default,
                Some(v) => match paddock_env::parse_duration(&v) {
                    Ok(time) => crate::quiet::Stall::of(time),
                    Err(e) => {
                        w.push(format!(
                            "DEVKIT_RUN_STALL: {e} (0 turns the hang detector off); the usual limit applies"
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

    /// The log file for a day: `--log-file`, else `<root>/logs/run.<day>.log`.
    pub fn log_path(&self, day: &str) -> PathBuf {
        self.log_file
            .clone()
            .unwrap_or_else(|| self.logs_dir().join(format!("{OWN_LOG}{day}.log")))
    }

    /// The folder of the troubleshooting log.
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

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
    fn the_hang_detector_uses_the_usual_limit_unless_set_and_zero_turns_it_off() {
        use crate::quiet::Stall;
        assert_eq!(cfg(&[]).0.stall, Stall::Default);
        assert_eq!(
            cfg(&[("DEVKIT_RUN_STALL", "900")]).0.stall,
            Stall::After(Duration::from_secs(900))
        );
        assert_eq!(
            cfg(&[("DEVKIT_RUN_STALL", "15m")]).0.stall,
            Stall::After(Duration::from_secs(900))
        );
        let (c, w) = cfg(&[("DEVKIT_RUN_STALL", "0")]);
        assert_eq!((c.stall, w.len()), (Stall::Off, 0));
        let (c, w) = cfg(&[("DEVKIT_RUN_STALL", "soon")]);
        assert_eq!((c.stall, w.len()), (Stall::Default, 1));
        let l = abs(["l"]);
        let (c, _) = cfg(&[("DEVKIT_RUN_DIR", txt(&l))]);
        assert_eq!(c.runs_dir(), l.join("runs"));
    }

    #[test]
    fn stdin_inherit_is_an_explicit_opt_in() {
        assert!(!cfg(&[]).0.stdin_inherit);
        assert!(!cfg(&[("DEVKIT_RUN_STDIN", "1")]).0.stdin_inherit);
        assert!(cfg(&[("DEVKIT_RUN_STDIN", "inherit")]).0.stdin_inherit);
    }

    #[test]
    fn a_setting_under_the_former_name_is_named_and_what_an_older_run_hands_on_is_not() {
        let of = |n: &[&str]| former_names(n.iter().map(|n| (*n).to_string()));
        let said = of(&[
            "PATH",
            "THROTTLE_STALL",
            "THROTTLE_HELD",
            "PLOCK_DIR",
            "HEAVY_SLOTS",
            "DEVKIT_RUN_FIRST",
        ])
        .expect("four settings");
        assert!(
            said.starts_with("DEVKIT_RUN_FIRST, HEAVY_SLOTS, PLOCK_DIR, THROTTLE_STALL: no effect"),
            "{said}"
        );
        assert_eq!(
            of(&[
                "THROTTLE_HELD",
                "HEAVY_HELD",
                "THROTTLE_NO_COPY",
                "DEVKIT_RUN_STALL"
            ]),
            None
        );
        // The one that keeps a secret out of the log counts under both names.
        assert!(!cfg(&[("THROTTLE_NO_COPY", "1")]).0.copy && cfg(&[]).0.copy);
    }

    #[test]
    fn the_run_logs_go_where_the_environment_the_program_or_the_state_folder_says() {
        let around = Host {
            runs: Some(abs(["around"])),
            ..Host::none()
        };
        let of = |v: Option<String>| {
            Config::from_env(&|k| v.clone().filter(|_| k == "DEVKIT_RUN_LOGS"), &around)
                .0
                .runs_dir()
        };
        assert_eq!(of(None), abs(["around"]));
        assert_eq!(of(Some(txt(&abs(["e"])).to_string())), abs(["e"]));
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
        let expected = PathBuf::from("/Users/u/Library/Application Support/devkit-run");
        assert_eq!(c.root, expected);
        assert!(
            c.log_path("2026-10-31")
                .ends_with("logs/run.2026-10-31.log")
        );
    }
}

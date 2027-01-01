//! How this tool starts a long step: as a step of `run` in its own process ([`run`]), which writes the run log, watches for a hang and says how it
//! ended. Here stand what `run` cannot know (this repository's folders, [`around`]) and the limits of a push row.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_ci_config::settings::PADDOCK_QUEUE_STALL;
use paddock_env::{There, there};
use paddock_run::boot;
use paddock_run::clock::SystemClock;
use paddock_run::program::{Around, Job};
use paddock_run::room::{self, Admission, Asks};
use paddock_run::runner::Over;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Once};
use std::time::Duration;

/// The whole capture's bound of the stack samples the push gate writes before it ends a hung step (`pre_push::stacks`): the kill is
/// never held longer than this by the looks. It is here because [`CAP_GRACE`] is counted from it.
pub const STACK_CAPTURE_LIMIT: Duration = Duration::from_secs(60);

/// What one row may run on its own, counted from the moment its command starts (no total is shared by the rows of a push): the backstop, GitLab's default job timeout. Measured cause
/// (docs/research/2026-11-19-gate-hang-detection.md section 0, the activity log 2026-11-14 to 19): the slowest healthy row known is
/// a cold app doctest build, 1122 s (docs/benchmarks.md, "Doctest row of the push gate"); 60 min is over three times it; no healthy
/// row ran longer. Before the stall judgement (WP-2) it is the only thing that ends a hung row. Queue time is not in it (a test reads
/// this constant: with no cap, the over-cap test is red).
pub const ROW_CAP: Duration = Duration::from_secs(60 * 60);

/// How long after [`ROW_CAP`] the limit that `run` itself keeps for the step still waits: the cap is enforced by
/// the executor's monitor, which logs the stacks before it ends the tree, so this is only the backstop if the monitor is gone.
///
/// At least the stack capture's own bound plus 15 s ([`STACK_CAPTURE_LIMIT`]): the monitor ends the tree after the capture, and this
/// limit must not end it first, mid-capture (review d).
pub const CAP_GRACE: Duration = Duration::from_secs(STACK_CAPTURE_LIMIT.as_secs() + 15);

/// How long a step waits for the build folder of another run of this checkout once that run is past its own row cap (`PADDOCK_QUEUE_STALL`
/// seconds overrides). While the holder is inside its cap the wait goes on; it is never run time (ADR 0102).
pub const QUEUE_STALL: Duration = Duration::from_secs(30 * 60);

/// `PADDOCK_QUEUE_STALL` (seconds, at least 1) or [`QUEUE_STALL`].
pub fn queue_stall(env: &HashMap<String, String>) -> Duration {
    env.get(PADDOCK_QUEUE_STALL.name)
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|s| *s >= 1)
        .map_or(QUEUE_STALL, Duration::from_secs)
}

/// What to say of a step whose worktree git did not name: nothing where there is no repository, for it has no folder of ours there.
fn no_worktree(cwd: &Path, why: &dyn std::fmt::Display) -> Option<String> {
    let at = crate::git::repository_above(cwd)?;
    Some(format!(
        "::warning::run: the step runs without the folders of its worktree: which one {} is in is not known: {why}",
        at.display()
    ))
}

/// The worktree `cwd` stands in; `None` outside a repository, or, with a warning, when git does not say it.
pub fn top(cwd: &Path) -> Option<PathBuf> {
    let top = crate::worktree::git::git_at(cwd).text(&["rev-parse", "--show-toplevel"]);
    match top {
        Ok(top) => Some(PathBuf::from(top.trim())),
        Err(why) => {
            if let Some(line) = no_worktree(cwd, &why) {
                eprintln!("{line}");
            }
            None
        }
    }
}

/// The folder that a step runs in. When it is not known, no worktree has a say in where `run` keeps its files, and a warning says so.
pub fn cwd() -> PathBuf {
    let not_known = "the current folder is not known, so `run` keeps its files where a step outside every worktree does";
    crate::log_text::or_warn(std::env::current_dir(), not_known).unwrap_or_default()
}

/// What `run` is told by this tool: its folders under the dev-targets folder, the state of the versions before it, and the variables a step
/// gets: `TMPDIR` (the worktree's folder on the dev volume) and the dev-targets folder itself, unless the caller set it. `cwd`: the folder the
/// step runs in.
pub fn around(cwd: &Path, env: &HashMap<String, String>) -> Around {
    around_at(cwd, top(cwd), env)
}

/// [`around`] for a caller that has asked for the worktree already: `top` is what [`top`] answered, so its warning comes once.
pub fn around_at(cwd: &Path, top: Option<PathBuf>, env: &HashMap<String, String>) -> Around {
    let get = |k: &str| env.get(k).cloned();
    let dev_targets = crate::places::dev_targets(
        crate::kept_names::For::Reading("handed to `run`, whose folders are the entries run-logs and run-state"),
        cwd,
        &get,
    );
    // conformance: dropped-error — `run` then keeps its state and its logs in the user's own folder, and prints where
    let dev_targets = dev_targets.ok();
    let mut set = Vec::new();
    if let Some(top) = &top {
        match crate::kept_folders::test_tmp(top, &get) {
            Ok(tmp) => set.extend(tmp.map(|t| ("TMPDIR".to_string(), t.into_os_string()))),
            Err(why) => eprintln!("::warning::run: the step keeps this shell's TMPDIR: {why}."),
        }
    }
    if let Some(d) = dev_targets.as_ref().filter(|_| !env.contains_key(crate::places::DEV_TARGETS_ENV)) {
        set.push((crate::places::DEV_TARGETS_ENV.to_string(), d.clone().into_os_string()));
    }
    // With settings that cannot be read a run has the usual limits and no id of its session; elsewhere than here there are none.
    let own = top
        .filter(|t| !matches!(there(t.join(crate::run_settings::RUNS).metadata()), There::No))
        .and_then(|t| {
            crate::log_text::or_warn(
                crate::run_settings::Settings::read(&t),
                "run: the usual limits hold, and the judge only reports",
            )
        });
    Around {
        judge: own.as_ref().map(limits),
        session_var: own.and_then(|s| s.session),
        set,
        ..folders(dev_targets.as_deref())
    }
}

/// The folders of `run` alone, below the dev-targets folder, for a caller that starts no step.
pub fn folders(dev_targets: Option<&Path>) -> Around {
    let below = |name: &str| dev_targets.map(|d| d.join(name));
    Around {
        called: "./dev run".into(),
        state: below("run"),
        runs: below("runs"),
        earlier: below("throttle").into_iter().collect(),
        judge: None,
        session_var: None,
        set: Vec::new(),
        turn: Arc::default(),
    }
}

/// When a step counts as stuck, as the repository's settings say it.
pub fn limits(settings: &crate::run_settings::Settings) -> paddock_run::launch::Limits {
    paddock_run::launch::Limits {
        silence: settings.step_silence,
        spin: settings.spin_cpu,
        ends: matches!(settings.judge, crate::run_settings::JudgeMode::End(_)),
    }
}

/// Runs `job` as a step of `run`, with the settings of `env`; `stop` ends it like a SIGTERM would. The only place of this tool that starts
/// one (Clippy refuses `paddock_run::program::job` elsewhere). The first call of a process also starts the disk clean and the look at the machine that are due
/// (neither is waited for, neither fails the step; both are skipped in CI and under tests), and names the variables of earlier versions that are set
/// and have no effect any more.
pub fn run(root: &Path, env: &HashMap<String, String>, around: &Around, job: Job<'_>, stop: &AtomicBool) -> Over {
    static OLD_NAMES: Once = Once::new();
    OLD_NAMES.call_once(|| {
        if let Some(old) = paddock_run::config::former_names(env.keys().cloned()) {
            eprintln!("::warning::run: {old}");
        }
    });
    let _ = crate::disk::self_clean::on_heavy_step(root, env);
    let _ = crate::env_health::on_heavy_step(root, env);
    let stopped = || stop.load(Ordering::SeqCst).then_some(paddock_run::exit::TERM);
    #[expect(clippy::disallowed_methods, reason = "the one place that starts a long step")]
    paddock_run::program::job(job, around, &settings(env, around), &stopped)
}

/// `command`, once there is room for it: for one that compiles and that this tool starts itself, because it reads the answer. It waits as a step
/// of `run` does, and not at all where a caller has waited or where it compiles nothing.
pub fn after_room(command: Command) -> Command {
    let get = crate::process_env::var;
    let text = |w: &std::ffi::OsStr| w.to_string_lossy().into_owned();
    let words: Vec<String> = std::iter::once(command.get_program()).chain(command.get_args()).map(text).collect();
    if room::passed(&get) || !room::waits_for_room(None, &words) {
        return command;
    }
    let (cfg, wrong) = boot::config(&around(&cwd(), &crate::process_env::vars().collect()));
    let id = boot::run_id(&get, &SystemClock, std::process::id());
    let session = boot::session(cfg, &wrong, &id, "run");
    let asks = Asks {
        name: &words[0],
        words: &words,
        ..Asks::default()
    };
    // A stop ends this process as it is: nothing has been started yet.
    let admission = Admission::of(Some(&session), &asks, &|| false);
    if let Some(said) = admission.text() {
        eprintln!("run: {said}");
    }
    let mut out = match admission.words() {
        Some(words) => with_words(&command, words),
        None => command,
    };
    admission.hand_on(&mut out);
    out
}

/// The same command with other words: its folder and what it changes of the environment stay.
fn with_words(command: &Command, words: &[String]) -> Command {
    let mut out = paddock_proc::command(command.get_program());
    out.args(&words[1..]);
    if let Some(dir) = command.get_current_dir() {
        out.current_dir(dir);
    }
    for (name, value) in command.get_envs() {
        match value {
            Some(value) => out.env(name, value),
            None => out.env_remove(name),
        };
    }
    out
}

/// `env`, where `run` finds its settings.
#[cfg(not(test))]
fn settings(env: &HashMap<String, String>, _: &Around) -> HashMap<String, String> {
    env.clone()
}

/// The same for a test of this crate. It never waits for room on the machine it runs on, unless its `env` names the variable itself (empty: it
/// waits). And its home is a folder beside its own state, whatever its `env` says: `run` keeps settings in the home folder, and without one in
/// the `env` it asks the user database, so it would find those of the person whose computer this is.
#[cfg(test)]
fn settings(env: &HashMap<String, String>, around: &Around) -> HashMap<String, String> {
    let mut env = env.clone();
    env.entry(paddock_run::room::PASSED_VAR.into()).or_insert_with(|| "1".into());
    // One that names no folder would write into the person's own.
    let state = around.state.as_ref().expect("a test names the state folder of its steps");
    env.extend(paddock_testkit::home_env(&state.join("home")));
    env
}

/// The settings of `run` in a test: everything it keeps stands below `dir`.
#[cfg(all(test, unix))]
pub(crate) fn around_in(dir: &Path) -> Around {
    Around {
        state: Some(dir.join("run-state")),
        runs: Some(dir.join("run-logs")),
        ..Around::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No test of this crate hangs on how busy its machine is; one that is about the wait asks for it.
    #[test]
    fn a_test_waits_for_room_only_when_it_asks() {
        let passed = paddock_run::room::PASSED_VAR;
        let own = around_of(Path::new("state"));
        assert_eq!(settings(&HashMap::new(), &own).get(passed).map(String::as_str), Some("1"));
        let asks = HashMap::from([(passed.to_string(), String::new())]);
        assert_eq!(settings(&asks, &own).get(passed).map(String::as_str), Some(""));
    }

    fn around_of(state: &Path) -> Around {
        Around {
            state: Some(state.to_path_buf()),
            ..Around::default()
        }
    }

    /// Neither without a home in its environment nor with the person's own.
    #[test]
    fn a_step_of_a_test_never_finds_the_settings_of_a_person() {
        let state = Path::new("state");
        for env in [HashMap::new(), crate::process_env::vars().collect()] {
            let given = settings(&env, &around_of(state));
            for name in ["HOME", "USERPROFILE", "APPDATA", "XDG_CONFIG_HOME"] {
                assert!(Path::new(&given[name]).starts_with(state), "{name}: {}", given[name]);
            }
        }
    }

    #[test]
    fn a_step_in_a_repository_that_git_cannot_read_is_said_and_one_outside_is_not() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(no_worktree(d.path(), &"why"), None);
        std::fs::write(d.path().join(".git"), "no git file").unwrap();
        assert!(top(d.path()).is_none() && no_worktree(d.path(), &"why").is_some_and(|l| l.ends_with("is not known: why")));
    }

    /// The variable of the session, and when a step counts as stuck, come from the repository's own settings.
    #[test]
    fn run_is_told_which_variable_names_the_session_and_the_judges_limits() {
        let named = |dir: &Path| around(dir, &HashMap::new()).session_var;
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let text = std::fs::read_to_string(here.join("../..").join(crate::run_settings::RUNS)).unwrap();
        let own = crate::run_settings::Settings::parse(&text).unwrap();
        assert_eq!(around(here, &HashMap::new()).judge, Some(limits(&own)));
        let want = own.session;
        assert!(want.is_some() && named(here) == want);
        assert_eq!(named(tempfile::tempdir().unwrap().path()), None);
    }

    /// Everything `run` keeps stands in the dev-targets folder, and a step is told of it; the caller's own value is not set again.
    #[test]
    fn run_is_told_the_folders_of_this_repository() {
        let dt = tempfile::tempdir().unwrap();
        let named = HashMap::from([(crate::places::DEV_TARGETS_ENV.to_string(), dt.path().display().to_string())]);
        let a = around(dt.path(), &named);
        assert_eq!((a.state, a.runs), (Some(dt.path().join("run")), Some(dt.path().join("runs"))));
        assert_eq!(a.earlier, [dt.path().join("throttle")]);
        assert!(a.set.iter().all(|(k, _)| k != crate::places::DEV_TARGETS_ENV), "{:?}", a.set);
        // Outside a repository, with nothing set: `run` uses the machine's own folders.
        let none = around(dt.path(), &HashMap::new());
        assert_eq!((none.state, none.earlier.len(), none.set.len()), (None, 0, 0));
    }
}

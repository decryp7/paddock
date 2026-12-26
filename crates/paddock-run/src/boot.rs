//! Starting a run from the real environment: the one place the program wiring lives, so a command of `run` and the front of a
//! tool ([`crate::front`]) start the same way (ER-22). Real clock, process table, load and the environment.

use crate::clock::{Clock, SystemClock};
use crate::config::Config;
use crate::log::Logger;
use crate::machine::SysLoad;
use crate::mask::Secrets;
use crate::places::{self, Host};
use crate::program::Around;
use crate::programs::About;
use crate::session::Session;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// One variable of the environment; an empty one is not set.
pub fn env_get(k: &str) -> Option<String> {
    paddock_env::var(k).filter(|v| !v.is_empty())
}

/// The folder this process stands in; the empty path, with a warning, when the system does not say (it was removed meanwhile).
pub(crate) fn here() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|why| {
        log::warn!("The folder this runs in is not known: {why}");
        PathBuf::new()
    })
}

/// The settings of this run from the environment and the machine's settings file, with what the program around it knows, and what is wrong
/// with them.
pub fn config(around: &Around) -> (Config, Vec<String>) {
    config_of(around, &env_get, Secrets::of(paddock_env::vars()))
}

/// [`config`] of the environment `get`, whose secrets are `secrets`. All that a run knows of its environment is read here, once.
pub fn config_of(
    around: &Around,
    get: &dyn Fn(&str) -> Option<String>,
    secrets: Secrets,
) -> (Config, Vec<String>) {
    let host = Host::real(around);
    let (mut cfg, mut warnings) = Config::from_env(get, &host);
    let file = settings(get, &host).unwrap_or_else(|why| {
        warnings.push(why);
        None
    });
    let (wait, wrong) = crate::room::Limits::of(get, file.as_deref());
    warnings.extend(wrong);
    cfg.wait = wait;
    cfg.record = records_here(get, file.as_deref());
    cfg.ci = crate::runner::ci(get);
    cfg.parent = crate::launch::parent(get);
    cfg.about = About::of(get, around.session_var.as_deref(), &secrets);
    cfg.secrets = secrets;
    cfg.set.clone_from(&around.set);
    cfg.judge = around.judge.unwrap_or_default();
    (cfg, warnings)
}

/// The text of the machine's settings file; `None`: there is none.
fn settings(
    get: &dyn Fn(&str) -> Option<String>,
    host: &Host<'_>,
) -> Result<Option<String>, String> {
    let Some(file) = places::config_file(get, host) else {
        return Ok(None);
    };
    (host.read_file)(&file).map_err(|e| {
        format!(
            "{}: {e}. None of its settings hold: the folders are the default ones, and no command is recorded",
            file.display()
        )
    })
}

/// Whether this machine records commands: all that the front of a tool reads before the tool starts.
///
/// # Errors
///
/// When its settings cannot be read, so that nobody knows.
pub fn records(get: &dyn Fn(&str) -> Option<String>) -> Result<bool, String> {
    // Without the file, where it changes nothing.
    if let Some(known) = said_by(get) {
        return Ok(known);
    }
    let file = settings(get, &Host::real(&Around::default()))?;
    Ok(records_here(get, file.as_deref()))
}

/// Whether a command's programs are recorded beside its run log: only where this machine's own settings say so ([`places::record_from_config`]),
/// and for one call where [`crate::programs::RECORD_VAR`] is `1`, or not where it is `0`. In CI the launcher of the step records them, without
/// the command line and without the names of other programs.
fn records_here(get: &dyn Fn(&str) -> Option<String>, file: Option<&str>) -> bool {
    said_by(get).unwrap_or_else(|| file.is_some_and(places::record_from_config))
}

/// The answer of the environment alone; `None` leaves it to the settings.
fn said_by(get: &dyn Fn(&str) -> Option<String>) -> Option<bool> {
    if get("CI").is_some() {
        return Some(false);
    }
    let said = get(crate::programs::RECORD_VAR).filter(|v| !v.is_empty())?;
    Some(said == "1")
}

/// A correlation id for this run: the caller's `DEVKIT_RUN_ID` when one was handed in, else a fresh one, which no other run of this process
/// has.
pub fn run_id(get: &dyn Fn(&str) -> Option<String>, clock: &dyn Clock, pid: u32) -> String {
    static LAST: AtomicU64 = AtomicU64::new(0);
    get(crate::programs::RUN_ID_VAR).unwrap_or_else(|| {
        let now = clock.now_micros();
        let next = |last: u64| now.max(last + 1);
        let last = LAST.try_update(Ordering::SeqCst, Ordering::SeqCst, |l| Some(next(l)));
        // conformance: dropped-error — the closure always has a next number, so there is no error
        format!("{:x}-{pid:x}", next(last.unwrap_or_default()))
    })
}

/// A line of `who`; an annotation of a CI system stands at the beginning of its line.
pub fn lines_of(who: &str, line: &str) -> String {
    if line.starts_with("::") {
        line.into()
    } else {
        format!("{who}: {line}")
    }
}

/// Writes a line to this program's errors. Whoever read them can be gone (a closed pipe): then nobody is left to tell, so the error is
/// dropped. `eprintln!` would end this program there, in the middle of a step it has to see to.
pub(crate) fn to_errors(line: &str) {
    use std::io::Write;
    #[expect(
        clippy::let_underscore_must_use,
        reason = "this is the last place to tell somebody; when it is closed, nobody listens any more"
    )]
    let _ = writeln!(std::io::stderr().lock(), "{line}");
}

/// A run over the real ports: its troubleshooting log under the state folder, `warnings` said and logged, and its lines on stderr
/// prefixed `who`.
pub fn session(cfg: Config, warnings: &[String], run_id: &str, who: &'static str) -> Session {
    session_with(
        cfg,
        warnings,
        run_id,
        Arc::new(move |m: &str| to_errors(&lines_of(who, m))),
    )
}

/// [`session`] with the human-readable lines handed to `say` (a run that stays quiet unless something is worth saying).
pub fn session_with(
    cfg: Config,
    warnings: &[String],
    run_id: &str,
    say: Arc<dyn Fn(&str) + Send + Sync>,
) -> Session {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let pid = std::process::id();
    let log = Logger::new(
        run_id.to_string(),
        pid,
        Arc::clone(&clock),
        Some(cfg.log_path(&crate::timefmt::day_text(clock.now_secs()))),
        cfg.verbose,
    );
    let log = Arc::new(log.waiting(cfg.disk_wait));
    crate::warnings::belong_to(&log, &cfg.secrets, &say);
    for w in warnings {
        say(w);
        log.warn("run.config", cfg.secrets.own(w), &[]);
    }
    Session::new(cfg, clock, Arc::new(SysLoad::default()), log, say)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Off by default (decision 1677 of 2026-12-23): the machine's own settings turn it on, one call can say otherwise, and CI never keeps one.
    #[test]
    fn a_command_is_recorded_only_where_the_machine_says_so_and_never_in_ci() {
        let on = |settings: &'static str, vars: &[(&str, &str)]| {
            let get = |k: &str| {
                let of = |v: &&(&str, &str)| v.0 == k;
                vars.iter().find(of).map(|v| v.1.to_string())
            };
            records_here(&get, Some(settings))
        };
        let yes = "dir = '/x'\nrecord = true # mine\n";
        assert!(on(yes, &[]) && on("", &[("DEVKIT_RECORD", "1")]));
        for no in [
            "",
            "record = false",
            "# record = true",
            "[other]\nrecord = true",
            "record",
        ] {
            assert!(!on(no, &[]), "{no:?}");
        }
        assert!(
            !on(yes, &[("DEVKIT_RECORD", "0")])
                && !on(yes, &[("CI", "true"), ("DEVKIT_RECORD", "1")])
        );
    }
}

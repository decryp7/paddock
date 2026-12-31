//! The agent's own log: one dated paddock-log file per process (`paddock-dyno-agent.<day>.log` in the agent's log folder, which the
//! Report-a-problem bundle reads beside the window's), with the panic hook and a crash marker the diagnostics section reads.
//! A process started by launchd has no stderr anyone reads; this file is what a person has. Names, codes and millisecond counts
//! only (the logging rules): no paths of the user's files, no content.

use crate::paths::{app_id, Dirs};
use dyno_core::names::AGENT_FOLDER;
use paddock_env::AppDirs;
use paddock_log::{CrashMarker, LogConfig, LogHandle, Logging};

/// The process name of the agent in log file names and crash markers.
pub const PROCESS: &str = "agent";

/// Installs the agent's log as the first thing `dyno-agent run` does. `None` when a log is installed already or the id is
/// refused: the agent then runs without a file log (and says so on standard error).
pub fn install(dirs: &Dirs) -> Option<LogHandle> {
    let _ = elapsed_ms();
    let config = LogConfig::new(&app_id(), PROCESS, env!("CARGO_PKG_VERSION"))
        .with_settings(chosen(dirs.places().config()))
        .with_log_dir(&dirs.logs())
        .with_crash_marker(&CrashMarker::path_for(dirs.root(), PROCESS));
    match Logging::new(config).install() {
        Ok(handle) => Some(handle),
        Err(e) => {
            eprintln!("dyno-agent: the log could not start ({e})");
            None
        }
    }
}

/// What the person chose about the log in the window's settings. The agent's folder `config` lies in the window's; one that a variable names
/// stands alone, and then the log is written as at first.
pub fn chosen(config: &std::path::Path) -> paddock_log::LogSettings {
    window_settings(config).map_or_else(Default::default, |file| paddock_diag::logging::stored(&file))
}

/// The file that the window's settings live in, `paddock_desktop::settings::open`.
fn window_settings(config: &std::path::Path) -> Option<std::path::PathBuf> {
    let window = config.parent().filter(|_| config.ends_with(AGENT_FOLDER));
    window.map(|window| window.join("settings.json"))
}

/// Takes over the level that the person has chosen by now, for an agent that waited for its turn. When the settings can't be read, the level
/// stays. The two limits of the files stay as they were when its log began.
pub fn take_level(log: &LogHandle, dirs: &Dirs) {
    let Some(file) = window_settings(dirs.places().config()) else {
        return;
    };
    let chosen = match paddock_diag::logging::read(&file) {
        Ok(chosen) => chosen.level,
        Err(why) => {
            log::warn!(Level:? = log.level(), Why = why.as_str(); "The log's level stays: the settings could not be read");
            return;
        }
    };
    let before = log.level();
    let say = || log::info!(Before:? = before, Level:? = chosen; "The log's level was changed while this agent waited");
    // Said while the more talkative of the two holds.
    match chosen.log_filter().cmp(&before.log_filter()) {
        std::cmp::Ordering::Equal => {}
        std::cmp::Ordering::Less => {
            say();
            log.set_level(chosen);
        }
        std::cmp::Ordering::Greater => {
            log.set_level(chosen);
            say();
        }
    }
}

/// Logs a refused data folder (ER-27): the kind of folder, the reason class and the next step, in the OS's own logs folder, because the
/// refused folder itself is never written to (not even a log) and a process started at login has no standard error anyone reads. No path
/// and no account id (the logging rules): the full text stays on standard error. The line is what the Report-a-problem bundle then shows.
/// Nothing is written when the app's folders are supplied ones (portable mode, `<ID>_HOME`), as in the app, or when the logs folder is
/// inside the refused folder's tree or the other way round (a variable that names the default folder or its parent): the text
/// then stays on standard error ([`log_refusal_in`] is the part that writes).
pub fn log_refusal(dirs: &Dirs) {
    match AppDirs::for_app(&app_id()) {
        Ok(app_dirs) if app_dirs.source() == paddock_env::Source::Os => {
            log_refusal_in(dirs, app_dirs.below(AGENT_FOLDER).logs(), crate::paths::refusal_class(dirs));
        }
        Ok(_) => {}
        Err(e) => eprintln!("dyno-agent: the refusal could not be logged, no logs folder is known ({e})"),
    }
}

/// Whether one folder is the other or inside it (a log written there would be written in, or beside, the refused tree).
fn overlaps(a: &std::path::Path, b: &std::path::Path) -> bool {
    let real = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let (a, b) = (real(a), real(b));
    a.starts_with(&b) || b.starts_with(&a)
}

/// [`log_refusal`] into `log_dir` for the refused `dirs`: installs the agent's log there (no crash marker), writes the one error line
/// and closes the log. Returns whether it wrote: nothing is written when `log_dir` and the refused folder overlap.
fn log_refusal_in(dirs: &Dirs, log_dir: &std::path::Path, (kind, class): (&str, &str)) -> bool {
    if overlaps(log_dir, dirs.root()) {
        eprintln!("dyno-agent: the refusal is not logged: the logs folder is in or around the refused folder");
        return false;
    }
    // The full text, with the folder, is on standard error and in the app's dialog.
    let next = format!(
        "set {} to a folder only your account can write, or remove the other accounts' entries on it",
        dyno_core::names::DATA_VARIABLE
    );
    let config = LogConfig::new(&app_id(), PROCESS, env!("CARGO_PKG_VERSION")).with_log_dir(log_dir);
    match Logging::new(config).install() {
        Ok(_handle) => {
            log::error!(
                ErrorCode = "DataFolderRefused", Kind = kind, Reason = class, NextStep = next.as_str();
                "Agent did not start: its data folder is refused"
            );
            true
        }
        Err(e) => {
            eprintln!("dyno-agent: the refusal could not be logged ({e})");
            false
        }
    }
}

static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Milliseconds since the agent process started its work (the first call, made by `dyno-agent run` first thing): the `ElapsedMs`
/// of every start line, so the gaps of a slow start read straight off the log.
pub fn elapsed_ms() -> u64 {
    u64::try_from(STARTED.get_or_init(std::time::Instant::now).elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// The OS version for the start lines ("unknown" when the OS does not say).
pub fn os_version() -> String {
    sysinfo::System::long_os_version().unwrap_or_else(|_| "unknown".into())
}

/// The CPU architecture for the start lines.
pub fn arch() -> &'static str {
    std::env::consts::ARCH
}

/// The parent process id (1 under launchd or the service manager), for the start line.
pub fn parent_pid() -> u32 {
    #[cfg(unix)]
    {
        std::os::unix::process::parent_id()
    }
    #[cfg(not(unix))]
    {
        0
    }
}

/// What the parent process is, for the start lines: the service manager when the parent is pid 1 (launchd under SMAppService,
/// init or systemd elsewhere), else the app or a shell that started the agent.
pub fn parent_name() -> &'static str {
    match parent_pid() {
        1 if cfg!(target_os = "macos") => "launchd",
        1 => "init",
        0 => "unknown",
        _ => "another program",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole way that `dyno-agent run` takes: the settings beside the agent's folder decide how the log that it starts is written.
    #[test]
    fn the_log_starts_as_the_person_chose_it() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let settings = serde_json::json!({"version": 1, "sections": {paddock_diag::logging::LOGGING: {"level": "debug"}}});
        std::fs::write(tmp.path().join("settings.json"), settings.to_string()).unwrap();
        let log = install(&Dirs::at(tmp.path().join(AGENT_FOLDER))).expect("a log");
        assert_eq!(log.level(), paddock_log::LogLevel::Debug);
    }

    /// Not known is not "Normal": a damaged file changes nothing and is said. A quieter level is said too.
    #[test]
    fn an_agent_whose_turn_comes_keeps_the_level_when_the_settings_are_damaged() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let file = tmp.path().join("settings.json");
        let choose = |level: &str| {
            let settings = serde_json::json!({"version": 1, "sections": {paddock_diag::logging::LOGGING: {"level": level}}});
            std::fs::write(&file, settings.to_string()).unwrap();
        };
        let dirs = Dirs::at(tmp.path().join(AGENT_FOLDER));
        choose("debug");
        let log = install(&dirs).expect("a log");
        std::fs::write(&file, "{").unwrap();
        take_level(&log, &dirs);
        assert_eq!(log.level(), paddock_log::LogLevel::Debug);
        choose("error");
        take_level(&log, &dirs);
        assert_eq!(log.level(), paddock_log::LogLevel::Error);
        let said = std::fs::read_to_string(log.active_file().expect("a file")).unwrap();
        assert!(said.contains("The log's level stays: the settings could not be read"), "{said}");
        assert!(said.contains("The log's level was changed while this agent waited"), "{said}");
    }

    #[test]
    fn a_logs_folder_in_or_around_the_refused_folder_is_never_written() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let data = tmp.path().join("Dyno");
        let logs = data.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        // The variable names the default folder (the logs are inside it) or its parent (it holds the logs folder).
        for root in [data.as_path(), tmp.path()] {
            assert!(
                !log_refusal_in(&Dirs::at(root), &logs, ("a folder the user named", "x")),
                "{root:?}"
            );
            assert!(std::fs::read_dir(&logs).unwrap().next().is_none(), "nothing written for {root:?}");
        }
        let other = tmp.path().join("elsewhere");
        std::fs::create_dir(&other).unwrap();
        assert!(log_refusal_in(
            &Dirs::at(&other),
            &logs,
            ("a folder the user named", "its access list gives other users access")
        ));
        let log = std::fs::read_dir(&logs).unwrap().flatten().next().expect("a log was written");
        let text = std::fs::read_to_string(log.path()).unwrap();
        assert!(
            text.contains("DataFolderRefused") && text.contains("its access list gives other users access"),
            "{text}"
        );
        assert!(
            !text.contains("elsewhere") && !text.contains("S-1-"),
            "no path and no account id: {text}"
        );
    }
}

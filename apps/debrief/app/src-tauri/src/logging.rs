//! Debrief's own log is the shared one ([`paddock_log`]): one CLEF file a day, which Debrief itself opens. The window's start installs it
//! ([`paddock_desktop::app::start_log`]) and hands it on with [`uses`]; here stands what the rest of Debrief asks it.
//!
//! How much is written, how large a day may get and how many days stay is the section "Logging" of the settings. What may be written at
//! all is the callers' business: see [`crate::activity::privacy`].

use crate::activity::Breadcrumb;
use paddock_log::LogHandle;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The log of this process. There is one, because `log` and `tracing` take only one.
static LOG: OnceLock<LogHandle> = OnceLock::new();

/// From here on this is the log that is asked. The first one stays.
pub fn uses(log: LogHandle) {
    LOG.get_or_init(|| log);
}

/// The latest activity entries of `window` (every window's when it has none), oldest first. Nothing without a log.
pub fn breadcrumbs(window: Option<&str>, n: usize) -> Vec<Breadcrumb> {
    LOG.get().map(|log| log.breadcrumbs(window, n)).unwrap_or_default()
}

/// The id of this run on every line of its log. `None`: this process writes none (the report of the command line).
pub fn session_id() -> Option<&'static str> {
    LOG.get().map(LogHandle::session_id)
}

/// The daily file Debrief writes to today in `dir`.
pub fn active_log_file(dir: &Path) -> PathBuf {
    paddock_log::today_file(dir, crate::diagnostics::LOG_NAME)
}

#[cfg(test)]
pub(crate) use test_support::{captured, install_test_logger, test_capture, test_lock, Captured};

#[cfg(test)]
mod test_support {
    use super::*;
    use paddock_log::{LineSink, LogConfig, LogLevel, LogSettings, Logging};
    use serde_json::Value;
    use std::collections::BTreeMap;
    use std::sync::{Mutex, MutexGuard};

    /// One line as the log wrote it.
    #[derive(Debug, Clone)]
    pub struct Captured {
        pub level: log::Level,
        /// The `SourceContext`.
        pub target: String,
        pub message: String,
        /// Every property, as text.
        pub props: BTreeMap<String, String>,
    }

    static LINES: Mutex<Vec<Captured>> = Mutex::new(Vec::new());

    struct Capture;

    impl LineSink for Capture {
        fn write_line(&self, level: log::Level, line: &str) {
            let event: serde_json::Map<String, Value> = serde_json::from_str(line).expect("the log writes JSON");
            let props: BTreeMap<String, String> = event
                .into_iter()
                .map(|(k, v)| (k, v.as_str().map_or_else(|| v.to_string(), str::to_string)))
                .collect();
            let of = |key: &str| props.get(key).cloned().unwrap_or_default();
            let (target, message) = (of("SourceContext"), of("@m"));
            crate::sync::lock(&LINES).push(Captured {
                level,
                target,
                message,
                props,
            });
        }
    }

    /// Serialises tests that touch process-wide logging state.
    pub fn test_lock() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        crate::sync::lock(&LOCK)
    }

    /// Makes the real log the log of this test process, once, without a file. It writes to standard output too, which nextest keeps for a
    /// failed or hung test (ER-27: a hang in a test must leave the wait it was in).
    pub fn install_test_logger() {
        LOG.get_or_init(|| {
            let app = paddock_env::AppId::new("debrief", "Debrief").expect("a plain name");
            let level = LogLevel::Debug;
            let config = LogConfig::new(&app, "app", env!("CARGO_PKG_VERSION"))
                .with_settings(LogSettings {
                    level,
                    ..LogSettings::default()
                })
                .with_panic_hook(false)
                .with_sink(Capture);
            Logging::new(config).install().expect("no other log in this process")
        });
    }

    /// Writes everything from here on, forgets what was captured, and holds the test lock.
    pub fn test_capture() -> MutexGuard<'static, ()> {
        let guard = test_lock();
        install_test_logger();
        LOG.get().expect("installed above").set_level(LogLevel::Trace);
        crate::sync::lock(&LINES).clear();
        guard
    }

    /// Everything written since [`test_capture`].
    pub fn captured() -> Vec<Captured> {
        crate::sync::lock(&LINES).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::SOURCE_CONTEXT;

    /// The parts of the shared log that Debrief relies on, through Debrief's own doors.
    #[test]
    fn an_error_carries_what_was_done_in_its_window_and_the_run() {
        let _g = test_capture();
        for op in ["file.open", "export.csv"] {
            log::info!(target: SOURCE_CONTEXT, SourceContext = SOURCE_CONTEXT, Operation = op, Trigger = "menu", Window = "w-crumbs"; "User {op} via menu");
        }
        log::error!(Window = "w-crumbs"; "Export failed: disk full (crumb test)");
        let all = captured();
        let error = all.iter().find(|c| c.message.contains("crumb test")).expect("the error is written");
        let carried: Vec<Breadcrumb> = serde_json::from_str(&error.props["Breadcrumbs"]).unwrap();
        let names = |crumbs: Vec<Breadcrumb>| crumbs.into_iter().map(|b| b.operation).collect::<Vec<_>>();
        assert_eq!(names(carried), ["file.open", "export.csv"]);
        assert_eq!(names(breadcrumbs(Some("w-crumbs"), 1)), ["export.csv"]);
        assert_eq!(Some(error.props["SessionId"].as_str()), session_id());
    }
}

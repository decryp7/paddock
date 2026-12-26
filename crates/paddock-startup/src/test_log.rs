//! What the tests of this crate read back from the log. The logger is one per process.

use std::sync::{Mutex, PoisonError};

/// A log record of this crate.
pub struct Line {
    pub level: log::Level,
    /// The value of `Window`, or nothing.
    pub window: String,
    pub message: String,
    pub thread: std::thread::ThreadId,
}

/// Every log record of this crate, of every test that runs in this process.
pub static LOGGED: Mutex<Vec<Line>> = Mutex::new(Vec::new());

struct Capture;

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        if !record.target().starts_with("paddock_startup") {
            return;
        }
        let window = record
            .key_values()
            .get("Window".into())
            .map(|v| v.to_string())
            .unwrap_or_default();
        let line = Line {
            level: record.level(),
            window,
            message: record.args().to_string(),
            thread: std::thread::current().id(),
        };
        LOGGED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(line);
    }
    fn flush(&self) {}
}

/// The messages the calling test's own thread logged: tests that share a process write into the same log.
pub fn mine() -> Vec<String> {
    let me = std::thread::current().id();
    let all = LOGGED.lock().unwrap_or_else(PoisonError::into_inner);
    let own = all.iter().filter(|line| line.thread == me);
    own.map(|line| line.message.clone()).collect()
}

/// Installs the capturing logger. Every test that reads `log_of` calls it (directly or through `app_with`): under nextest
/// each test is its own process, so a test cannot rely on another one having installed it first.
pub fn capture() {
    let _ = log::set_logger(&Capture);
    log::set_max_level(log::LevelFilter::Trace);
}

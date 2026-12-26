//! What the tests of this crate read back from the log. The logger is one per process.

use std::sync::{Mutex, PoisonError};

/// Every log record of this crate, as (level, window, message).
pub static LOGGED: Mutex<Vec<(log::Level, String, String)>> = Mutex::new(Vec::new());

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
        LOGGED.lock().unwrap_or_else(PoisonError::into_inner).push((
            record.level(),
            window,
            record.args().to_string(),
        ));
    }
    fn flush(&self) {}
}

/// Installs the capturing logger. Every test that reads `log_of` calls it (directly or through `app_with`): under nextest
/// each test is its own process, so a test cannot rely on another one having installed it first.
pub fn capture() {
    let _ = log::set_logger(&Capture);
    log::set_max_level(log::LevelFilter::Trace);
}

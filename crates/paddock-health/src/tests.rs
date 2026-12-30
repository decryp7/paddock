//! The log that this crate's tests read.

/// Every log record of this crate (target `paddock_health`), as (level, message); tests that look at logs install it.
static LOGGED: std::sync::Mutex<Vec<(log::Level, String)>> = std::sync::Mutex::new(Vec::new());

struct Capture;

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        if record.target() == "paddock_health" {
            let mut logged = LOGGED
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            logged.push((record.level(), record.args().to_string()));
        }
    }
    fn flush(&self) {}
}

/// Installs the capturing logger (once per process; tests run in parallel, so callers look for their own records).
pub(crate) fn capture_logs() {
    let _ = log::set_logger(&Capture);
    log::set_max_level(log::LevelFilter::Trace);
}

/// Whether a record at `level` containing `text` was logged.
pub(crate) fn logged(level: log::Level, text: &str) -> bool {
    let logged = LOGGED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    logged.iter().any(|(l, m)| *l == level && m.contains(text))
}

#[test]
fn the_logger_captures_this_crates_records_only() {
    capture_logs();
    log::info!(target: "paddock_health", "captured-record");
    log::info!(target: "elsewhere", "foreign-record");
    assert!(logged(log::Level::Info, "captured-record"));
    assert!(!logged(log::Level::Info, "foreign-record"));
    assert!(log::logger().enabled(&log::Metadata::builder().target("x").build()));
    log::logger().flush();
}

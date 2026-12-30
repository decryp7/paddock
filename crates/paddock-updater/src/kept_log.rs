//! What a test's own thread logged, for the tests that ask for a line.

use std::cell::RefCell;
use std::sync::Once;

struct Kept;

thread_local! {
    static LINES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

impl log::Log for Kept {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        let why = record.key_values().get("Why".into());
        let why = why.map(|why| format!(": {why}")).unwrap_or_default();
        LINES.with_borrow_mut(|l| l.push(format!("{}{why}", record.args())));
    }
    fn flush(&self) {}
}

/// Runs `what` and returns its answer with the lines that this thread logged meanwhile.
pub fn lines_of<R>(what: impl FnOnce() -> R) -> (R, Vec<String>) {
    static SET: Once = Once::new();
    SET.call_once(|| {
        log::set_logger(&Kept).unwrap();
        log::set_max_level(log::LevelFilter::Info);
    });
    LINES.take();
    let answer = what();
    (answer, LINES.take())
}

//! The one place for a failure that the caller can only say.

use std::fmt::Display;

/// Takes the result of a step whose failure changes nothing for the caller, and logs a failure as a warning: `warned("the old key stays",
/// store.delete(&name))`. `what` says what is so now, for a person who reads the log.
///
/// Where the failure changes the answer, it belongs into the answer. A clean-up has its own functions (`paddock_proc::cleanup`), and a
/// message whose reader may be gone is `nobody_waits`.
pub fn warned<E: Display>(what: &str, result: Result<(), E>) {
    if let Err(why) = result {
        log::warn!("{what}: {why}");
    }
}

#[cfg(test)]
mod tests {
    use super::warned;
    use std::sync::Mutex;

    struct Kept(Mutex<Vec<String>>);

    impl log::Log for Kept {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &log::Record<'_>) {
            let line = format!("{} {}", record.level(), record.args());
            self.0.lock().unwrap().push(line);
        }
        fn flush(&self) {}
    }

    static KEPT: Kept = Kept(Mutex::new(Vec::new()));

    #[test]
    fn a_failure_is_a_warning_with_its_cause_and_a_success_is_none() {
        log::set_logger(&KEPT).unwrap();
        log::set_max_level(log::LevelFilter::Warn);
        warned("The old key stays", Ok::<(), &str>(()));
        warned("The old key stays", Err("the store is locked"));
        let kept = KEPT.0.lock().unwrap();
        let kept: Vec<_> = kept.iter().filter(|l| l.contains("old key")).collect();
        assert_eq!(kept, ["WARN The old key stays: the store is locked"]);
    }
}

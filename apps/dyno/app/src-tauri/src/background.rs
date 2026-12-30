//! Work on threads of its own. A thread that can't start is never silent: the log says what now doesn't happen.

use crate::logging;
use std::time::Duration;

/// Runs `work` on a thread called `name`. `false` when the thread could not start; then the log says so and `work` was dropped.
pub fn run(name: &str, work: impl FnOnce() + Send + 'static) -> bool {
    match std::thread::Builder::new().name(name.into()).spawn(work) {
        Ok(_) => true,
        Err(e) => {
            logging::warn(&format!("the thread {name} could not start, so its work is not done: {e}"));
            false
        }
    }
}

/// Calls `beat` after each `pause`, for as long as the app runs.
pub fn every(name: &str, pause: Duration, mut beat: impl FnMut() + Send + 'static) -> bool {
    run(name, move || loop {
        std::thread::sleep(pause);
        beat();
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_beat_comes_again_and_again_on_a_thread_of_that_name() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut left = 3;
        assert!(every("a-beat", Duration::from_millis(1), move || {
            if left > 0 {
                left -= 1;
                tx.send(std::thread::current().name().map(str::to_string)).unwrap();
            }
        }));
        for _ in 0..3 {
            assert_eq!(paddock_testkit::wait::recv("a beat", &rx).as_deref(), Some("a-beat"));
        }
    }
}

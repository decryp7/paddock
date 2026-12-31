//! Work on threads of its own. A thread that can't start is never silent: the log says what now doesn't happen.

use crate::logging;
use std::time::Duration;

/// Runs `work` on a thread called `name`. `false` when the thread could not start; then the log says so and `work` was dropped.
pub fn run(name: &str, work: impl FnOnce() + Send + 'static) -> bool {
    #[cfg(test)]
    match in_test::START.get() {
        in_test::Start::AsAlways => {}
        in_test::Start::EndsFirst => {
            work();
            return true;
        }
        in_test::Start::Never => return false,
    }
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

/// A thread that is faster than whoever started it, and one that never starts, without waiting for either.
#[cfg(test)]
pub(crate) mod in_test {
    use std::cell::Cell;
    use std::panic::Location;
    use std::sync::Mutex;

    static UNDER_WAY: Mutex<Vec<&Location<'static>>> = Mutex::new(Vec::new());

    /// Work that a test waits for at its end, until this is dropped.
    pub(crate) struct UnderWay(&'static Location<'static>);

    impl UnderWay {
        #[track_caller]
        pub(crate) fn begins() -> Self {
            let from = Location::caller();
            UNDER_WAY.lock().unwrap().push(from);
            Self(from)
        }
    }

    impl Drop for UnderWay {
        fn drop(&mut self) {
            let mut all = UNDER_WAY.lock().unwrap();
            let own = all.iter().position(|from| *from == self.0);
            all.swap_remove(own.expect("it is there until it ends"));
        }
    }

    /// The places in the code that began what is under way.
    pub(crate) fn under_way() -> Vec<String> {
        UNDER_WAY.lock().unwrap().iter().map(ToString::to_string).collect()
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub(crate) enum Start {
        AsAlways,
        /// The work is over before [`super::run`] comes back.
        EndsFirst,
        Never,
    }

    thread_local! {
        pub(super) static START: Cell<Start> = const { Cell::new(Start::AsAlways) };
    }

    /// Does `f`, and what it starts goes like `start`.
    pub(crate) fn with<T>(start: Start, f: impl FnOnce() -> T) -> T {
        START.set(start);
        let out = f();
        START.set(Start::AsAlways);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_beat_comes_again_and_again_on_a_thread_of_that_name() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut left = 3;
        // clock: data — the pace of the beats; their number decides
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

//! Who may stop a registration, a repair or a wait for the service (ADR 0056, cancel ownership).
//!
//! Every operation owns its own [`OpCancel`]; nothing here is a process-wide flag. The one app-wide signal is Quit:
//! [`ServiceOps`], app state, cancels the operations that are running and refuses new ones.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The cancel of one operation. Clones share it; the shared service manager takes it as `&AtomicBool`
/// (`paddock_service` checks it between OS steps).
#[derive(Clone, Debug)]
pub struct OpCancel(Arc<AtomicBool>);

impl OpCancel {
    fn new() -> OpCancel {
        OpCancel(Arc::default())
    }

    /// For whoever only asks the service something. Quit doesn't know of it and doesn't wait, so nothing may be changed with it: that takes
    /// [`ServiceOps::begin`].
    pub fn only_to_look() -> OpCancel {
        OpCancel::new()
    }

    /// The flag the service manager checks.
    pub fn flag(&self) -> &AtomicBool {
        &self.0
    }

    /// Asks the operation to stop at its next step.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Whether a stop was asked for.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// One operation, from [`ServiceOps::begin`] until it is dropped, however it ends (a panic included). Quit cancels it and waits for that
/// end, so keep it for as long as something is changed.
#[derive(Debug)]
#[must_use = "the operation ends when it is dropped, and Quit no longer waits for it"]
pub struct Operation {
    cancel: OpCancel,
    _ends: Sender<()>,
}

impl Operation {
    /// The cancel to give to the work.
    pub fn cancel(&self) -> OpCancel {
        self.cancel.clone()
    }
}

/// An operation as Quit sees it.
struct Running {
    cancel: OpCancel,
    /// Closed when the [`Operation`] is dropped; nothing is ever sent.
    ended: Receiver<()>,
}

#[derive(Default)]
struct State {
    quitting: bool,
    running: Vec<Running>,
}

/// The running service operations and whether the app is quitting. Held as app state.
#[derive(Default)]
pub struct ServiceOps {
    /// Both under one lock, so that an operation is either refused or known to Quit.
    state: Mutex<State>,
    /// Whether the first-run registration was tried in this app (an attempt is not repeated in the same run).
    first_run: crate::login::FirstRunAttempt,
}

impl ServiceOps {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The one way to start work on the service: Quit cancels what this returns and waits until it is dropped. `None` once the app is
    /// quitting (nothing starts after Quit).
    pub fn begin(&self) -> Option<Operation> {
        let state = self.state();
        (!state.quitting).then(|| Self::begin_in(state))
    }

    /// As [`begin`](Self::begin), but after a Quit that has done its work: the service that it stopped comes back. The next Quit cancels it and
    /// waits for it as for any other. Call it before anything can quit again.
    pub fn begin_again(&self) -> Operation {
        Self::begin_in(self.state())
    }

    fn begin_in(mut state: std::sync::MutexGuard<'_, State>) -> Operation {
        state.running.retain(|one| one.ended.try_recv() == Err(TryRecvError::Empty));
        let (ends, ended) = std::sync::mpsc::channel();
        let cancel = OpCancel::new();
        state.running.push(Running {
            cancel: cancel.clone(),
            ended,
        });
        Operation { cancel, _ends: ends }
    }

    /// Runs `work` as one operation ([`begin`](Self::begin)). `None`, and `work` does not run, once the app is quitting.
    pub fn run<T>(&self, work: impl FnOnce(OpCancel) -> T) -> Option<T> {
        let operation = self.begin()?;
        let done = work(operation.cancel());
        eprintln!("PLANTED pause of 12 s before the end");
        std::thread::sleep(Duration::from_secs(12));
        Some(done)
    }

    /// How many operations a [`wait`](Self::wait) has not yet taken over (a test reads it to know that somebody has begun waiting: `wait`
    /// takes them all as its first step).
    #[cfg(test)]
    pub(crate) fn known(&self) -> usize {
        self.state().running.len()
    }

    /// Waits up to `bound` in all for the running operations to end (after [`quit`](Self::quit)); `true` when they all ended or none ran.
    pub fn wait(&self, bound: Duration) -> bool {
        let all = std::mem::take(&mut self.state().running);
        let deadline = Instant::now() + bound;
        all.into_iter().all(|one| {
            let left = deadline.saturating_duration_since(Instant::now());
            one.ended.recv_timeout(left) != Err(RecvTimeoutError::Timeout)
        })
    }

    /// This app's first-run attempt.
    pub fn first_run_attempt(&self) -> &crate::login::FirstRunAttempt {
        &self.first_run
    }

    /// Quit: refuses new operations and asks the running ones to stop at their next step.
    pub fn quit(&self) {
        let mut state = self.state();
        state.quitting = true;
        for one in &state.running {
            one.cancel.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_operation_has_its_own_cancel() {
        let ops = ServiceOps::default();
        let (first, second) = (ops.begin().unwrap(), ops.begin().unwrap());
        first.cancel().cancel();
        assert!(first.cancel().is_cancelled());
        assert!(!second.cancel().is_cancelled(), "a cancel belongs to one operation");
        assert!(!ops.begin().unwrap().cancel().is_cancelled(), "the next operation starts clean");
    }

    #[test]
    fn the_flag_is_the_operations_own() {
        let token = OpCancel::only_to_look();
        token.cancel();
        assert!(
            token.flag().load(Ordering::SeqCst),
            "the manager checks the flag the operation's cancel sets"
        );
        assert!(!OpCancel::only_to_look().flag().load(Ordering::SeqCst));
    }

    #[test]
    fn ended_operations_are_forgotten() {
        let ops = ServiceOps::default();
        let ended: Vec<_> = (0..3).map(|_| ops.begin().unwrap()).collect();
        drop(ended);
        let _live = ops.begin().unwrap();
        assert_eq!(ops.known(), 1, "a finished operation stays in the list");
    }

    #[test]
    fn quit_cancels_the_running_operations_and_refuses_new_ones() {
        let ops = ServiceOps::default();
        let running = ops.begin().unwrap();
        let ended = ops.begin().unwrap();
        drop(ended);
        ops.quit();
        assert!(running.cancel().is_cancelled());
        assert!(ops.begin().is_none(), "nothing starts after Quit");
        drop(running);
        assert!(ops.wait(Duration::ZERO));
        let again = ops.begin_again();
        assert!(!again.cancel().is_cancelled(), "what Quit has stopped may come back");
        ops.quit();
        assert!(
            again.cancel().is_cancelled() && !ops.wait(Duration::ZERO),
            "the next Quit knows of it"
        );
    }

    #[test]
    fn quit_waits_for_an_operation_and_none_starts_after_it() {
        let ops = std::sync::Arc::new(ServiceOps::default());
        let ended = std::sync::Arc::new(AtomicBool::new(false));
        let (began, wake) = std::sync::mpsc::channel::<()>();
        let (finish, wait) = std::sync::mpsc::channel::<()>();
        let (worker, flag) = (ops.clone(), ended.clone());
        let op = std::thread::spawn(move || {
            worker.run(move |cancel| {
                began.send(()).unwrap();
                wait.recv_timeout(paddock_testkit::HANG_GUARD).unwrap();
                flag.store(true, Ordering::SeqCst);
                cancel.is_cancelled()
            })
        });
        wake.recv_timeout(paddock_testkit::HANG_GUARD).unwrap();
        ops.quit();
        let joiner = ops.clone();
        let join = std::thread::spawn(move || joiner.wait(paddock_testkit::HANG_GUARD));
        finish.send(()).unwrap();
        assert!(join.join().unwrap(), "quit's join gave up on a running operation");
        assert!(ended.load(Ordering::SeqCst), "quit's join returned before the operation ended");
        assert_eq!(op.join().unwrap(), Some(true), "the running operation saw Quit's cancel");
        let mut ran = false;
        assert_eq!(
            ops.run(|_| ran = true),
            None,
            "nothing starts after Quit, so nothing registers again"
        );
        assert!(!ran);
    }

    #[test]
    fn quit_waits_for_every_operation_not_only_the_last() {
        let ops = ServiceOps::default();
        let (first, second) = (ops.begin().unwrap(), ops.begin().unwrap());
        drop((second, first));
        assert!(ops.wait(paddock_testkit::HANG_GUARD));
        let _running = ops.begin().unwrap();
        drop(ops.begin().unwrap());
        // clock: expires — the operation that is kept
        assert!(!ops.wait(Duration::from_millis(50)), "the first of two is still running");
    }

    /// The names of the process-wide items in `text`: any `static` item or `thread_local!` (a flag, an atomic, a `OnceLock`, a counter
    /// or a cell), whatever type it is wrapped in. `allowed` names the ones that are the process's by nature.
    fn process_wide_items(text: &str, allowed: &[&str]) -> Vec<(usize, String)> {
        let mut found = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("").trim();
            let code = code
                .strip_prefix("pub(crate) ")
                .or_else(|| code.strip_prefix("pub "))
                .unwrap_or(code);
            let code = code.strip_prefix("static mut ").or_else(|| code.strip_prefix("static "));
            if let Some(rest) = code {
                let name = rest.split([':', ' ']).next().unwrap_or("").to_string();
                if !allowed.contains(&name.as_str()) {
                    found.push((n + 1, name));
                }
            } else if line.trim_start().starts_with("thread_local!") {
                found.push((n + 1, "thread_local".to_string()));
            }
        }
        found
    }

    /// The probe has to see the shapes that made this bug: the earlier scan matched `static` and `AtomicBool` on one line only, so a
    /// flag in a wrapper type (`FirstRunAttempt`), a `OnceLock` or a split declaration passed.
    #[test]
    fn the_scan_for_process_wide_flags_sees_every_shape_of_one() {
        let seen = |text: &str| process_wide_items(text, &[]).len();
        assert_eq!(
            seen("pub static FIRST_RUN_ATTEMPT: FirstRunAttempt = FirstRunAttempt::new();"),
            1,
            "the wrapped flag"
        );
        assert_eq!(seen("static CANCEL: AtomicBool = AtomicBool::new(false);"), 1);
        assert_eq!(seen("static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();"), 1);
        assert_eq!(seen("pub(crate) static COUNT: AtomicUsize ="), 1, "a declaration split over lines");
        assert_eq!(seen("static mut N: u32 = 0;"), 1);
        assert_eq!(seen("thread_local! { static T: Cell<bool> = Cell::new(false); }"), 1);
        assert_eq!(
            seen("fn f(x: &'static str) -> &'static str { x } // static A: AtomicBool"),
            0,
            "'static and comments are not items"
        );
        assert_eq!(seen("const A: AtomicBool = AtomicBool::new(false);"), 0);
        assert_eq!(process_wide_items("static OK: u8 = 0;", &["OK"]), []);
    }

    /// ER-21: a process-wide cancel or quit flag made this class of bug (one test's or one operation's cancel
    /// reaching another); the sources that decide a service operation hold none.
    #[test]
    fn no_static_cancel_or_quit_flag_is_in_the_service_sources() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = vec![root.join("src/login.rs"), root.join("src/quit.rs")];
        let service = root.join("../../crates/dyno-agent/src/service");
        let mut dirs = vec![service];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    files.push(path);
                }
            }
        }
        // `FIRST_RUN_MARKER_PATH` is the one folder the first run's marker is in, not the cancel of an operation.
        let allowed = ["FIRST_RUN_MARKER_PATH"];
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            let tests_at = text.find("#[cfg(test)]").unwrap_or(text.len());
            let found = process_wide_items(&text[..tests_at], &allowed);
            assert!(
                found.is_empty(),
                "{}: {found:?} is process-wide state; give the operation its own `OpCancel` or put it in `ServiceOps` (ADR 0056)",
                file.display()
            );
        }
    }
}

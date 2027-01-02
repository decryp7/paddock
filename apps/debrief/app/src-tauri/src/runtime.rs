//! The one tokio runtime of the shell. Debrief makes it itself, at the first use, with tokio's own settings. It is
//! never ended: the process ends with it.
//!
//! Everything in the shell runs its background work through these functions: a second
//! runtime would double the threads. Tokio survives a fault in such work and tells whoever waits for it, so the log is told too
//! ([`paddock_jobs::caught`]).

use std::future::Future;
use std::panic::resume_unwind;
use std::sync::OnceLock;
use tokio::runtime::Runtime;

pub use tokio::task::JoinHandle;

fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| Runtime::new().expect("the system gives Debrief threads for its background work"))
}

fn caught<T>(work: impl FnOnce() -> T) -> std::thread::Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
}

/// Runs `task` in the background.
#[track_caller]
pub fn spawn<F>(task: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    runtime().spawn(async move {
        let mut task = std::pin::pin!(task);
        std::future::poll_fn(|cx| caught(|| task.as_mut().poll(cx)).unwrap_or_else(|fault| resume_unwind(fault))).await
    })
}

/// Runs `work` on the threads for work that blocks (files, long calculations).
#[track_caller]
pub fn spawn_blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> JoinHandle<T> {
    runtime().spawn_blocking(|| caught(work).unwrap_or_else(|fault| resume_unwind(fault)))
}

/// Runs `task` to its end on this thread. Never call it from a task: tokio panics there.
#[track_caller]
pub fn block_on<F: Future>(task: F) -> F::Output {
    runtime().block_on(task)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    /// What a command says when its work crashed comes from this text (`sync::blocking` puts it in brackets).
    #[test]
    fn a_crashed_job_says_what_it_panicked_with() {
        async fn text<T>(task: impl Future<Output = Result<T, impl std::fmt::Display>>) -> String {
            // The numbers are the tasks' ids.
            task.await
                .err()
                .expect("the job crashes")
                .to_string()
                .replace(|c: char| c.is_ascii_digit(), "")
        }
        fn crash() {
            panic!("boom (runtime test)")
        }
        let expected = "task  panicked with message \"boom (runtime test)\"";
        assert_eq!(block_on(text(spawn_blocking(crash))), expected);
        assert_eq!(block_on(text(spawn(async { crash() }))), expected);
    }

    /// The panic hook asks `is_caught` while the fault is on its way. A hook here would be every test's, so a value asks that is dropped
    /// on the way.
    #[test]
    fn a_fault_in_background_work_is_known_to_be_survived() {
        struct Asks(Arc<AtomicBool>);
        impl Drop for Asks {
            fn drop(&mut self) {
                self.0.store(paddock_jobs::is_caught(), Ordering::SeqCst);
            }
        }
        let crash = |heard: &Arc<AtomicBool>| {
            let _asks = Asks(heard.clone());
            panic!("planned (runtime test)");
        };
        let [blocking, task] = [(); 2].map(|()| Arc::new(AtomicBool::new(false)));
        let heard = blocking.clone();
        assert!(block_on(spawn_blocking(move || crash(&heard))).is_err());
        let heard = task.clone();
        assert!(block_on(spawn(async move {
            tokio::task::yield_now().await;
            crash(&heard)
        }))
        .is_err());
        assert_eq!([blocking, task].map(|heard| heard.load(Ordering::SeqCst)), [true, true]);
    }
}

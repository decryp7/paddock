//! The one tokio runtime of the shell. Debrief makes it itself, at the first use, with tokio's own settings. It is
//! never ended: the process ends with it.
//!
//! Everything in the shell runs its background work through these functions: a second
//! runtime would double the threads.

use std::future::Future;
use std::sync::OnceLock;
use tokio::runtime::Runtime;

pub use tokio::task::JoinHandle;

fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| Runtime::new().expect("the system gives Debrief threads for its background work"))
}

/// Runs `task` in the background.
#[track_caller]
pub fn spawn<F>(task: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    runtime().spawn(task)
}

/// Runs `work` on the threads for work that blocks (files, long calculations).
#[track_caller]
pub fn spawn_blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> JoinHandle<T> {
    runtime().spawn_blocking(work)
}

/// Runs `task` to its end on this thread. Never call it from a task: tokio panics there.
#[track_caller]
pub fn block_on<F: Future>(task: F) -> F::Output {
    runtime().block_on(task)
}

#[cfg(test)]
mod tests {
    use super::*;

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
}

//! The one tokio runtime of the shell. Debrief makes it itself, at the first use, with tokio's own settings (what Tauri does
//! when nobody hands it one), and hands it to Tauri before the app is built ([`hand_to_tauri`]). It is never ended: the
//! process ends with it.
//!
//! Everything in the shell runs its background work through these functions, never through `tauri::async_runtime`.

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

/// Gives Tauri this runtime, so that there is one. Call it before Tauri is used for anything: Tauri panics when it has made its own.
pub fn hand_to_tauri() {
    tauri::async_runtime::set(runtime().handle().clone());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// What a command says when its work crashed comes from this text (`sync::blocking` puts it in brackets).
    #[test]
    fn a_crashed_job_says_what_tauris_runtime_said() {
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
        assert_eq!(block_on(text(tauri::async_runtime::spawn_blocking(crash))), expected);
    }

    /// Does its work only in the process that the next test starts: Tauri takes a runtime once in a process.
    #[test]
    fn tauri_takes_this_runtime_in_a_lone_process() {
        if std::env::var_os("DEBRIEF_RUNTIME_PROBE").is_none() {
            return;
        }
        hand_to_tauri();
        let tauris = tauri::async_runtime::block_on(async { tokio::runtime::Handle::current().id() });
        assert_eq!(tauris, runtime().handle().id());
        println!("ONE RUNTIME");
    }

    #[test]
    fn tauri_works_on_the_runtime_it_was_handed() {
        let out = debrief_core::process::quiet_command(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "runtime::tests::tauri_takes_this_runtime_in_a_lone_process",
                "--nocapture",
            ])
            .env("DEBRIEF_RUNTIME_PROBE", "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && said.contains("ONE RUNTIME"),
            "{said}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn the_app_hands_it_over_before_tauri_is_built() {
        let lib = include_str!("lib.rs");
        let before = lib.split("let mut builder = tauri::Builder::default();").next().unwrap();
        assert_ne!(before.len(), lib.len(), "the app is built another way");
        assert!(
            before.trim_end().ends_with("runtime::hand_to_tauri();"),
            "the line before the builder"
        );
    }

    /// A second runtime would double the threads, and it would go with Tauri.
    #[test]
    fn only_this_module_uses_tauris_runtime() {
        fn read(dir: &Path, files: &mut Vec<(String, String)>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    read(&path, files);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    files.push((path.display().to_string(), std::fs::read_to_string(&path).unwrap()));
                }
            }
        }
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let own = source.join("runtime.rs").display().to_string();
        let mut files = Vec::new();
        read(&source, &mut files);
        let found: Vec<String> = files
            .iter()
            .filter(|(path, _)| *path != own)
            .flat_map(|(path, text)| {
                let used = |(_, line): &(usize, &str)| line.contains("async_runtime");
                text.lines().enumerate().filter(used).map(move |(i, _)| format!("{path}:{}", i + 1))
            })
            .collect();
        assert!(
            files.iter().any(|(path, _)| *path == own),
            "looked at {} files, not at this one",
            files.len()
        );
        assert!(
            found.is_empty(),
            "looked at {} files; use crate::runtime instead of tauri::async_runtime in {} lines:\n{}",
            files.len(),
            found.len(),
            found.join("\n")
        );
    }
}

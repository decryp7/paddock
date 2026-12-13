//! `dev ci dev-tool-store publish`: the runner-local store of `./dev`'s own binary on a Linux CI runner (user decision 109,
//! 2026-11-27; the Mac and Windows hosts keep the tool by its hash in the CI home already).
//!
//! The Actions cache service of the runners timed out in run 9180 (171 s per Rust job for restore, save and "Confirm the save"), and
//! a miss builds `./dev` from source (158 s). The store is a folder of the already-mounted `/sccache` volume,
//! `/sccache/paddock-dev-tools/<hash>/<files of the tool's cache entry>`, so no runner mount changes. It is kept by the one producer,
//! the plan job (ER-51):
//!
//!  - owner: an entry is written by this command only, and the lock names its holder (`.lock-owner`: pid, run, job, time);
//!  - lock: one writer at a time, a kernel file lock (`<store>/.lock`) that goes with the process, so a crashed writer leaves none;
//!  - atomic: an entry is built in a temp folder of the store and renamed into place, so a reader never sees half an entry; a
//!    reader copies the entry into its own `~/.paddock-dev/bin/<hash>` and runs that copy (ADR 0111: never the shared file), and
//!    `./dev self hash` still verifies it for its hash, so a damaged entry costs a rebuild, never a wrong binary;
//!  - size limit: an entry over [`MAX_ENTRY_BYTES`] is refused; the store keeps at most [`MAX_ENTRIES`] entries and [`MAX_BYTES`];
//!  - eviction: after a publish, the least recently used entries beyond those limits go (a reader marks the entry it used with
//!    `touch`), never the entry just written, and only folders named by a hash or this command's own temp names.
//!
//! The reader is `conformance/ci/dev-tool-cache.sh store-restore` (shell, because it runs before any `./dev` exists). Both read the
//! one layout above. Nothing here fails the job: a store that cannot be written is one `::warning::` and the Actions cache stays
//! the fallback.

use crate::safe_remove;
use clap::{Args, Subcommand};
use paddock_ci_config::settings::PADDOCK_DEV_TOOL_STORE;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

pub use paddock_tool_store::store::{DEFAULT_STORE, Limits, MAX_BYTES, MAX_ENTRIES, MAX_ENTRY_BYTES, Published, is_hash};

/// `dev ci dev-tool-store`.
#[derive(Args)]
pub struct StoreArgs {
    #[command(subcommand)]
    command: StoreCommand,
}

/// What the store command can do.
#[derive(Subcommand)]
enum StoreCommand {
    /// Keep the verified tool of this hash in the store (the plan job's step). Never fails the job.
    Publish(PublishArgs),
}

/// `publish`'s arguments.
#[derive(Args)]
struct PublishArgs {
    /// The tool's input hash (40 hex digits): the entry's name.
    #[arg(long)]
    hash: String,
    /// The tool's cache entry in this job's home (`<home>/bin/<hash>`): its files are what is kept.
    #[arg(long)]
    from: PathBuf,
    /// The store folder (default: `PADDOCK_DEV_TOOL_STORE`, else `/sccache/paddock-dev-tools`).
    #[arg(long)]
    store: Option<PathBuf>,
    /// Replace an entry that is there (a reader found it unusable).
    #[arg(long)]
    replace: bool,
    /// How long to wait for another writer's lock, in seconds.
    #[arg(long, default_value_t = 120)]
    lock_wait_secs: u64,
}

/// Removes `target` below `store` through the one deleting path of `tools/` (`safe_remove`, tests/it/safe_remove_lint.rs): strictly
/// under the store, no link on the way. True when it is gone. The store's removal port ([`paddock_tool_store::store::Remove`]).
fn rm(store: &Path, target: &Path) -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    safe_remove::remove_in_mount(store, target, home.as_deref()).is_ok()
}

/// Keeps the tool of `hash` from the folder `from` in `store` under the lock, deleting through `safe_remove`
/// ([`paddock_tool_store::store::publish`]).
pub fn publish(store: &Path, hash: &str, from: &Path, replace: bool, limits: Limits, owner: &str) -> Result<Published, String> {
    paddock_tool_store::store::publish(store, hash, from, replace, limits, owner, &rm)
}

/// `dev ci dev-tool-store`: a CI step's contract (plain lines, `::warning::` on a problem, exit 0 always for publish).
pub fn run(a: &StoreArgs, env: &dyn Fn(&str) -> Option<String>, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    match &a.command {
        StoreCommand::Publish(p) => {
            let store = p
                .store
                .clone()
                .or_else(|| env(PADDOCK_DEV_TOOL_STORE.name).filter(|s| !s.is_empty()).map(PathBuf::from))
                .unwrap_or_else(|| PathBuf::from(DEFAULT_STORE));
            let owner = format!(
                "pid {} run {} job {} unix {}\n",
                std::process::id(),
                env("GITHUB_RUN_ID").unwrap_or_default(),
                env("GITHUB_JOB").unwrap_or_default(),
                SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
            );
            let limits = Limits {
                lock_wait: Duration::from_secs(p.lock_wait_secs),
                ..Limits::default()
            };
            let t0 = Instant::now();
            match publish(&store, &p.hash, &p.from, p.replace, limits, &owner) {
                Ok(Published::Written(ev)) => {
                    let _ = writeln!(
                        out,
                        "dev-tool-store: kept {} in {} ({} ms); evicted {}",
                        p.hash,
                        store.display(),
                        t0.elapsed().as_millis(),
                        ev.len()
                    );
                }
                Ok(Published::Present) => {
                    let _ = writeln!(out, "dev-tool-store: {} is in {} already", p.hash, store.display());
                }
                Ok(Published::NoStore) => {
                    let _ = writeln!(
                        out,
                        "dev-tool-store: not kept: {} has no mounted volume above it (the Actions cache stays the only copy). Not measured.",
                        store.display()
                    );
                }
                Err(e) => {
                    let _ = writeln!(
                        err,
                        "::warning::dev-tool-store: the tool is not kept in {}: {e}. Next step: the Actions cache still serves it; check the /sccache volume (space, permissions).",
                        store.display()
                    );
                }
            }
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_never_fails_the_job_and_says_why_in_one_warning() {
        let t = tempfile::tempdir().unwrap();
        let a = StoreArgs {
            command: StoreCommand::Publish(PublishArgs {
                hash: "nothash".into(),
                from: t.path().to_path_buf(),
                store: Some(t.path().join("s")),
                replace: false,
                lock_wait_secs: 1,
            }),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(run(&a, &|_| None, &mut out, &mut err), 0);
        let err = String::from_utf8(err).unwrap();
        assert!(
            err.starts_with("::warning::dev-tool-store:") && err.contains("Next step:") && err.lines().count() == 1,
            "{err}"
        );
    }

    /// The moved store code deletes through `safe_remove` here (the port): an entry beyond the limit is evicted for real.
    #[test]
    fn publishing_beyond_the_limit_evicts_through_safe_remove() {
        let t = tempfile::tempdir().unwrap();
        let store = t.path().join("s");
        let from = t.path().join("entry");
        std::fs::create_dir(&from).unwrap();
        std::fs::write(from.join("paddock-dev-test"), b"tool").unwrap();
        let lim = Limits {
            entries: 1,
            lock_wait: Duration::from_millis(300),
            ..Limits::default()
        };
        let (h1, h2) = ("1".repeat(40), "2".repeat(40));
        assert_eq!(publish(&store, &h1, &from, false, lim, "o").unwrap(), Published::Written(vec![]));
        // The eviction order reads the modification time: make the first entry the older one.
        paddock_env::file_time::set_modified(&store.join(&h1), SystemTime::now() - Duration::from_secs(100)).unwrap();
        assert_eq!(
            publish(&store, &h2, &from, false, lim, "o").unwrap(),
            Published::Written(vec![h1.clone()])
        );
        assert!(!store.join(&h1).exists() && store.join(&h2).is_dir());
    }
}

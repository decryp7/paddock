//! The detached prune a heavy `./dev` step starts at the emergency level: its command, its start stamp and its own log.
//!
//! - **The command** runs `health check --scheduled` at nice 10 **from the folder the heavy step runs in** (`root`, a worktree), as
//!   `disk::self_clean::spawn_clean` does: the dev-targets folder itself is in no git repository, so a child started there cannot derive
//!   it or read the repo-local `paddock.*` settings, and would end having done nothing.
//! - **The stamp** is a row of the disk index (`last_health_prune_started`), written by the child before it prunes, so a prune that
//!   cannot reach its target is not started again by every `./dev` process for six hours (the disk clean's rule,
//!   `self_clean::RETRY_AFTER_SECS`). An unreadable stamp counts as a recent start (ER-33).
//! - **The log** is `<dev-targets>/health-prune-last.log`, this prune's own, overwritten by the next one: start, time, pid, duration and
//!   outcome (the clean's log is not shared).

use crate::disk::index::Index;
use crate::disk::self_clean::RETRY_AFTER_SECS;
use std::path::{Path, PathBuf};

/// The row of the disk index that holds the start of the last scheduled prune.
pub const STARTED_KEY: &str = "last_health_prune_started";
/// This prune's own log, in the dev-targets folder.
pub const LOG_FILE: &str = "health-prune-last.log";

/// The disk index of a dev-targets folder.
pub fn index_of(dev_targets: &Path) -> PathBuf {
    dev_targets.join(crate::disk::config::INDEX_FILE)
}

/// Whether a prune started at `started` (seconds since the epoch) is recent enough that none is started now.
pub fn recent(now: u64, started: Option<u64>) -> bool {
    started.is_some_and(|t| t <= now + crate::disk::self_clean::AHEAD_SECS && now.saturating_sub(t) < RETRY_AFTER_SECS)
}

/// The stamp of the last start: `Ok(None)` when there is no index yet (a machine that never pruned or cleaned), `Err` when it exists and
/// cannot be read.
pub fn read_started(index: &Path) -> Result<Option<u64>, String> {
    if !index
        .try_exists()
        .map_err(|e| format!("whether {} is there is not known ({e})", index.display()))?
    {
        return Ok(None);
    }
    Index::open_read_only(index)?.meta(STARTED_KEY)
}

/// Stamps a start. `Err` says why not: then nothing is pruned (the next command would start it again).
pub fn stamp_started(index: &Path, now: u64) -> Result<(), String> {
    let (opened, notes) = Index::open_or_recover(index, now);
    let Some(opened) = opened else {
        return Err(format!("the usage index cannot be used: {}", notes.join("; ")));
    };
    for note in notes {
        crate::log_text::eline(&format!("::warning::health: {note}"));
    }
    opened.set_meta(STARTED_KEY, now)
}

/// Whether a start is due: no recent start, and a stamp that can be read.
pub fn due(now: u64, index: &Path) -> Result<(), String> {
    match read_started(index) {
        Ok(started) if recent(now, started) => Err(format!("a prune started within the last {} hours", RETRY_AFTER_SECS / 3600)),
        Ok(_) => Ok(()),
        Err(e) => Err(format!("the start stamp cannot be read ({e})")),
    }
}

/// The command of the detached prune: nice 10, `exe health check --scheduled`, run in `root`.
pub fn prune_command(exe: &Path, root: &Path) -> std::process::Command {
    let mut cmd = paddock_proc::command("nice");
    cmd.args(["-n", "10"])
        .arg(exe)
        .args(["health", "check", "--scheduled"])
        .current_dir(root);
    cmd
}

/// The text a started prune puts first in its log.
pub fn start_line(now: u64, pid: u32) -> String {
    format!(
        "health prune: started at {} (pid {pid})",
        paddock_run::timefmt::rfc3339_micros(now.saturating_mul(1_000_000))
    )
}

/// The text a finished prune puts last in its log: the duration and the outcome.
pub fn end_line(secs: f64, removed: usize, bytes: u64, notes: usize) -> String {
    format!(
        "health prune: finished in {secs:.1} s: removed {removed} item(s), {} ({notes} note(s))",
        super::judge::gib(bytes)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_that_cannot_be_stamped_says_what_is_wrong_with_the_index() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("file"), "").unwrap();
        let why = stamp_started(&d.path().join("file/index.sqlite"), 1).unwrap_err();
        let (_, cause) = why.split_once("the usage index cannot be used: ").unwrap();
        assert!(!cause.is_empty(), "{why}");
        assert_eq!(stamp_started(&d.path().join("index.sqlite"), 1), Ok(()), "the control");
    }
}

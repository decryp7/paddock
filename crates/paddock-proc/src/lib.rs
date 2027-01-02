//! Child processes for the Paddock apps (plan X6). Every app forbids `std::process::Command::new` and points at this
//! crate instead, so the same rules hold everywhere:
//!
//! - [`command`]: no console window on Windows (R06), optionally a cleared environment ([`clean_env`]) and lower
//!   priority ([`lower_priority`], never through `nice(1)`, which strips `DYLD_*` on macOS).
//! - [`run_bounded`]: run to completion with a timeout and an output cap; on a timeout or the cap the whole process tree
//!   is ended (T03).
//! - [`Supervised`]: a long-running child whose whole tree ends on drop, on [`Supervised::terminate`] and when it exceeds
//!   a memory cap ([`MemoryCap`]); a [`Registry`] ends every supervised tree at shutdown ([`end_all`]).
//! - [`process_memory`], [`tree_memory`]: real memory, never the resident size: PSS (`smaps_rollup`, thread entries
//!   skipped) on Linux, the physical footprint on macOS, the private working set on Windows (R07, rule 26).
//! - [`login_path`]: the `PATH` of the user's login shell, for a service started by launchd or systemd.
//!
//! - [`StartJudge`], [`StartWatch`]: a start judged on whether the process is stopped ([`run_state`]), its CPU time, progress and a
//!   ready handshake, never on a fixed wait (ADR 0031); a stopped process is waited for and said so
//!   ([`StallCause::Paused`]); [`StallReport`] says why a wait looks stuck. [`InstanceLock`]: one instance per folder by a
//!   held OS lock; [`hint`]: a discovery file is only a hint (rule 53).
//!
//! - Liveness of a raw pid has one public answer, the three-valued [`presence`] (rule 53): "could not look" is
//!   [`Presence::Unknown`], never "gone". There is no bool `is_alive(pid)`:
//!
//!   ```text
//!   let _ = paddock_proc::is_alive(1);
//!   ```
//!
//!   ```text
//!   let _ = paddock_proc::may_be_alive(1);
//!   ```
//!
//!   A [`ProcessId`] answers [`ProcessId::confirmed_running`] and [`ProcessId::has_ended`], both false on `Unknown`.
//!   `Unknown` can persist: for a root-owned process (pid 1, a service) whose start time a non-root user cannot read, it is
//!   the answer every time. A wait on [`ProcessId::has_ended`] therefore always carries its own deadline and reports on
//!   expiry; it never loops on "not yet gone".
//!
//! - [`warm_up`]: pays the first run of a program (`--version`) before the start that matters, memoised by file identity and
//!   with its duration printed (ADR 0071); the start itself is waited for on ready or exit through [`StartWatch`].
//!
//! - [`spawn_detached`]: a child that outlives its starter and sees only the variables it was given ([`DetachedEnv`]) (own process group, no console); [`spawn_detached_clearing_handles`]
//!   (single-threaded callers) also keeps every inheritable handle from it on Windows, fail closed, and [`close_inherited`] for the child's first line on Unix; the one place (rule 55).
//! - [`own`]: what a process can prove it started (a test kit's reaper, ADR 0103): one look at the table with each process's
//!   group, user, zombie state, an environment token and a command-line text; a group of its own; Linux's child subreaper; a
//!   kill-on-close job on Windows.
//! - [`console`]: a GUI-subsystem program (no console window at login) that still prints when run from a terminal.
//! - [`self_test`]: the `--self-test` every sidecar answers, started from the built app by CI (rule 23).
//!
//! Processes are named by identity ([`ProcessId`]: pid plus start time), never by a bare pid, because the OS hands a freed
//! pid on (Windows at once): anything ended is first checked to still be the process that was meant (ADR 0033).
//!
//! A supervised Unix child runs in a process group: the group of its guard's keeper when the orphan guardian is on (the keeper
//! leads it, [`guardian`]), else a group of its own; [`kill_tree`] of the child ends that group (through the keeper, by
//! identity, for a guarded child; with `killpg` of the child's pid otherwise). Every supervised Windows child runs in a kill-on-close
//! job object, which ends the whole tree by handle, so its helpers end with it even when they left its tree or the app
//! crashed. Both are backed by a walk of the process table, by identity, for helpers that left the group or the job.

#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

mod answer;
pub mod cleanup;
mod command;
pub mod console;
mod detach;
pub mod gone;
pub mod guardian;
pub mod hang;
pub mod hint;
mod identity;
pub mod installed;
mod instance;
#[cfg(windows)]
mod job;
mod leftover;
mod login;
mod look;
pub mod own;
mod owner;
#[cfg(any(test, feature = "test-support"))]
pub mod recorded;
mod run;
mod run_watch;
mod runstate;
pub mod scope;
pub mod self_test;
mod session;
mod stall;
mod start;
#[cfg(any(test, feature = "test-support"))]
pub mod statewait;
mod supervised;
mod sys;
mod tree;
mod usage;
mod waited;
pub mod waiting_lock;
mod warm;
mod watch;

#[cfg(test)]
mod testchild;
#[cfg(test)]
mod testchild_old;

/// The effective user id of this process (Unix only), for checks that a file belongs to whoever runs the app.
#[cfg(unix)]
pub fn effective_uid() -> u32 {
    sys::effective_uid()
}

/// Whether this process ignores `signal` now (Unix only). Ask it before you listen for a stop: `nohup` starts a program with the hang-up
/// ignored, and a script its background programs with Ctrl+C ignored. Whoever did that wants the program to go on, and a listener would undo it.
#[cfg(unix)]
pub fn signal_is_ignored(signal: i32) -> bool {
    sys::signal_is_ignored(signal)
}

#[cfg(all(test, unix))]
mod uid_tests {
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn the_effective_uid_owns_the_files_this_process_creates() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mine");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(
            std::fs::metadata(&file).unwrap().uid(),
            super::effective_uid()
        );
    }
}

pub use answer::{AnswerProbe, ChildAnswer, Unanswered, wait_answer, wait_answer_with};
pub use command::{
    CREATE_NO_WINDOW, KEPT_ENV, RESTRICTING, attached_command, clean_env, command, lower_priority,
    lower_spawned,
};
pub use detach::{
    DetachError, DetachedEnv, close_inherited, keep_handles_from_children, note_inherited,
    spawn_detached, spawn_detached_clearing_handles,
};
pub use gone::wait_gone;
pub use identity::{Ending, Holder, ProcessId, StartTime, ended_among, holder};
pub use instance::{
    Claim, HeldState, InstanceError, InstanceLock, ThreadPace, held_state, is_held_now,
    is_held_settled,
};
pub use leftover::Leftover;
pub use login::{
    MAX_PATH_LEN, SHELL_TIMEOUT, ask_shell, login_path, merge_path, parse_probe_output,
    probe_script, shell_candidates,
};
pub use look::{Looker, TreeRow, TreeTotals, program_name, tree_rows};
/// The process-start counter of budget tests: `starts::assert_starts(1, || ...)` (counted in [`command`]; `paddock_env::starts`).
pub use paddock_env::starts;
pub use run::{
    Cut, DEFAULT_MAX_OUTPUT, Limits, MAX_INPUT, Outcome, Output, Printed, RunError, SPIN, STALL,
    run_bounded, run_bounded_noting, run_bounded_with_input, run_bounded_with_input_noting,
};
pub use runstate::{RunState, run_state};
pub use session::{FINISH_GRACE, Session, SessionError, SessionLimits};
pub use stall::{StallAction, StallCause, StallReport};
pub use start::{
    Cpu, ExitInfo, Liveness, Pace, Patience, Reading, StartJudge, StartProbe, StartState,
    StartWatch, Watched, liveness_of, tail_of, tree_cpu,
};
pub use supervised::{MemoryCap, Registry, Sampler, Supervised, end_all, global_registry};
pub use sys::{FAILED_STARTS, FailedStart, machine_cpu, machine_programs, take_failed_starts};
pub use tree::{
    PassedOn, Presence, Terminated, TreeEnding, ask, ask_outcome, descendants_of,
    descendants_of_all, end, end_unreaped_group, kill_tree, pass_on, presence, processes_inside,
    processes_mentioning, processes_with_command_lines, terminate,
};
pub use usage::{
    CpuSample, IoBytes, Listed, MAX_TREE, OsSource, ProcEntry, ProcessSource, Progress, Row, Table,
    descendants, identity, listing_started, parent_of, parse_pss, process_memory, read_children,
    read_pss, snapshot, table_from, table_of_listing, table_reads, tree_cpu_time,
    tree_cpu_time_from, tree_cpu_time_of, tree_memory, tree_memory_from, tree_memory_of,
    tree_memory_with, tree_progress, tree_progress_from,
};
pub use waited::{Sink, Waited, run_waited, run_waited_noting};
pub use warm::warm_up;
pub use watch::{
    MemoryEvent, MemoryListener, MemoryUse, MemoryWatch, REARM_PERCENT, Verdict, WARN_PERCENT,
};

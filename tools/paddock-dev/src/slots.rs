//! `dev ci slot`: job-isolation slots (ADR 0022 R0 addition). The logic is `paddock-slots`; this is the command line and
//! the process plumbing.
//!
//! # The holder
//!
//! A slot is an exclusive OS file lock, and a lock lives exactly as long as the process that took it. `acquire` therefore
//! starts a small *detached holder* (`dev ci slot hold`, this same binary), which takes the slot, tells `acquire` its
//! name through a pipe and keeps the lock. The holder:
//!
//! - ends when the job's folder (`--owner`) no longer exists, because the runner removes it after the job, however the job
//!   ended, or when `release` asks it to (a marker file; no signals, so the same on every OS);
//! - leads its own process group (Unix) or process group without a console (Windows), so a runner that kills the job's
//!   group at the end of a step does not free the slot in the middle of the job;
//! - carries no handle or descriptor of the step that started it ([`paddock_proc::spawn_detached_clearing_handles`]): the Gitea runner ends every process of a
//!   step's job object when the step's output pipe is still open 10 s after the step ended, and a holder that kept that pipe
//!   died with the step (run 8019). A holder without it outlives the step: the step's job object does not kill on close. It
//!   does not break away from the job object (the runner's job does not allow it); the runner ends it with the job, which is
//!   when it would end anyway;
//! - frees the slot at once if it is killed or crashes, because the kernel drops the lock.
//!
//! No stale lock can exist, so nothing is ever reclaimed and two jobs cannot hold one slot.
//!
//! # Work on an idle slot
//!
//! `idle-run --slot sN -- <command>` runs a command only while no job holds slot `sN`, and holds that slot's lock until the
//! command ends, so no job can take the slot while the command deletes its kept folders (the CI kit's disk sweep). A busy
//! slot is skipped (exit 0, `"ran": false`). The command sees `PADDOCK_CI_IDLE_SLOT=sN`.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use clap::Args;
use paddock_ci_config::settings::{PADDOCK_CI_IDLE_SLOT, PADDOCK_CI_LANE_TOKEN};
use paddock_cli::{CliError, Report};
use paddock_env::{There, there, winpath};
use paddock_proc::Unanswered;
use paddock_slots::{
    Announcement, FsLocks, Note, SlotError, SlotId, SlotLocks, SlotState, release as release_slot, slot_states, with_idle,
};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

/// The most slots a caller may ask for.
pub const MAX_SLOTS: u32 = 1024;
const DEFAULT_POLL_MS: u64 = 500;
/// The longest a CI job runs: the Gitea runner's default `runner.timeout` and Gitea's own job timeout, both 3 h (ADR 0025;
/// the runners set no other value).
pub const RUNNER_JOB_TIMEOUT_SECS: u64 = 3 * 60 * 60;
/// What the holder waits beyond that: the runner's own clean-up after a timed-out job, so the cap never ends a live job.
pub const HOLD_MARGIN_SECS: u64 = 30 * 60;
/// A holder lets go after this long even when its job folder still exists: a stalled runner that kept the folder (a job that
/// never ended and never released) frees its slot by itself.
pub const DEFAULT_MAX_HOLD_SECS: u64 = RUNNER_JOB_TIMEOUT_SECS + HOLD_MARGIN_SECS;
/// How long the holder keeps trying while every slot looks busy (paddock_slots::ACQUIRE_GRACE, in milliseconds).
const DEFAULT_GRACE_MS: u64 = paddock_slots::ACQUIRE_GRACE.as_millis() as u64;

/// `acquire`'s arguments.
#[derive(Args)]
pub struct AcquireArgs {
    /// How many slots there are (s1..sN).
    #[arg(long)]
    max: u32,
    /// The job's own folder: the slot is freed when it is gone.
    #[arg(long)]
    owner: PathBuf,
    /// The CI home that holds `slots/`.
    #[arg(long)]
    root: PathBuf,
    /// How often the holder looks for the end of the job (milliseconds).
    #[arg(long, default_value_t = DEFAULT_POLL_MS, hide = true)]
    poll_ms: u64,
    /// The longest the holder keeps the slot, in seconds, whether or not the job folder still exists (0: no limit).
    #[arg(long, default_value_t = DEFAULT_MAX_HOLD_SECS)]
    max_hold_secs: u64,
    /// How long the holder keeps trying while every slot looks busy before it says so (milliseconds; tests shorten it).
    #[arg(long, default_value_t = DEFAULT_GRACE_MS, hide = true)]
    acquire_grace_ms: u64,
    /// The kind of job (workflow, job and OS): its last slot is tried first, so the kept folders and the compile cache stay warm.
    #[arg(long)]
    key: Option<String>,
}

impl AcquireArgs {
    /// The arguments with the production defaults: a caller inside this tool (a Linux job's compile-cache lane) takes a slot in
    /// `root` for the life of the job folder `owner`, with no command line.
    pub fn new(max: u32, owner: PathBuf, root: PathBuf) -> AcquireArgs {
        AcquireArgs {
            max,
            owner,
            root,
            poll_ms: DEFAULT_POLL_MS,
            max_hold_secs: DEFAULT_MAX_HOLD_SECS,
            acquire_grace_ms: DEFAULT_GRACE_MS,
            key: None,
        }
    }
}

/// `check`'s arguments.
#[derive(Args)]
pub struct CheckArgs {
    /// The slot this job holds (`s1`...).
    #[arg(long)]
    slot: String,
    /// The CI home that holds `slots/`.
    #[arg(long)]
    root: PathBuf,
    /// The lock file's identity `acquire` reported (`lock` with --json: device:inode): the file must still be that one.
    #[arg(long)]
    lock: Option<String>,
    /// The token `acquire` printed: the holder must still be this job's own. Without it PADDOCK_CI_LANE_TOKEN is read, and
    /// without both the answer is "not known".
    #[arg(long)]
    token: Option<String>,
}

/// `release`'s arguments.
#[derive(Args)]
pub struct ReleaseArgs {
    /// The slot to let go (`s1`...).
    #[arg(long)]
    slot: String,
    /// The token `acquire` printed (second word of its output, `token` with --json): only the holder it belongs to is released.
    #[arg(long)]
    token: String,
    /// The CI home that holds `slots/`.
    #[arg(long)]
    root: PathBuf,
    /// How long to wait for the holder to let go.
    #[arg(long, default_value_t = 30)]
    timeout_secs: u64,
}

/// `status`'s arguments.
#[derive(Args)]
pub struct StatusArgs {
    /// How many slots there are.
    #[arg(long)]
    max: u32,
    /// The CI home that holds `slots/`.
    #[arg(long)]
    root: PathBuf,
}

/// `idle-run`'s arguments.
#[derive(Args)]
pub struct IdleRunArgs {
    /// The slot that must be idle (`s1`...).
    #[arg(long)]
    slot: String,
    /// The CI home that holds `slots/`.
    #[arg(long)]
    root: PathBuf,
    /// The command and its arguments, after `--`.
    #[arg(last = true, required = true)]
    command: Vec<String>,
}

/// `hold`'s arguments (the holder process).
#[derive(Args)]
pub struct HoldArgs {
    /// How many slots there are.
    #[arg(long)]
    max: u32,
    /// The job's folder.
    #[arg(long)]
    owner: PathBuf,
    /// The CI home.
    #[arg(long)]
    root: PathBuf,
    /// Look interval in milliseconds.
    #[arg(long, default_value_t = DEFAULT_POLL_MS)]
    poll_ms: u64,
    /// The longest the holder keeps the slot, in seconds (0: no limit).
    #[arg(long, default_value_t = DEFAULT_MAX_HOLD_SECS)]
    max_hold_secs: u64,
    /// How long to keep trying while every slot looks busy (milliseconds).
    #[arg(long, default_value_t = DEFAULT_GRACE_MS, hide = true)]
    acquire_grace_ms: u64,
    /// The kind of job whose last slot is tried first (see `acquire`).
    #[arg(long)]
    key: Option<String>,
}

fn check_max(max: u32) -> Result<(), CliError> {
    if (1..=MAX_SLOTS).contains(&max) {
        Ok(())
    } else {
        Err(CliError::usage(format!("--max must be from 1 to {MAX_SLOTS}, not {max}.")).with_hint("Give the number of job slots."))
    }
}

fn failure(e: SlotError) -> CliError {
    match e {
        SlotError::Invalid(_) => CliError::usage(e.to_string()),
        other => CliError::failure(other.to_string()),
    }
}

/// Reads the holder's one line.
pub fn parse_announcement(line: &str) -> Result<Announcement, CliError> {
    Announcement::parse(line).map_err(|_| CliError::failure(format!("The slot holder said {:?}, not a slot and a token.", line.trim())))
}

/// The holder's command line.
pub fn holder_args(a: &AcquireArgs, owner: &Path) -> Vec<String> {
    let mut args = vec![
        "ci".into(),
        "slot".into(),
        "hold".into(),
        "--max".into(),
        a.max.to_string(),
        "--owner".into(),
        owner.display().to_string(),
        "--root".into(),
        a.root.display().to_string(),
        "--poll-ms".into(),
        a.poll_ms.to_string(),
        "--max-hold-secs".into(),
        a.max_hold_secs.to_string(),
        "--acquire-grace-ms".into(),
        a.acquire_grace_ms.to_string(),
    ];
    if let Some(key) = &a.key {
        args.extend(["--key".to_string(), key.clone()]);
    }
    args
}

/// The holder must run from somewhere that does not stand in the job folder's way: a process whose working folder or program
/// file is inside `owner` stops Windows from deleting the folder when the job ends (and the slot would stay held). The
/// program is refused when it lies under the job folder (a dirty `tools/paddock-dev/target` or a `PADDOCK_DEV_FRESH` build
/// folder inside the job).
pub fn check_program_outside_owner(exe: &Path, owner: &Path) -> Result<(), CliError> {
    let (exe, owner) = (canonical_even_if_missing(exe)?, canonical_even_if_missing(owner)?);
    if exe.starts_with(&owner) {
        return Err(CliError::usage(format!(
            "The dev program {} is inside the job folder {}, so the slot holder would keep that folder from being deleted.",
            exe.display(),
            owner.display()
        ))
        .with_hint("Build or copy the tool outside the job folder (PADDOCK_DEV_TARGET_DIR, PADDOCK_DEV_HOME) and run it from there."));
    }
    Ok(())
}

/// The CI home holds the holder's working folder and the lock files; inside the job folder it would stand in the way of deleting
/// that folder just as the program would, and the slot's own files would vanish with the job.
pub fn check_root_outside_owner(root: &Path, owner: &Path) -> Result<(), CliError> {
    let (root, owner) = (canonical_even_if_missing(root)?, canonical_even_if_missing(owner)?);
    if root.starts_with(&owner) {
        return Err(CliError::usage(format!(
            "--root {} is inside the job folder {}, so the slot would disappear with the job and keep the folder from being deleted.",
            root.display(),
            owner.display()
        ))
        .with_hint("Use a CI home outside the job folder."));
    }
    Ok(())
}

/// `path` with symbolic links resolved, also when its last parts do not exist yet (the nearest existing folder is resolved).
/// A part that is there and can't be read may be a link to anywhere, so it is an error.
fn canonical_even_if_missing(path: &Path) -> Result<PathBuf, CliError> {
    let mut missing = Vec::new();
    let mut at = path;
    loop {
        match there(winpath::real(at)) {
            There::Yes(real) => return Ok(missing.iter().rev().fold(real, |acc, part| acc.join(part))),
            There::No => {}
            // Nothing lies below a file, so nothing there leads anywhere.
            There::NotKnown(why) if why.kind() == std::io::ErrorKind::NotADirectory => {}
            There::NotKnown(why) => {
                return Err(CliError::failure(format!(
                    "Where {} really is, is not known ({why}), so it may be inside the job folder.",
                    at.display()
                ))
                .with_hint("Give this user the right to read that folder, or pass another one."));
            }
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name.to_os_string());
                at = parent;
            }
            _ => return Ok(path.to_path_buf()),
        }
    }
}

/// The holder's command: a pipe for its announcement and nothing else attached to this process, started in the CI home (never
/// inside the job folder). It is started with [`paddock_proc::spawn_detached_clearing_handles`] (`dev` is single-threaded there).
pub fn holder_command(exe: &Path, args: &[String], root: &Path) -> std::process::Command {
    let mut cmd = paddock_proc::command(exe);
    cmd.args(args)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd
}

/// `dev ci slot acquire`.
pub fn acquire(a: &AcquireArgs) -> Result<Report, CliError> {
    // This program as the holder: never a test program (crate::tool_cache::self_exe), which would run its tests again.
    let exe = crate::tool_cache::self_exe().map_err(|why| {
        CliError::failure(format!(
            "The slot holder was not started: where this program lies is not known ({why})."
        ))
    })?;
    acquire_with(a, &exe)
}

/// What a holder said first on its output `out` (empty when it ended without saying anything). The read happens on its own thread, which ends when the holder
/// is stopped (its pipe closes).
///
/// # Errors
/// It said nothing within `limit`, or what it said can't be read: words that go on after its name.
pub(crate) fn first_line(out: Option<impl std::io::Read + Send + 'static>, limit: Duration) -> Result<String, String> {
    let out = out.ok_or("was started without a way to answer")?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let read = BufReader::new(out).read_line(&mut line).map(|_| line);
        #[expect(
            clippy::let_underscore_must_use,
            reason = "it fails when the caller's time is over, and then the caller has said so"
        )]
        let _ = tx.send(read);
    });
    // clock: matter — the caller's time, and the answer is that nothing was said
    match rx.recv_timeout(limit) {
        Ok(read) => read.map_err(|why| format!("answered, but it can't be read ({why})")),
        Err(RecvTimeoutError::Timeout) => Err(format!("said nothing within {} s", limit.as_secs())),
        Err(RecvTimeoutError::Disconnected) => Err("could not be listened to: its reader stopped".to_string()),
    }
}

/// Ends a child that is no use any more.
///
/// # Errors
/// It may still run: a sentence that names it and what to do.
pub(crate) fn stop(child: &mut std::process::Child) -> Result<(), String> {
    child
        .kill()
        .and_then(|()| child.wait())
        .map(|_| ())
        .map_err(|why| format!("it could not be stopped ({why}); end the process {} by hand", child.id()))
}

/// Waits for the end of a holder that has said its last word, so that it leaves nothing behind.
fn reap(child: &mut std::process::Child) -> String {
    child
        .wait()
        .map_or_else(|why| format!(" How it ended is not known ({why})."), |_| String::new())
}

/// `acquire` with the program that will hold the slot named (the running binary in production).
pub fn acquire_with(a: &AcquireArgs, exe: &Path) -> Result<Report, CliError> {
    acquire_judged(a, exe, |child| paddock_proc::wait_answer(child, "The slot holder"))
}

/// [`acquire_with`] with the wait for the holder's first line given (a test's own patience and pace).
fn acquire_judged(
    a: &AcquireArgs,
    exe: &Path,
    wait: impl FnOnce(&mut std::process::Child) -> Result<String, Unanswered>,
) -> Result<Report, CliError> {
    check_max(a.max)?;
    let owner = winpath::real(&a.owner).map_err(|e| {
        CliError::usage(format!("--owner {} does not exist: {e}.", a.owner.display()))
            .with_hint("Pass the job's own folder; it must exist.")
    })?;
    check_program_outside_owner(exe, &owner)?;
    check_root_outside_owner(&a.root, &owner)?;
    std::fs::create_dir_all(&a.root).map_err(|e| {
        CliError::failure(format!("{} cannot be created: {e}.", a.root.display())).with_hint("Pass a writable CI home with --root.")
    })?;
    // Read before the holder starts (it records the slot it takes): only for the notice, the holder reads the record itself.
    let before = a.key.as_deref().and_then(|k| FsLocks::new(&a.root).last_slot(k));
    // The holder must not inherit the runner's pipes (run 8019): a holder that keeps the step's pipe is ended with the step.
    // `spawn_detached_clearing_handles` fails closed: no holder at all rather than one that frees the slot in the middle of the job.
    let names = crate::child_env::of_step_helper();
    let mut child = paddock_proc::spawn_detached_clearing_handles(
        &mut holder_command(exe, &holder_args(a, &owner), &a.root),
        paddock_proc::DetachedEnv::Only(&names),
    )
    .map_err(|e| match e {
        paddock_proc::DetachError::Handles(_) => CliError::failure(format!("The slot holder was not started: {e}."))
            .with_hint("Report it with the job's log; the slot was not taken, so no other job is affected."),
        paddock_proc::DetachError::Spawn { .. } => {
            CliError::failure(format!("The slot holder could not be started: {e}.")).with_hint("Check that the dev binary can run.")
        }
    })?;
    let line = match wait(&mut child) {
        Ok(line) => line,
        Err(why) => {
            // It lives but is stuck: stop it, so it cannot take a slot later and keep it.
            let left = stop(&mut child).map_or_else(|e| format!(" But {e}, or it may still take a slot."), |()| String::new());
            return Err(
                CliError::failure(format!("{why}{left}")).with_hint("A busy machine alone does not end this wait; check the holder's log.")
            );
        }
    };
    if line.is_empty() {
        let end = reap(&mut child);
        return Err(CliError::failure(format!("The slot holder ended before it took a slot.{end}"))
            .with_hint("Run `./dev ci slot hold` by hand to see why."));
    }
    match parse_announcement(&line)? {
        Announcement::Slot(id, token) => {
            // The holder lives on by itself; reap nothing, wait for nothing.
            drop(child);
            if let Some(line) = cold_slot_notice(before, id, a.max) {
                eprintln!("{line}");
            }
            Ok(Report::new(
                json!({
                    "slot": id.to_string(),
                    "token": token,
                    "max": a.max,
                    "holder_pid": holder_pid(&a.root, id),
                    "lock": paddock_env::known(
                        "The end of the job cannot compare the lock file with the one it got",
                        lock_identity(&FsLocks::new(&a.root).lock_file(id)),
                    )
                    .flatten(),
                }),
                format!("{id} {token}"),
            ))
        }
        Announcement::None => {
            let end = reap(&mut child);
            Err(CliError::refused(format!(
                "All {} slots are busy (the holder kept trying for {:.1} s).{end}",
                a.max,
                a.acquire_grace_ms as f64 / 1000.0
            ))
            .with_hint("Wait for a job to finish or raise --max."))
        }
    }
}

/// The one `::notice::` line when a job did not get the slot its kind held last (it was busy, or the pool shrank): that slot's
/// kept folders and compile cache are not the ones this job uses, so its first build is cold. `None`: no earlier slot is known, or
/// the job has it.
pub fn cold_slot_notice(last: Option<SlotId>, got: SlotId, max: u32) -> Option<String> {
    let last = last.filter(|l| *l != got)?;
    let why = if last.number() > max {
        format!("it is beyond the pool of {max}")
    } else {
        "another job holds it".to_string()
    };
    Some(format!(
        "::notice::slot-affinity: this kind of job last ran in slot {last} ({why}); it runs in {got}, so its kept folders and compile cache are cold"
    ))
}

/// Who holds slot `id`; a record that cannot be read is said, and then nobody is named.
fn holder(locks: &FsLocks, id: SlotId) -> Option<paddock_slots::OwnerInfo> {
    paddock_env::known(&format!("It is not known who holds slot {id}"), locks.read_owner(id)).flatten()
}

fn holder_pid(root: &Path, id: SlotId) -> Value {
    holder(&FsLocks::new(root), id).map_or(Value::Null, |o| json!(o.pid))
}

/// Whether the holder's lifeline still runs, asked once per look (ER-51, rule 89): `pid` is `paddock_env::lifeline`'s, the test process
/// that started this holder through the programs above it (every test command names it; production never does, and then this always
/// answers yes). Its identity is taken here, once, while it is waiting on the command that started this holder. From then on the identity
/// decides, never the bare pid (rule 53): only a confirmed end counts (`has_ended`), so a process table that cannot be read keeps the slot.
/// Without an identity the pid is asked about at each look: one already gone means the test ended first, so the hold ends at its first look,
/// and one that can't be looked at keeps the slot too.
fn lifeline(pid: Option<u32>) -> impl FnMut() -> bool {
    lifeline_by(pid, paddock_proc::ProcessId::of, paddock_proc::presence)
}

/// [`lifeline`] with the reader of an identity and the look at a bare pid given (the tests' own can fail to read).
fn lifeline_by(
    pid: Option<u32>,
    identity: fn(u32) -> Option<paddock_proc::ProcessId>,
    look: fn(u32) -> paddock_proc::Presence,
) -> impl FnMut() -> bool {
    let held = pid.map(|pid| (pid, identity(pid)));
    move || match held {
        None => true,
        Some((pid, None)) => look(pid).may_be_alive(),
        Some((_, Some(id))) => !id.has_ended(),
    }
}

/// `dev ci slot hold` (the holder).
pub fn hold(a: &HoldArgs) -> Result<Report, CliError> {
    check_max(a.max)?;
    // Before anything else: descriptors inherited from the job (a pipe the runner waits on) must not outlive the step.
    paddock_proc::close_inherited();
    let locks = FsLocks::new(&a.root);
    let mut alive = lifeline(paddock_env::lifeline::from_env());
    let end = paddock_slots::hold_while(
        &locks,
        a.max,
        &a.owner,
        Duration::from_millis(a.poll_ms.max(1)),
        (a.max_hold_secs > 0).then(|| Duration::from_secs(a.max_hold_secs)),
        Duration::from_millis(a.acquire_grace_ms),
        a.key.as_deref(),
        &mut alive,
        &mut std::io::stdout(),
    )
    .map_err(failure)?;
    if let Some((id, paddock_slots::HoldEnd::LockLost)) = end {
        // The holder's pipes are cleared, so its error reaches nobody: the reason is also written next to the lock for `check`. When that
        // fails, `check` still finds that the holder is gone; the error below names both.
        let reason = format!("the lock file was deleted or replaced while it was held (at {})", a.root.display());
        let note = match locks.write_note(id, Note::Lost, &reason) {
            Ok(()) => String::new(),
            Err(why) => format!(" The reason could not be written beside the lock: {why}."),
        };
        return Err(CliError::failure(format!(
            "The lock file of slot {id} in {} was deleted or replaced while this job held it, so the slot no longer keeps other jobs out.{note}",
            a.root.display()
        ))
        .with_hint("Something deleted files under the slot folder (an old job's sccache cleanup of the shared mount?); remove old-style jobs from the runner and re-run the job."));
    }
    Ok(Report::new(json!({"ended": end.map(|(id, why)| format!("{id} {why:?}"))}), ""))
}

/// The identity of a lock file as text: `device:inode` on Unix (what the holder compares), else `present`. `None`: it is not there. An
/// error: whether it is, nobody can say.
pub fn lock_identity(path: &Path) -> std::io::Result<Option<String>> {
    let meta = match there(std::fs::metadata(path)) {
        There::Yes(meta) => meta,
        There::No => return Ok(None),
        There::NotKnown(why) => return Err(why),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(Some(format!("{}:{}", meta.dev(), meta.ino())))
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        Ok(Some("present".to_string()))
    }
}

/// `dev ci slot check`: this job still holds its slot. The holder is detached with its pipes cleared, so a lost lock reaches the job
/// only here (the sccache-stats step at the job's end): the holder's own `sN.lost` (why it let go), the lock file gone or another
/// file than the one `acquire` reported, nobody holding the slot any more, or another job holding it. Only the holder's token tells
/// the last one: the next holder locks the same file and removes the note. Each is a failure naming the slot, the cause and the next step.
pub fn check(a: &CheckArgs) -> Result<Report, CliError> {
    let id: SlotId = a.slot.parse().map_err(failure)?;
    let locks = FsLocks::new(&a.root);
    let next = "The slot's folders may have been shared with another job meanwhile: treat this job's cache results as unverified, \
        and remove old-style jobs (the ones that used the root of the shared mount) from the runner.";
    let not_known = |why: &dyn std::fmt::Display| {
        CliError::failure(format!("Whether this job still holds slot {id} is not known: {why}.")).with_hint(next)
    };
    if let Some(why) = locks.read_note(id, Note::Lost).map_err(|e| not_known(&e))? {
        return Err(CliError::failure(format!("Slot {id} was lost during this job: the holder said \"{why}\".")).with_hint(next));
    }
    let Some(now) = lock_identity(&locks.lock_file(id)).map_err(|e| not_known(&e))? else {
        return Err(CliError::failure(format!("The lock file of slot {id} in {} is gone.", a.root.display())).with_hint(next));
    };
    if let Some(want) = &a.lock
        && *want != now
    {
        return Err(CliError::failure(format!(
            "The lock file of slot {id} is not the one this job locked (it was {want}, it is {now}): it was deleted and made again."
        ))
        .with_hint(next));
    }
    if !locks.is_held(id).map_err(failure)? {
        return Err(CliError::failure(format!("Nobody holds slot {id} any more: its holder ended before the job did.")).with_hint(next));
    }
    let own = a
        .token
        .clone()
        .or_else(|| paddock_env::var(PADDOCK_CI_LANE_TOKEN.name))
        .filter(|token| !token.is_empty())
        .ok_or_else(|| not_known(&"it is held, but by whom cannot be compared without the token of this job's own holder"))?;
    let holder = locks
        .read_owner(id)
        .map_err(|e| not_known(&e))?
        .ok_or_else(|| not_known(&"it is held, but there is no whole record of who holds it"))?;
    if holder.token != own {
        return Err(CliError::failure(format!(
            "Another job holds slot {id} now ({}): this job's own holder ended before the job did.",
            holder.owner.display()
        ))
        .with_hint(next));
    }
    Ok(Report::new(
        json!({"slot": id.to_string(), "held": true, "lock": now}),
        format!("{id} held"),
    ))
}

/// `dev ci slot release`.
pub fn release(a: &ReleaseArgs) -> Result<Report, CliError> {
    let id: SlotId = a.slot.parse().map_err(failure)?;
    release_slot(
        &FsLocks::new(&a.root),
        id,
        &a.token,
        Duration::from_secs(a.timeout_secs),
        Duration::from_millis(20),
    )
    .map_err(failure)?;
    Ok(Report::new(
        json!({"slot": id.to_string(), "released": true}),
        format!("{id} released"),
    ))
}

/// The variable that tells an `idle-run` command which slot it holds.
pub const IDLE_SLOT_VAR: &str = PADDOCK_CI_IDLE_SLOT.name;

/// `dev ci slot idle-run`.
pub fn idle_run(a: &IdleRunArgs) -> Result<Report, CliError> {
    let id: SlotId = a.slot.parse().map_err(failure)?;
    let Some((program, args)) = a.command.split_first() else {
        return Err(CliError::usage("Give the command to run after --.")
            .with_hint("For example: idle-run --slot s3 --root <home> -- bash sweep.sh"));
    };
    let locks = FsLocks::new(&a.root);
    let ran = with_idle(&locks, id, || {
        paddock_proc::command(program)
            .args(args)
            .env(IDLE_SLOT_VAR, id.to_string())
            .stdin(Stdio::null())
            .status()
    })
    .map_err(failure)?;
    match ran {
        None => Ok(Report::new(
            json!({"slot": id.to_string(), "ran": false}),
            format!("{id} busy: skipped"),
        )),
        Some(Ok(status)) if status.success() => Ok(Report::new(json!({"slot": id.to_string(), "ran": true}), format!("{id} idle: ran"))),
        Some(Ok(status)) => {
            Err(CliError::failure(format!("The command run on idle slot {id} failed ({status})."))
                .with_hint("Its own output above says why."))
        }
        Some(Err(e)) => Err(CliError::failure(format!("{program} could not be started: {e}.")).with_hint("Check the command after --.")),
    }
}

/// What the holder of a busy slot cannot find out and therefore goes on holding. Its own output reaches nobody.
fn unread_of(locks: &FsLocks, slot: &SlotState) -> Option<String> {
    if !slot.busy {
        return None;
    }
    locks
        .read_note(slot.id, Note::Unread)
        .unwrap_or_else(|why| Some(format!("its holder left a note that cannot be read: {why}")))
}

/// `dev ci slot status`.
pub fn status(a: &StatusArgs) -> Result<Report, CliError> {
    check_max(a.max)?;
    let locks = FsLocks::new(&a.root);
    let states = slot_states(&locks, a.max).map_err(failure)?;
    let rows: Vec<Value> = states
        .iter()
        .map(|s| {
            let owner = if s.busy { holder(&locks, s.id) } else { None };
            let unread = unread_of(&locks, s);
            json!({
                "slot": s.id.to_string(),
                "busy": s.busy,
                "pid": owner.as_ref().map(|o| o.pid),
                "owner": owner.as_ref().map(|o| o.owner.display().to_string()),
                "unread": unread,
            })
        })
        .collect();
    let text = states
        .iter()
        .map(|s| {
            let unread = unread_of(&locks, s).map_or_else(String::new, |why| format!(" ({})", why.replace('\n', "; ")));
            format!("{} {}{unread}", s.id, if s.busy { "busy" } else { "free" })
        })
        .collect::<Vec<_>>()
        .join("\n");
    Ok(Report::new(json!({"slots": rows}), text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn announcements_are_a_slot_or_none() {
        assert_eq!(
            parse_announcement("s3 tok-1\n").unwrap(),
            Announcement::Slot(SlotId::new(3).unwrap(), "tok-1".into())
        );
        assert_eq!(parse_announcement("none\n").unwrap(), Announcement::None);
        assert!(parse_announcement("s3").is_err(), "a slot without its token is refused");
        assert!(parse_announcement("hello").is_err());
    }

    /// The lifeline answers: none is always alive (production), this very process is alive, and a pid nobody holds is gone at once.
    #[test]
    fn the_lifeline_is_alive_while_its_process_runs_and_absent_means_always() {
        assert!(lifeline(None)(), "no lifeline: the other ends decide");
        assert!(lifeline(Some(std::process::id()))(), "this test process runs");
        assert!(
            !lifeline(Some(paddock_testkit::process::NOBODY))(),
            "a pid nobody holds: the starter is gone"
        );
        // An identity that was read decides alone, whatever the bare number says by then.
        let ended = |_| {
            let start = paddock_proc::StartTime::from_micros(1);
            Some(paddock_proc::ProcessId::new(paddock_testkit::process::NOBODY, start))
        };
        assert!(!lifeline_by(Some(7), ended, |_| paddock_proc::Presence::Running)(), "it has ended");
        use paddock_proc::Presence::{Gone, Running, Unknown};
        for (look, alive) in [(Gone, false), (Running, true), (Unknown, true)] {
            let seen: fn(u32) -> paddock_proc::Presence = match look {
                Gone => |_| Gone,
                Running => |_| Running,
                Unknown => |_| Unknown,
            };
            assert_eq!(
                lifeline_by(Some(7), |_| None, seen)(),
                alive,
                "its start can't be read, and the look says {look:?}"
            );
        }
    }

    #[test]
    fn max_is_bounded() {
        assert!(check_max(1).is_ok() && check_max(MAX_SLOTS).is_ok());
        assert!(check_max(0).is_err() && check_max(MAX_SLOTS + 1).is_err());
    }

    #[test]
    fn the_cold_slot_notice_names_both_slots_and_appears_only_when_they_differ() {
        let s = |n| SlotId::new(n).unwrap();
        assert_eq!(cold_slot_notice(None, s(1), 4), None, "no record: nothing to compare");
        assert_eq!(cold_slot_notice(Some(s(2)), s(2), 4), None, "the same slot: warm");
        let busy = cold_slot_notice(Some(s(2)), s(1), 4).unwrap();
        assert!(busy.starts_with("::notice::") && busy.contains("s2") && busy.contains("s1") && busy.contains("another job holds it"));
        assert!(!busy.contains('\n'), "one line");
        assert!(cold_slot_notice(Some(s(7)), s(1), 4).unwrap().contains("beyond the pool of 4"));
    }

    #[test]
    fn holder_arguments_carry_everything_the_holder_needs() {
        let a = AcquireArgs {
            max: 4,
            owner: "o".into(),
            root: "r".into(),
            poll_ms: 7,
            max_hold_secs: 9,
            acquire_grace_ms: 1234,
            key: Some("CI/crate/macOS".into()),
        };
        let args = holder_args(&a, Path::new("/abs/o"));
        assert_eq!(args[..3], ["ci", "slot", "hold"]);
        assert!(args.windows(2).any(|w| w == ["--owner", "/abs/o"]));
        assert!(args.windows(2).any(|w| w == ["--poll-ms", "7"]));
        assert!(args.windows(2).any(|w| w == ["--max-hold-secs", "9"]));
        assert!(args.windows(2).any(|w| w == ["--key", "CI/crate/macOS"]));
        assert!(args.windows(2).any(|w| w == ["--acquire-grace-ms", "1234"]));
    }

    #[test]
    fn the_holder_starts_in_the_ci_home_with_its_own_pipe_and_nothing_else() {
        let cmd = holder_command(Path::new("dev"), &["ci".to_string()], Path::new("ci-home"));
        assert_eq!(cmd.get_current_dir(), Some(Path::new("ci-home")));
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["ci"]);
    }

    #[test]
    fn a_program_inside_the_job_folder_is_refused_and_one_outside_is_fine() {
        let d = tempfile::tempdir().unwrap();
        let (job, tools) = (d.path().join("job"), d.path().join("tools"));
        std::fs::create_dir_all(job.join("target/release")).unwrap();
        std::fs::create_dir_all(&tools).unwrap();
        let inside = job.join("target/release/paddock-dev");
        let outside = tools.join("paddock-dev");
        std::fs::write(&inside, "x").unwrap();
        std::fs::write(&outside, "x").unwrap();
        let err = check_program_outside_owner(&inside, &job).unwrap_err();
        assert_eq!(err.exit, paddock_cli::Exit::Usage);
        assert!(err.text().contains("inside the job folder") && err.text().contains("PADDOCK_DEV_TARGET_DIR"));
        assert!(check_program_outside_owner(&outside, &job).is_ok());
        // A path that does not exist (yet) is still judged by where it would be.
        assert!(check_program_outside_owner(&job.join("not-built-yet"), &job).is_err());
        assert!(check_program_outside_owner(&tools.join("not-built-yet"), &job).is_ok());
    }

    #[test]
    fn a_ci_home_inside_the_job_folder_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let job = d.path().join("job");
        std::fs::create_dir(&job).unwrap();
        let err = check_root_outside_owner(&job.join("ci"), &job).unwrap_err();
        assert_eq!(err.exit, paddock_cli::Exit::Usage);
        assert!(err.text().contains("inside the job folder") && err.text().contains("CI home outside"));
        assert!(check_root_outside_owner(&d.path().join("ci"), &job).is_ok());
    }

    /// A folder that can't be looked at may be a link into the job folder.
    #[test]
    fn a_place_that_is_not_known_counts_as_inside_the_job_folder() {
        let d = tempfile::tempdir().unwrap();
        let unknown = d.path().join("a\0b").join("ci");
        for refused in [
            check_root_outside_owner(&unknown, d.path()),
            check_program_outside_owner(&unknown, d.path()),
        ] {
            let text = refused.unwrap_err().text();
            assert!(
                text.contains("is not known") && text.contains("may be inside the job folder"),
                "{text}"
            );
        }
    }

    #[test]
    fn a_first_line_that_cannot_be_read_is_not_silence() {
        let says = |said: &'static [u8]| first_line(Some(said), Duration::from_secs(60));
        assert_eq!(says(b"PORT 1\nmore").unwrap(), "PORT 1\n");
        assert_eq!(says(b"").unwrap(), "");
        assert!(says(b"\xff\n").unwrap_err().contains("can't be read"));
        assert!(first_line(None::<&[u8]>, Duration::ZERO).is_err());
    }

    /// The holder lives until the job ends, so it must not hold what the step that started it was given (review N1).
    #[test]
    fn the_slot_holder_never_holds_a_credential_of_the_step_that_started_it() {
        let d = tempfile::tempdir().unwrap();
        let job = d.path().join("job");
        std::fs::create_dir(&job).unwrap();
        let holder = paddock_testkit::StandIn::new(d.path(), "holder")
            .records_env(&crate::child_env::planted::names())
            .stdout("none")
            .install()
            .unwrap();
        let mut env = paddock_testkit::env_lock();
        crate::child_env::planted::plant(&mut env, d.path());
        // The stand-in takes no slot; only what it was started with matters here.
        let _ = acquire_with(&args(&d.path().join("ci"), &job), holder.program());
        crate::child_env::planted::assert_seen(&holder, &[], d.path());
    }

    /// The real child: one that only sleeps is stuck by the judge (the idle patience, in ticks), is stopped and reported, with no
    /// 30 s of the old limit; a holder that dies without a line is the old "ended before it took a slot".
    #[test]
    fn a_holder_that_hangs_is_stopped_and_one_that_dies_is_reported() {
        let d = tempfile::tempdir().unwrap();
        let job = d.path().join("job");
        std::fs::create_dir(&job).unwrap();
        let silent = paddock_testkit::StandIn::new(d.path(), "silent-dev")
            .sleeps(Duration::from_secs(60))
            .install()
            .unwrap();
        let quick = paddock_proc::Patience {
            spin: paddock_testkit::HANG_GUARD,
            idle: Duration::from_millis(300),
            hang_guard: Duration::from_millis(300),
            note_after: 0,
            tick: Duration::from_millis(50),
            cpu_every: 1,
        };
        let wait = |c: &mut std::process::Child| {
            paddock_proc::ChildAnswer::start(c).map_or_else(
                || Ok(String::new()),
                |p| paddock_proc::wait_answer_with(p, "The slot holder", quick, paddock_proc::ThreadPace),
            )
        };
        let err = acquire_judged(&args(&d.path().join("ci"), &job), silent.program(), wait).unwrap_err();
        assert_eq!(err.exit, paddock_cli::Exit::Failure);
        assert!(
            err.text().contains("The slot holder gave no answer that can be used: "),
            "{}",
            err.text()
        );
        // The dying half uses the production patience: a start that is slow before it dies must not read as stuck.
        let dead = paddock_testkit::StandIn::new(d.path(), "dead-dev").install().unwrap();
        let err = acquire_with(&args(&d.path().join("ci"), &job), dead.program()).unwrap_err();
        assert!(err.text().contains("ended before it took a slot"), "{}", err.text());
    }

    /// The real child that starts slowly (sleeps, then answers `none`): the old 30 s limit, shortened to one second in the test that
    /// showed it, called it dead (run 11655); now it is waited for and its answer is the refusal it gave.
    #[test]
    fn a_real_holder_that_starts_slowly_is_waited_for() {
        let d = tempfile::tempdir().unwrap();
        let job = d.path().join("job");
        std::fs::create_dir(&job).unwrap();
        let slow = paddock_testkit::StandIn::new(d.path(), "slow-dev")
            .sleeps(Duration::from_secs(3))
            .stdout("none")
            .install()
            .unwrap();
        let err = acquire_with(&args(&d.path().join("ci"), &job), slow.program()).unwrap_err();
        assert!(err.text().contains("slots are busy"), "{}", err.text());
    }

    #[test]
    fn a_path_with_nothing_existing_in_it_is_taken_as_it_is() {
        assert_eq!(
            canonical_even_if_missing(Path::new("no-such-relative-path")).unwrap(),
            Path::new("no-such-relative-path")
        );
    }

    fn args(root: &Path, owner: &Path) -> AcquireArgs {
        AcquireArgs {
            max: 1,
            owner: owner.to_path_buf(),
            root: root.to_path_buf(),
            poll_ms: 20,
            max_hold_secs: 0,
            acquire_grace_ms: 50,
            key: None,
        }
    }

    #[test]
    fn a_program_that_cannot_start_is_a_failure_that_names_the_next_step() {
        let d = tempfile::tempdir().unwrap();
        let job = d.path().join("job");
        std::fs::create_dir(&job).unwrap();
        let err = acquire_with(&args(&d.path().join("ci"), &job), &d.path().join("no-such-dev")).unwrap_err();
        assert_eq!(err.exit, paddock_cli::Exit::Failure);
        assert!(err.text().contains("could not be started") && err.text().contains("dev binary"));
    }

    #[test]
    fn a_ci_home_that_cannot_be_created_is_reported_before_anything_starts() {
        let d = tempfile::tempdir().unwrap();
        let job = d.path().join("job");
        std::fs::create_dir(&job).unwrap();
        let file = d.path().join("a-file");
        std::fs::write(&file, "x").unwrap();
        let err = acquire_with(&args(&file.join("ci"), &job), &d.path().join("dev")).unwrap_err();
        assert!(err.text().contains("cannot be created") && err.text().contains("--root"));
    }

    /// A lock file that can't be looked at (a link to itself) is not one that is gone.
    #[cfg(unix)]
    #[test]
    fn the_end_of_a_job_says_when_its_lock_file_cannot_be_looked_at() {
        let d = tempfile::tempdir().unwrap();
        let file = FsLocks::new(d.path()).lock_file("s1".parse().unwrap());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let args = || CheckArgs {
            slot: "s1".into(),
            root: d.path().to_path_buf(),
            lock: None,
            token: None,
        };
        assert!(check(&args()).unwrap_err().message.contains("is gone"));
        std::os::unix::fs::symlink(&file, &file).unwrap();
        let why = check(&args()).unwrap_err().message;
        assert!(why.contains("still holds slot s1 is not known"), "{why}");
    }

    #[test]
    fn slot_errors_map_to_exit_kinds() {
        assert_eq!(failure(SlotError::Invalid("x".into())).exit, paddock_cli::Exit::Usage);
        assert_eq!(failure(SlotError::ReleaseTimeout("s1".into())).exit, paddock_cli::Exit::Failure);
    }
}

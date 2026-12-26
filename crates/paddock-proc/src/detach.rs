//! Starting a process that outlives its starter, optionally without the starter's handles ([`spawn_detached`],
//! [`spawn_detached_clearing_handles`]).
//!
//! A detached child that keeps a pipe the starter's parent gave it blocks that parent: the Gitea runner waits 10 s for a step's
//! pipe after the step ends, then ends every process of the step's job object (gitea/runner `internal/pkg/process/treekill.go`),
//! the detached child with it. Seen twice in `tools/paddock-dev` (the standard handles, then every handle: run 8019, jobs 37039
//! and 37040, where a second job took a slot whose holder had been ended). This is the one place that does it (rule 55).
//!
//! - **Unix:** `spawn_detached` leads a process group of its own (no Ctrl+C from the starter's terminal, a `killpg` reaches its
//!   tree). It does not close descriptors in the child: that needs a `pre_exec` hook, which forces fork+exec, and a fork carries
//!   copies of the process's descriptors until it execs. Rust opens its own descriptors close-on-exec; what is left are
//!   descriptors inherited from the starter's parent. The child closes those itself, first thing, with [`close_inherited`]
//!   (`close_range(3, ~0)` on Linux; elsewhere the open descriptors are read from `/dev/fd`; only when that fails does it count
//!   up to the descriptor limit). That also covers pipes a sibling thread's fork leaked on macOS (a pipe is not created
//!   close-on-exec atomically).
//! - **Windows:** `CreateProcessW` is called with handle inheritance on, so a child gets every inheritable handle of its parent,
//!   not only its standard handles. The runner's step pipe reaches a Rust starter as a plain inherited handle when it was started
//!   by another Rust program (std starts children with inheritance on, so the parent's own standard handles travel along beside
//!   the child's). [`spawn_detached_clearing_handles`] therefore clears the inherit flag of EVERY handle of this process
//!   ([`keep_handles_from_children`]); std makes the child's own stdio inheritable at the spawn, after that. The change is
//!   process-wide and stays, and it races any other thread that spawns a child or whose library does (std, WebView2): only a
//!   single-threaded program may use it. A multithreaded program uses [`spawn_detached`], which sets the flags only. The
//!   documented alternative, `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, is unstable in std (`CommandExt::spawn_with_attributes`,
//!   issue 114854). The flags differ on purpose, each as its callers already had them: [`spawn_detached`] sets
//!   `DETACHED_PROCESS | CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP`, the clearing variant `CREATE_NO_WINDOW |
//!   CREATE_NEW_PROCESS_GROUP`.
//!
//! **The environment.** A detached child lives on after the step or program that started it, and any process of the same user can read
//! a live process's environment (`/proc/<pid>/environ`). So the caller says what the child may see ([`DetachedEnv`]): a list of names, or
//! the session's environment less its credentials, with a reason. There is no default, and clippy forbids the raw ways to detach a child
//! (`CommandExt::process_group`, `CommandExt::creation_flags`) in the shared crates and the tools.

use std::ffi::OsString;
use std::process::{Child, Command};

/// What a detached child sees of this process's environment. Variables set on the command itself always reach it, and one removed there
/// never does.
///
/// It holds only for a child started through this module. Clippy forbids the raw flags that detach a child, and that is all it sees; a
/// plain `command(x).spawn()` whose `Child` is dropped, a shell's `&`, and direct calls of `posix_spawn`, `CreateProcessW` or `setsid` also
/// leave a process behind, with everything its starter had. Each caller has a test of what must arrive and what must not.
#[derive(Debug, Clone, Copy)]
pub enum DetachedEnv<'a> {
    /// Only these variables (usually [`crate::KEPT_ENV`] and what the program reads itself), the restricting ones
    /// ([`crate::RESTRICTING`]) and the marks by which a test or a scope finds and ends what it started.
    Only(&'a [&'a str]),
    /// Everything this process has but the variables that name themselves a credential ([`paddock_env::secret_names`]), for a program of
    /// the user's own session (an app's agent, a run of the developer's), with the reason. A credential the program needs is set on the
    /// command. Never for a helper of a CI step.
    Session(&'static str),
}

/// The marks an owner finds its processes by, kept for every detached child (ER-51): without them a helper started under a test or
/// in a scope outlives its owner. `RUNNER_TRACKING_ID` is the Gitea runner's: at a job's end it ends every process that has it (Linux and
/// macOS, ADR 0112). A scope's own marks ([`crate::scope::MARKER_PREFIX`]) are found by their prefix. None holds a secret.
const MARKS: [&str; 3] = [
    paddock_env::lifeline::VAR,
    "PADDOCK_REAPER_ID",
    "RUNNER_TRACKING_ID",
];

/// Gives `cmd` the environment `env` names, keeping what the caller set or removed on the command.
fn limit_env(cmd: &mut Command, env: DetachedEnv<'_>) {
    let names = match env {
        DetachedEnv::Only(names) => names,
        DetachedEnv::Session(why) => {
            log::debug!(Program = cmd.get_program().to_string_lossy().as_ref(), Reason = why; "A detached process gets the session's environment");
            let set: Vec<OsString> = cmd.get_envs().map(|(k, _)| k.to_os_string()).collect();
            for (name, _) in std::env::vars_os() {
                if !set.contains(&name)
                    && paddock_env::secret_names::is_secret_name(&name.to_string_lossy())
                {
                    cmd.env_remove(name);
                }
            }
            return;
        }
    };
    let own: Vec<(OsString, Option<OsString>)> = cmd
        .get_envs()
        .map(|(k, v)| (k.to_os_string(), v.map(OsString::from)))
        .collect();
    let scopes: Vec<String> = std::env::vars_os()
        .filter_map(|(k, _)| k.into_string().ok())
        .filter(|k| k.starts_with(crate::scope::MARKER_PREFIX))
        .collect();
    let keep: Vec<&str> = names
        .iter()
        .copied()
        .chain(MARKS)
        .chain(scopes.iter().map(String::as_str))
        .collect();
    crate::clean_env(cmd, &keep);
    for (name, value) in own {
        match value {
            Some(v) => cmd.env(name, v),
            None => cmd.env_remove(name),
        };
    }
}

/// Why [`spawn_detached`] did not start the child.
#[derive(Debug, thiserror::Error)]
pub enum DetachError {
    /// Not every handle of this process could be kept from the child (Windows, [`spawn_detached_clearing_handles`] only):
    /// starting it would leak one, and a leaked pipe ends the child with the step that started it. Nothing was started.
    #[error(
        "this process's handles could not be kept from the detached child ({0}), so it would be ended with its starter's step"
    )]
    Handles(#[source] std::io::Error),
    /// The operating system refused to start the program.
    #[error("{program} could not be started: {source}")]
    Spawn {
        /// The program that was to start.
        program: String,
        /// What the operating system said.
        #[source]
        source: std::io::Error,
    },
}

/// Windows creation flags of [`spawn_detached`]: no console at all, no window, its own process group.
#[cfg(windows)]
const DETACHED_FLAGS: u32 = 0x0000_0008 | crate::CREATE_NO_WINDOW | 0x0000_0200;

/// Windows creation flags of [`spawn_detached_clearing_handles`]: no window, its own process group (a console child; the CI slot
/// holder's flags since a7605e049).
#[cfg(windows)]
const CLEARING_FLAGS: u32 = crate::CREATE_NO_WINDOW | 0x0000_0200;

/// Starts `cmd` as a process that outlives this one: its own process group (Unix), or on Windows no console, no window and its
/// own process group. It changes nothing in this process, so it is safe from a multithreaded program. It does NOT keep this
/// process's inheritable handles from the child (Windows): use [`spawn_detached_clearing_handles`] where that matters and the
/// caller is single-threaded.
///
/// Build `cmd` with [`crate::command`] and set its arguments, working directory and standard streams first; `env` says what it sees of
/// this process's environment ([`DetachedEnv`]). The flags set here
/// replace any creation flags already on `cmd`. On Unix the started program should call [`close_inherited`] first.
///
/// # Errors
/// [`DetachError::Spawn`] when the program could not be started.
pub fn spawn_detached(cmd: &mut Command, env: DetachedEnv<'_>) -> Result<Child, DetachError> {
    #[cfg(windows)]
    detached_flags(cmd, DETACHED_FLAGS);
    start(cmd, env)
}

#[cfg(windows)]
#[expect(
    clippy::disallowed_methods,
    reason = "the one place that detaches a child"
)]
fn detached_flags(cmd: &mut Command, flags: u32) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(flags);
}

/// [`spawn_detached`], and on Windows first clears the inherit flag of every handle of this process ([`keep_handles_from_children`]),
/// so the child shares nothing with it but the standard streams `cmd` names. Fail closed: when the handles cannot all be kept
/// from it, nothing is started ([`DetachError::Handles`]). The creation flags are `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP`.
///
/// Precondition: the caller is single-threaded with respect to spawning, no other thread (or library, such as WebView2) starts a
/// process while this runs and none relies on an inheritable handle afterwards: the clear is process-wide and permanent.
///
/// # Errors
/// [`DetachError::Handles`] on Windows when a handle could not be made non-inheritable; [`DetachError::Spawn`] as for
/// [`spawn_detached`].
pub fn spawn_detached_clearing_handles(
    cmd: &mut Command,
    env: DetachedEnv<'_>,
) -> Result<Child, DetachError> {
    keep_handles_from_children().map_err(DetachError::Handles)?;
    #[cfg(windows)]
    detached_flags(cmd, CLEARING_FLAGS);
    start(cmd, env)
}

#[cfg_attr(
    unix,
    expect(
        clippy::disallowed_methods,
        reason = "the one place that detaches a child"
    )
)]
fn start(cmd: &mut Command, env: DetachedEnv<'_>) -> Result<Child, DetachError> {
    limit_env(cmd, env);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    crate::command::spawn_retrying(cmd).map_err(|source| DetachError::Spawn {
        program: cmd.get_program().to_string_lossy().into_owned(),
        source,
    })
}

/// The descriptor numbers (3 and above) in a listing of file names such as the entries of `/dev/fd`.
#[cfg(unix)]
pub fn parse_fd_listing<I, S>(names: I) -> Vec<i32>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut fds: Vec<i32> = names
        .into_iter()
        .filter_map(|n| n.as_ref().parse::<i32>().ok())
        .filter(|fd| *fd >= 3)
        .collect();
    fds.sort_unstable();
    fds.dedup();
    fds
}

/// The descriptors above 2 that were open when the process began, recorded by [`note_inherited`].
#[cfg(unix)]
static AT_ENTRY: std::sync::OnceLock<Vec<i32>> = std::sync::OnceLock::new();

/// Records which descriptors above 2 this process inherited. Call it as the first thing `main` does, before any file, pipe or
/// process of its own: [`close_inherited`] then closes exactly these and never one the process opened later (closing an owner's
/// descriptor under it makes std abort on its drop: "IO Safety violation: owned file descriptor already closed"). Only the first
/// call records. A descriptor the listing itself opened is closed again by the time the check below runs, so it is not recorded.
#[cfg(unix)]
pub fn note_inherited() {
    AT_ENTRY.get_or_init(|| open_among(listed_now()));
}

/// The open descriptors among the listed ones; without a listing each number up to the limit is asked, since "nothing was inherited" would
/// leave the caller's pipes open.
#[cfg(unix)]
#[allow(unsafe_code)] // fcntl(F_GETFD) asks whether a number is an open descriptor; it changes nothing
fn open_among(listed: std::io::Result<Vec<i32>>) -> Vec<i32> {
    // SAFETY: F_GETFD takes a plain integer and only reads the descriptor's flags.
    let open = |fd: &i32| unsafe { libc::fcntl(*fd as libc::c_int, libc::F_GETFD) } != -1;
    match listed {
        Ok(fds) => fds.into_iter().filter(open).collect(),
        Err(why) => {
            log::warn!("The open descriptors cannot be listed, so each number is asked: {why}");
            (3..limit_here()).filter(open).collect()
        }
    }
}

/// The descriptors above 2 that the system lists now, all or an error.
#[cfg(unix)]
fn listed_now() -> std::io::Result<Vec<i32>> {
    std::fs::read_dir("/dev/fd").and_then(listed_among)
}

/// [`listed_now`] over the entries: one that can't be read may be a descriptor, so it is the error of the whole.
#[cfg(unix)]
fn listed_among(
    entries: impl Iterator<Item = std::io::Result<std::fs::DirEntry>>,
) -> std::io::Result<Vec<i32>> {
    let names = entries
        .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect::<std::io::Result<Vec<_>>>()?;
    Ok(parse_fd_listing(names))
}

/// Nothing to record.
#[cfg(not(unix))]
pub fn note_inherited() {}

/// Closes every inherited descriptor above 2: those [`note_inherited`] recorded at the process's start, or, when it was never called,
/// every one open now (then the process must have opened none of its own yet).
#[cfg(unix)]
#[allow(unsafe_code)] // close(2) and close_range(2) on descriptors this process did not open itself
pub fn close_inherited() {
    if let Some(recorded) = AT_ENTRY.get() {
        recorded.iter().copied().for_each(close);
        return;
    }
    #[cfg(target_os = "linux")]
    {
        // SAFETY: close_range takes plain integers and closes only descriptors of this process.
        let done = unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) };
        if done == 0 {
            return;
        }
    }
    close_from_listing(listed_now());
}

/// Closes the listed descriptors, or counts up to the limit when there is no listing.
#[cfg(unix)]
fn close_from_listing(listed: std::io::Result<Vec<i32>>) {
    match listed {
        Ok(fds) => fds.into_iter().for_each(close),
        Err(why) => {
            log::warn!("The open descriptors cannot be listed, so each number is closed: {why}");
            close_up_to_the_limit();
        }
    }
}

/// The last resort when no listing of the open descriptors exists: every number up to the descriptor limit.
#[cfg(unix)]
fn close_up_to_the_limit() {
    (3..limit_here()).for_each(close);
}

/// [`descriptor_limit`] of this process.
#[cfg(unix)]
#[allow(unsafe_code)] // sysconf(3) only answers
fn limit_here() -> i32 {
    // SAFETY: sysconf has no preconditions.
    descriptor_limit(unsafe { libc::sysconf(libc::_SC_OPEN_MAX) })
}

/// How far to count: the system's limit, 1024 when it cannot say, never more than a million.
#[cfg(unix)]
pub fn descriptor_limit(reported: i64) -> i32 {
    if reported < 0 {
        1024
    } else {
        reported.min(1 << 20) as i32
    }
}

#[cfg(unix)]
#[allow(unsafe_code)] // see close_inherited
fn close(fd: i32) {
    // SAFETY: closing a number that is not open fails with EBADF; this process has opened no file of its own yet.
    unsafe {
        libc::close(fd as libc::c_int);
    }
}

/// Nothing to close.
#[cfg(not(unix))]
pub fn close_inherited() {}

/// The highest handle value [`keep_handles_from_children`] looks at. Handle values are multiples of 4 and a process's table
/// fills from the bottom; a holder's starter is a small process, so its inherited handles are far below this.
#[cfg(windows)]
const HANDLE_SCAN_LIMIT: usize = 1 << 20;

/// Stops every handle of this process from being inherited by children it starts later (Windows), and says how many were
/// inheritable. A child std starts afterwards still gets the stdio handles std makes for it at the spawn. `Err` when a handle
/// could not be changed, or not every handle was found below the scan limit ([`scan_handles`]): the caller must not start a
/// detached child then (it would keep that handle, a pipe the runner waits on).
#[cfg(windows)]
#[allow(unsafe_code)] // Win32 calls on this process's own handle table
pub fn keep_handles_from_children() -> std::io::Result<usize> {
    use windows_sys::Win32::Foundation::{
        GetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
    let mut count = 0u32;
    // SAFETY: GetCurrentProcess returns a pseudo handle; GetProcessHandleCount writes one u32.
    if unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    scan_handles(count, HANDLE_SCAN_LIMIT, |value| {
        let handle = value as HANDLE;
        let mut flags = 0u32;
        // SAFETY: GetHandleInformation only reads the entry; a value that names no handle fails and is skipped.
        if unsafe { GetHandleInformation(handle, &mut flags) } == 0 {
            return Ok(None);
        }
        if flags & HANDLE_FLAG_INHERIT == 0 {
            return Ok(Some(false));
        }
        // SAFETY: the handle is this process's own; clearing its inherit flag changes nothing else.
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Some(true))
    })
}

/// The scan of [`keep_handles_from_children`] over handle values 4, 8, ... up to `limit`, until `count` handles were seen.
/// `probe(value)` answers `None` for a value that names no handle, `Some(true)` for an inheritable handle it made non-inheritable,
/// `Some(false)` for one that was not inheritable. Fails closed: an error when a handle could not be changed, and when the limit is
/// reached before all `count` handles were seen (one of the missing ones may still be inheritable).
#[cfg_attr(not(windows), allow(dead_code))] // the scan is Windows-only; its tests run everywhere
fn scan_handles(
    count: u32,
    limit: usize,
    mut probe: impl FnMut(usize) -> std::io::Result<Option<bool>>,
) -> std::io::Result<usize> {
    let (mut seen, mut cleared) = (0u32, 0usize);
    let mut value = 4usize;
    while seen < count && value <= limit {
        match probe(value) {
            Ok(None) => {}
            Ok(Some(was_inheritable)) => {
                seen += 1;
                cleared += usize::from(was_inheritable);
            }
            Err(e) => {
                return Err(std::io::Error::new(
                    e.kind(),
                    format!("handle {value:#x} stays inheritable: {e}"),
                ));
            }
        }
        value += 4;
    }
    if seen < count {
        return Err(std::io::Error::other(format!(
            "only {seen} of this process's {count} handles were found up to {limit:#x}; one of the others may still be inheritable"
        )));
    }
    Ok(cleared)
}

/// Nothing to do: Unix children get only the descriptors they are given (the holder closes the rest, [`close_inherited`]).
#[cfg(not(windows))]
pub fn keep_handles_from_children() -> std::io::Result<usize> {
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_listing_that_breaks_off_is_no_shorter_listing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("7"), "").unwrap();
        let all = || std::fs::read_dir(dir.path()).unwrap();
        assert_eq!(listed_among(all()).unwrap(), [7]);
        let broken = all().chain([Err(std::io::Error::other("the disk"))]);
        assert!(listed_among(broken).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_listing_gives_the_open_descriptors_above_the_standard_three() {
        assert_eq!(
            parse_fd_listing(["0", "1", "2", "3", "17", "4", "x", "-1", "17", ""]),
            [3, 4, 17]
        );
        assert!(parse_fd_listing(Vec::<String>::new()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn the_descriptor_limit_is_bounded_and_has_a_default() {
        assert_eq!(
            (
                descriptor_limit(-1),
                descriptor_limit(256),
                descriptor_limit(i64::MAX)
            ),
            (1024, 256, 1 << 20)
        );
    }

    /// The child half of `the_last_resort_closes_inherited_descriptors`: opens a file, closes everything above 2 and checks.
    #[cfg(unix)]
    #[test]
    fn last_resort_child() {
        use std::os::fd::AsRawFd;
        let Ok(how) = std::env::var("PADDOCK_PROC_DETACH_CHILD") else {
            return;
        };
        let file = std::fs::File::open("/dev/null").unwrap();
        let fd = file.as_raw_fd();
        assert!(fd >= 3);
        if how == "no listing" {
            close_from_listing(Err(std::io::Error::other("no listing")));
        } else {
            close_inherited(); // nothing was noted at the start of this process
        }
        std::mem::forget(file); // already closed under it
        // SAFETY: fcntl(F_GETFD) only reads the descriptor's flags.
        #[allow(unsafe_code)]
        let still_open = unsafe { libc::fcntl(fd, libc::F_GETFD) } != -1;
        assert!(!still_open, "descriptor {fd} survived");
        println!("CHILD-OK");
    }

    #[cfg(unix)]
    #[test]
    fn the_last_resort_closes_inherited_descriptors() {
        for how in ["no listing", "nothing noted"] {
            // A test child of this very test binary.
            let out = crate::command(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "detach::tests::last_resort_child",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env("PADDOCK_PROC_DETACH_CHILD", how)
                .output()
                .unwrap();
            let said = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(said.contains("CHILD-OK"), "{how}: {said}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_system_listing_of_open_descriptors_is_readable_and_includes_the_standard_ones() {
        let names: Vec<String> = std::fs::read_dir("/dev/fd")
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().any(|n| n == "0") && names.iter().any(|n| n == "2"));
    }

    /// The scan stops once every handle was seen, counts the inheritable ones, and fails closed when the limit comes first or a
    /// handle cannot be changed (the count is injected; no handle table is read).
    #[test]
    fn the_handle_scan_fails_closed_when_it_cannot_see_or_change_every_handle() {
        // Handles at 8 (inheritable) and 16 (not); nothing else.
        let table = |v: usize| -> std::io::Result<Option<bool>> {
            Ok(match v {
                8 => Some(true),
                16 => Some(false),
                _ => None,
            })
        };
        assert_eq!(scan_handles(2, 64, table).unwrap(), 1);
        let mut looked = Vec::new();
        scan_handles(2, 64, |v| {
            looked.push(v);
            table(v)
        })
        .unwrap();
        assert_eq!(
            looked.last(),
            Some(&16),
            "the scan ends once both handles were seen"
        );
        let short = scan_handles(3, 64, table).unwrap_err();
        assert!(
            short
                .to_string()
                .contains("only 2 of this process's 3 handles"),
            "{short}"
        );
        assert!(
            scan_handles(2, 12, table).is_err(),
            "the limit came before the second handle"
        );
        let stuck = scan_handles(2, 64, |v| {
            if v == 8 {
                Err(std::io::Error::other("denied"))
            } else {
                table(v)
            }
        })
        .unwrap_err();
        assert!(
            stuck
                .to_string()
                .contains("handle 0x8 stays inheritable: denied"),
            "{stuck}"
        );
    }

    /// Changes the inherit flag of every handle of the test process: it needs nextest's one process per test (another test's
    /// child started meanwhile would get no inherited handles).
    #[test]
    fn handles_can_be_marked_non_inheritable_at_any_time() {
        keep_handles_from_children().unwrap();
    }

    /// An inheritable handle this process opened is no longer inheritable afterwards, and is counted. Changes every handle of the
    /// test process: it needs nextest's one process per test.
    #[cfg(windows)]
    #[test]
    #[allow(unsafe_code)] // Win32 calls on the test's own pipe handle
    fn an_inheritable_handle_is_no_longer_inheritable() {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::{
            GetHandleInformation, HANDLE_FLAG_INHERIT, SetHandleInformation,
        };
        let (_reader, writer) = std::io::pipe().unwrap();
        let h = writer.as_raw_handle();
        // SAFETY: the test's own open pipe handle.
        assert_ne!(
            unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) },
            0
        );
        assert!(keep_handles_from_children().unwrap() >= 1);
        let mut flags = 0u32;
        // SAFETY: as above; one u32 written.
        assert_ne!(unsafe { GetHandleInformation(h, &mut flags) }, 0);
        assert_eq!(flags & HANDLE_FLAG_INHERIT, 0);
    }

    /// A detached child leads a process group of its own (Unix) and is a live child the caller can end.
    #[cfg(unix)]
    #[test]
    #[allow(unsafe_code)] // getpgid on the pid of a child this test holds unreaped
    fn a_detached_child_leads_its_own_process_group() {
        let mut cmd = crate::command("sleep");
        cmd.arg("30")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null());
        let mut child = spawn_detached(&mut cmd, TEST_ENV).unwrap();
        let pid = child.id() as libc::pid_t;
        // SAFETY: getpgid reads the group of a pid; the child is held and not yet reaped, so the pid is its own.
        let group = unsafe { libc::getpgid(pid) };
        // SAFETY: getpgid(0) is this process's own group.
        let ours = unsafe { libc::getpgid(0) };
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(group, pid, "the child leads its own group");
        assert_ne!(group, ours);
    }

    const TEST_ENV: DetachedEnv<'static> = DetachedEnv::Only(crate::KEPT_ENV);

    /// The variables of [`NAMES`] a real detached child of this test binary has.
    fn seen_by_child(env: DetachedEnv<'_>, set: impl FnOnce(&mut Command)) -> Vec<String> {
        use std::io::Read;
        let mut cmd = crate::command(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "detach::tests::detached_child_half",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("PADDOCK_PROC_DETACH_SAY", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
        set(&mut cmd);
        let mut child = spawn_detached(&mut cmd, env).unwrap();
        let mut said = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut said)
            .unwrap();
        child.wait().unwrap();
        assert!(said.contains("DETACHED-OK"), "{said}");
        said.lines()
            .filter_map(|l| l.split_once("SEES ").map(|(_, n)| n.to_string()))
            .collect()
    }

    /// The names the child half reports when it has them.
    const NAMES: [&str; 7] = [
        "PADDOCK_DETACH_PLANTED_TOKEN",
        "PADDOCK_DETACH_LISTED",
        "PADDOCK_DETACH_OWN",
        "PADDOCK_DEV_DOWNLOAD",
        paddock_env::lifeline::VAR,
        "RUNNER_TRACKING_ID",
        "PADDOCK_SCOPE_1_2_3",
    ];

    /// A detached child sees the listed names, what its command sets, the restricting variables and the marks its owner ends it by,
    /// and nothing else of its starter: a planted credential does not reach it, and a listed name the command removed does not either.
    #[test]
    fn a_detached_child_sees_only_the_variables_it_was_given() {
        let mut env = paddock_testkit::env_lock();
        env.set("PADDOCK_DETACH_PLANTED_TOKEN", "planted-dummy");
        env.set("PADDOCK_DETACH_LISTED", "1");
        env.set("PADDOCK_DEV_DOWNLOAD", "0");
        env.set(paddock_env::lifeline::VAR, std::process::id().to_string());
        env.set("RUNNER_TRACKING_ID", "1");
        env.set("PADDOCK_SCOPE_1_2_3", "1");
        let mut keep = crate::KEPT_ENV.to_vec();
        keep.push("PADDOCK_DETACH_LISTED");
        let own = |c: &mut Command| {
            c.env("PADDOCK_DETACH_OWN", "1");
        };
        assert_eq!(seen_by_child(DetachedEnv::Only(&keep), own), NAMES[1..]);
        let removed = seen_by_child(DetachedEnv::Only(&keep), |c| {
            c.env_remove("PADDOCK_DETACH_LISTED");
        });
        assert_eq!(removed, NAMES[3..]);
        // A program of the session gets everything but the credential, and that one too when the caller sets it on the command (the
        // control: this child does report it when it has it).
        assert_eq!(
            seen_by_child(DetachedEnv::Session("a test"), own),
            NAMES[1..]
        );
        let given = seen_by_child(DetachedEnv::Session("a test"), |c| {
            own(c);
            c.env("PADDOCK_DETACH_PLANTED_TOKEN", "planted-dummy");
        });
        assert_eq!(given, NAMES);
    }

    /// The started program's standard output reaches the caller through the pipe `cmd` asked for.
    #[test]
    fn a_detached_child_keeps_the_streams_it_was_given() {
        use std::io::Read;
        let mut cmd = crate::command(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "detach::tests::detached_child_half",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("PADDOCK_PROC_DETACH_SAY", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
        let mut child = spawn_detached(&mut cmd, TEST_ENV).unwrap();
        let mut said = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut said)
            .unwrap();
        child.wait().unwrap();
        assert!(said.contains("DETACHED-OK"), "{said}");
    }

    /// The child half of `a_detached_child_keeps_the_streams_it_was_given`.
    #[test]
    fn detached_child_half() {
        if std::env::var_os("PADDOCK_PROC_DETACH_SAY").is_some() {
            println!("DETACHED-OK");
            for n in NAMES.iter().filter(|n| std::env::var_os(n).is_some()) {
                println!("SEES {n}");
            }
        }
    }

    /// A program that does not exist is a typed error that names it; nothing is left running.
    #[test]
    fn a_missing_program_is_a_spawn_error_naming_it() {
        let mut cmd = crate::command("paddock-proc-no-such-program");
        match spawn_detached(&mut cmd, TEST_ENV) {
            Err(DetachError::Spawn { program, .. }) => {
                assert_eq!(program, "paddock-proc-no-such-program")
            }
            other => panic!("expected a spawn error, got {other:?}"),
        }
    }

    /// The clearing variant starts the child too and keeps the streams it was given.
    #[test]
    fn the_clearing_variant_starts_a_child_with_its_streams() {
        use std::io::Read;
        let mut cmd = crate::command(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "detach::tests::detached_child_half",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("PADDOCK_PROC_DETACH_SAY", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
        let mut child = spawn_detached_clearing_handles(&mut cmd, TEST_ENV).unwrap();
        let mut said = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut said)
            .unwrap();
        child.wait().unwrap();
        assert!(said.contains("DETACHED-OK"), "{said}");
    }

    /// "Nothing was inherited" would leave the caller's pipe open for as long as this process lives.
    #[cfg(unix)]
    #[test]
    fn without_a_listing_the_open_descriptors_are_found_one_by_one() {
        use std::os::fd::AsRawFd;
        let own = std::fs::File::open("/dev/null").unwrap();
        let found = open_among(Err(std::io::Error::other("no /dev/fd")));
        assert!(found.contains(&own.as_raw_fd()), "{found:?}");
        assert!(!found.contains(&(limit_here() - 1)), "only open ones");
    }

    /// A descriptor the process opened itself, before `close_inherited`, must stay open: closing it under its owner makes std abort the
    /// process on the drop ("IO Safety violation: owned file descriptor already closed"; the slot holder, 18 of 200 stress iterations once
    /// its start check opened one). The probe runs in a child of this test binary, because closing every descriptor above 2 would also
    /// close the harness's own.
    #[cfg(unix)]
    #[test]
    fn a_descriptor_the_process_opened_itself_survives_close_inherited() {
        use std::os::fd::IntoRawFd;
        const PROBE: &str = "PADDOCK_CLOSE_INHERITED_PROBE";
        if std::env::var_os(PROBE).is_some() {
            // Open when the process notes what it was given, so it is one of those, and nobody here owns it.
            let given = std::fs::File::open("/dev/null")
                .expect("open")
                .into_raw_fd();
            probe_prelude();
            let own = std::fs::File::open("/dev/null").expect("open");
            close_inherited();
            assert!(open_among(Ok(vec![given])).is_empty(), "given and kept");
            own.metadata()
                .expect("the process's own descriptor is still open");
            drop(own);
            println!("probe-ok");
            return;
        }
        let me = std::env::current_exe().expect("exe");
        let out = crate::command::command(me)
            .args([
                "--exact",
                "detach::tests::a_descriptor_the_process_opened_itself_survives_close_inherited",
                "--nocapture",
            ])
            .env(PROBE, "1")
            .output()
            .expect("the probe starts");
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success() && text.contains("probe-ok"), "{text}");
    }

    /// What the probe does first thing, as `main` does.
    #[cfg(unix)]
    fn probe_prelude() {
        note_inherited();
    }
}

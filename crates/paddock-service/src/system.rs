//! The real [`System`]: helper programs through `paddock-proc` (no console window, a timeout that ends the whole tree,
//! bounded output), files through `paddock-env`'s atomic write.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]

use crate::port::{Output, RunError, System, heard};
use paddock_env::{EnvError, RepeatedFailure, There, there};
use paddock_proc::{Limits, Outcome};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long one helper call may take (`launchctl` and `systemctl` answer in well under a second; a hung one must not
/// hang a repair).
pub const HELPER_TIMEOUT: Duration = Duration::from_secs(30);
/// The most output kept from one helper call.
pub const MAX_HELPER_OUTPUT: usize = 256 * 1024;
/// The largest registration file read back.
pub const MAX_FILE: u64 = 1024 * 1024;

/// The OS itself.
#[derive(Debug)]
pub struct RealSystem {
    timeout: Duration,
    /// Why the last program could not be looked at.
    unread: RepeatedFailure,
}

impl Default for RealSystem {
    fn default() -> Self {
        Self {
            timeout: HELPER_TIMEOUT,
            unread: RepeatedFailure::default(),
        }
    }
}

impl RealSystem {
    /// The OS with the default helper timeout.
    pub fn new() -> Self {
        Self::default()
    }

    /// Another helper timeout.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

/// The call of `program`, found at `at`. `heard` knows systemctl by its words, so it is told not to translate them: `LC_ALL` wins over every
/// other setting but `LANGUAGE`. `C.UTF-8` keeps a name with other letters readable; a system without it takes `C`.
fn helper(program: &str, at: &Path, args: &[&str]) -> std::process::Command {
    let mut cmd = paddock_proc::command(at);
    cmd.args(args);
    if program == crate::paths::SYSTEMCTL {
        cmd.env("LC_ALL", "C.UTF-8").env_remove("LANGUAGE");
    }
    cmd
}

/// What `out` of `program` says. A text that isn't whole is no answer: what is missing could be what decides.
pub(crate) fn said(program: &str, out: &paddock_proc::Output) -> Result<Output, RunError> {
    if out.outcome == Outcome::TimedOut {
        return Err(RunError::TimedOut(program.to_string()));
    }
    let whole = |printed: paddock_proc::Printed| {
        let text = printed.text();
        text.map_err(|cut| RunError::NoReply(cut.to_string()))
    };
    let (stdout, stderr) = (whole(out.stdout())?, whole(out.stderr())?);
    // Without `stop_on_cap` a run only ends by exiting.
    let code = if let Outcome::Exited(status) = out.outcome {
        status.code()
    } else {
        None
    };
    heard(
        program,
        Output {
            code,
            stdout,
            stderr,
        },
    )
}

/// The error of a write with the kind that the system gave, so a caller can tell missing rights from a full disk.
fn with_its_kind(e: EnvError) -> std::io::Error {
    let kind = match &e {
        EnvError::Io { source, .. } => source.kind(),
        EnvError::InvalidApp(_)
        | EnvError::NoHome(_)
        | EnvError::NewerVersion { .. }
        | EnvError::ReadOnly { .. }
        | EnvError::NotAnObject
        | EnvError::Serialize(_) => std::io::ErrorKind::Other,
    };
    std::io::Error::new(kind, e)
}

impl System for RealSystem {
    fn run(&mut self, program: &str, args: &[&str]) -> Result<Output, RunError> {
        let resolved = crate::privileged::system_tool(program).map_err(|e| {
            RunError::NotStarted(format!("{program}: the system folder is unknown: {e}"))
        })?;
        let cmd = helper(program, resolved.as_ref(), args);
        let out =
            paddock_proc::run_bounded(cmd, Limits::new(self.timeout).max_output(MAX_HELPER_OUTPUT))
                .map_err(|e| RunError::NotStarted(format!("{program}: {e}")))?;
        said(program, &out)
    }

    fn spawn(&mut self, program: &Path, args: &[String]) -> Result<(), String> {
        let mut cmd = paddock_proc::command(program);
        cmd.args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        // Detached on purpose: the agent outlives the app that registered it and runs until log-out. At the next log-in the OS starts it
        // with the session's variables; here it gets the app's, which may hold more (a terminal's), less what names itself a credential.
        let env = paddock_proc::DetachedEnv::Session(
            "the agent runs in the user's session until log-out",
        );
        paddock_proc::spawn_detached(&mut cmd, env)
            .map(drop)
            .map_err(|e| e.to_string())
    }

    fn read(&mut self, path: &Path) -> std::io::Result<String> {
        let mut text = String::new();
        std::fs::File::open(path)?
            .take(MAX_FILE)
            .read_to_string(&mut text)?;
        Ok(text)
    }

    fn write(&mut self, path: &Path, text: &str) -> std::io::Result<()> {
        paddock_env::write_atomic(path, text.as_bytes(), false).map_err(with_its_kind)
    }

    fn write_private(&mut self, path: &Path, text: &str) -> std::io::Result<()> {
        paddock_env::write_atomic(path, text.as_bytes(), true).map_err(with_its_kind)
    }

    fn remove(&mut self, path: &Path) -> std::io::Result<()> {
        std::fs::remove_file(path)
    }

    fn is_program(&mut self, path: &Path) -> Option<bool> {
        let found = match there(path.metadata()) {
            There::Yes(m) => m.is_file() && m.len() > 0,
            There::No => false,
            There::NotKnown(why) => {
                let why = format!(
                    "whether {} is a program is not known: {why}",
                    path.display()
                );
                if self.unread.note(&why) {
                    log::warn!("{why}");
                }
                return None;
            }
        };
        self.unread.over();
        Some(found)
    }

    fn pause(&mut self, how_long: Duration) {
        std::thread::sleep(how_long);
    }

    fn cpu_time(&mut self, pid: u32) -> Option<Duration> {
        paddock_proc::ProcessId::of(pid).and_then(paddock_proc::tree_cpu_time)
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "production read: the service's facts about a process, never a verdict on one read"
    )]
    fn run_state(&mut self, pid: u32) -> paddock_proc::RunState {
        paddock_proc::ProcessId::of(pid)
            .map_or(paddock_proc::RunState::Unknown, paddock_proc::run_state)
    }
}

/// Copies `exe` to `<data>/bin/<file name>` (atomically, executable) and returns the copy: an AppImage's own files
/// disappear when it closes, so a unit must not point into its mount.
pub fn stable_copy(exe: &Path, data_dir: &Path) -> std::io::Result<PathBuf> {
    let name = exe.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the program has no file name",
        )
    })?;
    let bin = data_dir.join("bin");
    std::fs::create_dir_all(&bin)?;
    let target = bin.join(name);
    let bytes = std::fs::read(exe)?;
    paddock_env::write_atomic_created(&target, &bytes, &mut |tmp| {
        let f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o755))?;
        }
        Ok(f)
    })?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    /// The kind says whether rights were missing, and the text says where.
    #[cfg(unix)]
    #[test]
    fn a_refused_write_says_that_it_was_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let shut = dir.path().join("shut");
        std::fs::create_dir(&shut).unwrap();
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o500)).unwrap();
        if std::fs::write(shut.join("probe"), "x").is_ok() {
            paddock_testkit::not_measured!(
                "this user may write in every folder, so none can be shut",
                "Run it as a user without administrator rights."
            );
        }
        let mut sys = RealSystem::new();
        let file = shut.join("job.plist");
        for refused in [sys.write(&file, "x"), sys.write_private(&file, "x")] {
            let e = refused.unwrap_err();
            assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied, "{e}");
            assert!(e.to_string().contains("job.plist"), "{e}");
        }
        // Another reason keeps its own kind: here a file stands where the folder should be.
        std::fs::write(dir.path().join("file"), "x").unwrap();
        let e = sys
            .write(&dir.path().join("file").join("job.plist"), "x")
            .unwrap_err();
        assert_ne!(e.kind(), std::io::ErrorKind::PermissionDenied, "{e}");
    }

    #[cfg(unix)]
    #[test]
    fn a_private_write_is_owner_only() {
        // Only the private file is asserted: a plain write's mode follows the process umask.
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let private = dir.path().join("job.plist");
        let mut sys = RealSystem::new();
        sys.write_private(&private, "x").unwrap();
        let mode = std::fs::metadata(&private).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(sys.read(&private).unwrap(), "x");
    }

    use super::*;

    /// The agent started after "start at log-in" is switched on gets the user's variables and the app's arguments, and no credential. Only
    /// a stand-in is started and nothing is registered, so this runs on every system, with Windows' real creation flags there.
    #[test]
    fn the_started_agent_gets_the_session_and_no_credential() {
        let d = tempfile::tempdir().unwrap();
        let agent = paddock_testkit::StandIn::new(d.path(), "agent")
            .records_env(&["SERVICE_TEST_PLANTED_TOKEN", "SERVICE_TEST_SETTING"])
            .install()
            .unwrap();
        let mut env = paddock_testkit::env_lock();
        env.set("SERVICE_TEST_PLANTED_TOKEN", "planted-dummy");
        env.set("SERVICE_TEST_SETTING", "1");
        RealSystem::new()
            .spawn(agent.program(), &["run".to_string()])
            .unwrap();
        let call = paddock_testkit::wait::wait_for("the stand-in agent's record", || {
            agent.invocations().ok()?.into_iter().next()
        });
        assert_eq!(call.args, ["run"]);
        let seen: Vec<_> = call
            .env
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_deref()))
            .collect();
        assert_eq!(
            seen,
            [
                ("SERVICE_TEST_PLANTED_TOKEN", None),
                ("SERVICE_TEST_SETTING", Some("1"))
            ]
        );
        // Windows keeps the folder while the stand-in still runs: it has gone when the folder can be deleted.
        let folder = d.keep();
        paddock_testkit::wait::wait_for("the stand-in to end and its folder to go", || {
            std::fs::remove_dir_all(&folder).ok()
        });
    }

    #[cfg(unix)]
    #[test]
    fn helpers_report_their_output_and_a_hung_one_is_stopped() {
        let mut s = RealSystem::new();
        let o = s
            .run("/bin/sh", &["-c", "echo hi; echo oops >&2; exit 3"])
            .unwrap();
        assert_eq!(
            (o.code, o.stdout.trim(), o.stderr.trim()),
            (Some(3), "hi", "oops")
        );
        let mut quick = RealSystem::new().with_timeout(Duration::from_millis(300));
        assert!(matches!(
            quick.run("/bin/sh", &["-c", "sleep 30"]),
            Err(RunError::TimedOut(_))
        ));
        assert!(matches!(
            s.run("/nonexistent/helper", &[]),
            Err(RunError::NotStarted(_))
        ));
        // Ended by a signal: it says nothing about its work.
        assert!(matches!(
            s.run("/bin/sh", &["-c", "echo done; kill -9 $$"]),
            Err(RunError::NoReply(_))
        ));
    }

    #[test]
    fn what_a_helper_said_only_in_part_is_no_reply() {
        let run = |stdout, stderr| {
            let done = Outcome::Exited(std::process::ExitStatus::default());
            paddock_proc::Output::fake(done, stdout, stderr)
        };
        let table = [
            (run("on", "a word"), None),
            (run("o", "").cut_stdout(), Some("standard output")),
            (run("on", "a w").cut_stderr(), Some("error output")),
            (
                run("", "").cut_stdout().cut_stderr(),
                Some("standard output"),
            ),
        ];
        for (out, missing) in table {
            match (said("reg", &out), missing) {
                (Ok(o), None) => assert_eq!((o.stdout.trim(), o.stderr.trim()), ("on", "a word")),
                (Err(RunError::NoReply(why)), Some(part)) => {
                    assert!(why.contains(part) && why.contains("more than"), "{why}");
                }
                (got, _) => panic!("{out:?}: {got:?}"),
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn systemctl_answers_untranslated_whatever_language_the_caller_uses() {
        let mut env = paddock_testkit::env_lock();
        env.set("LC_ALL", "de_DE.UTF-8");
        env.set("LANGUAGE", "de");
        let says = |program| {
            let args = ["-c", "echo \"$LC_ALL:$LANGUAGE\""];
            let cmd = helper(program, Path::new("/bin/sh"), &args);
            let out = paddock_proc::run_bounded(cmd, Limits::new(Duration::from_secs(20))).unwrap();
            out.stdout().text().unwrap().trim().to_string()
        };
        assert_eq!(says(crate::paths::SYSTEMCTL), "C.UTF-8:");
        assert_eq!(says(crate::paths::LAUNCHCTL), "de_DE.UTF-8:de");
    }

    #[cfg(unix)]
    #[test]
    fn a_helper_that_prints_more_than_a_pipe_holds_is_read_while_it_runs() {
        // More than the 64 KiB a pipe buffers. Read only after the exit, the helper would block and time out.
        let mut s = RealSystem::new().with_timeout(Duration::from_secs(20));
        let o = s
            .run("/bin/sh", &["-c", "head -c 200000 /dev/zero | tr '\\0' a"])
            .unwrap();
        assert_eq!((o.code, o.stdout.len()), (Some(0), 200_000));
        // More than is kept: the part that is there is no answer, although the helper ended well.
        let cut = s.run("/bin/sh", &["-c", "head -c 300000 /dev/zero | tr '\\0' a"]);
        assert!(matches!(cut, Err(RunError::NoReply(_))), "{cut:?}");
    }

    #[test]
    fn the_cpu_time_and_run_state_of_a_process_are_read_by_identity_and_a_missing_one_is_not_known()
    {
        let mut sys = RealSystem::new();
        // Only this test process is looked at (read-only).
        assert!(sys.cpu_time(std::process::id()).is_some());
        assert_eq!(sys.cpu_time(u32::MAX), None);
        // Windows reads no run state of a process (`cpu_sample` has `stopped: None`), so there it is not known.
        let own = if cfg!(windows) {
            paddock_proc::RunState::Unknown
        } else {
            paddock_proc::RunState::Running
        };
        assert_eq!(sys.run_state(std::process::id()), own);
        assert_eq!(sys.run_state(u32::MAX), paddock_proc::RunState::Unknown);
    }

    #[test]
    fn files_are_written_atomically_read_back_and_removed() {
        let d = tempfile::tempdir().unwrap();
        let mut s = RealSystem::default();
        let f = d.path().join("LaunchAgents").join("x.plist");
        s.write(&f, "one").unwrap();
        s.write(&f, "two").unwrap();
        assert_eq!(s.read(&f).unwrap(), "two");
        assert_eq!(s.is_program(&f), Some(true));
        s.remove(&f).unwrap();
        assert_eq!(
            s.remove(&f).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        assert_eq!(s.is_program(&f), Some(false));
        std::fs::write(&f, "").unwrap();
        assert_eq!(
            s.is_program(&f),
            Some(false),
            "an empty build placeholder is no program"
        );
        assert_eq!(
            s.is_program(d.path()),
            Some(false),
            "a folder is no program"
        );
        #[cfg(unix)]
        {
            // A link to itself: the look fails for an administrator too.
            let round = d.path().join("round");
            std::os::unix::fs::symlink(&round, &round).unwrap();
            assert_eq!(s.is_program(&round), None);
        }
        s.pause(Duration::ZERO);
        assert!(s.spawn(&d.path().join("missing-program"), &[]).is_err());
    }

    #[test]
    fn an_appimage_gets_a_stable_executable_copy() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("pitwall-server");
        std::fs::write(&src, b"one").unwrap();
        let copy = stable_copy(&src, &d.path().join("data")).unwrap();
        assert_eq!(copy, d.path().join("data/bin/pitwall-server"));
        assert_eq!(std::fs::read(&copy).unwrap(), b"one");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777,
                0o755
            );
        }
        std::fs::write(&src, b"two").unwrap();
        stable_copy(&src, &d.path().join("data")).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"two");
        assert!(stable_copy(&d.path().join("missing"), &d.path().join("data")).is_err());
        assert!(stable_copy(Path::new("/"), &d.path().join("data")).is_err());
    }
}

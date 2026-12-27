//! Real processes under a deadline: nothing here can hang a test run, and nothing is left behind.
#![allow(dead_code)]

use paddock_proc::command;
use paddock_proc::{Supervised, guardian};
use paddock_testkit::{TestCommand, process::PrivateGuard};
use std::path::{Path, PathBuf};
use std::process::{ChildStderr, ChildStdin, ChildStdout, ExitStatus, Stdio};
use std::time::Duration;

pub const BIN: &str = env!("CARGO_BIN_EXE_run");
/// Every wait in the tests is bounded by the shared hang detector (user decision 711).
pub use paddock_testkit::HANG_GUARD;

/// Not a test of its own: this program as the guard of what its tests start ([`Held`]).
#[test]
fn guardian_entry() {
    guardian::serve_if_guardian();
}

/// A program that ends with the test, also when the test is killed and no clean-up of it runs (a test run that is stopped from outside).
pub struct Held {
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
    child: Supervised,
    /// Its private folders, removed after it has ended.
    _private: PrivateGuard,
}

impl Held {
    pub fn start(command: TestCommand) -> Held {
        guardian::enable_in_test_binary("procutil::guardian_entry");
        let (command, private) = command.into_parts();
        let mut child = Supervised::spawn(command).expect("it starts");
        Held {
            stdin: child.take_stdin(),
            stdout: child.take_stdout(),
            stderr: child.take_stderr(),
            child,
            _private: private,
        }
    }

    pub fn id(&self) -> u32 {
        self.child.process().expect("its start time is read").pid()
    }

    pub fn ended(&mut self) -> Option<ExitStatus> {
        self.child.exit_status()
    }

    pub fn kill(&mut self) {
        drop(self.child.kill());
    }
}

/// A child that is killed (and reaped) when dropped, so a failing test leaves no process behind.
pub struct Guard {
    pub child: Held,
    pub label: String,
}

impl Guard {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Waits for the exit within `limit` (the kit's poll); None on timeout.
    pub fn wait(&mut self, limit: Duration) -> Option<std::process::ExitStatus> {
        paddock_testkit::poll_for(limit, || self.child.ended())
    }

    /// What the run has said on its errors; for the message of a failed check, once it has ended.
    pub fn said(&mut self) -> String {
        use std::io::Read;
        let mut said = String::new();
        if let Some(errors) = &mut self.child.stderr
            && let Err(why) = errors.read_to_string(&mut said)
        {
            said.push_str(&format!("(its errors cannot be read: {why})"));
        }
        said
    }

    pub fn finish(&mut self) -> std::process::ExitStatus {
        self.wait(HANG_GUARD)
            .unwrap_or_else(|| panic!("{} did not finish within {HANG_GUARD:?}", self.label))
    }
}

/// Polls `cond` until it holds, at most [`HANG_GUARD`]: the kit's wait.
pub use paddock_testkit::wait_until;

/// A scratch world: the state folder, a flag file, an output file, a home folder.
pub struct World {
    pub dir: tempfile::TempDir,
    /// What every path of it begins with.
    base: PathBuf,
}

/// Makes the folder `target` reachable as `link` too; on Windows by a junction, which needs no right.
pub fn link_folder(target: &Path, link: &Path) {
    std::fs::create_dir_all(target).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let mut c = TestCommand::new("cmd");
        // With `\` alone: `mklink` takes what follows a `/` for a switch.
        let [link, target] = [link, target].map(|p| p.components().collect::<PathBuf>());
        let out = c.args(["/C", "mklink", "/J"]).arg(link).arg(target);
        let out = out.output().unwrap();
        assert!(out.status.success(), "{out:?}");
    }
}

/// A test that ends, by a panic too, releases every holder of its world and shows that none is left: nothing started with this world's
/// folder in its command line may outlive it (ER-14, ER-51). A survivor is ended by its identity and fails the test.
impl Drop for World {
    fn drop(&mut self) {
        self.release();
        let dir = self.dir.path().to_path_buf();
        let gone = paddock_testkit::poll_until_within(HANG_GUARD, || leaked_in(&dir).is_empty());
        let left = if gone { Vec::new() } else { leaked_in(&dir) };
        if left.is_empty() {
            return;
        }
        for id in &left {
            paddock_proc::end(*id);
        }
        let msg = format!(
            "test left {} process(es) running that mention {}",
            left.len(),
            dir.display()
        );
        if std::thread::panicking() {
            eprintln!("{msg}");
        } else {
            panic!("{msg}");
        }
    }
}

impl World {
    pub fn new() -> World {
        let dir = tempfile::tempdir().expect("tempdir");
        let base = dir.path().to_path_buf();
        World { dir, base }
    }
    /// The same behind a link, as `/tmp`, `/var` on macOS or a home on another disk is: each folder has two spellings.
    pub fn linked() -> World {
        let mut w = World::new();
        let base = w.path("linked");
        link_folder(&w.path("place"), &base);
        w.base = base;
        w
    }
    pub fn root(&self) -> PathBuf {
        let p = self.path("state");
        let _ = std::fs::create_dir_all(&p);
        p
    }
    /// `name` in this world, written with `/` and with the separators of the system.
    pub fn path(&self, name: &str) -> PathBuf {
        paddock_testkit::path::under(&self.base, name)
    }
    pub fn out(&self) -> String {
        std::fs::read_to_string(self.path("out")).unwrap_or_default()
    }
    pub fn out_words(&self) -> Vec<String> {
        self.out().split_whitespace().map(String::from).collect()
    }
    pub fn flag(&self) -> PathBuf {
        self.path("flag")
    }
    pub fn release(&self) {
        let _ = std::fs::write(self.flag(), "");
    }
    /// How many runs of this world go on now, by their entries in the folder of running steps.
    pub fn running(&self) -> usize {
        let entries = paddock_testkit::path::files_below(self.root().join("running"));
        entries.unwrap().len()
    }
    pub fn read(&self, p: impl AsRef<Path>) -> String {
        std::fs::read_to_string(p).unwrap_or_default()
    }
}

/// Everything below `dir`, as path and text. The programs of the world may still work there.
pub fn below(dir: &Path) -> Vec<(PathBuf, String)> {
    let all = paddock_testkit::path::contents_below(dir).unwrap();
    all.into_iter()
        .map(|(path, bytes)| (path, String::from_utf8_lossy(&bytes).into_owned()))
        .collect()
}

/// The shell loop every test holder runs, written once: it waits for the file named by `$<var>` and ends on its own when the flag's
/// folder is gone (the test's temp folder was deleted, so the flag can never appear) or after `${HOLD_MAX:-3000}` polls of 0.1 s
/// (at least 5 minutes; the slowest `run` test takes under 30 s, 40 s is the longest wait, ER-12). A holder that nobody released
/// (a test that panicked) ended up polling for ever with parent pid 1. Afterwards `[ -e <flag> ]` tells released from given up.
#[macro_export]
macro_rules! wait_flag_loop {
    ($flag:literal, $dir:literal) => {
        concat!(
            r#"hold_n=0; while [ ! -e ""#,
            $flag,
            r#"" ] && [ -d ""#,
            $dir,
            r#"" ] && [ "$hold_n" -lt "${HOLD_MAX:-3000}" ]; do sleep 0.1; hold_n=$((hold_n+1)); done"#
        )
    };
}

/// The command a holder runs: waits for the flag file (see [`wait_flag_loop`]), then appends its name to the output file; a holder that
/// gave up writes nothing.
pub const HOLD: &str = concat!(
    crate::wait_flag_loop!("$0", "${0%/*}"),
    r#"; [ -e "$0" ] && echo "$2" >> "$1""#
);

/// The processes of other tests or of the machine never match: the marker is this world's own folder name, unique to the run.
/// Identities (pid plus start time), never bare pids (rule 53).
pub fn leaked_in(dir: &Path) -> Vec<paddock_proc::ProcessId> {
    paddock_proc::processes_mentioning(&dir.to_string_lossy())
        .expect("the process table can be read")
}

/// Base environment of a test run: a private state folder, a private home. `TestCommand`
/// starts from an empty environment, so no `DEVKIT_RUN_*`, `CI` or `CARGO_TARGET_DIR` of the machine reaches the child (no deny-list).
pub fn base_env(c: &mut TestCommand, w: &World) {
    c.env("DEVKIT_RUN_DIR", w.root())
        // The world's home and every per-user folder derived from it, set together: testkit's command sandbox names its own (XDG_*,
        // APPDATA, ...), and `run` reads XDG_STATE_HOME and XDG_CONFIG_HOME before HOME on Linux, so a HOME alone left the
        // sandbox's folders in force there (run 9143, places tests on the Linux runner).
        .env("HOME", w.path("home"))
        .env("USERPROFILE", w.path("home"))
        .env("XDG_STATE_HOME", w.path("home/.local/state"))
        .env("XDG_CONFIG_HOME", w.path("home/.config"))
        .env("XDG_DATA_HOME", w.path("home/.local/share"))
        .env("XDG_CACHE_HOME", w.path("home/.cache"))
        .env("APPDATA", w.path("home/AppData/Roaming"))
        .env("LOCALAPPDATA", w.path("home/AppData/Local"))
        .env("CARGO_HOME", w.path("home/.cargo"))
        // The run logs go to the world's own dev-targets folder, never the machine's (ER-14).
        .env("DEVKIT_RUN_LOGS", w.path("dev-targets/runs"))
        .stdin(Stdio::null());
}

/// Starts `run <args>` in the world.
pub fn run(w: &World, args: &[&str]) -> Guard {
    run_env(w, args, &[])
}

pub fn run_env(w: &World, args: &[&str], env: &[(&str, &str)]) -> Guard {
    run_in(w, None, args, env)
}

/// Like `run_env`, in the folder `cwd`.
pub fn run_in(w: &World, cwd: Option<&Path>, args: &[&str], env: &[(&str, &str)]) -> Guard {
    let mut c = TestCommand::new(BIN);
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    base_env(&mut c, w);
    c.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in env {
        if *v == UNSET {
            c.env_remove(k);
        } else {
            c.env(k, v);
        }
    }
    Guard {
        child: Held::start(c),
        label: format!("run {args:?}"),
    }
}

/// As a value in the `env` of [`run_in`]: the variable is removed from `run`'s environment instead of set.
pub const UNSET: &str = "\u{0}unset";

/// Runs `run <args>` to the end and returns (exit code, stdout, stderr).
pub fn run_out(w: &World, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
    run_out_in(w, None, args, env)
}

/// Like `run_out`, in the folder `cwd`.
pub fn run_out_in(
    w: &World,
    cwd: Option<&Path>,
    args: &[&str],
    env: &[(&str, &str)],
) -> (i32, String, String) {
    let mut g = run_in(w, cwd, args, env);
    let st = g.finish();
    let mut o = String::new();
    let mut e = String::new();
    use std::io::Read;
    if let Some(mut s) = g.child.stdout.take() {
        let _ = s.read_to_string(&mut o);
    }
    if let Some(mut s) = g.child.stderr.take() {
        let _ = s.read_to_string(&mut e);
    }
    (st.code().unwrap_or(-1), o, e)
}

/// `run NAME -- sh -c HOLD FLAG OUT NAME`
pub fn hold_args<'a>(name: &'a str, flag: &'a str, out: &'a str) -> Vec<&'a str> {
    vec![name, "--", "sh", "-c", HOLD, flag, out, name]
}

/// `run NAME -- sh -c 'echo NAME >> OUT' OUT`
pub fn echo_args<'a>(name: &'a str, out: &'a str) -> Vec<&'a str> {
    vec![name, "--", "sh", "-c", r#"echo "$1" >> "$0""#, out, name]
}

/// A process that has already ended: its (now free) pid.
pub fn dead_pid() -> u32 {
    let mut c = command("sh")
        .args(["-c", "exit 0"])
        .spawn()
        .expect("spawn sh");
    let pid = c.id();
    let _ = c.wait();
    pid
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        // clock: data — the time of day written into a planted entry
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

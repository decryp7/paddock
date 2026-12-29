//! The `./dev` toolchain install lock (`toolchain_lock` and the functions it uses) keeps a live owner's lock and takes a dead one
//! (user decision 194, package P6 of the reviewed ADR 0136; reproductions of its case E11 and its review findings 1 to 4).
//!
//! The script under test is the real `./dev`: its functions are cut out of it by their own first line and the next line that is exactly
//! `}`, so the tests read what ships (ER-42: no copy to drift). Nothing here touches the real `RUSTUP_HOME`, `HOME` or `rustup`: the
//! lock sits in a temporary folder that stands in for `RUSTUP_HOME`; "live" and "other" processes are children this test starts and
//! ends by their handles (ER-51). A wait for a live owner has no end of its own, so the tests' own `sleep` counts the rounds and gives up
//! (`NAPS`); nothing waits for a guessed time (ER-12). A "taker" that must be live while another judges is a real `sh` that signals through a fifo.
//!
//! Record format under test (`$lock/owner`): line 1 the owner's pid, line 2 its start stamp in local time (as before, for an older
//! `./dev`), line 3 `flock` (the owner holds the kernel lock) or `mkdir` (it does not), line 4 the start stamp read under
//! `TZ=UTC LC_ALL=C`. A record of an older `./dev` has lines 1 and 2 only.
#![allow(clippy::unwrap_used, clippy::expect_used)]
// windows-twin: none: it runs `./dev` (a POSIX shell script) with sh and dash, flock and fifos, which Windows has only through Git for Windows (measured in the CI trial)
#![cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

const PIN: &str = "1.90.0";
/// The functions of `./dev` the lock needs, in the order they are defined; a name `./dev` does not have (yet) is skipped.
const FUNCS: [&str; 5] = [
    "told_each_minute() {",
    "proc_stamp() {",
    "ps_lists() {",
    "proc_alive() {",
    "toolchain_lock() {",
];
/// The pause between two looks at the lock, taken over: it takes no time, and after `NAPS` of them the script ends with this code.
const GAVE_UP: i32 = 75;
const NAPS: &str = "sleep() {\n  _naps=$((${_naps:-0} + 1))\n  [ \"$_naps\" -lt \"${NAPS:-3}\" ] || { echo gave-up >&2; exit 75; }\n}\n";

fn repo_root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

/// The lines of `./dev` from the line that starts `first` to the next line that is exactly `}`; `None` when `./dev` has no such function.
fn function_of(first: &str) -> Option<String> {
    let text = std::fs::read_to_string(repo_root().join("dev")).unwrap();
    let mut out = String::new();
    let mut inside = false;
    for line in text.lines() {
        if line.starts_with(first) {
            inside = true;
        }
        if inside {
            out.push_str(line);
            out.push('\n');
            if line == "}" {
                return Some(out);
            }
        }
    }
    None
}

/// The first existing file `name` on the search path of this process.
fn find_tool(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| paddock_testkit::path::is_file(p))
}

/// A scratch place: the lock folder's home, the scripts, and a child that stays alive until the test ends.
struct Rig {
    dir: tempfile::TempDir,
    live: Child,
}

fn spawn_sleeper() -> Child {
    #[expect(
        clippy::disallowed_methods,
        reason = "a child stands for a live process; it is ended by its handle in Drop"
    )]
    Command::new("sleep")
        .arg("600")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

/// What a script printed and how it ended.
struct Out {
    code: i32,
    out: String,
    err: String,
}

impl Out {
    fn all(&self) -> String {
        format!("exit {}; stdout {:?}; stderr {:?}", self.code, self.out, self.err)
    }
}

impl Rig {
    fn new() -> Rig {
        let rig = Rig {
            dir: tempfile::tempdir().unwrap(),
            live: spawn_sleeper(),
        };
        let lib: String = FUNCS.iter().filter_map(|f| function_of(f)).collect::<Vec<_>>().join("\n");
        std::fs::write(rig.dir.path().join("lib.sh"), format!("{NAPS}{lib}")).unwrap();
        rig
    }

    fn lock(&self) -> PathBuf {
        self.dir.path().join(format!(".paddock-install-{PIN}.lock"))
    }

    fn live_pid(&self) -> u32 {
        self.live.id()
    }

    /// `sh` text that wraps the named functions of `./dev`: each call of one first runs `hook "$1"` (the test defines `hook`).
    fn hooked(names: &[&str]) -> String {
        let mut s = String::new();
        for n in names {
            let Some(text) = function_of(&format!("{n}() {{")) else { continue };
            s.push_str(&text.replacen(&format!("{n}()"), &format!("real_{n}()"), 1));
            s.push_str(&format!("{n}() {{ hook \"$1\"; real_{n} \"$@\"; }}\n"));
        }
        s
    }

    /// Runs `body` with `./dev`'s lock functions defined, under `shell`, with the lock in this rig's `RUSTUP_HOME`.
    fn run(&self, shell: &Path, env: &[(&str, String)], body: &str) -> Out {
        let file = self.dir.path().join("under-test.sh");
        std::fs::write(&file, format!("set -eu\n. \"$WORK/lib.sh\"\n{body}\n")).unwrap();
        #[expect(
            clippy::disallowed_methods,
            reason = "a shell runs the script under test, and the test waits for it"
        )]
        let mut cmd = Command::new(shell);
        cmd.arg(&file)
            .env("RUSTUP_HOME", self.dir.path())
            .env("PADDOCK_DEV_PROC_ROOT", self.dir.path().join("no-proc"))
            .env("LK", self.lock())
            .env("LIVE", self.live_pid().to_string())
            .env("WORK", self.dir.path());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let o = cmd.output().unwrap();
        Out {
            code: o.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    fn sh(&self, body: &str) -> Out {
        self.run(&find_tool("sh").unwrap(), &[], body)
    }

    /// Writes the record: `lines` as they are (the owner file of the lock folder).
    fn write_record(&self, lines: &[&str]) {
        std::fs::create_dir_all(self.lock()).unwrap();
        std::fs::write(self.lock().join("owner"), format!("{}\n", lines.join("\n"))).unwrap();
    }

    /// The owner file, line by line.
    fn record(&self) -> Vec<String> {
        std::fs::read_to_string(self.lock().join("owner"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// The pid on line 1 of the record, empty when there is none.
    fn owner_pid(&self) -> String {
        self.record().first().cloned().unwrap_or_default()
    }

    /// The start stamp of the live child, local time (`utc` false) or as new records carry it.
    fn stamp_of_live(&self, utc: bool, tz: &str) -> String {
        let arg = if utc { " utc" } else { "" };
        let o = self.run(
            &find_tool("sh").unwrap(),
            &[("TZ", tz.to_string())],
            &format!("proc_stamp \"$LIVE\"{arg}\n"),
        );
        let s = o.out.trim().to_string();
        assert!(
            !s.is_empty() && s != "-",
            "premise: this platform's ps reads a start time: {}",
            o.all()
        );
        s
    }

    /// A folder of links to the named tools only, for a `PATH` that lacks `ps` or `perl`; `extra` are more tools to link.
    fn tools(&self, extra: &[&str]) -> String {
        let bin = self.dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for t in ["sed", "date", "sleep", "mkdir", "rm", "tr", "cat", "uname", "head", "cut"]
            .iter()
            .chain(extra)
        {
            let from = find_tool(t).unwrap_or_else(|| panic!("premise: the test host has `{t}`"));
            let to = bin.join(t);
            if !to.try_exists().unwrap() {
                symlink(from, to).unwrap();
            }
        }
        bin.display().to_string()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = self.live.kill();
        let _ = self.live.wait();
    }
}

/// A pid that no process has now: a child that was started and reaped.
fn dead_pid() -> u32 {
    #[expect(clippy::disallowed_methods, reason = "a child that ends at once gives a pid that is free")]
    let mut c = Command::new("true").spawn().unwrap();
    let pid = c.id();
    c.wait().unwrap();
    pid
}

/// `dash`, the shell of Debian and Ubuntu CI images. Missing is a failure, never a skipped pass (ER-33): the one test that needs it
/// is the guard of a shell that exits on a failed `exec` redirection, which macOS's `sh` does not do.
fn dash() -> PathBuf {
    find_tool("dash")
        .or_else(|| Some(PathBuf::from("/bin/dash")).filter(|p| paddock_testkit::path::is_file(p)))
        .expect(
            "not measured: `dash` is not installed here; install it (apt-get install dash) so the test of a failed `exec` redirection runs",
        )
}

/// Both takers run the real lock. The first is a real `sh` started while the second judges a dead owner; it takes the lock over and
/// stays alive. The second must then not get the lock too (E11: its `rm -rf` removed the first taker's lock and it took it as well).
/// The kernel lock the second holds while it judges makes the first wait, and here give up.
#[test]
fn two_takers_of_a_dead_toolchain_lock_do_not_both_get_it() {
    let rig = Rig::new();
    let dead = dead_pid();
    rig.write_record(&[&dead.to_string(), "Mon 30 Nov 12:00:00 2026", "flock", "Mon 30 Nov 12:00:00 2026"]);
    let body = format!(
        r#"{}
hook() {{
  [ "$1" = "$DEAD" ] || return 0
  [ ! -e "$WORK/hook-ran" ] || return 0
  : >"$WORK/hook-ran"
  mkfifo "$WORK/a-out" "$WORK/a-hold"
  sh -c '. "$WORK/lib.sh"; got=failed; told() {{ echo "$got" >"$WORK/a-out"; read _x <"$WORK/a-hold"; toolchain_lock release {PIN}; }}; trap told EXIT; toolchain_lock acquire {PIN}; got=got' >"$WORK/a.log" 2>&1 </dev/null &
  read _a <"$WORK/a-out"
  echo "$_a" >"$WORK/a-result"
}}
_b=failed
told() {{ echo "$_b" >"$WORK/b-result"; echo go >"$WORK/a-hold"; wait; }}
trap told EXIT
toolchain_lock acquire {PIN}
_b=got
"#,
        Rig::hooked(&["proc_stamp", "proc_alive"])
    );
    let o = rig.run(&find_tool("sh").unwrap(), &[("DEAD", dead.to_string())], &body);
    let a = std::fs::read_to_string(rig.dir.path().join("a-result")).unwrap_or_default();
    let b = std::fs::read_to_string(rig.dir.path().join("b-result")).unwrap_or_default();
    assert!(
        !(a.trim() == "got" && b.trim() == "got"),
        "both takers got the lock of a dead owner (first: {a:?}, second: {b:?}); {}",
        o.all()
    );
    assert!(
        a.trim() == "got" || b.trim() == "got",
        "neither taker got the lock (first {a:?}, second {b:?}); {}",
        o.all()
    );
}

/// An older `./dev` ignores the kernel lock, so it can replace the record while we judge it. The lock is not removed when the owner
/// changed since we read it (narrowed, not closed: the check and the `rm` are two steps).
#[test]
fn a_record_that_changed_while_it_was_judged_is_not_removed() {
    let rig = Rig::new();
    let dead = dead_pid();
    rig.write_record(&[&dead.to_string(), "Mon 30 Nov 12:00:00 2026", "mkdir", "Mon 30 Nov 12:00:00 2026"]);
    let stamp = rig.stamp_of_live(false, "UTC");
    let body = format!(
        r#"{}
hook() {{
  [ "$1" = "$DEAD" ] || return 0
  [ ! -e "$WORK/hook-ran" ] || return 0
  : >"$WORK/hook-ran"
  rm -rf "$LK"; mkdir "$LK"
  printf '%s\n%s\n' "$LIVE" "$STAMP" >"$LK/owner"
}}
toolchain_lock acquire {PIN}
echo "rc=$?"
"#,
        Rig::hooked(&["proc_stamp", "proc_alive"])
    );
    let o = rig.run(&find_tool("sh").unwrap(), &[("DEAD", dead.to_string()), ("STAMP", stamp)], &body);
    assert_eq!(
        rig.owner_pid(),
        rig.live_pid().to_string(),
        "the lock another starter made while we judged was removed and taken: {}",
        o.all()
    );
}

/// A live owner this user may not signal: `kill -0` fails (made so here by a `kill` that refuses that pid, as for another account's
/// process, also where this test runs as root) and `ps -p` still lists it. The lock stays.
#[test]
fn a_lock_whose_owner_cannot_be_signalled_is_not_taken_over() {
    let rig = Rig::new();
    rig.write_record(&[&rig.live_pid().to_string(), "Mon 30 Nov 12:00:00 2026"]);
    let o = rig.sh(&format!(
        "kill() {{ if [ \"$1\" = -0 ] && [ \"$2\" = \"$LIVE\" ]; then return 1; fi; command kill \"$@\"; }}\ntoolchain_lock acquire {PIN}\necho \"rc=$?\"\n"
    ));
    assert_eq!(
        rig.owner_pid(),
        rig.live_pid().to_string(),
        "pid {} is running, but its lock was taken over: {}",
        rig.live_pid(),
        o.all()
    );
}

/// With no `ps` (a minimal image), a pid that cannot be signalled is neither live nor gone: unknown, and the lock stays.
#[test]
fn without_ps_an_owner_that_cannot_be_signalled_keeps_the_lock() {
    let rig = Rig::new();
    rig.write_record(&[&rig.live_pid().to_string(), "Mon 30 Nov 12:00:00 2026"]);
    let path = rig.tools(&["perl"]);
    let o = rig.run(
        &find_tool("sh").unwrap(),
        &[("PATH", path)],
        &format!("kill() {{ if [ \"$1\" = -0 ] && [ \"$2\" = \"$LIVE\" ]; then return 1; fi; command kill \"$@\"; }}\ntoolchain_lock acquire {PIN}\n"),
    );
    assert_eq!(
        rig.owner_pid(),
        rig.live_pid().to_string(),
        "no ps: the lock of an unsignallable owner was taken: {}",
        o.all()
    );
}

/// A `ps` that exits 0 and lists nothing (an image whose `ps` lacks `-p`) is not a statement that the owner is gone: `ps` must list
/// this shell too before its silence counts.
#[test]
fn a_ps_that_lists_nothing_keeps_the_lock_of_an_owner_that_cannot_be_signalled() {
    let rig = Rig::new();
    rig.write_record(&[&rig.live_pid().to_string(), "Mon 30 Nov 12:00:00 2026"]);
    let path = rig.tools(&["perl"]);
    let ps = Path::new(&path).join("ps");
    paddock_testkit::exe::write_program(&ps, "#!/bin/sh\nexit 0\n").unwrap();
    let o = rig.run(
        &find_tool("sh").unwrap(),
        &[("PATH", path)],
        &format!("kill() {{ if [ \"$1\" = -0 ] && [ \"$2\" = \"$LIVE\" ]; then return 1; fi; command kill \"$@\"; }}\ntoolchain_lock acquire {PIN}\n"),
    );
    assert_eq!(
        rig.owner_pid(),
        rig.live_pid().to_string(),
        "a ps that lists nothing made the owner gone: {}",
        o.all()
    );
}

/// POSIX sh leaves a non-interactive shell when a redirection of the special builtin `exec` fails (dash does, macOS's `sh` does not).
/// A flock file this account cannot open (another account made it 0600, or here a folder is in its place) must give the warning and
/// the `mkdir` lock, not a silent exit.
#[test]
fn an_unopenable_flock_file_falls_back_to_mkdir() {
    let rig = Rig::new();
    std::fs::create_dir(format!("{}.flock", rig.lock().display())).unwrap();
    let o = rig.run(&dash(), &[], &format!("toolchain_lock acquire {PIN}\necho \"rc=$? pid=$$\"\n"));
    let pid = o.out.split("pid=").nth(1).unwrap_or("").trim().to_string();
    assert!(
        o.out.contains("rc=0") && !pid.is_empty(),
        "the script ended at the failed redirection: {}",
        o.all()
    );
    assert_eq!(rig.owner_pid(), pid, "the mkdir lock was not taken: {}", o.all());
    assert!(
        o.err.contains("without the kernel lock"),
        "no warning that the lock is the mkdir lock only: {}",
        o.all()
    );
    assert_eq!(
        rig.record().get(2).map(String::as_str),
        Some("mkdir"),
        "the record claims a kernel lock that is not held: {}",
        o.all()
    );
}

/// The flock file is private to this account, whatever the caller's umask: another account can neither read it nor lock it.
#[test]
fn the_flock_file_is_0600_and_the_callers_umask_is_restored() {
    let rig = Rig::new();
    let o = rig.sh(&format!("umask 022\ntoolchain_lock acquire {PIN}\necho \"umask=$(umask)\"\n"));
    let file = format!("{}.flock", rig.lock().display());
    let mode = std::fs::metadata(&file)
        .unwrap_or_else(|e| panic!("no flock file {file}: {e}; {}", o.all()))
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "mode of {file}: {}", o.all());
    assert!(o.out.contains("umask=0022"), "the umask was left changed: {}", o.all());
    assert_eq!(
        rig.record().get(2).map(String::as_str),
        Some("flock"),
        "the record does not say that the kernel lock is held: {}",
        o.all()
    );
}

/// No `perl`: one warning and the `mkdir` lock alone, as before; the record says it holds no kernel lock.
#[test]
fn without_perl_the_mkdir_lock_still_works() {
    let rig = Rig::new();
    let path = rig.tools(&["ps"]);
    let o = rig.run(
        &find_tool("sh").unwrap(),
        &[("PATH", path)],
        &format!("toolchain_lock acquire {PIN}\necho \"rc=$? pid=$$\"\n"),
    );
    let pid = o.out.split("pid=").nth(1).unwrap_or("").trim().to_string();
    assert!(o.out.contains("rc=0"), "{}", o.all());
    assert_eq!(rig.owner_pid(), pid, "{}", o.all());
    assert_eq!(rig.record().get(2).map(String::as_str), Some("mkdir"), "{}", o.all());
    assert!(o.err.contains("without the kernel lock"), "no warning: {}", o.all());
}

/// A record that claims a kernel lock, read by a run that does not hold it (no `perl`), says nothing: it is judged by its pid.
#[test]
fn a_flock_record_read_without_the_kernel_lock_is_judged_by_its_pid() {
    let rig = Rig::new();
    let stamp = rig.stamp_of_live(false, "UTC");
    let utc = rig.stamp_of_live(true, "UTC");
    rig.write_record(&[&rig.live_pid().to_string(), &stamp, "flock", &utc]);
    let path = rig.tools(&["ps"]);
    let o = rig.run(
        &find_tool("sh").unwrap(),
        &[("PATH", path)],
        &format!("toolchain_lock acquire {PIN}\n"),
    );
    assert_eq!(
        rig.owner_pid(),
        rig.live_pid().to_string(),
        "a live owner lost its lock to a run without the kernel lock: {}",
        o.all()
    );
}

/// A record that claims a kernel lock is dead when we hold that lock, whatever its pid: the pid is a live process that is not the
/// owner (a reused pid).
#[test]
fn a_flock_record_is_dead_when_we_hold_the_kernel_lock() {
    let rig = Rig::new();
    let stamp = rig.stamp_of_live(false, "UTC");
    let utc = rig.stamp_of_live(true, "UTC");
    rig.write_record(&[&rig.live_pid().to_string(), &stamp, "flock", &utc]);
    let o = rig.sh(&format!("toolchain_lock acquire {PIN}\necho \"rc=$? pid=$$\"\n"));
    let pid = o.out.split("pid=").nth(1).unwrap_or("").trim().to_string();
    assert!(
        o.out.contains("rc=0"),
        "a reused pid blocked a lock whose kernel lock is free: {}",
        o.all()
    );
    assert_eq!(rig.owner_pid(), pid, "{}", o.all());
}

/// A new record without a kernel lock (the `mkdir` lock alone) whose pid now runs another process: the UTC stamp differs, the lock
/// is taken.
#[test]
fn a_new_record_whose_stamp_does_not_match_the_live_pid_is_taken() {
    let rig = Rig::new();
    rig.write_record(&[
        &rig.live_pid().to_string(),
        "Thu Jan  1 00:00:00 1970",
        "mkdir",
        "Thu Jan  1 00:00:00 1970",
    ]);
    let o = rig.sh(&format!("toolchain_lock acquire {PIN}\necho \"rc=$? pid=$$\"\n"));
    let pid = o.out.split("pid=").nth(1).unwrap_or("").trim().to_string();
    assert!(o.out.contains("rc=0"), "a reused pid blocked the lock: {}", o.all());
    assert_eq!(rig.owner_pid(), pid, "{}", o.all());
}

/// The stamp of one live process does not depend on the time zone (E11: `ps -o lstart` is local time).
#[test]
fn the_utc_start_stamp_of_one_live_process_does_not_depend_on_the_time_zone() {
    let rig = Rig::new();
    let (utc, tokyo) = (rig.stamp_of_live(true, "UTC"), rig.stamp_of_live(true, "Asia/Tokyo"));
    assert_eq!(utc, tokyo, "one process, one start: the stamp changes with TZ");
}

/// The consequence: a live owner's record, written under one TZ, is not taken by a start under another.
#[test]
fn a_live_owners_lock_is_not_taken_over_by_a_start_under_another_time_zone() {
    let rig = Rig::new();
    let (local_utc, utc) = (rig.stamp_of_live(false, "UTC"), rig.stamp_of_live(true, "UTC"));
    rig.write_record(&[&rig.live_pid().to_string(), &local_utc, "mkdir", &utc]);
    let o = rig.run(
        &find_tool("sh").unwrap(),
        &[("TZ", "Asia/Tokyo".into())],
        &format!("toolchain_lock acquire {PIN}\n"),
    );
    assert_eq!(
        rig.owner_pid(),
        rig.live_pid().to_string(),
        "the live owner lost its lock to a start under another TZ: {}",
        o.all()
    );
}

/// A record of an older `./dev` (two lines): its stamp is local time of an unknown zone, so a different stamp proves nothing. While
/// its pid runs, the lock stays. Cost: a leftover old record whose pid was reused blocks until that process ends, and the line that the wait writes says what to do.
#[test]
fn an_old_record_with_a_live_pid_is_kept_whatever_its_stamp() {
    let rig = Rig::new();
    rig.write_record(&[&rig.live_pid().to_string(), "Thu Jan  1 09:00:00 1970"]);
    let o = rig.sh(&format!("toolchain_lock acquire {PIN}\n"));
    assert_eq!(
        rig.owner_pid(),
        rig.live_pid().to_string(),
        "a live pid's old-format lock was taken on its stamp alone: {}",
        o.all()
    );
}

/// Control: an old-format record whose pid is gone is taken, as before.
#[test]
fn an_old_record_with_a_dead_pid_is_taken() {
    let rig = Rig::new();
    rig.write_record(&[&dead_pid().to_string(), "Thu Jan  1 09:00:00 1970"]);
    let o = rig.sh(&format!("toolchain_lock acquire {PIN}\necho \"rc=$? pid=$$\"\n"));
    let pid = o.out.split("pid=").nth(1).unwrap_or("").trim().to_string();
    assert!(o.out.contains("rc=0"), "{}", o.all());
    assert_eq!(rig.owner_pid(), pid, "{}", o.all());
}

/// `release` removes the folder only when line 1 is this process: another owner's folder (made after ours was taken) stays.
#[test]
fn release_leaves_another_owners_folder() {
    let rig = Rig::new();
    rig.write_record(&[&rig.live_pid().to_string(), "Thu Jan  1 09:00:00 1970"]);
    let o = rig.sh(&format!("toolchain_lock release {PIN}\n"));
    assert_eq!(
        rig.owner_pid(),
        rig.live_pid().to_string(),
        "release removed another owner's lock: {}",
        o.all()
    );
}

/// Nothing started after `release` inherits the kernel lock's descriptor 9.
#[test]
fn nothing_started_after_release_has_descriptor_9() {
    let rig = Rig::new();
    let o = rig.sh(&format!(
        "toolchain_lock acquire {PIN}\ntoolchain_lock release {PIN}\nif {{ true >&9; }} 2>/dev/null; then echo open; else echo closed; fi\n"
    ));
    assert!(o.out.contains("closed"), "descriptor 9 is still open after release: {}", o.all());
}

/// The same after a failed acquire: no folder and none can be made. That is said, instead of a wait that nothing would end.
#[test]
fn a_lock_that_cannot_be_made_is_an_error_and_closes_descriptor_9() {
    let rig = Rig::new();
    let o = rig.run(
        &find_tool("sh").unwrap(),
        &[("NAPS", "50".into())],
        &format!(
            "mkdir() {{ return 1; }}\ntoolchain_lock acquire {PIN} || echo refused\nif {{ true >&9; }} 2>/dev/null; then echo open; else echo closed; fi\n"
        ),
    );
    assert!(
        o.out.contains("refused") && o.err.contains("::error::./dev cannot make the lock folder"),
        "{}",
        o.all()
    );
    assert!(
        o.out.contains("closed"),
        "descriptor 9 is still open after the failed acquire: {}",
        o.all()
    );
}

/// However long the owner works, the wait goes on, and a line each minute says who it waits for and what to do when that is nobody. The
/// clock is the test's own: 70 seconds pass between two looks, and the owner is done after the third.
#[test]
fn a_wait_has_no_end_of_its_own_and_says_each_minute_who_it_waits_for() {
    let rig = Rig::new();
    rig.write_record(&[&rig.live_pid().to_string(), "Mon 30 Nov 12:00:00 2026"]);
    let o = rig.sh(&format!(
        "_n=0\ndate() {{ echo $((1000 + 70 * _n)); }}\nsleep() {{ _n=$((_n + 1)); [ \"$_n\" -lt 30 ] || rm -rf \"$LK\"; }}\ntoolchain_lock acquire {PIN}\necho \"rc=$? pid=$$\"\n"
    ));
    let pid = o.out.split("pid=").nth(1).unwrap_or("").trim().to_string();
    assert!(o.out.contains("rc=0"), "{}", o.all());
    assert_eq!(rig.owner_pid(), pid, "{}", o.all());
    let who = format!("(process {}) holds {}", rig.live_pid(), rig.lock().display());
    let lines: Vec<&str> = o.err.lines().filter(|l| l.contains(&who)).collect();
    assert_eq!(lines.len(), 30, "{}", o.all());
    assert!(
        lines[0].contains("waiting, 0 min so far") && lines[29].contains("waiting, 33 min so far"),
        "{}",
        o.all()
    );
    assert!(
        lines[29].contains("If no install runs on this machine, delete that folder"),
        "{}",
        o.all()
    );
}

/// A long step says each minute that it still works, its exit code comes through, and the one who said it is gone afterwards.
#[test]
fn a_long_step_says_each_minute_that_it_works() {
    let rig = Rig::new();
    let o = rig.sh(r#"sleep() { [ -e "$WORK/slept" ] && exec env sleep 600; : >"$WORK/slept"; }
mkfifo "$WORK/said"
exec 3<>"$WORK/said"
_rc=0
told_each_minute "installing it" sh -c 'read -r l <&3; echo "$l"; exit 7' 2>&3 || _rc=$?
kill -0 "$_tk" 2>/dev/null && echo still-there
echo "rc=$_rc"
"#);
    assert_eq!(o.out, "dev: still installing it (1 min so far).\nrc=7\n", "{}", o.all());
}

/// An install that outlives its script (rustup orphaned by a kill) still holds the kernel lock through the inherited descriptor: the
/// next taker waits, although the record is gone.
#[test]
fn an_orphaned_install_still_holds_the_lock() {
    let rig = Rig::new();
    let body = format!(
        r#"toolchain_lock acquire {PIN}
env sleep 600 >/dev/null 2>&1 </dev/null &
_orphan=$!
toolchain_lock release {PIN}
_s=0
sh -c '. "$WORK/lib.sh"; toolchain_lock acquire {PIN}' >"$WORK/b.log" 2>&1 </dev/null || _s=$?
echo "second=$_s"
cat "$WORK/b.log" >&2
kill "$_orphan"
"#
    );
    let o = rig.sh(&body);
    assert!(
        o.out.contains(&format!("second={GAVE_UP}")),
        "a second install started while the orphaned one still ran: {}",
        o.all()
    );
    assert!(
        o.err
            .contains(".flock. It is free when that process and what it started have ended")
            && !o.err.contains("delete that folder"),
        "deleting the record would free nothing here: {}",
        o.all()
    );
}

/// A stand-in proc root: `<pid>/stat` with `comm` as given and start ticks `ticks` (field 22), and a boot id.
fn proc_root(rig: &Rig, name: &str, pid: u32, comm: &str, ticks: u64, boot: &str) -> String {
    let root = rig.dir.path().join(name);
    std::fs::create_dir_all(root.join(pid.to_string())).unwrap();
    std::fs::create_dir_all(root.join("sys/kernel/random")).unwrap();
    // fields 3 to 21 are 19 words (the state and 18 numbers); field 22 follows
    let ones = vec!["1"; 18].join(" ");
    std::fs::write(
        root.join(pid.to_string()).join("stat"),
        format!("{pid} ({comm}) S {ones} {ticks} 99 99\n"),
    )
    .unwrap();
    std::fs::write(root.join("sys/kernel/random/boot_id"), format!("{boot}\n")).unwrap();
    root.display().to_string()
}

fn stamp_under(rig: &Rig, root: &str) -> String {
    let o = rig.run(
        &find_tool("sh").unwrap(),
        &[("PADDOCK_DEV_PROC_ROOT", root.to_string())],
        "proc_stamp \"$LIVE\" utc\n",
    );
    o.out.trim().to_string()
}

/// On a system with /proc the line-4 stamp is exact: the boot id and the start ticks (field 22 of `/proc/<pid>/stat`, read after the
/// last `)` because `comm` may hold spaces and parentheses), not `ps -o lstart`, whose text can move by a second with btime.
#[test]
fn the_proc_stamp_is_the_boot_id_and_the_start_ticks_read_after_the_last_parenthesis() {
    let rig = Rig::new();
    let root = proc_root(&rig, "proc-a", rig.live_pid(), "a) b (c", 777, "BOOT-A");
    assert_eq!(stamp_under(&rig, &root), "proc:BOOT-A:777");
}

/// The same live pid under another boot id (a record from before a reboot, or from another host sharing the folder) is not the owner.
#[test]
fn a_record_from_another_boot_is_taken() {
    let rig = Rig::new();
    let old = proc_root(&rig, "proc-a", rig.live_pid(), "sleep", 777, "BOOT-A");
    let now = proc_root(&rig, "proc-b", rig.live_pid(), "sleep", 777, "BOOT-B");
    rig.write_record(&[&rig.live_pid().to_string(), "x", "mkdir", &stamp_under(&rig, &old)]);
    let o = rig.run(
        &find_tool("sh").unwrap(),
        &[("PADDOCK_DEV_PROC_ROOT", now)],
        &format!("toolchain_lock acquire {PIN}\necho \"rc=$? pid=$$\"\n"),
    );
    let pid = o.out.split("pid=").nth(1).unwrap_or("").trim().to_string();
    assert_eq!(rig.owner_pid(), pid, "a record of another boot kept the lock: {}", o.all());
}

/// Same boot, other start ticks: the pid was reused, the lock is taken. Same ticks: the live owner keeps it.
#[test]
fn start_ticks_tell_a_reused_pid_from_the_owner() {
    let rig = Rig::new();
    let a = proc_root(&rig, "proc-a", rig.live_pid(), "sleep", 777, "BOOT-A");
    let moved = proc_root(&rig, "proc-b", rig.live_pid(), "sleep", 778, "BOOT-A");
    rig.write_record(&[&rig.live_pid().to_string(), "x", "mkdir", &stamp_under(&rig, &a)]);
    let same = rig.run(
        &find_tool("sh").unwrap(),
        &[("PADDOCK_DEV_PROC_ROOT", a)],
        &format!("toolchain_lock acquire {PIN}\n"),
    );
    assert_eq!(
        rig.owner_pid(),
        rig.live_pid().to_string(),
        "the live owner lost its lock: {}",
        same.all()
    );
    let o = rig.run(
        &find_tool("sh").unwrap(),
        &[("PADDOCK_DEV_PROC_ROOT", moved)],
        &format!("toolchain_lock acquire {PIN}\necho \"pid=$$\"\n"),
    );
    let pid = o.out.split("pid=").nth(1).unwrap_or("").trim().to_string();
    assert_eq!(rig.owner_pid(), pid, "other start ticks did not free the lock: {}", o.all());
}

/// A line 4 of the other form (a `ps` text written by a host without /proc, or a proc form read where /proc cannot be read) is
/// unknown, not different: the lock stays while the pid is alive.
#[test]
fn a_line_4_of_the_other_form_keeps_the_lock_of_a_live_pid() {
    let rig = Rig::new();
    let root = proc_root(&rig, "proc-a", rig.live_pid(), "sleep", 777, "BOOT-A");
    // ps form on file, proc form now
    rig.write_record(&[&rig.live_pid().to_string(), "x", "mkdir", "Thu Jan  1 00:00:00 1970"]);
    let o = rig.run(
        &find_tool("sh").unwrap(),
        &[("PADDOCK_DEV_PROC_ROOT", root.clone())],
        &format!("toolchain_lock acquire {PIN}\n"),
    );
    assert_eq!(
        rig.owner_pid(),
        rig.live_pid().to_string(),
        "a ps-form record was judged against a proc stamp: {}",
        o.all()
    );
    // proc form on file, no readable /proc now
    rig.write_record(&[&rig.live_pid().to_string(), "x", "mkdir", "proc:BOOT-B:1"]);
    let o = rig.sh(&format!("toolchain_lock acquire {PIN}\n"));
    assert_eq!(
        rig.owner_pid(),
        rig.live_pid().to_string(),
        "a proc-form record was judged against a ps stamp: {}",
        o.all()
    );
}

/// What `./dev` does after the lock: it goes on running under `set -eu` (function calls in `if`, command substitutions, a failing
/// install, `release`) and ends by its own exit. macOS's bash 3.2 ended `./dev` by SIGSEGV or SIGABRT after `command exec 9>>file`
/// (trial 9591): the status here must be the script's own, never a signal.
#[test]
fn a_shell_that_took_the_lock_goes_on_running_to_its_own_exit() {
    let rig = Rig::new();
    let body = format!(
        r#"toolchain_lock acquire {PIN}
f() {{ return 1; }}
ensure() {{ toolchain_lock acquire {PIN} && return 1; return 1; }}
for i in 1 2 3; do x=$(echo $i | tr 1 2); done
if f; then :; fi
vv=$(echo hi | tr -d '\r' || true)
toolchain_lock release {PIN}
if ensure; then :; fi
toolchain_lock release {PIN}
[ -n "$vv" ] || exit 3
exit 7
"#
    );
    for shell in [find_tool("sh").unwrap(), dash()] {
        let o = rig.run(&shell, &[], &body);
        assert_eq!(
            o.code,
            7,
            "{}: the script did not reach its own exit (a negative code is a signal): {}",
            shell.display(),
            o.all()
        );
    }
}

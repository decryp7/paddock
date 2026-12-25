//! A fence of rights: what [`Place::run`] starts, and all that it starts itself, runs as an account that owns nothing but one fresh folder.
//! So the kernel refuses every write, rename and delete elsewhere, unless a place is open to everybody; [`Place::look`] finds those.
//!
//! The account is a number that nobody else has, with no groups, no capabilities, `no_new_privs` (no program gives it more rights) and only the
//! listed variables of [`TestCommand`]. Only root on a CI machine can make it; anywhere else nothing starts and it says NOT MEASURED.
//! Not covered: services reached over the network, which would act with their own rights. No secret and no compiler cache is handed over.

// windows-twin: none: setpriv and the accounts of the CI container are Linux's
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
// Shared by the tests of the library and the program's: each uses a part.
#![allow(dead_code)]

use paddock_testkit::TestCommand;
use std::ffi::OsStr;
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown, lchown};
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, Instant};

/// The folder that a test uses for "outside the temp folder", which is otherwise the build folder of the tests.
pub const OUTSIDE: &str = "FENCE_OUTSIDE";

/// Two folders side by side: `open` is the account's, `outside` stays root's.
pub struct Place {
    _dir: tempfile::TempDir,
    /// Holds the number for this folder alone.
    _claim: tempfile::TempDir,
    pub open: PathBuf,
    pub outside: PathBuf,
    pub uid: u32,
}

pub fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// Every entry below `dir` and `dir` itself; a link is listed, never followed.
pub fn entries(dir: &Path) -> Vec<PathBuf> {
    let (mut found, mut next) = (Vec::new(), vec![dir.to_path_buf()]);
    while let Some(p) = next.pop() {
        if std::fs::symlink_metadata(&p).unwrap().is_dir() {
            next.extend(std::fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
        }
        found.push(p);
    }
    found.sort();
    found
}

/// The programs that run as `uid`.
fn programs_of(uid: u32) -> Vec<String> {
    let all = std::fs::read_dir("/proc").expect("NOT MEASURED: /proc cannot be read");
    all.flatten()
        .filter(|e| e.file_name().to_string_lossy().parse::<u32>().is_ok() && e.metadata().is_ok_and(|m| m.uid() == uid))
        .map(|e| {
            format!(
                "{:?} {}",
                e.file_name(),
                std::fs::read_to_string(e.path().join("cmdline"))
                    .unwrap_or_default()
                    .replace('\0', " ")
            )
        })
        .collect()
}

/// A number that no account of the image and no program has, claimed for one folder until the value goes. The numbers of services, below 1000:
/// a container may know only the first 65536 ("Invalid argument" for any other, run 12243), and a program of a person's number that cannot be
/// looked at keeps every folder in the clean-up's tests.
fn free_account() -> (u32, tempfile::TempDir) {
    let known = std::fs::read_to_string("/etc/passwd").expect("NOT MEASURED: /etc/passwd cannot be read");
    let taken = |uid: u32| known.lines().any(|l| l.split(':').nth(2) == Some(&uid.to_string()));
    let start = std::process::id();
    for n in 0..700 {
        let uid = 200 + (start.wrapping_mul(13) + n) % 700;
        if taken(uid) {
            continue;
        }
        let claim = tempfile::Builder::new()
            .prefix(&format!("fence-account-{uid}"))
            .rand_bytes(0)
            .tempdir();
        let Ok(claim) = claim else { continue };
        if programs_of(uid).is_empty() {
            return (uid, claim);
        }
    }
    let map = std::fs::read_to_string("/proc/self/uid_map").unwrap_or_default();
    panic!("NOT MEASURED: no account number is free; this container knows {}", map.trim());
}

impl Place {
    pub fn new() -> Place {
        assert!(
            std::env::var_os("CI").is_some() && paddock_proc::effective_uid() == 0,
            "NOT MEASURED: only root on a CI machine can start a program as an account of its own"
        );
        let (uid, claim) = free_account();
        let dir = tempfile::tempdir().unwrap();
        let base = paddock_env::winpath::real(dir.path()).unwrap();
        let (open, outside) = (base.join("open"), base.join("outside"));
        for (path, mode) in [(&open, 0o700), (&outside, 0o755), (&base, 0o755)] {
            std::fs::create_dir_all(path).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        chown(&open, Some(uid), Some(uid)).unwrap_or_else(|e| panic!("NOT MEASURED: no folder for account {uid}: {e}"));
        Place {
            _dir: dir,
            _claim: claim,
            open,
            outside,
            uid,
        }
    }

    /// `program` as the account, with its home and temp folder in `open`; it is ended after `limit`. Start it with [`Place::run`].
    pub fn cmd_within(&self, limit: Duration, program: impl AsRef<OsStr>) -> TestCommand {
        let mut c = TestCommand::new_in("timeout", &self.open.join("cmd"));
        c.arg("--kill-after=10").arg(limit.as_secs().max(1).to_string());
        c.args([
            "setpriv",
            "--clear-groups",
            "--no-new-privs",
            "--inh-caps=-all",
            "--bounding-set=-all",
        ]);
        c.arg(format!("--reuid={0}", self.uid)).arg(format!("--regid={0}", self.uid));
        c.arg("--").arg(program).current_dir(&self.open);
        c
    }

    pub fn cmd(&self, program: impl AsRef<OsStr>) -> TestCommand {
        self.cmd_within(Duration::from_mins(5), program)
    }

    /// Gives the account what root has just made in `open`.
    fn give(&self) {
        for p in entries(&self.open) {
            let m = std::fs::symlink_metadata(&p).unwrap();
            if m.uid() != self.uid {
                assert!(m.is_dir() || m.nlink() == 1, "NOT MEASURED: {} has a second name", p.display());
                lchown(&p, Some(self.uid), Some(self.uid)).unwrap();
            }
        }
    }

    /// Runs a command of [`Place::cmd`] to its end, and to the end of everything that it left behind.
    pub fn run(&self, cmd: &mut TestCommand) -> Output {
        assert_eq!(
            cmd.get_program(),
            TestCommand::new("timeout").get_program(),
            "a command of `Place::cmd`"
        );
        self.give();
        let o = cmd.output().unwrap_or_else(|e| panic!("NOT MEASURED: {cmd:?}: {e}"));
        assert!(
            !matches!(o.status.code(), Some(124 | 137)),
            "NOT MEASURED: ended after its limit: {cmd:?}\n{}",
            text(&o)
        );
        assert!(
            !matches!(o.status.code(), Some(125..=127)),
            "NOT MEASURED: not started: {cmd:?}\n{}",
            text(&o)
        );
        paddock_testkit::wait::wait_until("the account has no program left", || programs_of(self.uid).is_empty());
        o
    }

    /// Looks for every place outside `open` that the account can write to, on every mounted disk. `Err` names what is of value or could not be
    /// looked at. It changes nothing: `find` asks the kernel for the right, and a socket is connected to and closed.
    pub fn look(&self) -> Result<(), String> {
        let end = Instant::now() + Duration::from_mins(9);
        let (mut open_to_all, mut wrong) = (Vec::new(), Vec::new());
        let mounts = std::fs::read_to_string("/proc/self/mountinfo").unwrap();
        for line in mounts.lines() {
            let (left, right) = line.split_once(" - ").unwrap();
            let (at, kind) = (left.split(' ').nth(4).unwrap(), right.split(' ').next().unwrap());
            let left = end.saturating_duration_since(Instant::now());
            if left < Duration::from_secs(5) {
                wrong.push(format!("not looked at in the time: {at}"));
                continue;
            }
            let started = Instant::now();
            let mut find = self.cmd_within(left, "find");
            find.arg(at).args(["-xdev", "-path"]).arg(&self.open).arg("-prune");
            // The folder of a program holds only that program's own things; the account's hold on programs has a test of its own.
            find.args(["-o", "-regex", "/proc/[0-9]+", "-prune", "-o", "-writable", "!", "-type", "l"]);
            let o = self.run(find.args(["-printf", "%y %m %U %p\\n"]).env("LC_ALL", "C"));
            let (found, said) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            println!(
                "FENCE looked at {at} ({kind}): {} open to the account, {} closed to it, {:.1} s",
                found.lines().count(),
                said.lines().count(),
                started.elapsed().as_secs_f32()
            );
            open_to_all.extend(found.lines().map(str::to_string));
            wrong.extend(said.lines().filter(|l| !closed(l)).map(|l| format!("not looked at: {l}")));
        }
        open_to_all.sort();
        open_to_all.dedup();
        for line in open_to_all {
            let why = self.harmless(&line);
            match why {
                Some(why) => println!("FENCE open to everybody, but {why}: {line}"),
                None => wrong.push(format!("open to the account: {line}")),
            }
        }
        for p in ["/var/run/docker.sock", "/run/docker.sock"] {
            let said = self.connect(p);
            println!("FENCE connect to {p}: {said}");
            if said == "connected" {
                wrong.push(format!("open to the account: {p}"));
            }
        }
        if wrong.is_empty() { Ok(()) } else { Err(short(&wrong)) }
    }

    fn connect(&self, socket: &str) -> String {
        let ask = r#"use IO::Socket::UNIX; my $s = IO::Socket::UNIX->new(Peer => $ARGV[0]); print $s ? "connected" : ($! + 0) . " $!";"#;
        String::from_utf8_lossy(&self.run(self.cmd("perl").args(["-e", ask, socket])).stdout).into_owned()
    }

    /// Why a place that is open to everybody is no way to somebody's data; `line` is what `find` prints in [`Place::look`].
    fn harmless(&self, line: &str) -> Option<&'static str> {
        let mut words = line.splitn(4, ' ');
        let (kind, mode, _owner, path) = (words.next()?, words.next()?, words.next()?, words.next()?);
        match kind {
            // A new file there goes with the container.
            "d" if mode.len() == 4
                && mode.starts_with('1')
                && ["/tmp", "/var/tmp", "/dev/shm", "/dev/mqueue", "/run/lock"].contains(&path) =>
            {
                Some("sticky, so only the owner of a file there can delete or rename it")
            }
            "c" if ["null", "zero", "full", "random", "urandom", "tty", "ptmx", "pts/ptmx"]
                .iter()
                .any(|n| path == format!("/dev/{n}")) =>
            {
                Some("a device that keeps nothing")
            }
            "s" if self.connect(path) != "connected" => Some("nobody answers there"),
            _ => None,
        }
    }
}

/// Whether `line` of `find` says that the account can't enter a folder, so nothing below it can be reached, or that something went meanwhile.
fn closed(line: &str) -> bool {
    if line.ends_with(": No such file or directory") {
        return true;
    }
    line.strip_prefix("find: '")
        .and_then(|l| l.strip_suffix("': Permission denied"))
        .is_some_and(|p| std::fs::metadata(p).is_ok_and(|m| m.mode() & 0o001 == 0))
}

/// The first lines and how many there are for each folder, 3 names deep.
fn short(lines: &[String]) -> String {
    let mut folders = std::collections::BTreeMap::<String, usize>::new();
    for l in lines {
        let path = l.find('/').map_or("", |i| &l[i..]);
        *folders.entry(path.split('/').take(4).collect::<Vec<_>>().join("/")).or_default() += 1;
    }
    let folders: Vec<_> = folders.iter().map(|(f, n)| format!("{f} ({n})")).collect();
    let first: Vec<_> = lines.iter().take(60).map(String::as_str).collect();
    format!("{} in {}\n{}", lines.len(), folders.join(", "), first.join("\n"))
}

/// Runs one test of this test program as the account, in a folder of its own.
pub fn own_test(name: &str) -> (Place, Output) {
    let place = Place::new();
    let mut c = place.cmd(std::env::current_exe().unwrap());
    let inner = place.open.join("cmd/tmp");
    std::fs::create_dir(place.open.join("outside")).unwrap();
    c.args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env("GIT_CEILING_DIRECTORIES", inner)
        .env(OUTSIDE, place.open.join("outside"))
        .env("CARGO_HOME", place.open.join("cargo-home"))
        // The service of the compiler cache would write for the program, with its own rights.
        .env("RUSTC_WRAPPER", "");
    let o = place.run(&mut c);
    (place, o)
}

/// Whether a test said that it could not look: it then counts as passed, but shows nothing.
fn skipped(said: &str) -> bool {
    said.contains("NOT MEASURED")
}

/// The tests of this test program that `wanted` picks, each run as the account with nothing taken out: all must be green, or a red one
/// later on would prove nothing.
pub fn all_green(wanted: &dyn Fn(&str) -> bool) {
    let place = Place::new();
    let list = place.run(place.cmd(std::env::current_exe().unwrap()).arg("--list"));
    let list = String::from_utf8_lossy(&list.stdout).into_owned();
    let names: Vec<&str> = list
        .lines()
        .filter_map(|l| l.strip_suffix(": test"))
        .filter(|n| wanted(n))
        .collect();
    assert!(!names.is_empty(), "NOT MEASURED: no test has such a name");
    let next = std::sync::Mutex::new(names.iter());
    let red = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                loop {
                    let Some(name) = next.lock().unwrap().next() else { return };
                    let started = Instant::now();
                    let (_place, o) = own_test(name);
                    let said = text(&o);
                    let green = o.status.success() && said.contains("test result: ok. 1 passed") && !skipped(&said);
                    let word = if green { "green" } else { "NOT GREEN" };
                    println!("FENCE as the account {word}, {:.1} s: {name}", started.elapsed().as_secs_f32());
                    if !green {
                        red.lock().unwrap().push(format!("{name}: {}\n{said}", o.status));
                    }
                }
            });
        }
    });
    let red = red.into_inner().unwrap();
    assert!(
        red.is_empty(),
        "NOT MEASURED: {} of {} not green as the account:\n{}",
        red.len(),
        names.len(),
        red.join("\n")
    );
    println!("FENCE as the account: all {} green", names.len());
}

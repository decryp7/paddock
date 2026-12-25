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

/// Every entry below `dir` and `dir` itself, none when it is not there; a link is listed, never followed.
pub fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut next: Vec<_> = dir.symlink_metadata().is_ok().then(|| dir.to_path_buf()).into_iter().collect();
    while let Some(p) = next.pop() {
        if std::fs::symlink_metadata(&p).unwrap().is_dir() {
            next.extend(std::fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
        }
        found.push(p);
    }
    found.sort();
    found
}

/// The programs that run as `uid`, each with its state, its parent and its words. One that has ended and that nobody has waited for (`Z`)
/// is named apart by [`Place::run`]: it does nothing any more.
fn programs_of(uid: u32) -> Vec<String> {
    let all = std::fs::read_dir("/proc").expect("NOT MEASURED: /proc cannot be read");
    all.flatten()
        .filter(|e| e.file_name().to_string_lossy().parse::<u32>().is_ok() && e.metadata().is_ok_and(|m| m.uid() == uid))
        .map(|e| {
            let read = |f: &str| std::fs::read_to_string(e.path().join(f)).unwrap_or_default();
            let stat = read("stat");
            let state: Vec<&str> = stat
                .rsplit_once(") ")
                .map_or(Vec::new(), |(_, after)| after.split(' ').take(2).collect());
            let (name, words) = (read("comm"), read("cmdline").replace('\0', " "));
            format!("{}: process {:?} {} {words}", state.join(", parent "), e.file_name(), name.trim())
        })
        .collect()
}

/// The numbers that [`free_account`] gives.
const ACCOUNTS: std::ops::Range<u32> = 200..900;

/// A number that no account of the image and no program has, claimed for one folder until the value goes. The numbers of services, below 1000:
/// a container may know only the first 65536 ("Invalid argument" for any other, run 12243), and a program of a person's number that cannot be
/// looked at keeps every folder in the clean-up's tests.
fn free_account() -> (u32, tempfile::TempDir) {
    let known = std::fs::read_to_string("/etc/passwd").expect("NOT MEASURED: /etc/passwd cannot be read");
    let taken = |uid: u32| known.lines().any(|l| l.split(':').nth(2) == Some(&uid.to_string()));
    let start = std::process::id();
    for n in 0..ACCOUNTS.len() as u32 {
        let uid = ACCOUNTS.start + (start.wrapping_mul(13) + n) % ACCOUNTS.len() as u32;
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
        paddock_testkit::wait::wait_for_seen("the account has no program left", || {
            let (ended, left): (Vec<_>, Vec<_>) = programs_of(self.uid).into_iter().partition(|p| p.starts_with('Z'));
            if !left.is_empty() {
                return Err(left);
            }
            if !ended.is_empty() {
                println!("FENCE ended, and nobody has waited for them: {ended:?}");
            }
            Ok(())
        });
        o
    }

    /// Looks for every place outside `open` that the account can write to, on every mounted disk. `Err` names what is of value or could not be
    /// looked at. It changes nothing: `find` asks the kernel for the right, and a socket is connected to and closed.
    pub fn look(&self) -> Result<(), String> {
        let end = Instant::now() + Duration::from_mins(9);
        let mut wrong = Vec::new();
        let layer = std::fs::metadata("/").unwrap().dev();
        let mounts = std::fs::read_to_string("/proc/self/mountinfo").unwrap();
        for line in mounts.lines() {
            let (left, right) = line.split_once(" - ").unwrap();
            let left: Vec<&str> = left.split(' ').collect();
            let (source, at, kind) = (left[3], left[4], right.split(' ').next().unwrap());
            let time = end.saturating_duration_since(Instant::now());
            if time < Duration::from_secs(5) {
                wrong.push(format!("not looked at in the time: {at}"));
                continue;
            }
            let started = Instant::now();
            let mut find = self.cmd_within(time, "find");
            find.arg(at).args(["-xdev", "-path"]).arg(&self.open).arg("-prune");
            // The folder of a program holds only that program's own things; the account's hold on programs has a test of its own.
            find.args(["-o", "-regex", "/proc/[0-9]+", "-prune", "-o", "-writable", "!", "-type", "l"]);
            let o = self.run(find.args(["-printf", "%y %m %U %p\\n"]).env("LC_ALL", "C"));
            let (found, said) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            println!(
                "FENCE looked at {at} ({kind}, {source}): {} open to the account, {} closed to it, {:.1} s",
                found.lines().count(),
                said.lines().count(),
                started.elapsed().as_secs_f32()
            );
            wrong.extend(said.lines().filter(|l| !closed(l)).map(|l| format!("not looked at: {l}")));
            // The container's own layer (on no mount, by the number of the disk), and the volume that carries the number of this job's task.
            let volume = source.contains("GITEA-ACTIONS-TASK");
            let of_this_job =
                |path: &str| volume || (at == "/" && kind == "overlay" && std::fs::symlink_metadata(path).is_ok_and(|m| m.dev() == layer));
            let (mut goes, mut cache) = (Vec::new(), Vec::new());
            for line in found.lines() {
                let path = line.splitn(4, ' ').nth(3).unwrap_or_default();
                if let Some(why) = self.harmless(line) {
                    println!("FENCE open to everybody, but {why}: {line}");
                } else if of_this_job(path) {
                    goes.push(line.to_string());
                } else if Path::new(path).starts_with(CACHE) {
                    cache.push(line.to_string());
                } else {
                    wrong.push(format!("open to the account: {line}"));
                }
            }
            if !goes.is_empty() {
                println!(
                    "FENCE open to everybody, but it goes with the container of this job ({source}): {}",
                    short(&goes, 0)
                );
            }
            if !cache.is_empty() {
                println!(
                    "FENCE open to everybody, a cache of compiled code that is listed before and after: {}",
                    short(&cache, 12)
                );
                wrong.extend(SharedCache::before().describe().err());
            }
        }
        for p in ["/var/run/docker.sock", "/run/docker.sock"] {
            let said = self.connect(p);
            println!("FENCE connect to {p}: {said}");
            if said == "connected" {
                wrong.push(format!("open to the account: {p}"));
            }
        }
        if wrong.is_empty() { Ok(()) } else { Err(short(&wrong, 60)) }
    }

    fn connect(&self, socket: &str) -> String {
        let ask = r#"use IO::Socket::UNIX; my $s = IO::Socket::UNIX->new(Peer => $ARGV[0]); print $s ? "connected" : ($! + 0) . " $!";"#;
        String::from_utf8_lossy(&self.run(self.cmd("perl").args(["-e", ask, socket])).stdout).into_owned()
    }

    /// Why a place that is open to everybody is no way to somebody's data; `line` is what `find` prints in [`Place::look`].
    fn harmless(&self, line: &str) -> Option<&'static str> {
        let mut words = line.splitn(4, ' ');
        let (kind, mode, owner, path) = (words.next()?, words.next()?, words.next()?, words.next()?);
        match kind {
            // A new file there goes with the container.
            "d" if mode.len() == 4
                && mode.starts_with('1')
                && owner != self.uid.to_string()
                && ["/tmp", "/var/tmp", "/dev/shm", "/dev/mqueue", "/run/lock", "/tmp/.X11-unix", SHARED].contains(&path) =>
            {
                Some("sticky, so only the owner of a file there can delete or rename it")
            }
            "c" if keeps_nothing(Path::new(path)) => Some("a device that keeps nothing"),
            "f" if path.starts_with("/proc/pressure/") => Some("a question to the kernel, which keeps nothing"),
            "s" if self.connect(path) != "connected" => Some("nobody answers there"),
            _ => None,
        }
    }
}

/// The one shared folder that is open to everybody and accepted: a part of a compiler cache, from which only cached code can be lost.
const CACHE: &str = "/sccache/preprocessor";

/// The folder that jobs share: sticky, so nobody can delete or rename what others have there, but everybody can make a new name.
const SHARED: &str = "/sccache";

/// What lies in [`CACHE`], read by root: the size, the time and the owner of each file and folder; and the names directly in [`SHARED`].
pub struct SharedCache(
    std::collections::BTreeMap<PathBuf, (bool, u64, i64, i64, u32, u32)>,
    std::collections::BTreeMap<PathBuf, u32>,
);

impl SharedCache {
    pub fn before() -> SharedCache {
        let (mut all, mut next) = (std::collections::BTreeMap::new(), vec![PathBuf::from(CACHE)]);
        while let Some(p) = next.pop() {
            // Another job may delete one while this reads.
            let gone = |e: &std::io::Error| {
                assert_eq!(
                    e.kind(),
                    std::io::ErrorKind::NotFound,
                    "NOT MEASURED: {} cannot be read: {e}",
                    p.display()
                )
            };
            let m = match p.symlink_metadata() {
                Ok(m) => m,
                Err(e) => {
                    gone(&e);
                    continue;
                }
            };
            if m.is_dir() {
                match std::fs::read_dir(&p) {
                    Ok(list) => next.extend(list.map(|e| e.expect("NOT MEASURED: the shared cache cannot be read").path())),
                    Err(e) => gone(&e),
                }
            }
            all.insert(p, (m.is_dir(), m.len(), m.mtime(), m.mtime_nsec(), m.uid(), m.mode()));
        }
        let names = std::fs::read_dir(SHARED)
            .into_iter()
            .flatten()
            .map(|e| e.expect("NOT MEASURED: /sccache cannot be read"));
        let names = names.filter_map(|e| Some((e.path(), e.metadata().ok()?.uid()))).collect();
        SharedCache(all, names)
    }

    /// Prints what it is. `Err`: something in it is no entry of a compiler cache, by its name.
    fn describe(&self) -> Result<(), String> {
        let files: Vec<_> = self.0.iter().filter(|(_, v)| !v.0).collect();
        let mut kinds = std::collections::BTreeMap::<String, usize>::new();
        let mut odd = Vec::new();
        for (path, (dir, _, _, _, uid, mode)) in &self.0 {
            let names = path.strip_prefix(CACHE).unwrap();
            let hex = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            let shape: Vec<String> = names
                .iter()
                .map(|n| n.to_string_lossy())
                .map(|n| if hex(&n) { format!("hex{}", n.len()) } else { n.into_owned() })
                .collect();
            let name = names.file_name().unwrap_or_default().to_string_lossy();
            if !names.as_os_str().is_empty() && !(hex(&name) && (*dir && name.len() <= 2 || !*dir && name.len() >= 32)) {
                odd.push(path.display().to_string());
            }
            let what = if *dir { "folder" } else { "file" };
            *kinds
                .entry(format!("{what} {} {:o} of {uid}", shape.join("/"), mode & 0o7777))
                .or_default() += 1;
        }
        println!(
            "FENCE {CACHE}: {} files, {} bytes; kinds: {kinds:?}",
            files.len(),
            files.iter().map(|(_, v)| v.1).sum::<u64>()
        );
        let mut by_time = files.clone();
        by_time.sort_by_key(|(_, v)| (v.2, v.3));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        for (what, entry) in [("oldest", by_time.first()), ("newest", by_time.last())] {
            if let Some((path, (_, size, time, ..))) = entry {
                let days = (now as f64 - *time as f64) / 86400.0;
                let start: Vec<u8> = std::fs::read(path).unwrap_or_default().into_iter().take(16).collect();
                println!(
                    "FENCE {CACHE}: {what} {} of {size} bytes, written {time} ({days:.2} days ago), starts with {start:02x?}",
                    path.display()
                );
            }
        }
        if odd.is_empty() {
            Ok(())
        } else {
            Err(format!("no entry of a compiler cache in {CACHE}: {}", short(&odd, 20)))
        }
    }

    /// Nothing went since [`SharedCache::before`], and nothing there belongs to an account of a test. What another job writes meanwhile is
    /// new or changed, and is printed.
    pub fn is_unchanged(&self) {
        let after = SharedCache::before();
        let gone: Vec<_> = self.0.keys().filter(|p| !after.0.contains_key(*p)).collect();
        let written: Vec<_> = after.0.iter().filter(|(p, v)| self.0.get(*p) != Some(v)).collect();
        println!(
            "FENCE {CACHE}: {} entries before, {} after, {} gone, new or changed: {written:?}",
            self.0.len(),
            after.0.len(),
            gone.len()
        );
        assert!(
            gone.is_empty(),
            "NOT MEASURED: deleted in {CACHE} meanwhile, by whom is not known: {gone:?}"
        );
        let ours: Vec<_> = written.iter().filter(|(_, v)| ACCOUNTS.contains(&v.4)).collect();
        assert!(ours.is_empty(), "NOT MEASURED: an account of a test wrote in {CACHE}: {ours:?}");
        let missing: Vec<_> = self.1.keys().filter(|p| !after.1.contains_key(*p)).collect();
        let new: Vec<_> = after.1.iter().filter(|(p, _)| !self.1.contains_key(*p)).collect();
        println!(
            "FENCE {SHARED}: {} names before, {} after, new (with the owner): {new:?}",
            self.1.len(),
            after.1.len()
        );
        assert!(
            missing.is_empty(),
            "NOT MEASURED: missing in {SHARED}, by whom is not known: {missing:?}"
        );
        let ours: Vec<_> = after.1.iter().filter(|(_, uid)| ACCOUNTS.contains(uid)).collect();
        assert!(
            ours.is_empty(),
            "NOT MEASURED: an account of a test has a name in {SHARED}: {ours:?}"
        );
    }
}

/// Whether this is `null` (also under the name of a file of the kernel that the container hides), `zero`, `full`, `random`, `urandom`, `tty` or
/// `ptmx`, by the number of the device.
fn keeps_nothing(path: &Path) -> bool {
    let number = |p: &Path| std::fs::metadata(p).map(|m| m.rdev()).ok();
    let known = ["null", "zero", "full", "random", "urandom", "tty", "ptmx", "pts/ptmx"].map(|n| number(format!("/dev/{n}").as_ref()));
    number(path).is_some_and(|n| known.contains(&Some(n)))
}

/// Whether `line` of `find` says that something went meanwhile, or names a folder that is closed to the account: it has no right to enter it, or
/// root itself can't look into it, or all in it, which root lists here, is closed as well.
fn closed(line: &str) -> bool {
    if line.ends_with(": No such file or directory") {
        return true;
    }
    let Some(dir) = line.strip_prefix("find: '").and_then(|l| l.strip_suffix("': Permission denied")) else {
        return false;
    };
    let shut = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.mode() & if m.is_dir() { 0o003 } else { 0o002 } == 0);
    match std::fs::read_dir(dir) {
        _ if std::fs::metadata(dir).is_ok_and(|m| m.mode() & 0o001 == 0) => true,
        // Gone by now: a folder of another test at the same time, for example (run 12250).
        Err(e) => matches!(e.kind(), std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound),
        Ok(all) => all.into_iter().all(|e| e.is_ok_and(|e| shut(&e.path()))),
    }
}

/// How many there are for each folder, 2 names deep, and the first lines.
fn short(lines: &[String], first: usize) -> String {
    let mut folders = std::collections::BTreeMap::<String, usize>::new();
    for l in lines {
        let path = l.find('/').map_or("", |i| &l[i..]);
        *folders.entry(path.split('/').take(3).collect::<Vec<_>>().join("/")).or_default() += 1;
    }
    let folders: Vec<_> = folders.iter().map(|(f, n)| format!("{f} ({n})")).collect();
    let shown: Vec<_> = lines.iter().take(first).map(String::as_str).collect();
    format!("{} in {}\n{}", lines.len(), folders.join(", "), shown.join("\n"))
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

/// Builds the test kit's stand-in program where the tests look for it, which the account can't do.
fn make_stand_in() {
    let dir = tempfile::tempdir().unwrap();
    let made = paddock_testkit::StandIn::new(dir.path(), "x").install();
    made.expect("NOT MEASURED: no stand-in program");
}

/// Whether a test said that it could not look: it then counts as passed, but shows nothing.
fn skipped(said: &str) -> bool {
    said.contains("NOT MEASURED")
}

/// The tests of this test program that `wanted` picks, each run as the account with nothing taken out: all must be green, or a red one
/// later on would prove nothing.
pub fn all_green(wanted: &dyn Fn(&str) -> bool) {
    let cache = SharedCache::before();
    make_stand_in();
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
    cache.is_unchanged();
}

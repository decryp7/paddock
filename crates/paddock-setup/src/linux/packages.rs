//! The programs that know the installed packages: `dpkg-query`, `dpkg-deb` and `apt-get`. What they print is read once, here.

use super::apply::{Stopped, stopped};
use crate::apply::Refusal;
use paddock_proc::{Limits, Outcome, Output, clean_env, command, run_bounded};
use paddock_updater::packaging::Packaging;
use paddock_updater::rules::Inside;
use semver::Version;
use std::io;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::time::Duration;

/// What the system knows of packages, and the one that installs them. A test has its own.
pub trait Packages {
    /// The package that `program` was installed with.
    ///
    /// # Errors
    /// It is not known, and why.
    fn owner(&mut self, program: &Path) -> Result<String, String>;
    /// The installed version of `package`.
    ///
    /// # Errors
    /// It is not installed whole, or that is not known.
    fn installed(&mut self, package: &str) -> Result<Version, String>;
    /// What the package file `copy` says about itself.
    ///
    /// # Errors
    /// It can't be read.
    fn inside(&mut self, copy: &Path) -> Result<Inside, String>;
    /// Installs `copy`, and what it needs besides.
    ///
    /// # Errors
    /// What the system said.
    fn install(&mut self, copy: &Path) -> Result<(), Stopped>;
}

/// The packages of Debian and Ubuntu.
#[derive(Debug, Default)]
pub struct Debian;

const DPKG_QUERY: &str = "/usr/bin/dpkg-query";
const DPKG_DEB: &str = "/usr/bin/dpkg-deb";
const APT_GET: &str = "/usr/bin/apt-get";

/// How `apt-get` is asked. Nobody can answer it: it says yes for itself, never removes a package for the update, keeps settings that an
/// administrator has changed, and waits for another installation, but not for ever.
const INSTALL: [&str; 10] = [
    "install",
    "--yes",
    "--quiet",
    "--no-remove",
    "--option",
    "Dpkg::Options::=--force-confdef",
    "--option",
    "Dpkg::Options::=--force-confold",
    "--option",
    "DPkg::Lock::Timeout=120",
];

/// Whoever installs or removes packages holds this lock of dpkg.
const LOCK: &str = "/var/lib/dpkg/lock-frontend";

/// Ends an installation that hangs. Late, because it may leave the package half installed.
const SILENT: Duration = Duration::from_secs(30 * 60);

impl Packages for Debian {
    fn owner(&mut self, program: &Path) -> Result<String, String> {
        let mut asked = command(DPKG_QUERY);
        asked.arg("--search").arg(program);
        owner_in(&said(asked, Limits::hang_guarded())?, program)
    }

    fn installed(&mut self, package: &str) -> Result<Version, String> {
        let mut asked = command(DPKG_QUERY);
        asked.args([
            "--show",
            "--showformat=${db:Status-Status} ${Version}",
            package,
        ]);
        installed_in(&said(asked, Limits::hang_guarded())?)
    }

    fn inside(&mut self, copy: &Path) -> Result<Inside, String> {
        let mut asked = command(DPKG_DEB);
        asked.arg("--field").arg(copy).args(["Package", "Version"]);
        inside_in(&said(asked, Limits::hang_guarded())?)
    }

    fn install(&mut self, copy: &Path) -> Result<(), Stopped> {
        let mut asked = command(APT_GET);
        asked.args(INSTALL).arg(copy);
        said(asked, Limits::hang_guarded().stall(SILENT))
            .map(drop)
            .map_err(|why| not_installed(why, is_locked(Path::new(LOCK))))
    }
}

/// Why `apt-get` failed, for the user: it gives the same exit code when it had to wait too long for another installation (`locked`).
fn not_installed(why: String, locked: io::Result<bool>) -> Stopped {
    let refusal = match locked {
        Ok(true) => Refusal::PackagesBusy,
        Ok(false) => Refusal::InstallerEnded,
        // What apt-get says stays the reason.
        Err(unknown) => {
            return stopped(Refusal::InstallerEnded, "the system")(format!(
                "{why} (whether something else is being installed is not known: {unknown})"
            ));
        }
    };
    stopped(refusal, "the system")(why)
}

/// Runs `asked` with nothing of the caller around it, and gives what it printed.
fn said(mut asked: std::process::Command, limits: Limits) -> Result<String, String> {
    let name = asked.get_program().to_string_lossy().into_owned();
    clean_env(&mut asked, &[]);
    asked
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .env("LC_ALL", "C.UTF-8")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .current_dir("/")
        .stdin(std::process::Stdio::null());
    let out = run_bounded(asked, limits).map_err(|why| format!("{name}: {why}"))?;
    answer(&out).map_err(|why| format!("{name} {why}"))
}

/// What a program printed that ended well, or how it ended and its last words.
fn answer(out: &Output) -> Result<String, String> {
    let ended = match (out.unfinished(), out.outcome) {
        (Some(why), _) => why.to_string(),
        (None, Outcome::Exited(status)) if !status.success() => format!("ended with {status}"),
        _ => {
            let text = out.stdout().text();
            return text.map_err(|why| format!("ended, but its answer is not whole: {why}"));
        }
    };
    let words = out.stderr().last_words();
    let words: Vec<&str> = words
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let said = match words.is_empty() {
        true => "nothing".into(),
        false => words.join(" "),
    };
    Err(format!("{ended}, and said: {said}"))
}

/// Whether another program holds the lock of dpkg: it installs or removes something. The lock is of the kind that `fcntl` knows, and is asked,
/// not taken.
fn is_locked(lock: &Path) -> io::Result<bool> {
    // SAFETY: a plain C structure of numbers, for which zero is a value.
    let mut asked: libc::flock = unsafe { std::mem::zeroed() };
    asked.l_type = libc::F_WRLCK as libc::c_short;
    asked.l_whence = libc::SEEK_SET as libc::c_short;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock)?;
    // SAFETY: the file is open and the structure lives until the call returns.
    let done = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &raw mut asked) };
    if done == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(asked.l_type != libc::F_UNLCK as libc::c_short)
}

/// Reads `paddock-sample: /usr/lib/Paddock Sample/paddock-setup`.
fn owner_in(printed: &str, program: &Path) -> Result<String, String> {
    let strange = || format!("no package owns {}: {printed:?}", program.display());
    let line = printed.strip_suffix('\n').unwrap_or(printed);
    let (package, path) = line.split_once(": ").ok_or_else(strange)?;
    // `name:amd64` for a package that can be there for two processors.
    let package = package.split(':').next().unwrap_or(package);
    let known = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    let is_name = package.starts_with(known)
        && package
            .chars()
            .all(|c| known(c) || matches!(c, '+' | '-' | '.'));
    if Path::new(path) == program && is_name {
        Ok(package.to_string())
    } else {
        Err(strange())
    }
}

/// Reads `installed 1.2.0`.
fn installed_in(printed: &str) -> Result<Version, String> {
    printed
        .strip_prefix("installed ")
        .and_then(|version| Packaging::Deb.read_version(version))
        .ok_or_else(|| format!("the installed version is not known: {printed:?}"))
}

/// Reads the two lines `Package: paddock-sample` and `Version: 1.2.0`.
fn inside_in(printed: &str) -> Result<Inside, String> {
    let strange = || format!("the package does not say what it is: {printed:?}");
    let mut lines = printed.lines();
    let mut field = |name: &str| {
        let value = lines.next().and_then(|line| line.strip_prefix(name));
        value.map(str::to_string).ok_or_else(strange)
    };
    let inside = Inside {
        known_as: field("Package: ")?,
        version: field("Version: ")?,
    };
    match lines.next() {
        None => Ok(inside),
        Some(_) => Err(strange()),
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_failed_or_was_ended_leaves_its_cause() {
        let ask = |outcome, says| answer(&Output::fake(outcome, "out", says));
        assert_eq!(ask(Outcome::fake_exit(0), ""), Ok("out".into()));
        let failed = ask(Outcome::fake_exit(100), "\nE: no lock\n").unwrap_err();
        assert!(
            failed.contains("100") && failed.ends_with("said: E: no lock"),
            "{failed}"
        );
        let ended = ask(Outcome::TimedOut, "").unwrap_err();
        assert!(
            ended.len() > 30 && ended.ends_with("said: nothing"),
            "{ended}"
        );
    }

    #[test]
    fn a_failed_install_beside_another_one_says_to_wait() {
        let why = |locked| {
            let stopped = not_installed("apt-get ended with 100".into(), locked);
            assert!(stopped.why.contains("ended with 100"), "{}", stopped.why);
            (stopped.refusal, stopped.why.contains("no such lock"))
        };
        assert_eq!(why(Ok(true)), (Refusal::PackagesBusy, false));
        assert_eq!(why(Ok(false)), (Refusal::InstallerEnded, false));
        let unknown = Err(io::Error::other("no such lock"));
        assert_eq!(why(unknown), (Refusal::InstallerEnded, true));
    }

    /// The real programs, asked only what changes nothing. The package is made here and never installed.
    #[test]
    #[cfg(target_os = "linux")]
    fn the_programs_of_the_system_answer_as_we_read_them() {
        for program in [DPKG_QUERY, DPKG_DEB] {
            if !Path::new(program).try_exists().unwrap() {
                paddock_testkit::not_measured!("this system has no {program}");
            }
        }
        let system = &mut Debian;
        assert_eq!(system.owner(Path::new(DPKG_QUERY)), Ok("dpkg".into()));
        let nobody = system.owner(Path::new("/nobody/has/this")).unwrap_err();
        assert!(nobody.contains("ended with"), "{nobody}");
        // Its version isn't one of ours, but it is read as that of a whole installation.
        let other = system.installed("dpkg").unwrap_err();
        assert!(other.contains("\"installed 1."), "{other}");
        assert!(system.installed("no-such-package-of-ours").is_err());

        let dir = tempfile::tempdir().unwrap();
        let tree = dir.path().join("tree");
        std::fs::create_dir_all(tree.join("DEBIAN")).unwrap();
        let about = "Package: a-b\nVersion: 1.3.0~rc.1\nArchitecture: all\nMaintainer: Try <try@example.invalid>\nDescription: Try\n";
        std::fs::write(tree.join("DEBIAN/control"), about).unwrap();
        let file = dir.path().join("a b.deb");
        let mut build = command(DPKG_DEB);
        build
            .args(["--root-owner-group", "--build"])
            .arg(&tree)
            .arg(&file);
        said(build, Limits::hang_guarded()).unwrap();
        let inside = system.inside(&file).unwrap();
        assert_eq!((&*inside.known_as, &*inside.version), ("a-b", "1.3.0~rc.1"));
        assert!(system.inside(Path::new("/nobody/has/this")).is_err());
    }

    #[test]
    fn a_lock_that_another_program_holds_is_seen_and_not_taken() {
        use paddock_testkit::lock::{await_free, await_held};
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("lock-frontend");
        std::fs::write(&lock, "").unwrap();
        await_free("a lock nobody took", || is_locked(&lock).unwrap());
        // `fcntl` never sees a lock of the same process, so another program has to hold it, as dpkg does.
        let holds = "import fcntl,sys; f=open(sys.argv[1],'w'); fcntl.lockf(f,fcntl.LOCK_EX); print('held',flush=True); sys.stdin.read()";
        let started = paddock_proc::command("python3")
            .args(["-c", holds])
            .arg(&lock)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn();
        let Ok(mut other) = started else {
            paddock_testkit::not_measured!("there is no python3 to hold the lock");
        };
        let mut said = [0; 4];
        io::Read::read_exact(other.stdout.as_mut().unwrap(), &mut said).unwrap();
        await_held("the other program's lock", || is_locked(&lock).unwrap());
        drop(other.stdin.take());
        assert!(other.wait().unwrap().success());
        await_free("the lock after its holder", || is_locked(&lock).unwrap());
    }

    #[test]
    fn the_owner_is_read_only_from_an_answer_about_this_program() {
        let program = Path::new("/usr/lib/A B/paddock-setup");
        let owner = |printed: &str| owner_in(printed, program).ok();
        let ours = Some("a-b".to_string());
        assert_eq!(owner("a-b: /usr/lib/A B/paddock-setup\n"), ours);
        assert_eq!(owner("a-b:amd64: /usr/lib/A B/paddock-setup\n"), ours);
        for strange in [
            "",
            "a-b\n",
            "a-b: /usr/lib/other\n",
            "a, b: /usr/lib/A B/paddock-setup\n",
            "../a: /usr/lib/A B/paddock-setup\n",
            "diversion by a from: /usr/lib/A B/paddock-setup\n",
            "a: /usr/lib/A B/paddock-setup\nb: /usr/lib/A B/paddock-setup\n",
        ] {
            assert_eq!(owner(strange), None, "{strange:?}");
        }
    }

    #[test]
    fn only_a_whole_installation_has_a_version() {
        let try_version = "1.3.0-rc.1".parse().unwrap();
        assert_eq!(installed_in("installed 1.3.0~rc.1"), Ok(try_version));
        for strange in [
            "",
            "unpacked 1.2.0",
            "installed ",
            "installed 1.2.0installed 1.2.0",
        ] {
            assert!(installed_in(strange).is_err(), "{strange:?}");
        }
    }

    #[test]
    fn a_package_has_to_say_its_name_and_version_and_nothing_else() {
        let inside = Inside {
            known_as: "a-b".into(),
            version: "1.2.0".into(),
        };
        assert_eq!(inside_in("Package: a-b\nVersion: 1.2.0\n"), Ok(inside));
        for strange in [
            "",
            "Package: a\n",
            "Version: 1\nPackage: a\n",
            "Package: a\nVersion: 1\n b\n",
        ] {
            assert!(inside_in(strange).is_err(), "{strange:?}");
        }
    }
}

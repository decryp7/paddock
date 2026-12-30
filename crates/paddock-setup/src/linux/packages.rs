//! The programs that know the installed packages: `dpkg-query`, `dpkg-deb` and `apt-get`. What they print is read once, here.

use paddock_proc::{Limits, Outcome, clean_env, command, run_bounded};
use paddock_updater::packaging::Packaging;
use paddock_updater::rules::Inside;
use semver::Version;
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
    fn install(&mut self, copy: &Path) -> Result<(), String>;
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

    fn install(&mut self, copy: &Path) -> Result<(), String> {
        let mut asked = command(APT_GET);
        asked.args(INSTALL).arg(copy);
        said(asked, Limits::hang_guarded().stall(SILENT)).map(drop)
    }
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
    match out.outcome {
        Outcome::Exited(status) if status.success() => {
            out.stdout().text().map_err(|why| format!("{name}: {why}"))
        }
        _ => {
            let words = out.stderr().last_words();
            let words: Vec<&str> = words
                .lines()
                .filter(|line| !line.trim().is_empty())
                .collect();
            Err(format!("{name}: {}", words.join(" ")))
        }
    }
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
mod tests {
    use super::*;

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

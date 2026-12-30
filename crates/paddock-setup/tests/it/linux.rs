//! An update of a package for Linux, with a key made in the test, in folders of the test. The system's programs are played: nothing is
//! installed, and no test needs an administrator.

use paddock_setup::apply::{Refusal, RunId};
use paddock_setup::linux::apply::{Built, Handed, Stopped, apply};
use paddock_setup::linux::packages::Packages;
use paddock_updater::rules::Inside;
use paddock_updater::signing::{SigningKey, comment};
use paddock_updater::{Product, UpdateKey};
use semver::Version;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

const PACKAGE: &str = "try-app";
const NAME: &str = "Try App_1.1.0_amd64.deb";
const PROGRAM: &str = "/usr/lib/Try App/paddock-setup";

/// A system with one package installed. It installs a file by remembering what was in it.
struct System {
    installed: Version,
    inside: Inside,
    /// Done when the system is asked what is in the package, which is after the signature was checked.
    after_the_check: Box<dyn FnMut()>,
    /// What the installation says, and the version that is there after it.
    install: Result<Version, String>,
    got: Option<String>,
}

impl Packages for System {
    fn owner(&mut self, program: &Path) -> Result<String, String> {
        assert_eq!(program, Path::new(PROGRAM));
        Ok(PACKAGE.into())
    }
    fn installed(&mut self, package: &str) -> Result<Version, String> {
        assert_eq!(package, PACKAGE);
        Ok(self.installed.clone())
    }
    fn inside(&mut self, copy: &Path) -> Result<Inside, String> {
        // Nobody else may read it yet: it could be somebody's secret file.
        for (path, mode) in [(copy, 0o600), (copy.parent().unwrap(), 0o700)] {
            assert_eq!(rights(path), mode, "{}", path.display());
        }
        (self.after_the_check)();
        Ok(self.inside.clone())
    }
    fn install(&mut self, copy: &Path) -> Result<(), Stopped> {
        for (path, mode) in [(copy, 0o644), (copy.parent().unwrap(), 0o755)] {
            assert_eq!(rights(path), mode, "{}", path.display());
        }
        self.got = Some(std::fs::read_to_string(copy).unwrap());
        self.installed = self.install.clone().map_err(|why| Stopped {
            refusal: Refusal::PackagesBusy,
            why,
        })?;
        Ok(())
    }
}

fn rights(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

struct Try {
    dir: tempfile::TempDir,
    key: SigningKey,
    system: System,
    handed: Handed,
}

impl Try {
    /// Version 1.0.0 is installed, and the download holds "new" and is signed as version 1.1.0.
    fn new() -> Try {
        let dir = tempfile::tempdir().unwrap();
        let key = SigningKey::generate().unwrap();
        std::fs::create_dir(dir.path().join("lib")).unwrap();
        let file = dir.path().join("download");
        std::fs::write(&file, "new").unwrap();
        let next = Version::new(1, 1, 0);
        let caller = std::fs::metadata(&file).unwrap().uid();
        Try {
            system: System {
                installed: Version::new(1, 0, 0),
                inside: Inside {
                    known_as: PACKAGE.into(),
                    version: "1.1.0".into(),
                },
                after_the_check: Box::new(|| {}),
                install: Ok(next.clone()),
                got: None,
            },
            handed: Handed {
                file,
                signature: key.sign(b"new", &comment(NAME, "1.1.0")),
                version: next,
                size: Some(3),
                caller,
            },
            dir,
            key,
        }
    }

    fn updates(&self) -> PathBuf {
        self.dir.path().join("lib").join(PACKAGE).join("updates")
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.updates().join("setup.log")).unwrap()
    }

    fn run_where(&mut self, of_root: &dyn Fn(&Path) -> Result<(), String>) -> Result<(), Stopped> {
        let built = Built {
            product: Product::new("Try App").unwrap(),
            key: UpdateKey::parse(&self.key.public_text()).unwrap(),
        };
        let state = self.dir.path().join("lib");
        let system = &mut self.system;
        apply(
            &self.handed,
            &built,
            Path::new(PROGRAM),
            &state,
            of_root,
            system,
        )
    }

    fn run(&mut self) -> Result<(), Stopped> {
        self.run_where(&|_| Ok(()))
    }

    /// It is refused for this reason, before anything was installed, and nothing is left but the log and the lock.
    #[track_caller]
    fn refused(&mut self, refusal: Refusal) {
        let stopped = self.run().expect_err("it was installed");
        assert_eq!(stopped.refusal, refusal, "{}", stopped.why);
        assert_eq!(self.system.got, None);
        self.leaves_only_the_log();
        let log = self.log();
        assert!(log.contains(&format!("{refusal:?}")), "{log}");
    }

    #[track_caller]
    fn leaves_only_the_log(&self) {
        let names = std::fs::read_dir(self.updates()).unwrap();
        let mut names: Vec<_> = names.map(|e| e.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["lock", "setup.log"]);
    }
}

#[test]
fn n_becomes_n_plus_1() {
    let mut new = Try::new();
    new.run().unwrap();
    assert_eq!(new.system.got.as_deref(), Some("new"));
    new.leaves_only_the_log();
}

#[test]
fn a_package_signed_with_another_key_is_refused() {
    let mut new = Try::new();
    let other = SigningKey::generate().unwrap();
    new.handed.signature = other.sign(b"new", &comment(NAME, "1.1.0"));
    new.refused(Refusal::SignatureInvalid);
}

#[test]
fn a_package_with_other_bytes_than_the_signed_ones_is_refused() {
    let mut new = Try::new();
    std::fs::write(&new.handed.file, "bad").unwrap();
    new.refused(Refusal::SignatureInvalid);
}

#[test]
fn a_signed_package_of_another_product_or_kind_is_refused() {
    for name in ["Other_1.1.0_amd64.deb", "Try App_1.1.0_amd64.AppImage"] {
        let mut new = Try::new();
        new.handed.signature = new.key.sign(b"new", &comment(name, "1.1.0"));
        new.refused(Refusal::WrongProduct);
    }
}

#[test]
fn a_package_that_names_itself_otherwise_is_refused() {
    for (name, version) in [("other", "1.1.0"), (PACKAGE, "9.0.0")] {
        let mut new = Try::new();
        new.system.inside = Inside {
            known_as: name.into(),
            version: version.into(),
        };
        new.refused(Refusal::WrongProduct);
    }
}

#[test]
fn the_same_or_an_older_version_is_refused() {
    for installed in [Version::new(1, 1, 0), Version::new(2, 0, 0)] {
        let mut new = Try::new();
        new.system.installed = installed;
        new.refused(Refusal::NotNewer);
    }
}

/// Whoever asks for a file that isn't theirs gets the same answer whether it is there or not, and hears nothing of its size.
#[test]
fn what_is_no_file_of_the_callers_gets_one_and_the_same_answer() {
    let answer = |change: &dyn Fn(&mut Try)| {
        let mut new = Try::new();
        change(&mut new);
        new.refused(Refusal::SourceNotLocal);
        let stopped = new.run().unwrap_err();
        assert!(new.log().contains(&stopped.why), "{}", new.log());
        stopped
    };
    let gone = answer(&|new| new.handed.file = new.dir.path().join("gone"));
    let theirs = answer(&|new| {
        new.handed.caller += 1;
        new.handed.size = Some(2);
    });
    let link = answer(&|new| {
        let link = new.dir.path().join("link");
        std::os::unix::fs::symlink(&new.handed.file, &link).unwrap();
        new.handed.file = link;
    });
    let second = answer(&|new| {
        // conformance: not-a-program — a text file of the test
        std::fs::hard_link(&new.handed.file, new.dir.path().join("second")).unwrap();
    });
    let folder = answer(&|new| new.handed.file = new.dir.path().to_path_buf());
    // Nobody writes into the pipe: who opened it and waited would wait for ever.
    let pipe = answer(&|new| {
        let pipe = new.dir.path().join("pipe");
        let made = paddock_proc::command("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        new.handed.file = pipe;
    });
    for other in [theirs, link, second, folder, pipe] {
        assert_eq!(other, gone);
    }
}

#[test]
fn a_too_large_file_is_refused() {
    let mut new = Try::new();
    new.handed.size = Some(2);
    new.refused(Refusal::TooLarge);
}

#[test]
fn a_file_swapped_after_the_check_is_not_installed() {
    let mut new = Try::new();
    let download = new.handed.file.clone();
    new.system.after_the_check = Box::new(move || {
        std::fs::remove_file(&download).unwrap();
        std::fs::write(&download, "bad").unwrap();
    });
    new.run().unwrap();
    assert_eq!(new.system.got.as_deref(), Some("new"));
}

#[test]
fn a_second_run_is_refused_while_the_first_is_at_work() {
    use paddock_env::held_lock::{HeldLock, Mode};
    let mut new = Try::new();
    std::fs::create_dir_all(new.updates()).unwrap();
    let file = std::fs::File::create(new.updates().join("lock")).unwrap();
    let first = HeldLock::try_lock(file, Mode::Exclusive).unwrap().unwrap();
    let at_work = new.updates().join(RunId::new(1, 2).as_str());
    std::fs::create_dir(&at_work).unwrap();
    assert_eq!(new.run().unwrap_err().refusal, Refusal::Busy);
    // It took nothing away from the first.
    assert!(at_work.metadata().unwrap().is_dir());
    first.release().unwrap();
    new.run().unwrap();
    // The first ended without clearing up, so the next one did.
    new.leaves_only_the_log();
}

#[test]
fn a_folder_that_others_may_change_is_not_used() {
    let mut new = Try::new();
    for bad in ["lib", "updates"] {
        let not_this = |path: &Path| match path.ends_with(bad) {
            true => Err("somebody may write there".to_string()),
            false => Ok(()),
        };
        let stopped = new.run_where(&not_this).unwrap_err();
        assert_eq!(stopped.refusal, Refusal::UpdatesFolder);
        assert_eq!(new.system.got, None);
    }
    // Not even a log is written there.
    assert_eq!(std::fs::read_dir(new.updates()).unwrap().count(), 0);
}

#[test]
fn a_failed_install_writes_its_cause() {
    let failed = [
        (
            Err("E: it is broken".to_string()),
            "E: it is broken",
            Refusal::PackagesBusy,
        ),
        (
            Ok(Version::new(1, 0, 0)),
            "version 1.0.0 is installed",
            Refusal::InstallerEnded,
        ),
    ];
    for (install, says, refusal) in failed {
        let mut new = Try::new();
        new.system.install = install;
        let stopped = new.run().unwrap_err();
        assert_eq!(stopped.refusal, refusal);
        assert!(stopped.why.contains(says), "{}", stopped.why);
        new.leaves_only_the_log();
        let log = new.log();
        assert!(log.contains(says), "{log}");
    }
}

//! `apply-update` on Linux: puts a signed package in the place of the installed one. It runs with the rights of an administrator, after
//! `pkexec` has asked for the password.
//!
//! Nothing that the caller says is believed. The download may be swapped at any time, so it is opened once, copied into a folder that only
//! the administrator may read, and from then on only the copy counts. Whether it fits is decided by [`paddock_updater::rules::decide`], as on
//! every system; the installed version and the package's name come from the system.

use super::packages::Packages;
use crate::apply::{Refusal, RunId, copy_limit};
use crate::log::{Clock, SetupLog, Sink};
use crate::logfs::{FileLog, SystemClock};
use paddock_env::held_lock::{HeldLock, Mode};
use paddock_proc::cleanup::remove_dir_all_warn;
use paddock_updater::packaging::Packaging;
use paddock_updater::rules::{App, Update, decide};
use paddock_updater::signature::verify;
use paddock_updater::{Product, UpdateKey};
use semver::Version;
use std::fs::{DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Read, Seek};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Where the system keeps what its packages remember.
pub const STATE: &str = "/var/lib";

/// What was handed over. Nobody has checked it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handed {
    /// The download.
    pub file: PathBuf,
    /// The base64 text of its signature.
    pub signature: String,
    /// The version that the user was shown.
    pub version: Version,
    /// The size that was announced.
    pub size: Option<u64>,
    /// The user who asked, as the system says it. Only a file of theirs is read.
    pub caller: u32,
}

/// What was built into this program.
#[derive(Debug, Clone)]
pub struct Built {
    /// The app.
    pub product: Product,
    /// The update key.
    pub key: UpdateKey,
}

/// Why nothing was installed: the kind, which has an exit code, and what was seen, which is only for the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stopped {
    /// The kind.
    pub refusal: Refusal,
    /// What was seen.
    pub why: String,
}

pub(super) fn stopped<E: std::fmt::Display>(
    refusal: Refusal,
    what: &str,
) -> impl Fn(E) -> Stopped + '_ {
    move |why| Stopped {
        refusal,
        why: format!("{what}: {why}"),
    }
}

/// A step with a file that the system refused.
fn io(what: &str) -> impl Fn(io::Error) -> Stopped + '_ {
    move |why| stopped((&why).into(), what)(why)
}

/// Says whether a folder and all above it belong to root and only root may change them.
pub type OfRoot<'a> = &'a dyn Fn(&Path) -> Result<(), String>;

/// The updates folder of an installed package. There is one only when it is known that nobody else may change it.
#[derive(Debug)]
pub struct Updates(PathBuf);

impl Updates {
    /// `<state>/<package>/updates`, made if it isn't there.
    fn of(state: &Path, package: &str, of_root: OfRoot) -> Result<Updates, Stopped> {
        let changeable = stopped(Refusal::UpdatesFolder, "the updates folder");
        of_root(state).map_err(&changeable)?;
        let home = state.join(package);
        let updates = home.join("updates");
        for folder in [&home, &updates] {
            match DirBuilder::new().mode(0o755).create(folder) {
                Err(why) if why.kind() != ErrorKind::AlreadyExists => {
                    let full = Refusal::from(&why) == Refusal::DiskFull;
                    let refusal = if full {
                        Refusal::DiskFull
                    } else {
                        Refusal::NoFolder
                    };
                    return Err(stopped(refusal, "the updates folder can't be made")(why));
                }
                _ => {}
            }
        }
        of_root(&updates).map_err(&changeable)?;
        Ok(Updates(updates))
    }

    fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// Only one update at a time.
    fn lock(&self) -> Result<HeldLock, Stopped> {
        let path = self.at("lock");
        let unknown = stopped(Refusal::LockUnknown, "the lock can't be taken");
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(&path)
            .map_err(&unknown)?;
        match HeldLock::try_lock(file, Mode::Exclusive).map_err(&unknown)? {
            Some(held) => Ok(held),
            None => Err(Stopped {
                refusal: Refusal::Busy,
                why: "its lock is held".into(),
            }),
        }
    }

    /// Removes the folders of runs that were ended. Only for the holder of the lock.
    fn sweep(&self, _held: &HeldLock) -> io::Result<()> {
        for entry in std::fs::read_dir(&self.0)? {
            let entry = entry?;
            let is_run = entry.file_name().to_str().is_some_and(RunId::is_run_folder);
            if is_run {
                remove_dir_all_warn(&entry.path());
            }
        }
        Ok(())
    }
}

/// The folder of one run. It goes with all that is in it.
struct Run(PathBuf);

impl Run {
    fn new(updates: &Updates) -> io::Result<Run> {
        let id = RunId::new(std::process::id(), SystemClock.unix_ms());
        let folder = updates.at(id.as_str());
        DirBuilder::new().mode(0o700).create(&folder)?;
        Ok(Run(folder))
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        remove_dir_all_warn(&self.0);
    }
}

/// Installs the update that was handed over in the place of the package that `program` belongs to.
///
/// # Errors
/// The old version is still there, or `apt-get` stopped; [`Stopped`] says which.
pub fn apply(
    handed: &Handed,
    built: &Built,
    program: &Path,
    state: &Path,
    of_root: OfRoot,
    packages: &mut dyn Packages,
) -> Result<(), Stopped> {
    let package = packages
        .owner(program)
        .map_err(stopped(Refusal::NoPackage, "the installed package"))?;
    let updates = Updates::of(state, &package, of_root)?;
    let place = FileLog::new(updates.at("setup.log"));
    let mut log = SetupLog::in_updates(&updates, place, SystemClock);
    let phase = log.begin("apply-update");
    log.line("apply-update", &format!("version {}", handed.version));
    let done = locked(handed, built, &package, &updates, packages, &mut log);
    let outcome = match &done {
        Ok(()) => "installed".to_string(),
        Err(stopped) => format!("{:?}: {}", stopped.refusal, stopped.why),
    };
    log.end("apply-update", phase, &outcome);
    done
}

fn locked(
    handed: &Handed,
    built: &Built,
    package: &str,
    updates: &Updates,
    packages: &mut dyn Packages,
    log: &mut dyn Sink,
) -> Result<(), Stopped> {
    let held = updates.lock()?;
    updates
        .sweep(&held)
        .map_err(io("earlier updates can't be removed"))?;
    let run = Run::new(updates).map_err(io("no folder could be made"))?;
    let copy = run.0.join("update.deb");
    let mut file = copied(handed, &copy)?;
    log.line("apply-update", "copied");

    let signed = verify(&built.key, &mut file, &handed.signature, None)
        .map_err(|why| stopped((&why).into(), "the signature")(why.into_update_error()))?;
    let inside = packages
        .inside(&copy)
        .map_err(stopped(Refusal::WrongProduct, "the package"))?;
    let installed = packages
        .installed(package)
        .map_err(stopped(Refusal::InstallDir, "the installed package"))?;
    let app = App {
        product: &built.product,
        packaging: Packaging::Deb,
        known_as: package,
        installed,
    };
    let update = Update {
        signed: &signed,
        announced: &handed.version,
        inside: Some(&inside),
    };
    decide(&app, &update).map_err(|misfit| stopped(misfit.clone().into(), "refused")(misfit))?;
    log.line("apply-update", "checked");

    // `apt-get` reads it as a user without rights. Before the check it could have been anybody's secret file.
    let open = |path: &Path, mode| std::fs::set_permissions(path, Permissions::from_mode(mode));
    open(&copy, 0o644)
        .and_then(|()| open(&run.0, 0o755))
        .map_err(io("the copy can't be made ready"))?;
    log.line("apply-update", "apt-get starts");
    let refused = stopped(Refusal::InstallerEnded, "the system");
    packages.install(&copy)?;
    log.line("apply-update", "apt-get ended");
    let now = packages.installed(package).map_err(&refused)?;
    if now != handed.version {
        return Err(refused(format!("version {now} is installed after it")));
    }
    Ok(())
}

/// The same words for whatever isn't a file of the caller's: who asks for `/root/secret` must not learn whether it is there.
const NOT_THEIRS: &str = "it is no file of the caller's";

/// Opens the download, when it is a file of the caller's with one name, and no link.
fn opened(handed: &Handed) -> io::Result<Option<File>> {
    let theirs = |file: &File| {
        let about = file.metadata()?;
        io::Result::Ok(about.is_file() && about.nlink() == 1 && about.uid() == handed.caller)
    };
    let looked_at = |flags| {
        let mut way = OpenOptions::new();
        way.read(true).custom_flags(libc::O_NOFOLLOW | flags);
        way.open(&handed.file)
    };
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // It is looked at before it is opened for reading: some devices do something when they are opened, and a pipe waits.
        let found = looked_at(libc::O_PATH)?;
        if !theirs(&found)? {
            return Ok(None);
        }
        File::open(format!("/proc/self/fd/{}", found.as_raw_fd())).map(Some)
    }
    // Only for the tests on a Mac. No program of a package runs there.
    #[cfg(not(target_os = "linux"))]
    {
        let found = looked_at(libc::O_NONBLOCK)?;
        Ok(theirs(&found)?.then_some(found))
    }
}

/// Copies the download to the new file `to`, which only this user can read. Gives the copy back, to read it from its start.
fn copied(handed: &Handed, to: &Path) -> Result<File, Stopped> {
    let limit = copy_limit(handed.size);
    // conformance: dropped-error — the reason would tell the caller about a file that they can't see
    let Ok(Some(source)) = opened(handed) else {
        return Err(stopped(Refusal::SourceNotLocal, "the download")(NOT_THEIRS));
    };
    let mut copy = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)
        .map_err(io("the copy can't be made"))?;
    // One more than allowed shows that there is more.
    let bytes = io::copy(&mut source.take(limit.saturating_add(1)), &mut copy)
        .map_err(io("the update can't be copied"))?;
    if bytes > limit {
        return Err(stopped(Refusal::TooLarge, "the download")(format!(
            "it has more than {limit} bytes"
        )));
    }
    copy.sync_all()
        .and_then(|()| copy.rewind())
        .map_err(io("the copy can't be written"))?;
    Ok(copy)
}

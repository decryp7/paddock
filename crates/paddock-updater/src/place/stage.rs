//! What the ways without an administrator have in common: the folder beside the app in which an update is made ready, the check of its
//! signature and the steps. The folder is on the same disk, so the last step is only a change of names.

use crate::packaging::Packaging;
use crate::refusal::Refusal;
use crate::signature::{self, Signed, UpdateKey};
use crate::{Package, Product, UpdateError};
use paddock_env::{There, there};
use paddock_proc::cleanup::remove_dir_all_warn;
use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// Older than any update that may still run.
const LEFT_BEHIND: Duration = Duration::from_secs(24 * 3600);

/// How many names are tried for the folder.
const TRIES: usize = 100;

static NEXT: AtomicU64 = AtomicU64::new(0);

/// It goes when it is dropped, with all that is in it.
pub(super) struct Stage(PathBuf);

impl Stage {
    /// Makes the folder beside `app`, for this user only, and removes those that an update left behind when it was ended.
    pub(super) fn beside(app: &Path) -> io::Result<Stage> {
        let above = app
            .parent()
            .ok_or_else(|| io::Error::other("it is in no folder"))?;
        let mut name = beginning(app);
        sweep(above, &name);
        name.push(format!("{}-", std::process::id()));
        for _ in 0..TRIES {
            let mut name = name.clone();
            name.push(NEXT.fetch_add(1, Ordering::Relaxed).to_string());
            let folder = above.join(name);
            match make(&folder) {
                // Left by an earlier program that had the same number.
                Err(why) if why.kind() == ErrorKind::AlreadyExists => {}
                made => return made.map(|()| Stage(folder)),
            }
        }
        Err(io::Error::other(
            "folders of earlier updates take every name. Remove them, or try again tomorrow",
        ))
    }

    /// Leaves the folder there. The sweep of a later update removes it.
    #[cfg(target_os = "macos")]
    pub(super) fn leave(self) {
        std::mem::forget(self);
    }

    /// A place in the folder.
    pub(super) fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        remove_dir_all_warn(&self.0);
    }
}

fn beginning(app: &Path) -> OsString {
    let mut name = OsString::from(".");
    name.push(name_of(app));
    name.push(".paddock-update-");
    name
}

fn make(folder: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(folder)
}

/// Removes the folders in `above` whose names begin with `beginning` and that nobody has touched for a day. An app is never the only copy in
/// one of them: it leaves its place only in the step that puts the new one there.
fn sweep(above: &Path, beginning: &OsString) {
    let read = match there(std::fs::read_dir(above)) {
        There::Yes(read) => read,
        There::No => return,
        There::NotKnown(why) => {
            return log::warn!(
                "what earlier updates left in {} is not looked for: {why}",
                above.display()
            );
        }
    };
    let beginning = beginning.as_encoded_bytes();
    for entry in read {
        let old = entry.and_then(|entry| {
            let ours = entry.file_name().as_encoded_bytes().starts_with(beginning);
            let old = ours && {
                let found = entry.metadata()?;
                let age = SystemTime::now().duration_since(found.modified()?);
                // conformance: dropped-error — one from the future is not old: the clock was set back
                found.is_dir() && age.is_ok_and(|age| age >= LEFT_BEHIND)
            };
            Ok(old.then(|| entry.path()))
        });
        match old {
            Ok(Some(folder)) => {
                log::info!(
                    "{} was left by an earlier update and goes",
                    folder.display()
                );
                remove_dir_all_warn(&folder);
            }
            Ok(None) => {}
            Err(why) => log::warn!("a leftover of an earlier update stays: {why}"),
        }
    }
}

/// What an update has to be signed with, and for whom.
#[derive(Debug, Clone)]
pub struct Ours {
    /// The app.
    pub product: Product,
    /// The update key of this build.
    pub key: UpdateKey,
}

impl Ours {
    /// Checks that the package `copy`, which lies where nobody else puts files, is signed for this app and version.
    pub(super) fn check(
        &self,
        way: Packaging,
        copy: &Path,
        signature: &str,
        announced: &semver::Version,
    ) -> Result<Signed, UpdateError> {
        signature::verify_file(&self.key, copy, signature, &self.product, announced, None).map_err(
            |why| {
                refused(
                    way,
                    (&why).into(),
                    why.into_update_error().detail().unwrap_or_default(),
                )
            },
        )
    }
}

/// How far an update is. After each of these steps a whole app is in its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The download lies beside the app.
    Copied,
    /// The key signed it.
    Checked,
    /// It is taken apart, and what it says about itself is known.
    Opened,
    /// The new app is in the place of the old one.
    Placed,
}

/// What an update asks of the disk. A test can refuse one step, or see their order.
pub trait Disk {
    /// Copies the download.
    fn copy(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::copy(from, to).map(drop)
    }

    /// Has the disk keep what is in the file `file`, or in the folder `file` and everything below it.
    fn keep(&self, file: &Path) -> io::Result<()> {
        each(file, &mut |at, _| std::fs::File::open(at)?.sync_all())
    }

    /// Has the disk keep the names in `folder`.
    fn keep_names(&self, folder: &Path) -> io::Result<()> {
        std::fs::File::open(folder)?.sync_all()
    }

    /// Gives two folders each other's place.
    #[cfg(target_os = "macos")]
    fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
        paddock_env::exchange::exchange(one, other)
    }
}

/// The disk itself.
#[derive(Debug)]
pub struct RealDisk;

impl Disk for RealDisk {}

/// Calls `with` for `at` and for each file and folder below it, what is in a folder before the folder. A link is not followed.
fn each(
    at: &Path,
    with: &mut dyn FnMut(&Path, &std::fs::Metadata) -> io::Result<()>,
) -> io::Result<()> {
    let about = at.symlink_metadata()?;
    if about.is_symlink() {
        return Ok(());
    }
    if about.is_dir() {
        for entry in std::fs::read_dir(at)? {
            each(&entry?.path(), with)?;
        }
    }
    with(at, &about)
}

/// How many bytes are in `at` and below it. `None`: not known.
fn bytes_in(at: &Path) -> Option<u64> {
    let mut all = 0_u64;
    let counted = each(at, &mut |_, about| {
        all = all.saturating_add(if about.is_file() { about.len() } else { 0 });
        Ok(())
    });
    match counted {
        Ok(()) => Some(all),
        Err(why) => {
            log::warn!("how much is in {} is not known: {why}", at.display());
            None
        }
    }
}

/// Hears of each [`Step`].
pub type Tell<'a> = &'a mut dyn FnMut(Step);

/// Writes each step into the log.
pub(super) fn into_the_log() -> impl FnMut(Step) {
    let began = std::time::Instant::now();
    move |step| {
        let ms = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
        log::info!(Step = format!("{step:?}").as_str(), Ms = ms; "update.place");
    }
}

/// An update of this kind of package that was refused, with what was seen.
pub(super) fn refused(
    way: Packaging,
    refusal: Refusal,
    detail: impl std::fmt::Display,
) -> UpdateError {
    UpdateError::Refused {
        refusal,
        way,
        detail: detail.to_string(),
    }
}

/// Why the new version of `app` can't be made ready beside it. `needs`: what has to have room there.
pub(super) fn not_ready(
    way: Packaging,
    app: &Path,
    needs: &[&Path],
    why: &io::Error,
) -> UpdateError {
    let folder = app.parent().unwrap_or(app).display();
    if matches!(
        why.kind(),
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem
    ) {
        return refused(way, Refusal::NotWritable, format!("{folder}: {why}"));
    }
    let refusal = Refusal::from(why);
    if refusal != Refusal::DiskFull {
        return refused(way, refusal, format!("{folder}: {why}"));
    }
    let needs: Option<u64> = needs.iter().map(|at| bytes_in(at)).sum();
    let needs = needs.map_or("how much it needs is not known".into(), |bytes| {
        format!("it needs about {}", paddock_download::human_bytes(bytes))
    });
    refused(
        way,
        refusal,
        format!("{folder} is on it, and {needs} until it is installed"),
    )
}

/// The version of a [`Package`].
pub(super) fn announced(way: Packaging, package: &Package) -> Result<semver::Version, UpdateError> {
    semver::Version::parse(package.version)
        .map_err(|why| refused(way, Refusal::Broken, format!("its version: {why}")))
}

/// The name of a file or folder, for a name beside it.
fn name_of(path: &Path) -> OsString {
    path.file_name().map(OsString::from).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_is_taken_is_passed_over() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Try.app");
        // The next numbers of this process. Other tests of it may take some of them, so there are a few.
        let next = NEXT.load(Ordering::Relaxed);
        for number in next..next + 5 {
            let taken = format!(".Try.app.paddock-update-{}-{number}", std::process::id());
            std::fs::create_dir(dir.path().join(taken)).unwrap();
        }
        let stage = Stage::beside(&app).unwrap();
        assert!(stage.0.metadata().unwrap().is_dir());
        drop(stage);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 5);
    }

    #[test]
    fn a_full_disk_and_a_closed_folder_are_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Try.app");
        std::fs::create_dir(&app).unwrap();
        std::fs::write(app.join("one"), vec![0; 3 << 20]).unwrap();
        let download = dir.path().join("download");
        std::fs::write(&download, vec![0; 2 << 20]).unwrap();
        let folder = dir.path().display().to_string();
        let says = |kind: ErrorKind, needs: &[&Path], refusal: Refusal| {
            let why = not_ready(Packaging::App, &app, needs, &kind.into());
            assert!(
                matches!(&why, UpdateError::Refused { refusal: got, .. } if *got == refusal),
                "{why}"
            );
            let text = why.message();
            assert!(text.contains(&folder), "{text}");
            text
        };
        for full in [ErrorKind::StorageFull, ErrorKind::QuotaExceeded] {
            let text = says(full, &[&app, &download], Refusal::DiskFull);
            assert!(text.contains("needs about 5"), "{text}");
        }
        let gone = dir.path().join("gone");
        let text = says(ErrorKind::StorageFull, &[&app, &gone], Refusal::DiskFull);
        assert!(text.contains("not known"), "{text}");
        for closed in [ErrorKind::PermissionDenied, ErrorKind::ReadOnlyFilesystem] {
            says(closed, &[], Refusal::NotWritable);
        }
        says(ErrorKind::Other, &[], Refusal::Io);
    }

    #[test]
    fn only_old_folders_of_this_app_are_swept_and_the_own_one_goes_at_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Try.app");
        let make = |name: &str, age: Duration| {
            let folder = dir.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join("file"), "x").unwrap();
            let then = SystemTime::now() - age;
            std::fs::File::open(&folder)
                .unwrap()
                .set_modified(then)
                .unwrap();
        };
        make(".Try.app.paddock-update-1-0", LEFT_BEHIND);
        make(".Try.app.paddock-update-2-0", LEFT_BEHIND / 2);
        make(".Other.app.paddock-update-1-0", LEFT_BEHIND * 2);
        make("Try.app", LEFT_BEHIND * 2);
        let there = || {
            let names = std::fs::read_dir(dir.path()).unwrap();
            let mut names: Vec<_> = names.map(|e| e.unwrap().file_name()).collect();
            names.sort();
            names
        };
        let stage = Stage::beside(&app).unwrap();
        let own = name_of(&stage.0);
        let mut wanted: Vec<OsString> = [
            ".Other.app.paddock-update-1-0",
            ".Try.app.paddock-update-2-0",
            "Try.app",
        ]
        .map(OsString::from)
        .to_vec();
        let mut with_own = [wanted.clone(), vec![own]].concat();
        with_own.sort();
        assert_eq!(there(), with_own);
        drop(stage);
        wanted.sort();
        assert_eq!(there(), wanted);
    }
}

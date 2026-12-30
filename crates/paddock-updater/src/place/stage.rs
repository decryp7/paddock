//! What the ways without an administrator have in common: the folder beside the app in which an update is made ready, the check of its
//! signature and the steps. The folder is on the same disk, so the last step is only a change of names.

use crate::signature::{self, Signed, UpdateKey};
use crate::{Package, Product, UpdateError};
use paddock_env::{There, there};
use paddock_proc::cleanup::remove_dir_all_warn;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// Older than any update that may still run.
const LEFT_BEHIND: Duration = Duration::from_secs(24 * 3600);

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
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        name.push(format!("{}-{number}", std::process::id()));
        let folder = above.join(name);
        make(&folder)?;
        Ok(Stage(folder))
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
                // One from the future is not old: the clock was set back.
                let age = SystemTime::now().duration_since(found.modified()?);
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
        copy: &Path,
        signature: &str,
        announced: &semver::Version,
    ) -> Result<Signed, UpdateError> {
        signature::verify_file(&self.key, copy, signature, &self.product, announced, None)
            .map_err(|e| e.into_update_error())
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

pub(super) fn failed<E: std::fmt::Display>(what: &str) -> impl Fn(E) -> UpdateError + '_ {
    move |why| UpdateError::InstallFailed {
        detail: format!("{what}: {why}"),
    }
}

/// Why nothing can be put beside `app`, and what the user can do.
pub(super) fn no_place(app: &Path) -> impl Fn(std::io::Error) -> UpdateError + '_ {
    move |why| {
        let folder = app.parent().unwrap_or(app).display().to_string();
        UpdateError::InstallFailed {
            detail: format!(
                "nothing can be written to {folder}: {why}. Move the app to a folder that you may change, for example Applications in your \
                 home folder, or install the new version from the releases page"
            ),
        }
    }
}

/// The version of a [`Package`].
pub(super) fn announced(package: &Package) -> Result<semver::Version, UpdateError> {
    semver::Version::parse(package.version)
        .map_err(failed("the version of the update can't be read"))
}

/// The name of a file or folder, for a name beside it.
fn name_of(path: &Path) -> OsString {
    path.file_name().map(OsString::from).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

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

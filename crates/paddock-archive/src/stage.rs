//! Extract into a staging folder beside the destination, then swap it in.

use crate::control::Control;
use crate::error::{ArchiveError, Result, io};
use crate::options::Options;
use crate::readers::{Format, read_into};
use crate::writer::Report;
use paddock_env::{There, there};
use paddock_proc::cleanup::remove_dir_all_warn;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// How old a leftover beside a destination is before it is removed: older than any extraction that may still run in another process.
const LEFT_BEHIND: Duration = Duration::from_secs(24 * 3600);

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A staging name for `dest`, unique per process and call: `.<name>.paddock-<kind>-<pid>-<n>` beside it.
fn sibling(dest: &Path, kind: &str) -> PathBuf {
    let name = dest
        .file_name()
        .map_or_else(|| "out".to_string(), |n| n.to_string_lossy().into_owned());
    let parent = parent_of(dest);
    parent.join(format!(
        ".{name}.paddock-{kind}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn parent_of(dest: &Path) -> PathBuf {
    match dest.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// Removes a folder when dropped, unless disarmed: a failure or a cancel leaves no staging behind.
struct Cleanup(Option<PathBuf>);

impl Cleanup {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            remove_dir_all_warn(&p);
        }
    }
}

/// Unpacks `archive` into the folder `dest`, all or nothing: the entries are written to a staging folder beside `dest`
/// (same disk, so the final step is a rename), and only when every entry was written is `dest` replaced by it. A failure, a
/// limit or a cancel removes the staging folder and leaves an existing `dest` exactly as it was (rule 11: build new data,
/// then swap). The format is recognised from the file's content. What a crash left beside `dest` more than a day ago is removed first.
pub fn extract(archive: &Path, dest: &Path, opts: &Options, ctl: &dyn Control) -> Result<Report> {
    let format = Format::sniff(archive)?;
    let parent = parent_of(dest);
    std::fs::create_dir_all(&parent).map_err(io("create folder", &parent))?;
    sweep_stale(dest, LEFT_BEHIND);
    let staging = sibling(dest, "staging");
    std::fs::create_dir(&staging).map_err(io("create folder", &staging))?;
    let mut cleanup = Cleanup(Some(staging.clone()));
    let report = read_into(archive, format, &staging, opts, ctl)?;
    ctl.check()?;
    swap(&staging, dest)?;
    cleanup.disarm();
    Ok(report)
}

/// Unpacks the one file that the `.xz` file `archive` holds to `dest`, whole or not at all: it is written beside `dest`, brought to the disk
/// and then moved there, so an old `dest` stays as it is until the new one is complete. Returns how many bytes it has.
///
/// The smallest of `limits`' file size, total size and ratio stops it while it is written, and so does a cancel. What the file says about its
/// size isn't trusted. Whoever calls checks the checksum before, and sets the right to run the file afterwards.
///
/// # Errors
/// `archive` is no `.xz` file, is damaged, holds more than `limits` allow or needs more than 128 MiB of memory.
#[cfg(feature = "xz")]
pub fn expand_xz(
    archive: &Path,
    dest: &Path,
    limits: &crate::options::Limits,
    ctl: &dyn Control,
) -> Result<u64> {
    match Format::sniff(archive) {
        Ok(Format::TarXz) => {}
        Ok(_) | Err(ArchiveError::Unsupported(_)) => {
            return Err(ArchiveError::Unsupported(format!(
                "{} is not an .xz file. Download it again.",
                archive.display()
            )));
        }
        Err(why) => return Err(why),
    }
    let parent = parent_of(dest);
    std::fs::create_dir_all(&parent).map_err(io("create folder", &parent))?;
    sweep_stale(dest, LEFT_BEHIND);
    let new = sibling(dest, "expand");
    let mut out = std::fs::File::create_new(&new).map_err(io("write", &new))?;
    let done = crate::readers::xz_into(archive, limits, &mut out, &new, ctl)
        .and_then(|n| out.sync_all().map(|()| n).map_err(io("write", &new)))
        .and_then(|n| ctl.check().map(|()| n).map_err(ArchiveError::from));
    // Windows moves no file that is open.
    drop(out);
    let done = done.and_then(|n| {
        std::fs::rename(&new, dest)
            .map(|()| n)
            .map_err(io("move into place", dest))
    });
    if done.is_err() {
        paddock_proc::cleanup::remove_file_warn(&new);
    }
    done
}

/// Replaces `dest` by `staging` (a rename); an existing `dest` is moved aside first and removed afterwards, and put back if the
/// second rename fails.
fn swap(staging: &Path, dest: &Path) -> Result<()> {
    match there(dest.metadata()) {
        There::Yes(found) if found.is_dir() => {}
        There::Yes(_) => {
            return Err(ArchiveError::Io {
                op: "replace",
                path: dest.to_path_buf(),
                source: std::io::Error::other("it is a file, not a folder"),
            });
        }
        There::No => {
            return std::fs::rename(staging, dest).map_err(io("move into place", dest));
        }
        There::NotKnown(why) => return Err(io("replace", dest)(why)),
    }
    let old = sibling(dest, "old");
    std::fs::rename(dest, &old).map_err(io("move aside", dest))?;
    if let Err(e) = std::fs::rename(staging, dest) {
        return Err(ArchiveError::Io {
            op: "move into place",
            path: dest.to_path_buf(),
            source: put_back(&old, dest, e),
        });
    }
    remove_dir_all_warn(&old);
    Ok(())
}

/// Puts the folder that was moved aside back after `why`. When that fails too, the error says where the folder is now.
fn put_back(old: &Path, dest: &Path, why: std::io::Error) -> std::io::Error {
    match std::fs::rename(old, dest) {
        Ok(()) => why,
        Err(back) => std::io::Error::other(format!(
            "{why}; the folder that was there could not be put back ({back}): it is now at {}, move it back yourself",
            old.display()
        )),
    }
}

/// Why a folder that was moved aside has to stay, `None` when `dest` is there again and nobody needs it.
fn still_needed(old: &Path, dest: &Path, found: std::io::Result<Metadata>) -> Option<String> {
    let (old, dest) = (old.display(), dest.display());
    match there(found) {
        There::Yes(found) if found.is_dir() => None,
        There::Yes(_) => Some(format!(
            "{old} stays: {dest} is no folder, so it is the only copy"
        )),
        There::No => Some(format!("{old} stays: it is the only copy of {dest}")),
        There::NotKnown(why) => Some(format!(
            "{old} stays: whether {dest} is there is not known, so it may be the only copy: {why}"
        )),
    }
}

/// Removes staging, expansion and moved-aside leftovers of `dest` that a crash left in its parent folder and that are older
/// than `older_than` (so a run in another process is not touched). Returns how many were removed. A folder that was moved aside stays while
/// `dest` is not there: it is then the only copy. What can't be read or removed stays too, and the log says so.
fn sweep_stale(dest: &Path, older_than: Duration) -> usize {
    sweep(dest, older_than, &mut |dest| dest.metadata())
}

/// [`sweep_stale`] with its look at `dest`, which is made again right before each delete that rests on it.
fn sweep(
    dest: &Path,
    older_than: Duration,
    look: &mut dyn FnMut(&Path) -> std::io::Result<Metadata>,
) -> usize {
    let name = dest
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    /// Where the prefix of a folder that was moved aside stands in the list.
    const OLD: usize = 2;
    let prefixes = [
        format!(".{name}.paddock-staging-"),
        format!(".{name}.paddock-expand-"),
        format!(".{name}.paddock-old-"),
    ];
    let parent = parent_of(dest);
    let read = match there(std::fs::read_dir(&parent)) {
        There::Yes(read) => read,
        There::No => return 0,
        There::NotKnown(why) => {
            log::warn!(
                "leftovers in {} are not looked for: {why}",
                parent.display()
            );
            return 0;
        }
    };
    let mut removed = 0;
    for entry in read {
        let path = match &entry {
            Ok(entry) => entry.path(),
            Err(_) => parent.clone(),
        };
        let swept = entry.and_then(|entry| {
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let Some(kind) = prefixes.iter().position(|p| file_name.starts_with(p)) else {
                return Ok(false);
            };
            let found = entry.metadata()?;
            // One from the future (the clock was set back) is not old.
            if SystemTime::now()
                .duration_since(found.modified()?)
                .is_ok_and(|age| age >= older_than)
            {
                if kind == OLD
                    && let Some(why) = still_needed(&path, dest, look(dest))
                {
                    log::warn!("{why}");
                    return Ok(false);
                }
                if found.is_dir() {
                    std::fs::remove_dir_all(&path)?;
                } else {
                    std::fs::remove_file(&path)?;
                }
                return Ok(true);
            }
            Ok(false)
        });
        match swept {
            Ok(true) => removed += 1,
            Ok(false) => {}
            Err(why) => log::warn!("the leftover {} stays: {why}", path.display()),
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_file_name_is_staged_in_the_current_folder() {
        assert_eq!(parent_of(Path::new("rt")), PathBuf::from("."));
        assert_eq!(parent_of(Path::new("a/rt")), PathBuf::from("a"));
        assert!(sibling(Path::new("rt"), "staging").starts_with("."));
    }

    #[test]
    fn a_failed_second_rename_puts_the_old_folder_back() {
        let d = tempfile::tempdir().unwrap();
        let dest = d.path().join("rt");
        std::fs::create_dir(&dest).unwrap();
        std::fs::write(dest.join("old"), "o").unwrap();
        let e = swap(&d.path().join("no-such-staging"), &dest).unwrap_err();
        assert!(matches!(
            e,
            ArchiveError::Io {
                op: "move into place",
                ..
            }
        ));
        assert_eq!(std::fs::read_to_string(dest.join("old")).unwrap(), "o");
        assert_eq!(
            std::fs::read_dir(d.path()).unwrap().count(),
            1,
            "no moved-aside folder is left"
        );
    }

    #[test]
    fn a_folder_that_cannot_be_put_back_is_named_with_its_new_place() {
        let d = tempfile::tempdir().unwrap();
        let (old, dest) = (d.path().join("old"), d.path().join("rt"));
        std::fs::create_dir(&old).unwrap();
        // Something else took the place meanwhile, so the folder can't go back.
        std::fs::create_dir_all(dest.join("other")).unwrap();
        let e = put_back(&old, &dest, std::io::Error::other("the first cause")).to_string();
        assert!(
            e.contains("the first cause") && e.contains(&old.display().to_string()),
            "{e}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_destination_that_cannot_be_looked_at_is_not_a_free_place() {
        let d = tempfile::tempdir().unwrap();
        // A link to itself: the look fails for an administrator too.
        let dest = d.path().join("rt");
        std::os::unix::fs::symlink(&dest, &dest).unwrap();
        let staging = d.path().join("staging");
        std::fs::create_dir(&staging).unwrap();
        let e = swap(&staging, &dest).unwrap_err();
        assert!(matches!(e, ArchiveError::Io { op: "replace", .. }), "{e}");
    }

    /// The first look says that the folder is there; before the second delete another program takes it away.
    #[test]
    fn a_folder_that_goes_during_the_clean_up_keeps_what_was_moved_aside() {
        let d = tempfile::tempdir().unwrap();
        let dest = d.path().join("rt");
        std::fs::create_dir(&dest).unwrap();
        for _ in 0..2 {
            std::fs::create_dir(sibling(&dest, "old")).unwrap();
        }
        let mut looks = 0;
        let removed = sweep(&dest, Duration::ZERO, &mut |dest| {
            looks += 1;
            if looks > 1 {
                return Err(std::io::ErrorKind::NotFound.into());
            }
            dest.metadata()
        });
        assert_eq!((removed, looks), (1, 2));
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 2);
    }

    #[test]
    fn what_was_moved_aside_is_called_the_only_copy_only_when_that_is_known() {
        let d = tempfile::tempdir().unwrap();
        let (old, dest) = (d.path().join("old"), d.path().join("rt"));
        let missing = still_needed(&old, &dest, dest.metadata()).unwrap();
        assert!(missing.contains("is the only copy"), "{missing}");
        let refused = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let why = still_needed(&old, &dest, Err(refused)).unwrap();
        assert!(why.contains("not known") && why.contains("may be"), "{why}");
        std::fs::write(&dest, "a file").unwrap();
        assert!(still_needed(&old, &dest, dest.metadata()).is_some());
        std::fs::remove_file(&dest).unwrap();
        std::fs::create_dir(&dest).unwrap();
        assert_eq!(still_needed(&old, &dest, dest.metadata()), None);
    }

    #[test]
    fn a_folder_that_was_moved_aside_stays_while_it_is_the_only_copy() {
        let d = tempfile::tempdir().unwrap();
        let dest = d.path().join("rt");
        let old = sibling(&dest, "old");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("precious"), "p").unwrap();
        assert_eq!(sweep_stale(&dest, Duration::ZERO), 0);
        assert_eq!(std::fs::read_to_string(old.join("precious")).unwrap(), "p");
        std::fs::create_dir(&dest).unwrap();
        assert_eq!(
            sweep_stale(&dest, Duration::ZERO),
            1,
            "it is not needed any more"
        );
    }
}

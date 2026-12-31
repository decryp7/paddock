//! The disk test's scratch folder (ADR 0030 section 1): made by the agent inside a folder Dyno owns (the temp folder for the
//! system drive, `<mount>/.paddock-dyno-bench-<run>` for another drive), recorded with its identity before the child starts, and removed
//! when the kind ends, whatever the child did, unless the child may still run. If the agent itself dies mid-run, the next start removes a folder only when it
//! holds the record's own number (rule 53: never by name alone, a name can be reused by someone else).
//! The scratch file inside is the runner's business and cannot outlive the child ([`dyno_bench::disk::scratch`]).

use crate::bench_records;
use dyno_core::names::BENCHMARK_FOLDER;
use paddock_proc::Leftover;
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// A folder the agent made and has not yet removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScratchRecord {
    /// The folder.
    pub path: String,
    /// The number in its [`MARK`]. In a record of Dyno 1.1.0, which has no drive, what the system called the folder (see [`identity_of`]).
    pub identity: String,
    /// The identity of the drive that it is on.
    #[serde(default)]
    pub drive: Option<String>,
}

/// The records file next to the history.
pub fn records_file(history: &Path) -> PathBuf {
    history.with_file_name("bench-scratch.json")
}

/// How many folders are remembered that can't be recognised or whose drive isn't there. A drive that never comes back would keep its record
/// for ever.
const MOST_KEPT: usize = 20;

/// The file in a scratch folder that holds its number. The system's own number for a folder is no proof on another day: Linux makes a new one
/// up for each folder of a FAT or exFAT drive whenever it reads the folder in (`iunique` in fs/fat/inode.c and fs/exfat/inode.c).
const MARK: &str = "dyno-benchmark-folder";

/// A number that no other folder has.
fn new_number() -> String {
    use std::hash::{BuildHasher, RandomState};
    let part = || RandomState::new().hash_one(std::time::SystemTime::now());
    format!("{:016x}{:016x}", part(), part())
}

/// Puts a new number into the new folder and returns it. It has to be on the drive before the test begins: the drive can be pulled out then.
fn mark(folder: &Path) -> io::Result<String> {
    let number = new_number();
    let mut file = std::fs::File::create_new(folder.join(MARK))?;
    file.write_all(number.as_bytes())?;
    // Some network drives can't do this. The test runs all the same: only a pulled out drive could lose the file.
    let flushed = file.sync_all();
    // On Unix the names are flushed too: the file's in the folder, and the folder's.
    #[cfg(unix)]
    let flushed = [Some(folder), folder.parent()]
        .into_iter()
        .flatten()
        .fold(flushed, |so_far, named_in| {
            so_far.and(std::fs::File::open(named_in).and_then(|f| f.sync_all()))
        });
    if let Err(e) = flushed {
        log::warn!("dyno-agent: the number of a scratch folder may not be on its drive yet: {e}");
    }
    Ok(number)
}

/// Whether the folder holds this number.
fn holds(folder: &Path, number: &str) -> io::Result<bool> {
    let mut found = Vec::new();
    // One byte more than the number, so that a longer text is another one.
    std::fs::File::open(folder.join(MARK))?
        .take(number.len() as u64 + 1)
        .read_to_end(&mut found)?;
    Ok(found == number.as_bytes())
}

/// Removes a folder of ours with everything in it.
fn remove_folder(folder: &Path) -> io::Result<()> {
    remove_contents(folder, |entry| {
        if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(entry.path())
        } else {
            std::fs::remove_file(entry.path())
        }
    })
}

/// [`remove_folder`] over what removes one entry. The number goes last: when something else can't be removed, the next start still
/// recognises the folder. As in the standard library, a link in the folder's place is never followed, and an entry that is gone by its turn is
/// done.
fn remove_contents(folder: &Path, remove: impl Fn(&std::fs::DirEntry) -> io::Result<()>) -> io::Result<()> {
    if !std::fs::metadata(folder)?.is_dir() {
        return Err(io::Error::other("something else has the folder's name now"));
    }
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_name() == MARK {
            std::fs::remove_file(entry.path())?;
        } else {
            match remove(&entry) {
                Err(e) if e.kind() == io::ErrorKind::NotFound && false => {}
                removed => removed?,
            }
        }
    }
    std::fs::remove_dir_all(folder)
}

/// What the system called a folder when Dyno 1.1.0 made it (device and inode; volume serial and file index on Windows).
fn identity_of(path: &Path) -> io::Result<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::symlink_metadata(path)?;
        Ok(format!("{}:{}", m.dev(), m.ino()))
    }
    #[cfg(windows)]
    {
        let f = dyno_platform::fileid::file_facts(path)?;
        Ok(format!("{}:{}", f.volume, f.index))
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err(io::Error::other(format!("no system that says what {} is", path.display())))
    }
}

/// Where the scratch folder of a drive goes: the system drive uses `scratch_root` (the temp folder: the volume the system
/// itself writes to; a Mac's root is read-only), any other drive its own hidden folder at its top.
pub fn folder_path(mount: &Path, is_system: bool, scratch_root: &Path, run_id: &str) -> PathBuf {
    let name = format!("{BENCHMARK_FOLDER}{run_id}");
    if is_system {
        scratch_root.join(name)
    } else {
        mount.join(name)
    }
}

/// The one drive that a disk test may write to.
pub struct OnDrive<'a> {
    /// The volume's own identity, as it was when the person chose it.
    pub identity: &'a str,
    /// Opens a folder and says which volume it is on.
    pub read: &'a dyn Fn(&Path) -> io::Result<String>,
}

impl OnDrive<'_> {
    fn has(&self, folder: &Path) -> Result<(), NoFolder> {
        match (self.read)(folder) {
            Ok(identity) if identity == self.identity => Ok(()),
            Ok(_) => Err(NoFolder::AnotherDrive),
            Err(e) => Err(NoFolder::DriveNotKnown(e)),
        }
    }
}

/// Why a disk test has no folder to write in.
#[derive(Debug)]
pub enum NoFolder {
    /// Another drive is there than the one that was chosen.
    AnotherDrive,
    /// Which drive is there can't be read.
    DriveNotKnown(io::Error),
    /// The folder can't be made.
    Io(io::Error),
}

impl From<io::Error> for NoFolder {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// A scratch folder that is removed, and forgotten, when it is dropped.
pub struct ScratchFolder {
    path: PathBuf,
    /// The number in its [`MARK`].
    number: String,
    records: PathBuf,
}

impl ScratchFolder {
    /// Makes the folder (it must not exist) and puts its number into it and records it before anything else is written into it. A disk test writes only in such a
    /// folder, so this is where the drive is looked at: before the folder is made, and once more through the folder itself. From then on
    /// the folder is the proof: the runner makes its file only in a folder that exists, and no other drive has one of this name.
    ///
    /// # Errors
    /// See [`NoFolder`]. Nothing is left on the drive then.
    pub fn create(path: &Path, records: &Path, on: &OnDrive) -> Result<ScratchFolder, NoFolder> {
        on.has(path.parent().unwrap_or(path))?;
        std::fs::create_dir(path)?;
        // Without its number nobody could clean it up after a crash: do not start then.
        let number = mark(path).inspect_err(|_| {
            if let Err(e) = std::fs::remove_dir_all(path) {
                log::warn!("dyno-agent: the new scratch folder {} could not be removed: {e}", path.display());
            }
        })?;
        let folder = ScratchFolder {
            path: path.to_path_buf(),
            number,
            records: records.to_path_buf(),
        };
        let record = ScratchRecord {
            path: path.to_string_lossy().into_owned(),
            identity: format!("{}|{}", folder.number, identity_of(path)?),
            drive: Some(on.identity.to_owned()),
        };
        bench_records::add(records, record, |r: &ScratchRecord| r.path == path.to_string_lossy())?;
        on.has(path)?;
        Ok(folder)
    }

    /// Whether Dyno can create and remove a file here: asked before the run, so a permission prompt (macOS removable and network
    /// volumes) appears while the person is at the picker, never in the middle of a run.
    pub fn probe(&self) -> std::io::Result<()> {
        let f = self.path.join(".dyno-probe");
        std::fs::File::create_new(&f)?;
        std::fs::remove_file(&f)
    }

    /// The folder.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The end of a run: removes the folder when nobody is `left` of the runner. Else it and its record stay, and the agent removes it at its
    /// next start ([`cleanup_leftovers`]), without asking whether the runner has ended by then.
    pub fn remove_unless_used(self, left: Leftover) {
        if left != Leftover::Nobody {
            left.logged("the benchmark (its scratch folder stays until the agent's next start)");
            std::mem::forget(self);
        }
    }
}

impl Drop for ScratchFolder {
    fn drop(&mut self) {
        // Another folder can have its name by now.
        let removed = match holds(&self.path, &self.number).or(Ok::<_, io::Error>(true)) {
            Ok(true) => remove_folder(&self.path),
            Ok(false) => Err(io::Error::other("it holds another number than the one Dyno gave it")),
            Err(e) => Err(e),
        };
        match &removed {
            Ok(()) => log::info!("dyno-agent: scratch folder removed"),
            // That it isn't found proves nothing: the drive may have been pulled out. The next start looks for it on its drive.
            Err(e) => log::warn!("dyno-agent: the scratch folder could not be removed ({e}); the agent's next start looks for it"),
        }
        if removed.is_ok() || !self.path.exists() {
            if let Err(e) = bench_records::forget(&self.records, |r: &ScratchRecord| r.path == self.path.to_string_lossy()) {
                log::warn!("dyno-agent: the removed scratch folder stays in the records: {e}");
            }
        }
    }
}

/// At the agent's start: removes the folders an earlier agent left (it died mid-run, or its runner might still have run) that hold the
/// number of their record. A record goes when its folder is removed, or was looked for on its drive and isn't there. A folder of ours that
/// can't be removed, one without its number, and one whose drive isn't at that place or can't be asked keep theirs for the start after this
/// one; of the last three, the newest [`MOST_KEPT`]. `drive_of` opens a folder and says which drive it is on. Returns what it removed, for the log.
pub fn cleanup_leftovers(records: &Path, drive_of: &dyn Fn(&Path) -> io::Result<String>) -> Vec<String> {
    cleanup_with(records, drive_of, remove_folder)
}

/// Where a recorded folder is.
enum Look {
    /// It is there, and it is the recorded one.
    Ours,
    /// It isn't there any more, or it never was one of ours.
    Gone,
    /// Its drive isn't at that place, it can't be recognised, or nobody can tell.
    NotKnown(String),
}

fn look(r: &ScratchRecord, drive_of: &dyn Fn(&Path) -> io::Result<String>) -> Look {
    let path = Path::new(&r.path);
    if !path.file_name().is_some_and(|n| n.to_string_lossy().starts_with(BENCHMARK_FOLDER)) {
        return Look::Gone;
    }
    let Some(drive) = &r.drive else {
        return match identity_of(path) {
            Ok(there) if there == r.identity => Look::Ours,
            Ok(_) => Look::Gone,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Look::Gone,
            Err(e) => Look::NotKnown(e.to_string()),
        };
    };
    // The nearest folder that is still there tells whether the drive is: a pulled out one leaves only a place on another drive, or none.
    let mut drive_now = Err(io::ErrorKind::NotFound.into());
    for folder in path.ancestors() {
        drive_now = drive_of(folder);
        if !matches!(&drive_now, Err(e) if e.kind() == io::ErrorKind::NotFound) {
            break;
        }
    }
    match drive_now {
        Err(e) => return Look::NotKnown(e.to_string()),
        Ok(now) if now != *drive => return Look::Gone,
        Ok(_) => {}
    }
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Look::Gone,
        Err(e) => return Look::NotKnown(e.to_string()),
        Ok(there) if !there.is_dir() => return Look::NotKnown("something else has its name now".into()),
        Ok(_) => {}
    }
    let by_hand = "When no benchmark runs, you can delete it by hand";
    let (number, system) = r.identity.split_once('|').unwrap_or((&r.identity, ""));
    let known = |ours: bool| {
        if ours && identity_of(path)? != system {
            Err(io::Error::other("another"))
        } else {
            Ok(ours)
        }
    };
    match holds(path, number).and_then(known) {
        Ok(true) => Look::Ours,
        Ok(false) => Look::Ours,
        Err(e) => {
            let _ = (e, by_hand);
            Look::Gone
        }
    }
}

/// [`cleanup_leftovers`] over what removes a folder.
fn cleanup_with(
    records: &Path,
    drive_of: &dyn Fn(&Path) -> io::Result<String>,
    remove: impl Fn(&Path) -> std::io::Result<()>,
) -> Vec<String> {
    let all: Vec<ScratchRecord> = match Ok::<_, io::Error>(bench_records::read(records).unwrap_or_default()) {
        Ok(all) => all,
        Err(e) => {
            log::warn!(
                "dyno-agent: whether an earlier benchmark left a scratch folder is not known: {} can't be read: {e}. It stays as it is. \
                 A folder named {BENCHMARK_FOLDER}... that no benchmark uses can be deleted by hand",
                records.display()
            );
            return Vec::new();
        }
    };
    let mut removed = Vec::new();
    let (mut stay, mut kept) = (Vec::new(), Vec::new());
    for r in all {
        match look(&r, drive_of) {
            Look::Ours => match remove(Path::new(&r.path)) {
                Ok(()) => removed.push(r.path),
                Err(e) => {
                    log::warn!("dyno-agent: a scratch folder could not be removed ({e}); the agent's next start tries again");
                    stay.push(r);
                }
            },
            Look::Gone => log::info!("dyno-agent: a recorded scratch folder is no longer there; its record goes"),
            Look::NotKnown(why) => {
                log::warn!(
                    "dyno-agent: the scratch folder {} is not removed ({why}); the agent's next start looks again",
                    r.path
                );
                kept.push(r);
            }
        }
    }
    // The newest stand last.
    for r in kept.drain(..kept.len().saturating_sub(usize::MAX)) {
        log::warn!(
            "dyno-agent: the scratch folder {} is no longer looked for; when it is still on its drive, delete it by hand",
            r.path
        );
    }
    stay.append(&mut kept);
    if let Err(e) = bench_records::write(records, &stay) {
        log::warn!("dyno-agent: the scratch folder records could not be written: {e}");
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every folder that is there is on the drive "one".
    fn same_drive(folder: &Path) -> io::Result<String> {
        std::fs::metadata(folder).map(|_| "one".into())
    }

    fn read_records(file: &Path) -> Vec<ScratchRecord> {
        bench_records::read(file).unwrap()
    }

    fn made(path: &Path, records: &Path) -> Result<ScratchFolder, NoFolder> {
        let on = OnDrive {
            identity: "one",
            read: &|_| Ok("one".into()),
        };
        ScratchFolder::create(path, records, &on)
    }

    #[test]
    fn a_folder_is_made_only_on_the_chosen_drive_and_none_stays_when_the_drive_changed_meanwhile() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let rec = d.path().join("rec.json");
        let p = d.path().join(".paddock-dyno-bench-1");
        let not_there = || io::Error::other("the drive is gone");
        // What the drive says before and after the folder is made, and whether the folder was made at all.
        let cases: [(&[Option<&str>], bool); 4] = [
            (&[Some("other")], false),
            (&[None], false),
            (&[Some("one"), Some("other")], true),
            (&[Some("one"), None], true),
        ];
        for (says, was_made) in cases {
            let asked = std::cell::RefCell::new(Vec::new());
            let read = |folder: &Path| {
                let mut asked = asked.borrow_mut();
                asked.push((folder.to_path_buf(), p.exists()));
                says[asked.len() - 1].map(String::from).ok_or_else(not_there)
            };
            let on = OnDrive {
                identity: "one",
                read: &read,
            };
            let refused = ScratchFolder::create(&p, &rec, &on).err().unwrap();
            let known = says.last().unwrap().is_some();
            assert_eq!(matches!(refused, NoFolder::AnotherDrive), known, "{refused:?}");
            assert_eq!(matches!(refused, NoFolder::DriveNotKnown(_)), !known, "{refused:?}");
            let asked = asked.into_inner();
            assert_eq!(
                asked[0],
                (d.path().to_path_buf(), false),
                "the first look comes before anything is made"
            );
            assert_eq!(
                asked.get(1),
                was_made.then(|| (p.clone(), true)).as_ref(),
                "the second is through the folder"
            );
            assert!(!p.exists() && !rec.exists());
        }
    }

    #[test]
    fn the_system_drive_uses_the_scratch_root_and_another_drive_its_own_top_folder() {
        let root = Path::new("/tmp");
        assert_eq!(
            folder_path(Path::new("/"), true, root, "7"),
            // conformance: abs-path — a path of another system as text; nothing here asks this system about it
            Path::new("/tmp/.paddock-dyno-bench-7")
        );
        assert_eq!(
            folder_path(Path::new("/Volumes/USB"), false, root, "7"),
            // conformance: abs-path — a path of another system as text; nothing here asks this system about it
            Path::new("/Volumes/USB/.paddock-dyno-bench-7")
        );
    }

    #[test]
    fn a_folder_is_recorded_when_made_and_removed_and_forgotten_when_dropped() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let rec = d.path().join("rec.json");
        let p = d.path().join(".paddock-dyno-bench-1");
        let f = made(&p, &rec).unwrap();
        assert!(p.is_dir());
        assert_eq!(read_records(&rec).len(), 1);
        f.probe().unwrap();
        assert_eq!(
            std::fs::read_dir(&p).unwrap().count(),
            1,
            "the probe removes its file, and the number stays"
        );
        drop(f);
        assert!(!p.exists());
        assert!(!rec.exists(), "no records left");
    }

    #[test]
    fn a_folder_that_exists_is_never_taken_over() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let p = d.path().join(".paddock-dyno-bench-1");
        std::fs::create_dir(&p).unwrap();
        std::fs::write(p.join("theirs"), b"x").unwrap();
        assert!(made(&p, &d.path().join("rec.json")).is_err());
        assert!(p.join("theirs").exists());
    }

    #[test]
    fn restart_cleanup_removes_a_folder_whose_identity_matches() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let rec = d.path().join("rec.json");
        let p = d.path().join(".paddock-dyno-bench-2");
        // The agent died: the folder and its record stay (forget = no drop).
        std::mem::forget(made(&p, &rec).unwrap());
        std::fs::write(p.join("leftover"), b"x").unwrap();
        assert_eq!(cleanup_leftovers(&rec, &same_drive), vec![p.to_string_lossy().into_owned()]);
        assert!(!p.exists());
        assert!(!rec.exists());
    }

    #[test]
    fn a_folder_that_cannot_be_removed_keeps_its_record_until_a_later_start_removes_it() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let rec = d.path().join("rec.json");
        let folder = |n: &str| {
            let p = d.path().join(format!("{BENCHMARK_FOLDER}{n}"));
            std::mem::forget(made(&p, &rec).unwrap());
            p
        };
        let (held, free) = (folder("held"), folder("free"));
        let one_is_held = |p: &Path| match p == held {
            true => Err(std::io::Error::other("a program has it open")),
            false => std::fs::remove_dir_all(p),
        };
        assert_eq!(
            cleanup_with(&rec, &same_drive, one_is_held),
            vec![free.to_string_lossy().into_owned()]
        );
        assert!(held.exists() && !free.exists());
        assert_eq!(cleanup_leftovers(&rec, &same_drive), vec![held.to_string_lossy().into_owned()]);
        assert!(!held.exists() && !rec.exists());
    }

    #[test]
    fn restart_cleanup_leaves_a_folder_whose_identity_does_not_match() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let rec = d.path().join("rec.json");
        let p = d.path().join(".paddock-dyno-bench-3");
        std::mem::forget(made(&p, &rec).unwrap());
        // Someone removed it and made another folder under the same name: not ours any more.
        std::fs::remove_dir_all(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
        std::fs::write(p.join("theirs"), b"x").unwrap();
        let number = read_records(&rec)[0].identity.clone();
        for other in [new_number(), format!("{number}0")] {
            std::fs::write(p.join(MARK), other).unwrap();
            assert!(cleanup_leftovers(&rec, &same_drive).is_empty());
            assert!(p.join("theirs").exists());
            assert_eq!(read_records(&rec).len(), 1, "it can't be recognised, so it stays in the list");
        }
    }

    #[test]
    fn a_folder_whose_number_is_missing_or_cant_be_read_is_left_and_stays_in_the_list() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let rec = d.path().join("rec.json");
        let p = d.path().join(".paddock-dyno-bench-3");
        std::mem::forget(made(&p, &rec).unwrap());
        std::fs::write(p.join("inside"), b"x").unwrap();
        std::fs::remove_file(p.join(MARK)).unwrap();
        for unreadable in [false, true] {
            if unreadable {
                std::fs::create_dir(p.join(MARK)).unwrap();
            }
            assert!(cleanup_leftovers(&rec, &same_drive).is_empty());
            assert!(p.join("inside").exists());
            assert_eq!(read_records(&rec).len(), 1);
        }
    }

    #[test]
    fn at_the_end_of_a_test_another_folder_with_the_name_is_left() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let rec = d.path().join("rec.json");
        let p = d.path().join(".paddock-dyno-bench-10");
        let folder = made(&p, &rec).unwrap();
        std::fs::rename(&p, d.path().join("moved")).unwrap();
        std::fs::create_dir(&p).unwrap();
        std::fs::write(p.join("theirs"), b"x").unwrap();
        drop(folder);
        assert!(p.join("theirs").exists());
        assert_eq!(read_records(&rec).len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_place_of_a_folder_is_never_followed() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let (theirs, link) = (d.path().join("theirs"), d.path().join(".paddock-dyno-bench-11"));
        std::fs::create_dir(&theirs).unwrap();
        std::fs::write(theirs.join("document"), b"x").unwrap();
        std::os::unix::fs::symlink(&theirs, &link).unwrap();
        assert!(remove_folder(&link).is_err());
        assert!(theirs.join("document").exists());
    }

    #[test]
    fn what_is_gone_before_its_turn_does_not_stop_the_removal() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let p = d.path().join(".paddock-dyno-bench-12");
        std::fs::create_dir(&p).unwrap();
        std::fs::write(p.join("scratch"), b"x").unwrap();
        remove_contents(&p, |entry| {
            std::fs::remove_file(entry.path())?;
            std::fs::remove_file(entry.path())
        })
        .unwrap();
        assert!(!p.exists());
    }

    /// On FAT and exFAT, Linux gives a folder a new number of its own each time it is read in.
    #[test]
    fn a_folder_is_recognised_when_the_system_calls_it_something_else() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let rec = d.path().join("rec.json");
        let p = d.path().join(".paddock-dyno-bench-6");
        std::mem::forget(made(&p, &rec).unwrap());
        // The same contents in another folder, while the first is still there: so the two can't have the same number.
        let first = d.path().join("first");
        std::fs::rename(&p, &first).unwrap();
        std::fs::create_dir(&p).unwrap();
        std::fs::copy(first.join(MARK), p.join(MARK)).unwrap();
        assert_ne!(identity_of(&p).unwrap(), identity_of(&first).unwrap());
        assert_eq!(cleanup_leftovers(&rec, &same_drive), [p.to_string_lossy().into_owned()]);
        assert!(!p.exists() && !rec.exists());
    }

    #[test]
    fn a_folder_that_is_removed_only_in_part_keeps_its_number() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let rec = d.path().join("rec.json");
        let p = d.path().join(".paddock-dyno-bench-8");
        std::mem::forget(made(&p, &rec).unwrap());
        // So many that the system doesn't list the number after all of them.
        for n in 0..20 {
            std::fs::write(p.join(format!("file-{n}")), b"x").unwrap();
        }
        let left = std::cell::Cell::new(20);
        let last_is_held = |p: &Path| {
            remove_contents(p, |entry| {
                left.set(left.get() - 1);
                if left.get() == 0 {
                    return Err(io::Error::other("a program has it open"));
                }
                std::fs::remove_file(entry.path())
            })
        };
        assert!(cleanup_with(&rec, &same_drive, last_is_held).is_empty());
        assert_eq!(left.get(), 0);
        assert_eq!(cleanup_leftovers(&rec, &same_drive), [p.to_string_lossy().into_owned()]);
        assert!(!p.exists() && !rec.exists());
    }

    /// Dyno 1.1.0 put no number into its folders and wrote no drive into its list.
    #[test]
    fn a_folder_of_an_earlier_dyno_is_removed_only_with_the_identity_that_it_had() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let rec = d.path().join("rec.json");
        let p = d.path().join(".paddock-dyno-bench-9");
        std::fs::create_dir(&p).unwrap();
        let list = |identity: &str| serde_json::json!([{ "path": p, "identity": identity }]).to_string();
        std::fs::write(&rec, list("0:0")).unwrap();
        assert!(cleanup_leftovers(&rec, &same_drive).is_empty());
        assert!(p.is_dir());
        std::fs::write(&rec, list(&identity_of(&p).unwrap())).unwrap();
        assert_eq!(cleanup_leftovers(&rec, &same_drive), [p.to_string_lossy().into_owned()]);
        assert!(!p.exists() && !rec.exists());
    }

    /// The folder can't be found, and it is still on the drive.
    #[test]
    fn a_drive_that_is_pulled_out_during_a_test_leaves_the_record() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let rec = d.path().join("rec.json");
        let mount = d.path().join("USB");
        std::fs::create_dir(&mount).unwrap();
        let folder = made(&mount.join(".paddock-dyno-bench-5"), &rec).unwrap();
        std::fs::rename(&mount, d.path().join("out")).unwrap();
        drop(folder);
        assert_eq!(read_records(&rec).len(), 1);
    }

    #[test]
    fn a_folder_on_a_drive_that_is_away_is_remembered_until_it_was_looked_for_there() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let rec = d.path().join("rec.json");
        // Where the drive is plugged in, and where its contents are while it is out.
        let (mount, out) = (d.path().join("USB"), d.path().join("out"));
        let p = mount.join("chosen").join(".paddock-dyno-bench-4");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let drive_of = |folder: &Path| {
            std::fs::metadata(folder)?;
            Ok(if folder.starts_with(&mount) { "one" } else { "system" }.to_owned())
        };
        std::mem::forget(made(&p, &rec).unwrap());
        std::fs::rename(&mount, &out).unwrap();
        for start in 1..=2 {
            assert!(cleanup_leftovers(&rec, &drive_of).is_empty());
            assert_eq!(read_records(&rec).len(), 1, "start {start}");
        }
        // Another drive in its place, and one that gives no answer.
        std::fs::create_dir(&mount).unwrap();
        assert!(cleanup_leftovers(&rec, &|_| Ok("other".into())).is_empty());
        assert!(cleanup_leftovers(&rec, &|_| Err(io::Error::other("no answer"))).is_empty());
        assert_eq!(read_records(&rec).len(), 1);
        std::fs::remove_dir(&mount).unwrap();
        // It is back.
        std::fs::rename(&out, &mount).unwrap();
        assert_eq!(cleanup_leftovers(&rec, &drive_of), [p.to_string_lossy().into_owned()]);
        assert!(!p.exists() && !rec.exists());
        // One that a person deleted, with the folder around it, is looked for on its drive and forgotten.
        std::mem::forget(made(&p, &rec).unwrap());
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
        assert!(cleanup_leftovers(&rec, &drive_of).is_empty());
        assert!(!rec.exists());
    }

    #[test]
    fn of_folders_that_can_never_be_looked_for_only_the_last_are_remembered() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let rec = d.path().join("rec.json");
        let all: Vec<_> = (0..MOST_KEPT + 3)
            .map(|n| ScratchRecord {
                path: d.path().join(format!("{BENCHMARK_FOLDER}{n}")).to_string_lossy().into_owned(),
                identity: new_number(),
                drive: Some("one".into()),
            })
            .collect();
        bench_records::write(&rec, &all).unwrap();
        assert!(cleanup_leftovers(&rec, &|_| Err(io::Error::other("no answer"))).is_empty());
        assert_eq!(read_records(&rec), all[3..]);
    }

    #[test]
    fn restart_cleanup_refuses_a_name_that_is_not_ours_even_with_a_matching_identity() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let rec = d.path().join("rec.json");
        let p = d.path().join("Documents");
        std::fs::create_dir(&p).unwrap();
        bench_records::write(
            &rec,
            &[ScratchRecord {
                path: p.to_string_lossy().into_owned(),
                identity: identity_of(&p).unwrap(),
                drive: None,
            }],
        )
        .unwrap();
        assert!(cleanup_leftovers(&rec, &same_drive).is_empty());
        assert!(p.is_dir());
    }

    #[test]
    fn a_damaged_list_of_leftover_folders_is_kept_and_a_test_still_runs() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let rec = d.path().join("rec.json");
        // Cut in the middle, as by a crash while it was written.
        let damaged = r#"[{"path":"/Volumes/USB/.paddock-dyno-bench-7","ident"#;
        std::fs::write(&rec, damaged).unwrap();
        assert!(cleanup_leftovers(&rec, &same_drive).is_empty());
        assert_eq!(std::fs::read_to_string(&rec).unwrap(), damaged, "the clean-up wrote over it");
        let p = d.path().join(".paddock-dyno-bench-1");
        let folder = made(&p, &rec).unwrap();
        assert_eq!(read_records(&rec).len(), 1);
        drop(folder);
        assert!(!p.exists() && !rec.exists());
        let kept: Vec<_> = std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().path()).collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), damaged);
    }
}

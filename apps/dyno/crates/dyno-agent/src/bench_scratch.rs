//! The disk test's scratch folder (ADR 0030 section 1): made by the agent inside a folder Dyno owns (the temp folder for the
//! system drive, `<mount>/.paddock-dyno-bench-<run>` for another drive), recorded with its identity before the child starts, and removed
//! when the kind ends, whatever the child did, unless the child may still run. If the agent itself dies mid-run, the next start removes a folder only when the
//! record's identity still matches what is on disk (rule 53: never by name alone, a name can be reused by someone else).
//! The scratch file inside is the runner's business and cannot outlive the child ([`dyno_bench::disk::scratch`]).

use crate::bench_records;
use dyno_core::names::BENCHMARK_FOLDER;
use paddock_proc::Leftover;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

/// A folder the agent made and has not yet removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScratchRecord {
    /// The folder.
    pub path: String,
    /// Its identity when it was made (device and inode; volume serial and file index on Windows).
    pub identity: String,
}

/// The records file next to the history.
pub fn records_file(history: &Path) -> PathBuf {
    history.with_file_name("bench-scratch.json")
}

/// A folder's identity, `None` when it cannot be read.
pub fn identity_of(path: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::symlink_metadata(path).ok()?;
        Some(format!("{}:{}", m.dev(), m.ino()))
    }
    #[cfg(windows)]
    {
        let f = dyno_platform::fileid::file_facts(path).ok()?;
        Some(format!("{}:{}", f.volume, f.index))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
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
    records: PathBuf,
}

impl ScratchFolder {
    /// Makes the folder (it must not exist) and records its identity before anything is written into it. A disk test writes only in such a
    /// folder, so this is where the drive is looked at: before the folder is made, and once more through the folder itself. From then on
    /// the folder is the proof: the runner makes its file only in a folder that exists, and no other drive has one of this name.
    ///
    /// # Errors
    /// See [`NoFolder`]. Nothing is left on the drive then.
    pub fn create(path: &Path, records: &Path, on: &OnDrive) -> Result<ScratchFolder, NoFolder> {
        on.has(path.parent().unwrap_or(path))?;
        std::fs::create_dir(path)?;
        let folder = ScratchFolder {
            path: path.to_path_buf(),
            records: records.to_path_buf(),
        };
        let Some(identity) = identity_of(path) else {
            // Cannot be recorded, so a crash could not be cleaned up by identity: do not start (the drop removes the folder).
            return Err(io::Error::other("the new scratch folder's identity cannot be read").into());
        };
        let record = ScratchRecord {
            path: path.to_string_lossy().into_owned(),
            identity,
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
        let removed = std::fs::remove_dir_all(&self.path);
        log::info!("dyno-agent: scratch folder removed: {}", removed.is_ok());
        if removed.is_ok() || !self.path.exists() {
            if let Err(e) = bench_records::forget(&self.records, |r: &ScratchRecord| r.path == self.path.to_string_lossy()) {
                log::warn!("dyno-agent: the removed scratch folder stays in the records: {e}");
            }
        }
    }
}

/// At the agent's start: removes the folders an earlier agent left (it died mid-run, or its runner might still have run) whose identity
/// still matches their record, and forgets the records. A folder of ours that can't be removed keeps its record, for the start after this
/// one. Returns what it removed, for the log.
pub fn cleanup_leftovers(records: &Path) -> Vec<String> {
    cleanup_with(records, |p| std::fs::remove_dir_all(p))
}

/// [`cleanup_leftovers`] over what removes a folder.
fn cleanup_with(records: &Path, remove: impl Fn(&Path) -> std::io::Result<()>) -> Vec<String> {
    let all: Vec<ScratchRecord> = match bench_records::read(records) {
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
    let mut stay = Vec::new();
    for r in all {
        let p = Path::new(&r.path);
        let ours = p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(BENCHMARK_FOLDER))
            && identity_of(p).as_deref() == Some(r.identity.as_str());
        if ours {
            match remove(p) {
                Ok(()) => removed.push(r.path),
                Err(e) => {
                    log::warn!("dyno-agent: a scratch folder could not be removed ({e}); the agent's next start tries again");
                    stay.push(r);
                }
            }
        } else if p.exists() {
            log::info!("dyno-agent: a scratch folder record does not match what is on disk; the folder is left alone");
        }
    }
    if let Err(e) = bench_records::write(records, &stay) {
        log::warn!("dyno-agent: the scratch folder records could not be written: {e}");
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(std::fs::read_dir(&p).unwrap().count(), 0, "the probe removes its file");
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
        assert_eq!(cleanup_leftovers(&rec), vec![p.to_string_lossy().into_owned()]);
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
        assert_eq!(cleanup_with(&rec, one_is_held), vec![free.to_string_lossy().into_owned()]);
        assert!(held.exists() && !free.exists());
        assert_eq!(cleanup_leftovers(&rec), vec![held.to_string_lossy().into_owned()]);
        assert!(!held.exists() && !rec.exists());
    }

    #[test]
    fn restart_cleanup_leaves_a_folder_whose_identity_does_not_match() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let rec = d.path().join("rec.json");
        let p = d.path().join(".paddock-dyno-bench-3");
        std::mem::forget(made(&p, &rec).unwrap());
        // Someone removed it and made another folder under the same name: not ours any more.
        std::fs::remove_dir(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
        std::fs::write(p.join("theirs"), b"x").unwrap();
        // The identity of a recreated directory can repeat on some file systems (the inode is reused): make the record unmistakably stale.
        let mut all = read_records(&rec);
        all[0].identity = "0:0".into();
        bench_records::write(&rec, &all).unwrap();
        assert!(cleanup_leftovers(&rec).is_empty());
        assert!(p.join("theirs").exists());
        assert!(!rec.exists(), "the record is dropped either way");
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
            }],
        )
        .unwrap();
        assert!(cleanup_leftovers(&rec).is_empty());
        assert!(p.is_dir());
    }

    #[test]
    fn a_damaged_list_of_leftover_folders_is_kept_and_a_test_still_runs() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let rec = d.path().join("rec.json");
        // Cut in the middle, as by a crash while it was written.
        let damaged = r#"[{"path":"/Volumes/USB/.paddock-dyno-bench-7","ident"#;
        std::fs::write(&rec, damaged).unwrap();
        assert!(cleanup_leftovers(&rec).is_empty());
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

//! What the folders of a push or a CI job grew by: measured at its end, compared with the size their owner record kept from the time before,
//! one line for each folder with its owner. The size stands in the record ([`super::record`]), so it goes where the folder goes and needs no
//! other store. It deletes nothing and fails nothing.

use super::config::gib;
use super::measure::{Size, folder_size_on, par_map};
use super::record::{self, Kind, Measured, Record};
use crate::looked::Looked;
use crate::worktree::note::{format_utc, now_secs};
use paddock_env::There;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How many folders are measured together.
const JOBS: usize = 4;
/// How many threads read when there is only one folder (2026-12-24, 64.6 GiB on macOS: 1.3 s with 4, 1.4 s with 8, 1.7 s with 16).
const THREADS: usize = 4;

/// A folder, whose it is, and what it holds now and held before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grown {
    /// The folder.
    pub path: PathBuf,
    /// Its owner record; `None` for a folder without one: nobody can clean it up safely. `Err`: there is one that can't be read, and why.
    pub record: Result<Option<Record>, String>,
    /// Its size now.
    pub now: Size,
    /// What its record kept.
    pub before: Option<Measured>,
    /// Whether this size is in the record now, where it belongs there; `Err` says why not.
    pub kept: Result<(), String>,
    /// How long measuring took.
    pub took: Duration,
}

/// Measures `folders` that are there, for `limit` each at most, and keeps every whole size in its folder's record.
pub fn measure(folders: &[PathBuf], limit: Duration) -> Vec<Grown> {
    let may_be_folder = |f: &&PathBuf| match paddock_env::there(f.metadata()) {
        There::Yes(m) => m.is_dir(),
        There::No => false,
        // Its size is then not whole, and only a whole size is kept.
        There::NotKnown(_) => true,
    };
    let there: Vec<PathBuf> = folders.iter().filter(may_be_folder).cloned().collect();
    let found = par_map(&there, JOBS, |f| {
        let start = Instant::now();
        (folder_size_on(f, limit, THREADS / there.len().clamp(1, JOBS)), start.elapsed())
    });
    let at = now_secs();
    let mut out: Vec<Grown> = there
        .into_iter()
        .zip(found)
        .map(|(path, (now, took))| {
            let record = record::read(&path);
            let known = record.as_ref().ok().and_then(Option::as_ref);
            let before = known.and_then(|r| r.measured);
            // Half a size kept would show as growth the next time.
            let kept = match known {
                Some(r) if !now.partial => {
                    let measured = Some(Measured { bytes: now.bytes, at });
                    record::write(&path, &Record { measured, ..r.clone() })
                }
                _ => Ok(()),
            };
            Grown {
                path,
                record,
                now,
                before,
                kept,
                took,
            }
        })
        .collect();
    out.sort_by(|a, b| b.now.bytes.cmp(&a.now.bytes).then_with(|| a.path.cmp(&b.path)));
    out
}

impl Grown {
    /// Whose it is: the worktree it serves with that one's owner, else the owner in its own record.
    fn owner(&self) -> String {
        let r = match &self.record {
            Ok(Some(r)) => r,
            Ok(None) => return "without an owner record".into(),
            Err(why) => return format!("whose it is is not known ({why})"),
        };
        if r.link.is_empty() {
            return format!("of {}", r.owner);
        }
        let link = Path::new(&r.link);
        let name = link.file_name().map_or_else(|| r.link.clone(), |n| n.to_string_lossy().into());
        match record::read(link) {
            Ok(Some(w)) => format!("of worktree {name} ({})", w.owner),
            Ok(None) => format!("of worktree {name}"),
            Err(why) => format!("of worktree {name} (whose that is is not known: {why})"),
        }
    }

    /// The folder in one line.
    pub fn text(&self) -> String {
        let more = if self.now.partial { "over " } else { "" };
        let change = match self.before {
            _ if self.now.partial => "not measured to the end".into(),
            None => Looked::at(self.record.iter().flatten(), "owner record", "owner records").none("earlier size"),
            Some(b) if self.now.bytes >= b.bytes => format!("{} more than on {}", gib(self.now.bytes - b.bytes), format_utc(b.at)),
            Some(b) => format!("{} less than on {}", gib(b.bytes - self.now.bytes), format_utc(b.at)),
        };
        let name = self.path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into());
        let kind = self
            .record
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .map_or("folder", |r| match r.kind {
                Kind::Slot => "kept folder",
                Kind::Build => "build folder",
                Kind::Worktree => "worktree",
                Kind::Scratch => "scratch folder",
            });
        let unkept = match &self.kept {
            Ok(()) => String::new(),
            Err(why) => format!("; this size is not kept for the next time ({why})"),
        };
        format!(
            "{more}{} ({change}), {kind} {name}, {}, read in {:.1} s{unkept}",
            gib(self.now.bytes),
            self.owner(),
            self.took.as_secs_f64()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(60);

    fn folder(root: &Path, name: &str, record: Option<Record>) -> PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        if let Some(r) = record {
            record::write(&dir, &r).unwrap();
        }
        dir
    }

    #[test]
    fn a_folder_says_what_it_grew_by_and_whose_it_is() {
        let root = tempfile::tempdir().unwrap();
        let tree = folder(root.path(), "tree", Some(Record::new(Kind::Worktree, "implementer:x")));
        let mut own = Record::new(Kind::Build, "worktree-build");
        own.link = tree.to_string_lossy().into();
        let build = folder(root.path(), "tree-1-crates", Some(own));
        let first = measure(std::slice::from_ref(&build), LONG);
        assert!(
            first[0].text().contains(
                "(no earlier size in the 1 owner record that was read), build folder tree-1-crates, of worktree tree (implementer:x)"
            ),
            "{}",
            first[0].text()
        );
        std::fs::write(build.join("out"), vec![7u8; 3 << 20]).unwrap();
        let second = measure(std::slice::from_ref(&build), LONG);
        assert!(second[0].now.bytes - second[0].before.unwrap().bytes >= 3 << 20);
        assert!(second[0].text().contains(" more than on "), "{}", second[0].text());
        // The record keeps everything else it said.
        assert_eq!(record::read(&build).unwrap().unwrap().owner, "worktree-build");
        std::fs::remove_file(build.join("out")).unwrap();
        assert!(measure(&[build], LONG)[0].text().contains(" less than on "));
    }

    #[test]
    fn a_folder_without_an_owner_is_named_as_one_and_gets_no_record() {
        let root = tempfile::tempdir().unwrap();
        let dir = folder(root.path(), "someones", None);
        let gone = root.path().join("gone");
        let found = measure(&[dir.clone(), gone], LONG);
        assert_eq!(found.len(), 1);
        assert!(found[0].text().contains("without an owner record"));
        assert_eq!(record::read(&dir), Ok(None));
    }

    /// A folder in the place of the record can't be read as one, root neither: that is not "without an owner record".
    #[test]
    fn a_record_that_cannot_be_read_is_not_a_missing_one() {
        let root = tempfile::tempdir().unwrap();
        let tree = folder(root.path(), "tree", None);
        std::fs::create_dir(record::path_of(&tree)).unwrap();
        assert!(record::read(&tree).is_err(), "the look fails here");
        let mut own = Record::new(Kind::Build, "worktree-build");
        own.link = tree.to_string_lossy().into();
        let build = folder(root.path(), "tree-1-crates", Some(own));
        for dir in [tree, build] {
            let text = measure(&[dir], LONG)[0].text();
            assert!(text.contains("is not known") && text.contains("cannot read"), "{text}");
        }
    }

    /// The size could not be written into the record, so the next look compares with an older one: it says so.
    #[cfg(unix)]
    #[test]
    fn a_size_that_could_not_be_kept_is_said() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may write into a folder without the right to", "run it as another user");
        }
        let root = tempfile::tempdir().unwrap();
        let dir = folder(root.path(), "b", Some(Record::new(Kind::Build, "x")));
        let shut = paddock_testkit::shut_folder(&dir, 0o555);
        let text = measure(std::slice::from_ref(&dir), LONG)[0].text();
        drop(shut);
        assert!(text.contains("not kept for the next time (cannot write"), "{text}");
    }

    #[test]
    fn a_size_that_was_not_measured_to_the_end_is_not_kept() {
        let root = tempfile::tempdir().unwrap();
        let mut r = Record::new(Kind::Slot, "ci:7/crate");
        r.measured = Some(Measured { bytes: 5, at: 1 });
        let dir = folder(root.path(), "slot", Some(r));
        for n in 0..300 {
            std::fs::write(dir.join(n.to_string()), "x").unwrap();
        }
        let found = measure(std::slice::from_ref(&dir), Duration::ZERO);
        assert!(found[0].now.partial);
        assert!(
            found[0].text().starts_with("over ")
                && found[0]
                    .text()
                    .contains(" (not measured to the end), kept folder slot, of ci:7/crate, read in 0."),
            "{}",
            found[0].text()
        );
        assert_eq!(record::read(&dir).unwrap().unwrap().measured.unwrap().bytes, 5);
    }
}

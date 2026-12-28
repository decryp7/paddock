//! `disk scan`: find the folders, work out their states, measure their sizes and write the index.
//!
//! The folders are what sits directly under each root, and what sits under a container folder of a root (`wt`: the worktrees).
//! A folder with an owner record is tracked; any other is an orphan. Nothing here writes into a folder.

use super::config::Settings;
use super::index::{self, FolderRow, Index, SizeRow};
use super::measure::{par_map, sizes};
use super::record::{self, Record};
use super::state::{Context, State, inspect};
use crate::worktree::note::now_secs;
use crate::worktree::procs::process_folders;
use paddock_env::{There, there};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// A folder found under a root.
#[derive(Debug, Clone)]
pub struct Found {
    /// The folder.
    pub path: PathBuf,
    /// Its record, if it has a readable one.
    pub record: Option<Record>,
    /// Why a record file there could not be read.
    pub record_error: Option<String>,
}

/// What a search for folders gave.
#[derive(Debug, Clone, Default)]
pub struct Discovered {
    /// The folders, those of each root in the order of their names.
    pub folders: Vec<Found>,
    /// What could not be looked at, and why: what is there is not known, so "no folder" is no answer for it.
    pub unread: Vec<(PathBuf, String)>,
}

/// The real folders in `dir` (links left out), sorted; none when it is not there. What cannot be looked at goes to `unread`.
fn children(dir: &Path, unread: &mut Vec<(PathBuf, String)>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    match there(std::fs::read_dir(dir)) {
        There::Yes(entries) => {
            for e in entries {
                match e.and_then(|e| Ok((e.file_type()?, e.path()))) {
                    Ok((kind, path)) if kind.is_dir() => v.push(path),
                    Ok(_) => {}
                    Err(e) => unread.push((dir.to_path_buf(), format!("something in it cannot be read ({e})"))),
                }
            }
        }
        There::No => {}
        // A file with the name of a root or container holds no folder.
        There::NotKnown(e) if e.kind() == std::io::ErrorKind::NotADirectory => {}
        There::NotKnown(e) => unread.push((
            dir.to_path_buf(),
            format!("it cannot be listed ({e}); give this user the right to read it"),
        )),
    }
    v.sort();
    v
}

/// Every folder the tooling could have made, under every root that exists.
pub fn discover(s: &Settings) -> Discovered {
    discover_in(&s.roots, &s.containers)
}

/// [`discover`] over the given roots and container folder names (`wt`, `gen-check`: a folder with no record whose children are
/// the tracked folders).
pub fn discover_in(roots: &[PathBuf], containers: &[String]) -> Discovered {
    let mut out = Discovered::default();
    for root in roots {
        for child in children(root, &mut out.unread) {
            let name = child.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
            match record::read(&child) {
                Ok(None) if containers.contains(&name) => {
                    let inner = children(&child, &mut out.unread);
                    out.folders.extend(inner.into_iter().map(|path| found(record::read(&path), path)));
                }
                read => out.folders.push(found(read, child)),
            }
        }
    }
    out
}

/// A folder with what reading its record gave.
fn found(read: Result<Option<Record>, String>, path: PathBuf) -> Found {
    match read {
        Ok(record) => Found {
            path,
            record,
            record_error: None,
        },
        Err(e) => Found {
            path,
            record: None,
            record_error: Some(e),
        },
    }
}

/// What a scan knows.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    /// Every folder.
    pub folders: Vec<FolderRow>,
    /// The newest size of each, by path.
    pub sizes: HashMap<String, SizeRow>,
    /// Things worth telling (an index that was set aside, a record that could not be read).
    pub notes: Vec<String>,
}

/// The row of a found folder, with its state worked out, and what about it could not be looked at.
fn row_of(f: &Found, ctx: &Context) -> (FolderRow, Option<String>) {
    let i = inspect(&f.path, f.record.as_ref(), ctx);
    let r = f.record.as_ref();
    let row = FolderRow {
        path: f.path.to_string_lossy().to_string(),
        kind: r.map_or(String::new(), |r| r.kind.word().to_string()),
        owner: r.map_or(String::new(), |r| r.owner.clone()),
        branch: r.map_or(String::new(), |r| r.branch.clone()),
        head: r.map_or(String::new(), |r| r.head.clone()),
        created: r.map_or(0, |r| r.created),
        last_used: i.last_used,
        state: i.state.word().to_string(),
        repo: r.map_or(String::new(), |r| r.repo.clone()),
        link: r.map_or(String::new(), |r| r.link.clone()),
    };
    (row, i.unread)
}

/// The clock and the processes' folders for [`row_of`].
pub fn context(s: &Settings, now: u64) -> Context {
    Context {
        now,
        live_secs: s.live_secs,
        process_folders: process_folders(),
    }
}

/// How a scan treats sizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sizes {
    /// Not at all (a fast rebuild of the records and states).
    Skip,
    /// Measure folders whose cached size is older than the setting.
    Stale,
    /// Measure every folder.
    All,
}

/// Runs a scan. With an index the folders and sizes are written to it; without one they are only returned.
pub fn scan(s: &Settings, mode: Sizes, index: Option<&mut Index>, note: &mut dyn FnMut(&str)) -> Snapshot {
    let started = Instant::now();
    let now = now_secs();
    let mut snap = Snapshot::default();
    let Discovered { folders: found, unread } = discover(s);
    note(&format!("disk: {} folders under {} root(s)", found.len(), s.roots.len()));
    for (path, why) in unread {
        snap.notes.push(format!(
            "{}: {why}; what is in it is not in this list until this user may look there",
            path.display()
        ));
    }
    for f in &found {
        if let Some(e) = &f.record_error {
            snap.notes.push(format!("{}: {e}; counted as an orphan", f.path.display()));
        }
    }
    let ctx = context(s, now);
    if let Err(why) = &ctx.process_folders {
        snap.notes.push(format!(
            "the folders of the running programs cannot be read ({why}), so one that a program works in may stand here as merged or stale-pushed; \
             a clean asks again before it removes something"
        ));
    }
    for (row, unread) in par_map(&found, s.jobs, |f| row_of(f, &ctx)) {
        if let Some(why) = unread {
            snap.notes.push(format!("{} counts as {}: {why}", row.path, row.state));
        }
        snap.folders.push(row);
    }
    note(&format!("disk: states worked out in {:.1}s", started.elapsed().as_secs_f64()));
    let cached = index::ask(index.as_deref(), "the sizes", Index::latest_sizes, &mut snap.notes);
    let want: Vec<PathBuf> = match mode {
        Sizes::Skip => Vec::new(),
        Sizes::All => found.iter().map(|f| f.path.clone()).collect(),
        Sizes::Stale => found
            .iter()
            .filter(|f| {
                cached
                    .get(f.path.to_string_lossy().as_ref())
                    .is_none_or(|c| now.saturating_sub(c.measured_at) >= s.size_max_age_secs)
            })
            .map(|f| f.path.clone())
            .collect(),
    };
    let measured = if want.is_empty() {
        Vec::new()
    } else {
        note(&format!(
            "disk: measuring {} folder(s) on {} thread(s), {}s each at most",
            want.len(),
            s.jobs,
            s.folder_timeout.as_secs()
        ));
        sizes(&want, s.jobs, s.folder_timeout)
    };
    let new_rows: Vec<SizeRow> = want
        .iter()
        .zip(&measured)
        .map(|(p, m)| SizeRow {
            path: p.to_string_lossy().to_string(),
            bytes: m.bytes,
            partial: m.partial,
            measured_at: now,
        })
        .collect();
    for r in cached.values() {
        snap.sizes.insert(r.path.clone(), r.clone());
    }
    for r in &new_rows {
        snap.sizes.insert(r.path.clone(), r.clone());
    }
    let present: std::collections::HashSet<&str> = snap.folders.iter().map(|f| f.path.as_str()).collect();
    snap.sizes.retain(|p, _| present.contains(p.as_str()));
    if let Some(i) = index
        && let Err(e) = i.sync_folders(&snap.folders).and_then(|()| i.record_sizes(&new_rows, now))
    {
        snap.notes
            .push(format!("the index could not be written ({e}); this report is not saved"));
    }
    note(&format!("disk: scan finished in {:.1}s", started.elapsed().as_secs_f64()));
    snap
}

/// The folders of a snapshot in a state.
pub fn count_state(snap: &Snapshot, state: State) -> usize {
    snap.folders.iter().filter(|f| f.state == state.word()).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::config::CommonArgs;
    use crate::disk::record::{Kind, Record};

    fn settings(root: &std::path::Path, index: &std::path::Path) -> Settings {
        let args = CommonArgs {
            roots: vec![root.to_path_buf()],
            index: Some(index.to_path_buf()),
            jobs: Some(2),
            ..CommonArgs::default()
        };
        Settings::resolve_with(&args, &|_| None, &|| {
            Err("tests never derive the dev-targets folder from the real git config".to_string())
        })
    }

    fn tree() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("dev-targets");
        // a build folder with a record, a build folder without, a worktree container with one record-less folder.
        std::fs::create_dir_all(root.join("app-target")).unwrap();
        std::fs::write(root.join("app-target/blob"), vec![0u8; 50_000]).unwrap();
        record::write(&root.join("app-target"), &Record::new(Kind::Build, "implementer:x")).unwrap();
        std::fs::create_dir_all(root.join("mystery")).unwrap();
        std::fs::create_dir_all(root.join("wt/old-worktree")).unwrap();
        std::fs::write(root.join("a-file"), b"not a folder").unwrap();
        d
    }

    #[test]
    fn folders_under_a_root_and_its_containers_are_found_and_files_are_not() {
        let d = tree();
        let s = settings(&d.path().join("dev-targets"), &d.path().join("i.sqlite"));
        let names: Vec<String> = discover(&s)
            .folders
            .iter()
            .map(|f| paddock_testkit::path::text(f.path.strip_prefix(d.path().join("dev-targets")).unwrap()))
            .collect();
        assert_eq!(names, ["app-target", "mystery", "wt/old-worktree"]);
    }

    /// A root that cannot be listed (a name with a zero byte, for root too) is not an empty one, and the other root is still read. One that is
    /// not there is no news.
    #[test]
    fn a_root_that_cannot_be_listed_is_named_and_the_others_are_read() {
        let d = tree();
        let mut s = settings(&d.path().join("dev-targets"), &d.path().join("i.sqlite"));
        s.roots.insert(0, PathBuf::from("a\0b"));
        s.roots.insert(0, d.path().join("not-there"));
        let snap = scan(&s, Sizes::Skip, None, &mut |_| {});
        assert_eq!(snap.folders.len(), 3);
        // Windows has a second note: no list of the running programs.
        let told = snap
            .notes
            .iter()
            .any(|n| n.contains("the folders of the running programs cannot be read"));
        assert_eq!(told, process_folders().is_err(), "{:?}", snap.notes);
        let named: Vec<_> = snap.notes.iter().filter(|n| n.contains("cannot be listed")).collect();
        assert!(matches!(named[..], [n] if n.starts_with("a\0b: ")), "{:?}", snap.notes);
        assert!(!snap.notes.iter().any(|n| n.contains("not-there")), "{:?}", snap.notes);
    }

    /// A folder whose own time cannot be read (a zero byte in the name, on every system) is in the list with the reason, whether it has a record or
    /// not, so it does not stay for ever unseen.
    #[test]
    fn a_folder_whose_time_cannot_be_read_is_listed_with_the_reason() {
        for record in [None, Some(Record::new(Kind::Build, "builder:test"))] {
            let f = Found {
                path: PathBuf::from("a\0b"),
                record,
                record_error: None,
            };
            let ctx = Context {
                now: 1,
                live_secs: 1,
                process_folders: Ok(Vec::new()),
            };
            let (row, unread) = row_of(&f, &ctx);
            assert!(unread.is_some_and(|why| why.contains("last written to cannot be read")), "{row:?}");
        }
    }

    /// The folder of a worktree that cannot be looked at is told with the reason, not only as "unsaved".
    #[test]
    fn a_scan_says_which_worktree_could_not_be_looked_at() {
        let d = tree();
        let build = d.path().join("dev-targets/app-target");
        let mut r = Record::new(Kind::Build, "implementer:x");
        r.link = "a\0b".into();
        record::write(&build, &r).unwrap();
        let s = settings(&d.path().join("dev-targets"), &d.path().join("i.sqlite"));
        let notes = scan(&s, Sizes::Skip, None, &mut |_| {}).notes;
        assert!(
            notes
                .iter()
                .any(|n| n.contains("app-target") && n.contains("could not be looked at")),
            "{notes:?}"
        );
    }

    #[test]
    fn a_scan_writes_states_and_sizes_and_a_missing_index_is_rebuilt_from_the_records() {
        let d = tree();
        let idx = d.path().join("i.sqlite");
        let s = settings(&d.path().join("dev-targets"), &idx);
        let mut i = Index::open(&idx).unwrap();
        let snap = scan(&s, Sizes::All, Some(&mut i), &mut |_| {});
        assert_eq!(snap.folders.len(), 3);
        assert_eq!(count_state(&snap, State::Orphan), 2);
        let tracked = snap.folders.iter().find(|f| f.path.ends_with("app-target")).unwrap();
        assert_eq!((tracked.kind.as_str(), tracked.owner.as_str()), ("build", "implementer:x"));
        assert!(snap.sizes[&tracked.path].bytes >= 50_000);
        drop(i);
        // The index is lost: the records bring the tracked folders back; the sizes are measured again by the next scan.
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", idx.display()));
        }
        let mut again = Index::open(&idx).unwrap();
        assert!(again.folders().unwrap().is_empty());
        let rebuilt = scan(&s, Sizes::Skip, Some(&mut again), &mut |_| {});
        let rows = again.folders().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rebuilt.folders.iter().filter(|f| !f.kind.is_empty()).count(), 1);
        assert_eq!(rows.iter().find(|r| r.path.ends_with("app-target")).unwrap().owner, "implementer:x");
    }

    #[test]
    fn a_scan_does_not_measure_again_what_was_measured_recently() {
        let d = tree();
        let idx = d.path().join("i.sqlite");
        let s = settings(&d.path().join("dev-targets"), &idx);
        let mut i = Index::open(&idx).unwrap();
        scan(&s, Sizes::Stale, Some(&mut i), &mut |_| {});
        let before = i.history().unwrap().values().map(Vec::len).sum::<usize>();
        let mut said = Vec::new();
        scan(&s, Sizes::Stale, Some(&mut i), &mut |m| said.push(m.to_string()));
        assert_eq!(i.history().unwrap().values().map(Vec::len).sum::<usize>(), before);
        assert!(!said.iter().any(|m| m.contains("measuring")), "{said:?}");
    }

    #[test]
    fn an_unreadable_record_is_an_orphan_with_a_note() {
        let d = tree();
        std::fs::write(d.path().join("dev-targets/mystery").join(record::FILE), "garbage = = =").unwrap();
        let s = settings(&d.path().join("dev-targets"), &d.path().join("i.sqlite"));
        let snap = scan(&s, Sizes::Skip, None, &mut |_| {});
        assert!(
            snap.notes.iter().any(|n| n.contains("mystery") && n.contains("orphan")),
            "{:?}",
            snap.notes
        );
    }
}

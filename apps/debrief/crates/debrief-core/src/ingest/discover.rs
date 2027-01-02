//! Finding the files of an import, as a stream in sorted order.
//!
//! The walk lists many folders at once (listing and `stat` wait on the disk or the network, so more walkers
//! than cores help): when a folder's listing is consumed, the listings of its next sub-folders are already being
//! made on the walkers. The files are *emitted* in one deterministic order, the sorted order of their paths
//! (a depth-first walk that visits each folder's entries by name, which is exactly how `PathBuf` sorts), whatever
//! the walkers did. That order is what source ids follow (ADR 0014, ADR 0051), so the import can start reading the
//! first file while the walk goes on: no list has to be complete first. [`discover`] collects the stream into the
//! sorted list for callers that want one.
//!
//! Several opened roots stream one after another when none contains another (every file of one root then sorts
//! before every file of the next); roots inside one another are merged and sorted before they are emitted.
//!
//! What can't be listed or looked at is emitted too, as [`Unread`] with the reason: nobody knows what it holds, so it
//! must not look like a folder without files.

use super::links::is_link;
use crate::api::UnrecognizedFile;
use crate::profile::CompiledProfile;
use crate::workspace::ImportProgress;
use rayon::prelude::*;
use std::collections::{HashSet, VecDeque};
use std::ffi::OsString;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// Entries of one folder counted into the progress at once, so a single huge folder still shows a growing number.
const FLUSH_EVERY: usize = 256;

/// Folders listed ahead of the one being emitted (bounds what the walkers hold in memory).
const LOOKAHEAD: usize = 64;

/// Files of one folder probed in parallel above this count.
const PROBE_PARALLEL: usize = 64;

/// A file the walk found, with what the import needs to number its sources before reading it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundFile {
    pub path: PathBuf,
    pub size: u64,
    /// Sources the file can become (see the probe given to [`discover_stream`]).
    pub slots: u32,
}

/// What the walk could not look into: a folder (or the rest of it), or an entry of which nobody can say what it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    pub path: PathBuf,
    /// A sentence for the user.
    pub reason: String,
    /// See [`UnrecognizedFile::links`].
    pub links: usize,
}

impl Unread {
    /// It as one of the files that were not read, with its display name for the opened `roots`.
    pub fn into_file(self, roots: &[PathBuf]) -> UnrecognizedFile {
        UnrecognizedFile {
            name: crate::workspace::display_name(&self.path, roots),
            path: self.path.to_string_lossy().into_owned(),
            reason: self.reason,
            crashed: false,
            limit: None,
            unlisted: true,
            links: self.links,
        }
    }
}

/// What the walk emits, in the sorted order of the paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    File(FoundFile),
    Unread(Unread),
}

impl Found {
    fn path(&self) -> &Path {
        match self {
            Found::File(f) => &f.path,
            Found::Unread(u) => &u.path,
        }
    }
}

/// The files of some paths, and what could not be looked into while they were searched.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub files: Vec<PathBuf>,
    pub unread: Vec<Unread>,
}

/// The entries of `dir`, and why there may be more of them. What came before an error is kept. A folder that is gone holds
/// nothing, and what is no folder has no entries: both are an answer, not an error.
pub(crate) fn list_folder(dir: &Path) -> (Vec<std::fs::DirEntry>, Option<Unread>) {
    let mut unread = None;
    let entries = paddock_env::list_folder(dir, |why| {
        unread = (!is_gone(&why)).then(|| Unread {
            path: dir.to_path_buf(),
            reason: format!("the folder can't be listed in full, so there may be logs in it that were not read: {why}"),
            links: 0,
        });
    });
    (entries, unread)
}

/// Whether the error says that nothing stands at the path. Any other one says nothing about that.
pub fn is_gone(error: &std::io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

/// Whether the file can be read now: its first byte is.
pub fn can_be_read(file: &Path) -> std::io::Result<()> {
    std::fs::File::open(file)?.read(&mut [0]).map(|_| ())
}

/// The note for a followed file that can't be read at the moment.
pub fn unread_since(file: &Path, name: String, error: &std::io::Error) -> UnrecognizedFile {
    let reason = format!("the file can't be read at the moment, so nobody knows what was written to it since: {error}");
    UnrecognizedFile {
        name,
        ..Unread {
            path: file.to_path_buf(),
            reason,
            links: 0,
        }
        .into_file(&[])
    }
}

enum Entry {
    Found(Found),
    Dir(PathBuf),
}

/// The listing of one folder, made on a walker and consumed by the emitter.
#[derive(Default)]
struct Slot {
    cell: Mutex<Option<Vec<Entry>>>,
    ready: Condvar,
}

impl Slot {
    fn set(&self, entries: Vec<Entry>) {
        *self.cell.lock().unwrap_or_else(|p| p.into_inner()) = Some(entries);
        self.ready.notify_all();
    }

    /// The listing once it is made; `None` when the import was cancelled meanwhile.
    fn wait(&self, progress: &ImportProgress) -> Option<Vec<Entry>> {
        let mut cell = self.cell.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if let Some(entries) = cell.take() {
                return Some(entries);
            }
            if progress.is_cancelled() {
                return None;
            }
            cell = self
                .ready
                .wait_timeout(cell, Duration::from_millis(25))
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }
}

struct Walk<'a> {
    root: &'a Path,
    /// The opened folders, which say whether the target of a link is read anyway.
    roots: &'a [PathBuf],
    /// The links to tell of, as they were found.
    links: Mutex<Vec<Unread>>,
    profile: &'a CompiledProfile,
    removed: &'a HashSet<PathBuf>,
    known: &'a HashSet<String>,
    probe: &'a (dyn Fn(&Path) -> u32 + Sync),
    progress: &'a ImportProgress,
}

type Emit<'e> = &'e mut (dyn FnMut(Found) -> bool + Send);

impl<'a> Walk<'a> {
    /// What could not be looked into, then the entries of `dir` that the profile selects, sorted by name (files probed on the
    /// calling walker). A Cancel ends it between two
    /// entries, however many there are; what it gives then is not used.
    fn list(&self, dir: &Path) -> Vec<Entry> {
        let (entries, unread) = list_folder(dir);
        let mut named: Vec<(OsString, Entry)> = Vec::new();
        let mut files: Vec<(OsString, PathBuf, u64)> = Vec::new();
        for entry in entries {
            if self.progress.is_cancelled() {
                return Vec::new();
            }
            let p = entry.path();
            let rel = p.strip_prefix(self.root).unwrap_or(&p);
            if self.profile.exclude.is_match(rel) || self.removed.contains(&p) {
                continue;
            }
            match entry.file_type() {
                Ok(t) if t.is_symlink() => {
                    let link = super::links::unread_link(&p, rel, self.roots, self.profile);
                    self.links.lock().unwrap_or_else(|p| p.into_inner()).extend(link);
                }
                Ok(t) if t.is_dir() => named.push((entry.file_name(), Entry::Dir(p))),
                Ok(t) if t.is_file() && self.profile.include.is_match(rel) && !self.known.contains(p.to_string_lossy().as_ref()) => {
                    files.push((entry.file_name(), p, entry.metadata().map_or(0, |m| m.len())));
                }
                Err(e) if e.kind() != ErrorKind::NotFound => {
                    let reason = format!("nobody can say whether this is a log or a folder with logs: {e}");
                    named.push((entry.file_name(), Entry::Found(Found::Unread(Unread { path: p, reason, links: 0 }))));
                }
                _ => {}
            }
        }
        let probe = |(name, path, size): (OsString, PathBuf, u64)| {
            (!self.progress.is_cancelled()).then(|| {
                let slots = (self.probe)(&path);
                (name, Entry::Found(Found::File(FoundFile { path, size, slots })))
            })
        };
        if files.len() > PROBE_PARALLEL {
            named.par_extend(files.into_par_iter().filter_map(probe));
        } else {
            named.extend(files.into_iter().filter_map(probe));
        }
        named.sort_by(|a, b| a.0.cmp(&b.0));
        let unread = unread.map(|u| Entry::Found(Found::Unread(u)));
        unread.into_iter().chain(named.into_iter().map(|(_, e)| e)).collect()
    }

    fn spawn_list<'s>(&'s self, scope: &rayon::Scope<'s>, dir: PathBuf) -> Arc<Slot> {
        let slot = Arc::new(Slot::default());
        let mine = slot.clone();
        scope.spawn(move |_| {
            mine.set(if self.progress.is_cancelled() {
                Vec::new()
            } else {
                self.list(&dir)
            });
        });
        slot
    }

    /// Emits the entries of a listed folder in order, descending into sub-folders at their place. `false` once the
    /// consumer stopped or the import was cancelled.
    fn visit<'s>(&'s self, scope: &rayon::Scope<'s>, slot: &Slot, emit: Emit<'_>) -> bool {
        let Some(entries) = slot.wait(self.progress) else { return false };
        let dirs: Vec<PathBuf> = entries
            .iter()
            .filter_map(|e| if let Entry::Dir(d) = e { Some(d.clone()) } else { None })
            .collect();
        let mut next = 0;
        let mut ahead: VecDeque<Arc<Slot>> = VecDeque::new();
        let mut top_up = |ahead: &mut VecDeque<Arc<Slot>>| {
            while ahead.len() < LOOKAHEAD && next < dirs.len() {
                ahead.push_back(self.spawn_list(scope, dirs[next].clone()));
                next += 1;
            }
        };
        top_up(&mut ahead);
        for entry in entries {
            if self.progress.is_cancelled() {
                return false;
            }
            match entry {
                Entry::Found(f) => {
                    if !emit(f) {
                        return false;
                    }
                }
                Entry::Dir(_) => {
                    let Some(child) = ahead.pop_front() else { return true };
                    top_up(&mut ahead);
                    if !self.visit(scope, &child, emit) {
                        return false;
                    }
                }
            }
        }
        true
    }
}

/// Whether some root of `roots` (sorted) lies inside another, so their files interleave in sorted order.
fn nested(roots: &[PathBuf]) -> bool {
    roots
        .iter()
        .enumerate()
        .any(|(i, a)| roots.iter().enumerate().any(|(j, b)| i != j && a.starts_with(b)))
}

/// Streams the files under `paths` (a file counts itself) that the profile's include/exclude globs select (relative
/// to the folder), minus `removed` and `known` ones, to `emit` (links are not followed: the opened `roots` say which of them are told) in sorted order and without duplicates, while `threads`
/// walkers list folders ahead of it. `probe` tells how many sources a file can become (run on the walkers). `emit`
/// returns `false` to stop; a cancel in `progress` stops the walk at the next entry.
#[allow(clippy::too_many_arguments)] // the walk's inputs, as for `discover`, plus the probe and the sink
pub fn discover_stream(
    paths: &[PathBuf],
    roots: &[PathBuf],
    profile: &CompiledProfile,
    removed: &HashSet<PathBuf>,
    known: &HashSet<String>,
    progress: &ImportProgress,
    threads: usize,
    probe: &(dyn Fn(&Path) -> u32 + Sync),
    emit: Emit<'_>,
) {
    let mut paths: Vec<PathBuf> = paths.to_vec();
    paths.sort();
    paths.dedup();
    if nested(&paths) {
        // Files of one root sort among those of another: gather, sort, then emit.
        let mut all: Vec<Found> = Vec::new();
        for path in &paths {
            stream_root(path, roots, profile, removed, known, progress, threads, probe, &mut |f| {
                all.push(f);
                true
            });
        }
        all.sort_by(|a, b| a.path().cmp(b.path()));
        all.dedup_by(|a, b| a.path() == b.path());
        for f in all {
            if progress.is_cancelled() || !emit(f) {
                return;
            }
        }
        return;
    }
    for path in &paths {
        let mut go = true;
        stream_root(path, roots, profile, removed, known, progress, threads, probe, &mut |f| {
            go = emit(f);
            go
        });
        if !go || progress.is_cancelled() {
            return;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn stream_root(
    root: &Path,
    roots: &[PathBuf],
    profile: &CompiledProfile,
    removed: &HashSet<PathBuf>,
    known: &HashSet<String>,
    progress: &ImportProgress,
    threads: usize,
    probe: &(dyn Fn(&Path) -> u32 + Sync),
    emit: Emit<'_>,
) {
    // Named by a change, not opened: what was opened is a path without links.
    if let Some(opened) = roots.iter().find(|r| root != *r && root.starts_with(r)).filter(|_| is_link(root)) {
        let rel = root.strip_prefix(opened).unwrap_or(root);
        if !profile.exclude.is_match(rel) && !removed.contains(root) {
            if let Some(link) = super::links::unread_link(root, rel, roots, profile) {
                emit(Found::Unread(link));
            }
        }
        return;
    }
    if root.is_file() {
        if !known.contains(root.to_string_lossy().as_ref()) {
            let size = std::fs::metadata(root).map_or(0, |m| m.len());
            emit(Found::File(FoundFile {
                path: root.to_path_buf(),
                size,
                slots: probe(root),
            }));
        }
        return;
    }
    let walk = Walk {
        root,
        roots,
        links: Mutex::default(),
        profile,
        removed,
        known,
        probe,
        progress,
    };
    // One thread more than the walkers: the emitter runs on the pool too and mostly waits for listings.
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads.max(1) + 1)
        .thread_name(|i| format!("debrief-walk-{i}"))
        .build();
    let run = |emit: Emit<'_>| {
        rayon::scope(|s| {
            let first = walk.spawn_list(s, root.to_path_buf());
            if walk.visit(s, &first, emit) {
                let mut links = std::mem::take(&mut *walk.links.lock().unwrap_or_else(|p| p.into_inner()));
                links.sort_by(|a, b| a.path.cmp(&b.path));
                // The first `false` ends it.
                super::links::told(links, root).into_iter().all(|l| emit(Found::Unread(l)));
            }
        })
    };
    match pool {
        Ok(pool) => pool.install(|| run(emit)),
        Err(e) => {
            log::warn!("parallel folder walk unavailable ({e}); walking on the shared threads");
            run(emit)
        }
    }
}

/// The files under `paths` (a file counts itself) that the profile's include/exclude globs select (relative to
/// the folder), minus `removed` and `known` ones, sorted and without duplicates. Counts go to `progress` while
/// walking on `threads` walkers; after a cancel the list holds what was found until then.
pub fn discover(
    paths: &[PathBuf],
    roots: &[PathBuf],
    profile: &CompiledProfile,
    removed: &HashSet<PathBuf>,
    known: &HashSet<String>,
    progress: &ImportProgress,
    threads: usize,
) -> Listing {
    let mut all = Listing::default();
    let (mut files, mut bytes) = (0usize, 0u64);
    discover_stream(paths, roots, profile, removed, known, progress, threads, &|_| 1, &mut |found| {
        let f = match found {
            Found::File(f) => f,
            Found::Unread(u) => {
                all.unread.push(u);
                return true;
            }
        };
        files += 1;
        bytes += f.size;
        if files >= FLUSH_EVERY {
            progress.found(
                std::mem::take(&mut files),
                std::mem::take(&mut bytes),
                f.path.parent().unwrap_or(&f.path),
            );
        }
        all.files.push(f.path);
        true
    });
    if files > 0 {
        progress.found(files, bytes, all.files.last().and_then(|p| p.parent()).unwrap_or(Path::new("")));
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Profile;
    use crate::test_dirs::scratch_dir;

    fn tree() -> PathBuf {
        let dir = std::fs::canonicalize(scratch_dir("discover")).unwrap();
        for f in ["a.log", "sub/b.log", "sub/deep/c.log", "z.log"] {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
        dir
    }

    fn all(paths: &[PathBuf]) -> Listing {
        let p = CompiledProfile::compile(Profile::default_profile()).unwrap();
        discover(paths, paths, &p, &HashSet::new(), &HashSet::new(), &ImportProgress::default(), 2)
    }

    #[test]
    fn a_root_inside_another_is_merged_sorted_and_listed_once() {
        let dir = tree();
        let found = all(&[dir.join("sub"), dir.clone()]).files;
        let want: Vec<PathBuf> = ["a.log", "sub/b.log", "sub/deep/c.log", "z.log"]
            .iter()
            .map(|f| dir.join(f))
            .collect();
        assert_eq!(found, want);
    }

    /// A name that no system takes stands for a folder without rights: an administrator may list those.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_listed_is_no_empty_folder() {
        let dir = tree();
        let refused = dir.join("x".repeat(300));
        let found = all(&[refused.clone(), dir.join("sub")]);
        assert_eq!(
            found.files,
            [dir.join("sub/b.log"), dir.join("sub/deep/c.log")],
            "the others are read"
        );
        let [unread] = &found.unread[..] else { panic!("{found:?}") };
        assert_eq!(unread.path, refused);
        assert!(unread.reason.starts_with("the folder can't be listed"), "{}", unread.reason);
        // Also when one path lies inside the other.
        let found = all(&[dir.clone(), refused]);
        assert_eq!((found.files.len(), found.unread.len()), (4, 1), "{found:?}");
        // What is gone holds nothing.
        assert_eq!(all(&[dir.join("gone")]), Listing::default());
    }

    #[test]
    fn the_consumer_can_stop_merged_roots_after_the_first_file() {
        let dir = tree();
        let p = CompiledProfile::compile(Profile::default_profile()).unwrap();
        let mut got = Vec::new();
        discover_stream(
            &[dir.join("sub"), dir.clone()],
            std::slice::from_ref(&dir),
            &p,
            &HashSet::new(),
            &HashSet::new(),
            &ImportProgress::default(),
            2,
            &|_| 1,
            &mut |f| {
                got.push(f.path().to_path_buf());
                false
            },
        );
        assert_eq!(got, [dir.join("a.log")]);
    }

    #[test]
    fn a_cancelled_import_lists_nothing_from_merged_roots() {
        let dir = tree();
        let progress = ImportProgress::default();
        progress.cancel();
        let p = CompiledProfile::compile(Profile::default_profile()).unwrap();
        let found = discover(
            &[dir.join("sub"), dir.clone()],
            &[dir],
            &p,
            &HashSet::new(),
            &HashSet::new(),
            &progress,
            2,
        );
        assert_eq!(found, Listing::default());
    }

    /// Both while the entries are read and while the files are looked into.
    #[test]
    fn a_cancel_is_heard_while_one_folder_is_listed() {
        let dir = tree();
        let p = CompiledProfile::compile(Profile::default_profile()).unwrap();
        let (progress, looked_into) = (ImportProgress::default(), std::sync::atomic::AtomicUsize::new(0));
        let walk = Walk {
            root: &dir,
            roots: std::slice::from_ref(&dir),
            links: Mutex::default(),
            profile: &p,
            removed: &HashSet::new(),
            known: &HashSet::new(),
            probe: &|_| {
                looked_into.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                progress.cancel();
                1
            },
            progress: &progress,
        };
        walk.list(&dir);
        assert_eq!(
            looked_into.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the second file is not looked into"
        );
        assert!(
            walk.list(&dir).is_empty(),
            "a folder that is listed after the Cancel gives no entry"
        );
    }

    #[test]
    fn the_consumer_can_stop_the_walk_inside_a_folder() {
        let dir = tree();
        let p = CompiledProfile::compile(Profile::default_profile()).unwrap();
        let mut got = Vec::new();
        discover_stream(
            std::slice::from_ref(&dir),
            std::slice::from_ref(&dir),
            &p,
            &HashSet::new(),
            &HashSet::new(),
            &ImportProgress::default(),
            2,
            &|_| 1,
            &mut |f| {
                got.push(f.path().to_path_buf());
                false
            },
        );
        assert_eq!(got, [dir.join("a.log")]);
    }
}

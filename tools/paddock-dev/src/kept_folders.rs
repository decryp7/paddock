//! The register of kept folders (`docs/kept-folders.toml`) and the eviction of a dropped worktree's own folders (ER-51, ER-22;
//! the class "a kept folder shared by several worktrees with no per-worktree key and no lock": the gen-check folder poisoned by
//! cargo's mtime check across trees on 2026-11-29, the per-worktree build-folder rule before it).
//!
//! A *kept folder* is a build, cache or scratch folder that outlives one command and that code picks by a root derived from the
//! machine (the dev-targets folder, the tool home, the git common directory), not by a path the caller handed in. The register
//! declares each one once: where it is, who shares it, its key, whether a lock is held for the whole use, its owner, its size
//! limit and its eviction. Three rules keep it true:
//!
//! - a folder one worktree makes for itself carries that worktree in its name ([`worktree_key`]) and an owner record whose
//!   `link` is the worktree ([`record_owner`]); `./dev worktree drop` then removes it through [`evict_for_worktree`], and
//!   `./dev disk clean` finds it once the worktree is gone (its container is [`crate::disk::config::DEFAULT_CONTAINERS`]);
//! - a folder shared by several worktrees is keyed by content or held under one lock for the whole use, as its entry says;
//! - an entry with no size limit or no eviction says so in `gap`; the number of gaps only shrinks (`MAX_GAPS`, ER-46).
//!
//! The test in `kept_folders/tests.rs` (with `kept_folders/register_tests.rs`, test code only) scans the production code for the functions
//! that derive such a root (`RUST_MARKERS`) and the scripts for the variables that name one (`TEXT_MARKERS`), and fails when a file does
//! so that the register does not name, or names and no longer does (ER-42: a declared list read through its accessor, the code
//! through the project's own lexer).

pub mod lanes;

use crate::disk::measure::folder_size;
use crate::disk::record::{self, Kind, Record};
use crate::disk::tally::Tally;
use crate::safe_remove::{Did, Reason};
use crate::worktree::git::key;
use paddock_ci_config::settings::PADDOCK_JOB_TEMP;
use paddock_proc::{Claim, InstanceLock};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long the size of a folder is measured for the report of an eviction.
const MEASURE_LIMIT: Duration = Duration::from_secs(120);

/// The worktree's identity in a folder name: its folder name and an FNV-1a hash of its resolved path, so two worktrees (even of the
/// same name in different places) never share a folder and one worktree always gets the same one.
pub fn worktree_key(root: &Path) -> String {
    let path = paddock_env::winpath::real(root).unwrap_or_else(|_| root.to_path_buf());
    let hash = path
        .to_string_lossy()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    let name: String = path
        .file_name()
        .map(|n| {
            n.to_string_lossy()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect()
        })
        .unwrap_or_default();
    format!("{name}-{:08x}", hash & 0xffff_ffff)
}

/// Whether `name` has the shape of a [`worktree_key`]: a name, a dash and the eight hexadecimal digits of the hash.
pub fn is_worktree_key(name: &str) -> bool {
    let hex = |h: &str| h.len() == 8 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    name.rsplit_once('-').is_some_and(|(n, h)| !n.is_empty() && hex(h))
}

/// Makes `dir` (and its parents) and gives it the owner record of a build folder that serves `worktree`; an existing record is only
/// touched (its last use moves), so the folder keeps its creation time and owner.
pub fn record_owner(dir: &Path, owner: &str, worktree: &Path) -> Result<(), String> {
    record_as(dir, Kind::Build, owner, worktree)
}

fn record_as(dir: &Path, kind: Kind, owner: &str, worktree: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    if let Ok(Some(_)) = record::read(dir) {
        record::touch(dir);
        return Ok(());
    }
    let mut r = Record::new(kind, owner);
    r.link = key(worktree);
    record::write(dir, &r)
}

/// Makes the agent scratch folder `dir` of `worktree` with its owner record ([`SCRATCH_OWNER`], kind scratch); an existing one is
/// only touched.
pub fn record_scratch(dir: &Path, worktree: &Path) -> Result<(), String> {
    record_as(dir, Kind::Scratch, SCRATCH_OWNER, worktree)
}

/// The container under the dev-targets folder that holds each worktree's test temp folder ([`run_tmp`]). Short on purpose: a Unix
/// socket path is capped at 104 bytes on macOS (`sun_path`), and .NET's diagnostic socket, `debrief-ipc`'s tests and others put theirs
/// in `$TMPDIR` (`dotnet-diagnostic-<pid>-<time>-socket` is about 40 bytes). The first long folder
/// (`<dev-targets>/test-tmp/<worktree name>-<hash>`) failed `debrief-ipc`'s `a_failing_step_after_making_the_folder_removes_it_again`
/// and the .NET real-runtime test.
pub const TEST_TMP_CONTAINER: &str = "tt";

/// The owner recorded on a worktree's test temp folder. `safe_remove` reads it: a folder with this owner is scratch by declaration
/// (user decision of 23 December 2026, roadmap 1116), removable with no git proof whatever it holds.
pub const TEST_TMP_OWNER: &str = "dev:test-tmp";

/// The container under the dev-targets folder that holds each worktree's agent scratch folder (`./dev worktree scratch-dir`).
pub const SCRATCH_CONTAINER: &str = "scratch";

/// The owner recorded on a worktree's agent scratch folder: notes and source copies an agent makes (roadmap 1683; before it they
/// went to `<dev-targets>/runs`, which has no owner and no eviction for them). Scratch by declaration, like [`TEST_TMP_OWNER`].
pub const SCRATCH_OWNER: &str = "dev:agent-scratch";

/// An agent scratch folder nothing was written in for this long is removed by `./dev disk clean`: the age the run logs beside it
/// already have (14 days, decision 1676), read from its one owner.
pub const SCRATCH_MAX_AGE: Duration = paddock_throttle::capture::MAX_AGE;

/// Whether a folder of this owner is scratch by declaration: no git proof, judged by its own use and never by its worktree's git
/// state (roadmap 1116).
pub fn declared_scratch(owner: &str) -> bool {
    owner == TEST_TMP_OWNER || owner == SCRATCH_OWNER
}

/// The longest test temp folder, in bytes, that leaves room for the longest socket name in `$TMPDIR` (about 40 bytes) under the
/// 104-byte `sun_path` cap, a separator and the terminating NUL. A longer one is refused ([`run_tmp`] says so), never used.
pub const TEST_TMP_MAX_LEN: usize = 60;

/// The test temp folder of `worktree`: `<dev-targets>/tt/<8 hex digits of the worktree key>` (pure; [`run_tmp`] makes it). Only the
/// hash of [`worktree_key`] names it, to stay short; the owner record's `link` names the worktree, so a drop finds it.
pub fn test_tmp_folder(dev_targets: &Path, worktree: &Path) -> PathBuf {
    let key = worktree_key(worktree);
    let hash = key.rsplit('-').next().unwrap_or(&key);
    dev_targets.join(TEST_TMP_CONTAINER).join(hash)
}

/// Whether `env` is a CI job's: the runner's per-job `TMPDIR` is its own and stays (`job-tmpdir`, docs/lessons.md).
fn in_ci(env: &dyn Fn(&str) -> Option<String>) -> bool {
    let set = |k: &str| env(k).is_some_and(|v| !v.is_empty());
    set(PADDOCK_JOB_TEMP.name) || set("GITEA_ACTIONS") || set("CI")
}

/// The folder of `worktree` that holds its test runs' temp folders: `Ok(None)` in CI (a job keeps its own `TMPDIR`) and for a
/// worktree that is itself inside the test temp container (a test's fixture repository: the run around it already gave it a folder,
/// and a folder of its own would be left behind for every fixture; 1275 of 1286 folders were such, 2026-12-24), else the folder
/// under the dev-targets folder, made with its owner record so `./dev worktree drop` removes it with the worktree
/// (docs/kept-folders.toml entry `test-tmp`; research note fseventsd-growth-2026-11-30, WP-1). Longer than `max_len` is refused.
fn test_tmp_capped(worktree: &Path, env: &dyn Fn(&str) -> Option<String>, max_len: usize) -> Result<Option<PathBuf>, String> {
    if in_ci(env) {
        return Ok(None);
    }
    let targets = crate::places::dev_targets(worktree, env).map_err(|e| format!("no dev-targets folder for the test temp folder: {e}"))?;
    let resolved = |p: &Path| paddock_env::winpath::real(p).unwrap_or_else(|_| p.to_path_buf());
    let container = targets.join(TEST_TMP_CONTAINER);
    no_link(&container)?;
    if container.is_dir() && resolved(worktree).starts_with(resolved(&container)) {
        return Ok(None);
    }
    let dir = test_tmp_folder(&targets, worktree);
    within_cap(&dir, max_len)?;
    no_link(&dir)?;
    record_owner(&dir, TEST_TMP_OWNER, worktree)?;
    Ok(Some(dir))
}

/// Runs are made and swept in this folder, so it is a folder of its own: through a link they would be somebody else's. The dev-targets
/// folder above it may lie behind one.
fn no_link(dir: &Path) -> Result<(), String> {
    match dir.symlink_metadata() {
        Ok(m) if m.is_symlink() => {
            let to = std::fs::read_link(dir).map_or_else(|e| format!("a place that cannot be read ({e})"), |t| t.display().to_string());
            Err(format!(
                "{} is a link to {to}, and test runs would be made and deleted there. Next: delete the link (not what is behind it) and \
                 run again; the folder is made anew",
                dir.display()
            ))
        }
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{} cannot be looked at ({e})", dir.display())),
        _ => Ok(()),
    }
}

fn within_cap(dir: &Path, max_len: usize) -> Result<(), String> {
    if dir.as_os_str().len() > max_len {
        return Err(format!(
            "the test temp folder {} is {} bytes, over the {max_len} that keep a socket path under macOS's 104-byte limit; \
             point paddock.worktreeRoot or PADDOCK_DEV_TARGETS at a shorter folder",
            dir.display(),
            dir.as_os_str().len()
        ));
    }
    Ok(())
}

/// One test run's own temp folder, removed when it is dropped (success, failure and unwinding alike). Its lock file beside it is held
/// for the folder's whole life, so a later run of the worktree can tell a run that was killed (its lock is free) from a live one.
#[derive(Debug)]
pub struct RunTmp {
    dir: PathBuf,
    lock: Option<InstanceLock>,
}

impl RunTmp {
    /// The folder the run gets as `TMPDIR`.
    pub fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for RunTmp {
    fn drop(&mut self) {
        if let Err(why) = remove_run(&self.dir, self.lock.take()) {
            eprintln!(
                "::warning::the run's temp folder {} was not removed: {why}. Next: the next run of this worktree tries again.",
                self.dir.display()
            );
        }
    }
}

/// The lock file of the run folder `dir`.
fn lock_of(dir: &Path) -> PathBuf {
    dir.with_extension("lock")
}

/// Removes a run's folder and then its lock file; `lock` is released in between (Windows cannot delete a held file).
fn remove_run(dir: &Path, lock: Option<InstanceLock>) -> Result<(), Reason> {
    let parent = dir.parent().ok_or_else(|| "it has no parent".to_string())?.to_path_buf();
    if dir.symlink_metadata().is_ok() {
        let kind = crate::safe_remove::Kind::RunTmp(lock.as_ref());
        // The run's lock is the proof that no process has the folder; the list is not read.
        let seen = crate::safe_remove::Seen::with(Ok(Vec::new()));
        crate::safe_remove::remove_kind(&kind, dir, std::slice::from_ref(&parent), &seen)?.whole()?;
    }
    drop(lock);
    match std::fs::remove_file(lock_of(dir)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("its lock file could not be removed ({e})")),
    }
}

/// A run folder's name: `r` and six hex digits (short: it is part of every socket path in `TMPDIR`).
pub(crate) fn is_run_name(name: &str) -> bool {
    name.len() == 7 && name.starts_with('r') && name.bytes().skip(1).all(|b| b.is_ascii_hexdigit())
}

/// Removes what runs that were killed left under `parent`: each run folder whose lock nobody holds.
fn sweep_runs(parent: &Path) {
    let Ok(rd) = std::fs::read_dir(parent) else { return };
    for lock_file in rd.flatten().map(|e| e.path()) {
        let dir = lock_file.with_extension("");
        let is_run =
            lock_file.extension().is_some_and(|x| x == "lock") && dir.file_name().and_then(|n| n.to_str()).is_some_and(is_run_name);
        if !is_run {
            continue;
        }
        // per-item: one claim per run folder of this worktree (the live ones and the killed ones, a handful)
        if let Ok(Claim::Acquired(lock)) = InstanceLock::claim(&lock_file)
            && let Err(why) = remove_run(&dir, Some(lock))
        {
            eprintln!(
                "::warning::the temp folder {} of a run that ended was not removed: {why}.",
                dir.display()
            );
        }
    }
}

/// The temp folder of one test run started by `./dev throttle` or the push gates in `worktree`, to hand it as `TMPDIR`: its own, below
/// the worktree's folder ([`test_tmp_capped`] says when there is none), removed when the value is dropped (roadmap 1116). It first
/// removes what killed runs of the worktree left.
pub fn run_tmp(worktree: &Path, env: &dyn Fn(&str) -> Option<String>) -> Result<Option<RunTmp>, String> {
    run_tmp_capped(worktree, env, TEST_TMP_MAX_LEN)
}

/// [`run_tmp`] with the folder's length cap given (a test's own folders are longer than a real dev-targets folder).
fn run_tmp_capped(worktree: &Path, env: &dyn Fn(&str) -> Option<String>, max_len: usize) -> Result<Option<RunTmp>, String> {
    let Some(parent) = test_tmp_capped(worktree, env, max_len)? else {
        return Ok(None);
    };
    sweep_runs(&parent);
    static MADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos())
        ^ std::process::id().rotate_left(12);
    for _ in 0..16 {
        let n = seed.wrapping_add(MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed).wrapping_mul(0x9e37_79b9));
        let dir = parent.join(format!("r{:06x}", n & 0x00ff_ffff));
        within_cap(&dir, max_len)?;
        // The lock is taken before the folder exists, so no sweep ever sees a live run's folder without its held lock.
        let lock = match InstanceLock::claim(&lock_of(&dir)).map_err(|e| e.to_string())? {
            Claim::Acquired(l) => Some(l),
            Claim::Held => continue,
            Claim::Unsupported => None,
        };
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(Some(RunTmp { dir, lock })),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("cannot make {}: {e}", dir.display())),
        }
    }
    Err(format!("no free run folder name under {}", parent.display()))
}

/// One folder a drop removed (or would remove).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evicted {
    /// The folder.
    pub path: PathBuf,
    /// Its size in bytes (the walk stopped at [`MEASURE_LIMIT`] gives the part counted).
    pub bytes: u64,
    /// What was done with it, or would be.
    pub did: Did,
}

/// What an eviction found: what it removed and what it kept, with the reason.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Eviction {
    /// The folders removed (or, for a plan, to be removed).
    pub removed: Vec<Evicted>,
    /// Folders that name the worktree and did not go, with `safe_remove`'s reason.
    pub kept: Vec<(PathBuf, Reason)>,
}

impl Eviction {
    /// Their numbers.
    pub fn tally(&self) -> Tally {
        let mut tally = Tally::default();
        for e in &self.removed {
            tally.add(&e.did, e.bytes);
        }
        tally
    }
}

/// The folders that serve `worktree`: the recorded ones (directly under `dev_targets` and inside the containers of
/// [`crate::disk::config::DEFAULT_CONTAINERS`]) whose owner record says so (kind build or scratch, `link` the worktree), and the
/// ones named by [`worktree_key`] (`<container>/<key>` or `<key>`): that name carries a hash of the worktree's path, so it is the
/// worktree's whatever its record says. A folder with no record, with another worktree's link or of another kind is never named
/// here by its record; see [`lookalikes`] for what stays.
pub fn folders_of(dev_targets: &Path, worktree: &Path) -> Vec<PathBuf> {
    folders_and_unread(dev_targets, worktree).0
}

/// [`folders_of`], and what could not be looked at: it may hold one of them.
fn folders_and_unread(dev_targets: &Path, worktree: &Path) -> (Vec<PathBuf>, Vec<(PathBuf, Reason)>) {
    let wanted = key(worktree);
    let containers: Vec<String> = crate::disk::config::DEFAULT_CONTAINERS.iter().map(|s| (*s).to_string()).collect();
    let listing = crate::disk::scan::discover_in(&[dev_targets.to_path_buf()], &containers);
    let mut out: Vec<PathBuf> = listing
        .found
        .into_iter()
        .filter_map(|f| f.record.map(|r| (f.path, r)))
        // Agent scratch is among them: the removal's scratch rule keeps it until its 14 days are over.
        .filter(|(_, r)| matches!(r.kind, Kind::Build | Kind::Scratch) && !r.link.is_empty())
        .filter(|(_, r)| r.link == wanted || key(Path::new(&r.link)) == wanted)
        .map(|(p, _)| p)
        .collect();
    for p in keyed(dev_targets, worktree) {
        if p.is_dir() && !out.contains(&p) {
            out.push(p);
        }
    }
    (out, listing.unread)
}

/// Where a folder named by the key of `worktree` lies: directly under `dev_targets`, or in a container of it (agent scratch aside).
pub fn keyed(dev_targets: &Path, worktree: &Path) -> Vec<PathBuf> {
    let name = worktree_key(worktree);
    let containers = crate::disk::config::DEFAULT_CONTAINERS.iter().filter(|c| **c != SCRATCH_CONTAINER);
    std::iter::once(dev_targets.join(&name))
        .chain(containers.map(|c| dev_targets.join(c).join(&name)))
        .collect()
}

/// What the removal is asked for the folder `p` of `worktree`: one found by its name only has no record of its own (the one on its
/// workspace folder does not count), and the name's hash proves whose it is. A record that cannot be read is the removal's to refuse.
fn kind_of<'a>(p: &Path, worktree: &'a Path) -> crate::safe_remove::Kind<'a> {
    match record::read(p) {
        Ok(None) => crate::safe_remove::Kind::Orphan { worktree: Some(worktree) },
        _ => crate::safe_remove::Kind::Recorded,
    }
}

/// The most lookalikes one report names.
const MAX_LOOKALIKES: usize = 20;

/// Folders directly under `dev_targets` (and its `build` folder) named like `worktree` (`<name>` or `<name>-...`) that no owner
/// record links to it and that [`folders_of`] did not name: they may be its build folders (an agent's own `--config build.target-dir`),
/// but nothing proves it, so a drop leaves them and says so (ER-27). At most [`MAX_LOOKALIKES`].
pub fn lookalikes(dev_targets: &Path, worktree: &Path) -> Vec<(PathBuf, Reason)> {
    let Some(name) = worktree
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
    else {
        return Vec::new();
    };
    let named = folders_of(dev_targets, worktree);
    let wanted = key(worktree);
    let mut out = Vec::new();
    for base in [dev_targets.to_path_buf(), dev_targets.join("build")] {
        let Ok(rd) = std::fs::read_dir(&base) else { continue };
        let mut names: Vec<_> = rd.filter_map(Result::ok).collect();
        names.sort_by_key(std::fs::DirEntry::file_name);
        for e in names {
            let (p, n) = (e.path(), e.file_name().to_string_lossy().to_string());
            if !p.is_dir() || named.contains(&p) || !(n == name || n.starts_with(&format!("{name}-"))) {
                continue;
            }
            // A record that links another worktree makes it that one's; none or an empty link proves nothing.
            let other = matches!(record::read(&p), Ok(Some(r)) if !r.link.is_empty() && r.link != wanted);
            if other || out.len() >= MAX_LOOKALIKES {
                continue;
            }
            out.push((
                p,
                format!(
                    "named like {name} but no owner record links it to this worktree, so it is not proven its; check it and remove it by hand"
                ),
            ));
        }
    }
    out
}

/// What a drop of `worktree` would reclaim, removing nothing: every folder is asked what the drop asks, with the worktree gone by then.
pub fn plan_for_worktree(dev_targets: &Path, worktree: &Path) -> Eviction {
    let roots = [dev_targets.to_path_buf()];
    let (folders, kept) = folders_and_unread(dev_targets, worktree);
    let mut out = Eviction {
        kept,
        ..Eviction::default()
    };
    let seen = crate::safe_remove::Seen {
        going: Some(worktree),
        ..crate::safe_remove::Seen::with(crate::worktree::procs::process_folders())
    };
    for p in folders {
        match crate::safe_remove::check_kind(&kind_of(&p, worktree), &p, &roots, &seen) {
            Ok(fate) => out.removed.push(Evicted {
                bytes: folder_size(&p, MEASURE_LIMIT).bytes,
                path: p,
                did: crate::disk::tally::would(fate),
            }),
            Err(why) => out.kept.push((p, why)),
        }
    }
    out.kept.extend(lookalikes(dev_targets, worktree));
    out
}

/// Removes the recorded folders of `worktree` through [`crate::safe_remove`] (the owner record proves the folder is ours; a folder a
/// process works in is kept). Call it after the worktree itself is gone.
pub fn evict_for_worktree(dev_targets: &Path, worktree: &Path) -> Eviction {
    evict_with(dev_targets, worktree, crate::worktree::procs::process_folders())
}

/// [`evict_for_worktree`] with the process list given (tests).
pub fn evict_with(dev_targets: &Path, worktree: &Path, processes: crate::safe_remove::ProcessFolders) -> Eviction {
    let roots = [dev_targets.to_path_buf()];
    let (folders, kept) = folders_and_unread(dev_targets, worktree);
    let mut out = Eviction {
        kept,
        ..Eviction::default()
    };
    for p in folders {
        let bytes = folder_size(&p, MEASURE_LIMIT).bytes;
        let seen = crate::safe_remove::Seen::with(processes.clone());
        match crate::safe_remove::remove_kind(&kind_of(&p, worktree), &p, &roots, &seen) {
            Ok(r) => out.removed.push(Evicted {
                path: p,
                bytes,
                did: r.did,
            }),
            // Nothing asks about it again there, so the line says what a person does.
            Err(why) if matches!(record::read(&p), Ok(None)) && !crate::disk::orphan::swept(&p, &roots) => {
                let why = format!("{why}; it has no owner record and no clean looks for it there: delete it by hand when nothing uses it");
                out.kept.push((p, why));
            }
            Err(why) => out.kept.push((p, why)),
        }
    }
    out.kept.extend(lookalikes(dev_targets, worktree));
    out
}

#[cfg(test)]
mod register_tests;
#[cfg(test)]
mod tests;

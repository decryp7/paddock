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

pub mod gen_check;
pub mod lanes;

use crate::disk::measure::folder_size;
use crate::disk::record::{self, Kind, Record};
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

/// Makes `dir` (and its parents) and gives it the owner record of a build folder that serves `worktree`; an existing record is only
/// touched (its last use moves), so the folder keeps its creation time and owner.
pub fn record_owner(dir: &Path, owner: &str, worktree: &Path) -> Result<(), String> {
    crate::gm::hit(228);
    record_as(dir, Kind::Build, owner, worktree)
}

fn record_as(dir: &Path, kind: Kind, owner: &str, worktree: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    if matches!(record::read(dir), Ok(Some(_))) {
        record::touch(dir);
        return Ok(());
    }
    crate::gm::hit(229);
    let mut r = Record::new(kind, owner);
    r.link = key(worktree);
    record::write(dir, &r)
}

/// Makes the agent scratch folder `dir` of `worktree` with its owner record ([`SCRATCH_OWNER`], kind scratch); an existing one is
/// only touched.
pub fn record_scratch(dir: &Path, worktree: &Path) -> Result<(), String> {
    crate::gm::hit(230);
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
    crate::gm::hit(231);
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
    crate::gm::hit(232);
    let resolved = |p: &Path| paddock_env::winpath::real(p).unwrap_or_else(|_| p.to_path_buf());
    crate::gm::hit(233);
    let container = targets.join(TEST_TMP_CONTAINER);
    crate::gm::hit(234);
    if crate::gm::c(
        235,
        crate::gm::c(236, container.is_dir()) && crate::gm::c(237, resolved(worktree).starts_with(resolved(&container))),
    ) {
        crate::gm::hit(238);
        return Ok(None);
    }
    let dir = test_tmp_folder(&targets, worktree);
    crate::gm::hit(239);
    if crate::gm::on(240) {
        within_cap(&dir, max_len)?;
    }
    crate::gm::hit(241);
    if crate::gm::on(242) {
        record_owner(&dir, TEST_TMP_OWNER, worktree)?;
    }
    crate::gm::hit(243);
    Ok(Some(dir))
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
    crate::gm::hit(244);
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
        crate::gm::hit(245);
        &self.dir
    }
}

impl Drop for RunTmp {
    fn drop(&mut self) {
        crate::gm::hit(246);
        if let Err(why) = remove_run(&self.dir, self.lock.take())
            && crate::gm::c(247, true)
        {
            crate::gm::hit(248);
            eprintln!(
                "::warning::the run's temp folder {} was not removed: {why}. Next: the next run of this worktree tries again.",
                self.dir.display()
            );
        }
    }
}

/// The lock file of the run folder `dir`.
fn lock_of(dir: &Path) -> PathBuf {
    crate::gm::hit(249);
    dir.with_extension("lock")
}

/// Removes a run's folder and then its lock file; `lock` is released in between (Windows cannot delete a held file).
fn remove_run(dir: &Path, lock: Option<InstanceLock>) -> Result<(), String> {
    crate::gm::hit(250);
    let parent = dir.parent().ok_or("it has no parent")?;
    // No home here: `parent` is the worktree's folder we derived, and a test's own HOME lies inside a run's folder below it.
    crate::gm::hit(251);
    let remove = |p: &Path| crate::safe_remove::remove_under(parent, p, None);
    crate::gm::hit(252);
    if crate::gm::c(253, remove(dir).is_err()) {
        // What a test left that denies the removal would keep the whole run folder.
        crate::gm::hit(254);
        if crate::gm::on(255) {
            crate::safe_remove::unlock(dir);
        }
        crate::gm::hit(256);
        if crate::gm::on(257) {
            remove(dir).map_err(|e| e.to_string())?;
        }
    }
    crate::gm::hit(258);
    drop(lock);
    crate::gm::hit(259);
    remove(&lock_of(dir)).map(|_| ()).map_err(|e| e.to_string())
}

/// A run folder's name: `r` and six hex digits (short: it is part of every socket path in `TMPDIR`).
fn is_run_name(name: &str) -> bool {
    crate::gm::hit(260);
    name.len() == 7 && name.starts_with('r') && name.bytes().skip(1).all(|b| crate::gm::c(261, b.is_ascii_hexdigit()))
}

/// Removes what runs that were killed left under `parent`: each run folder whose lock nobody holds.
fn sweep_runs(parent: &Path) {
    crate::gm::hit(262);
    let Ok(rd) = std::fs::read_dir(parent) else {
        crate::gm::hit(263);
        return;
    };
    crate::gm::hit(264);
    for lock_file in rd.flatten().map(|e| e.path()) {
        crate::gm::hit(265);
        let dir = lock_file.with_extension("");
        crate::gm::hit(266);
        let is_run = crate::gm::c(267, lock_file.extension().is_some_and(|x| crate::gm::c(269, x == "lock")))
            && crate::gm::c(268, dir.file_name().and_then(|n| n.to_str()).is_some_and(is_run_name));
        crate::gm::hit(270);
        if crate::gm::c(271, !is_run) {
            crate::gm::hit(272);
            continue;
        }
        // per-item: one claim per run folder of this worktree (the live ones and the killed ones, a handful)
        crate::gm::hit(273);
        if let Ok(Claim::Acquired(lock)) = InstanceLock::claim(&lock_file)
            && let Err(why) = remove_run(&dir, Some(lock))
            && crate::gm::c(274, true)
        {
            crate::gm::hit(275);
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
    crate::gm::hit(276);
    run_tmp_capped(worktree, env, TEST_TMP_MAX_LEN)
}

/// [`run_tmp`] with the folder's length cap given (a test's own folders are longer than a real dev-targets folder).
fn run_tmp_capped(worktree: &Path, env: &dyn Fn(&str) -> Option<String>, max_len: usize) -> Result<Option<RunTmp>, String> {
    crate::gm::hit(277);
    let Some(parent) = test_tmp_capped(worktree, env, max_len)? else {
        crate::gm::hit(278);
        return Ok(None);
    };
    crate::gm::hit(279);
    if crate::gm::on(280) {
        sweep_runs(&parent);
    }
    static MADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    crate::gm::hit(281);
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos())
        ^ std::process::id().rotate_left(12);
    crate::gm::hit(282);
    for _ in 0..16 {
        crate::gm::hit(283);
        let n = seed.wrapping_add(MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed).wrapping_mul(0x9e37_79b9));
        crate::gm::hit(284);
        let dir = parent.join(format!("r{:06x}", n & 0x00ff_ffff));
        crate::gm::hit(285);
        if crate::gm::on(286) {
            within_cap(&dir, max_len)?;
        }
        // The lock is taken before the folder exists, so no sweep ever sees a live run's folder without its held lock.
        crate::gm::hit(287);
        let lock = match InstanceLock::claim(&lock_of(&dir)).map_err(|e| e.to_string())? {
            Claim::Acquired(l) => {
                crate::gm::hit(288);
                Some(l)
            }
            Claim::Held => {
                crate::gm::hit(289);
                continue;
            }
            Claim::Unsupported => {
                crate::gm::hit(290);
                None
            }
        };
        crate::gm::hit(291);
        match std::fs::create_dir(&dir) {
            Ok(()) => {
                crate::gm::hit(292);
                return Ok(Some(RunTmp { dir, lock }));
            }
            Err(e) if crate::gm::c(293, e.kind() == std::io::ErrorKind::AlreadyExists) => {
                crate::gm::hit(294);
                continue;
            }
            Err(e) => {
                crate::gm::hit(295);
                return Err(format!("cannot make {}: {e}", dir.display()));
            }
        }
    }
    crate::gm::hit(296);
    Err(format!("no free run folder name under {}", parent.display()))
}

/// One folder a drop removed (or would remove).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evicted {
    /// The folder.
    pub path: PathBuf,
    /// Its size in bytes (the walk stopped at [`MEASURE_LIMIT`] gives the part counted).
    pub bytes: u64,
}

/// What an eviction found: what it removed and what it kept, with the reason.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Eviction {
    /// The folders removed (or, for a plan, to be removed).
    pub removed: Vec<Evicted>,
    /// Folders that name the worktree and were kept, with the reason (`safe_remove`'s refusal).
    pub kept: Vec<(PathBuf, String)>,
}

impl Eviction {
    /// The bytes of the removed folders.
    pub fn bytes(&self) -> u64 {
        self.removed.iter().map(|e| e.bytes).sum()
    }
}

/// The folders that serve `worktree`: the recorded ones (directly under `dev_targets` and inside the containers of
/// [`crate::disk::config::DEFAULT_CONTAINERS`]) whose owner record says so (kind build or scratch, `link` the worktree), and the
/// ones named by [`worktree_key`] (`<container>/<key>` or `<key>`): that name carries a hash of the worktree's path, so it is the
/// worktree's whatever its record says. A folder with no record, with another worktree's link or of another kind is never named
/// here by its record; see [`lookalikes`] for what stays.
pub fn folders_of(dev_targets: &Path, worktree: &Path) -> Vec<PathBuf> {
    let wanted = key(worktree);
    let containers: Vec<String> = crate::disk::config::DEFAULT_CONTAINERS.iter().map(|s| (*s).to_string()).collect();
    let mut out: Vec<PathBuf> = crate::disk::scan::discover_in(&[dev_targets.to_path_buf()], &containers)
        .into_iter()
        .filter_map(|f| f.record.map(|r| (f.path, r)))
        .filter(|(_, r)| matches!(r.kind, Kind::Build | Kind::Scratch) && !r.link.is_empty())
        .filter(|(_, r)| r.link == wanted || key(Path::new(&r.link)) == wanted)
        .map(|(p, _)| p)
        .collect();
    let name = worktree_key(worktree);
    for base in std::iter::once(dev_targets.to_path_buf()).chain(containers.iter().map(|c| dev_targets.join(c))) {
        let p = base.join(&name);
        if p.is_dir() && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// The most lookalikes one report names.
const MAX_LOOKALIKES: usize = 20;

/// Folders directly under `dev_targets` (and its `build` folder) named like `worktree` (`<name>` or `<name>-...`) that no owner
/// record links to it and that [`folders_of`] did not name: they may be its build folders (an agent's own `--config build.target-dir`),
/// but nothing proves it, so a drop leaves them and says so (ER-27). At most [`MAX_LOOKALIKES`].
pub fn lookalikes(dev_targets: &Path, worktree: &Path) -> Vec<(PathBuf, String)> {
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
                format!("named like {name} but no owner record links it to this worktree, so it is not proven its; check it and remove it by hand"),
            ));
        }
    }
    out
}

/// What a drop of `worktree` would reclaim, removing nothing.
pub fn plan_for_worktree(dev_targets: &Path, worktree: &Path) -> Eviction {
    Eviction {
        removed: folders_of(dev_targets, worktree)
            .into_iter()
            .map(|p| Evicted {
                bytes: folder_size(&p, MEASURE_LIMIT).bytes,
                path: p,
            })
            .collect(),
        kept: lookalikes(dev_targets, worktree),
    }
}

/// Removes the recorded folders of `worktree` through [`crate::safe_remove`] (the owner record proves the folder is ours; a folder a
/// process works in is kept). Call it after the worktree itself is gone.
pub fn evict_for_worktree(dev_targets: &Path, worktree: &Path) -> Eviction {
    evict_with(dev_targets, worktree, crate::worktree::procs::process_folders())
}

/// [`evict_for_worktree`] with the process list given (tests).
pub fn evict_with(dev_targets: &Path, worktree: &Path, processes: crate::safe_remove::ProcessFolders) -> Eviction {
    let mut out = Eviction::default();
    let roots = [dev_targets.to_path_buf()];
    for p in folders_of(dev_targets, worktree) {
        // A folder found by its name only has no record of its own (the one on its workspace folder does not count): the name's
        // hash proves it is this worktree's, so it takes the record the removal needs.
        if !matches!(record::read(&p), Ok(Some(_))) {
            let _ = record_owner(&p, "dev:keyed", worktree);
        }
        let bytes = folder_size(&p, MEASURE_LIMIT).bytes;
        match crate::safe_remove::remove_with(&p, &roots, processes.clone()) {
            Ok(r) => out.removed.push(Evicted { path: r.path, bytes }),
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

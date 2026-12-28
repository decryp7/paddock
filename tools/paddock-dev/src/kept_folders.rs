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
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod lanes;

use crate::disk::measure::folder_size;
use crate::disk::record::{self, Kind, Record};
use crate::worktree::git::key;
use paddock_ci_config::settings::PADDOCK_JOB_TEMP;
use paddock_env::{There, there};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The container under the dev-targets folder that holds each worktree's build folders of the generators.
pub const GEN_CHECK_CONTAINER: &str = "gen-check";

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

/// The folder of the Windows lint inside a build folder: one of its own, so that it doesn't wait for the lock of the other builds. The push
/// check and `build-dir` read the name here.
pub const WINDOWS_LINT: &str = "xwin";

/// The folder of the look for dropped errors inside a build folder: one of its own, because it runs Clippy with other lints than the push check.
pub const DROPPED_ERRORS: &str = "dropped-errors";

/// Makes `dir` (and its parents) and gives it the owner record of a build folder that serves `worktree`; an existing record is only
/// touched (its last use moves), so the folder keeps its creation time and owner. One that cannot be read is left as it is, and `Err` says
/// so: whose folder it is is not known.
pub fn record_owner(dir: &Path, owner: &str, worktree: &Path) -> Result<(), String> {
    let writable = |e| format!("{e}; check that this user may write there");
    std::fs::create_dir_all(dir).map_err(|e| writable(format!("cannot make {}: {e}", dir.display())))?;
    if record::read(dir).map_err(|e| not_known_whose(dir, &e, Next::Again))?.is_some() {
        record::touch(dir).map_err(writable)?;
        return Ok(());
    }
    let mut r = Record::new(Kind::Build, owner);
    r.link = key(worktree);
    record::write(dir, &r).map_err(writable)
}

/// What a person can do about a folder whose owner record cannot be read. It depends on what still runs again for the folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Next {
    /// The command that stopped can be run again; without a record it writes a new one.
    Again,
    /// The worktree is still there, and its drop is to come.
    BeforeTheDrop,
    /// The worktree is gone: no command comes back to this folder.
    ByHand,
}

/// Why nobody takes or removes `dir`, whose owner record cannot be read, and what to do.
pub(crate) fn not_known_whose(dir: &Path, why: &str, next: Next) -> String {
    let (dir, record) = (dir.display(), record::path_of(dir).display().to_string());
    let next = match next {
        Next::Again => format!("repair {record}, or delete it when you know that the folder is yours, and run this again"),
        Next::BeforeTheDrop => format!("repair {record} before the drop, or delete the folder by hand after it"),
        Next::ByHand => format!("delete the folder by hand when no program uses it: {dir}"),
    };
    format!("its owner record is unreadable ({why}), so whose folder {dir} is is not known; {next}")
}

/// The container under the dev-targets folder that holds each worktree's test temp folder ([`test_tmp`]). Short on purpose: a Unix
/// socket path is capped at 104 bytes on macOS (`sun_path`), and .NET's diagnostic socket, `debrief-ipc`'s tests and others put theirs
/// in `$TMPDIR` (`dotnet-diagnostic-<pid>-<time>-socket` is about 40 bytes). The first long folder
/// (`<dev-targets>/test-tmp/<worktree name>-<hash>`) failed `debrief-ipc`'s `a_failing_step_after_making_the_folder_removes_it_again`
/// and the .NET real-runtime test.
pub const TEST_TMP_CONTAINER: &str = "tt";

/// The owner recorded on a worktree's test temp folder. `safe_remove` reads it: inside such a folder a git repository the test kit
/// marked as a fixture (`paddock_env::test_fixture`) is the kit's scratch, not anyone's work.
pub const TEST_TMP_OWNER: &str = "dev:test-tmp";

/// The longest test temp folder, in bytes, that leaves room for the longest socket name in `$TMPDIR` (about 40 bytes) under the
/// 104-byte `sun_path` cap, a separator and the terminating NUL. A longer one is refused ([`test_tmp`] says so), never used.
pub const TEST_TMP_MAX_LEN: usize = 60;

/// The test temp folder of `worktree`: `<dev-targets>/tt/<8 hex digits of the worktree key>` (pure; [`test_tmp`] makes it). Only the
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

/// The folder a test run started by `./dev run` or the push gates gets as `TMPDIR`, for `worktree`: `Ok(None)` in CI and for a worktree
/// that is itself inside such a folder (both keep their own), else the worktree's folder under the dev-targets folder, made with its owner record so `./dev worktree drop` removes it
/// with the worktree (docs/kept-folders.toml entry `test-tmp`; research note fseventsd-growth-2026-11-30, WP-1: fixtures in the
/// per-user temp folder were about a fifth of fseventsd's events, on the volume Time Machine backs up).
pub fn test_tmp(worktree: &Path, env: &dyn Fn(&str) -> Option<String>) -> Result<Option<PathBuf>, String> {
    test_tmp_capped(worktree, env, TEST_TMP_MAX_LEN)
}

/// [`test_tmp`] with the folder's length cap given (a test's own folders are longer than a real dev-targets folder).
fn test_tmp_capped(worktree: &Path, env: &dyn Fn(&str) -> Option<String>, max_len: usize) -> Result<Option<PathBuf>, String> {
    if in_ci(env) {
        return Ok(None);
    }
    let targets = crate::places::dev_targets(worktree, env).map_err(|e| {
        format!(
            "no dev-targets folder for the test temp folder: {e}; set {} or `git config paddock.worktreeRoot`",
            crate::places::DEV_TARGETS_ENV
        )
    })?;
    // A worktree that a test made below such a folder is that test's: it keeps the folder it was given. 1,275 of the 1,286 folders in `tt`
    // were made by such worktrees (23 December 2026).
    let real = |p: &Path| paddock_env::winpath::real(p).unwrap_or_else(|_| p.to_path_buf());
    if real(worktree).starts_with(real(&targets.join(TEST_TMP_CONTAINER))) {
        return Ok(None);
    }
    let dir = test_tmp_folder(&targets, worktree);
    if dir.as_os_str().len() > max_len {
        return Err(format!(
            "the test temp folder {} is {} bytes, over the {max_len} that keep a socket path under macOS's 104-byte limit; \
             point paddock.worktreeRoot or PADDOCK_DEV_TARGETS at a shorter folder",
            dir.display(),
            dir.as_os_str().len()
        ));
    }
    record_owner(&dir, TEST_TMP_OWNER, worktree)?;
    Ok(Some(dir))
}

/// One folder a drop removed (or would remove).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evicted {
    /// The folder.
    pub path: PathBuf,
    /// Its size in bytes (the walk stopped at [`MEASURE_LIMIT`] gives the part counted).
    pub bytes: u64,
}

/// The folders a search found, and what it could not look at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folders {
    /// The folders.
    pub folders: Vec<PathBuf>,
    /// What could not be looked at, and why: a folder may be there that `folders` lacks.
    pub unread: Vec<(PathBuf, String)>,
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
/// worktree's whatever its record says. So does the name of its test temp folder ([`test_tmp_folder`]): it is among them when its record
/// cannot be read. A folder with no record, with another worktree's link or of another kind is never named
/// here by its record; see [`lookalikes`] for what stays.
pub fn folders_of(dev_targets: &Path, worktree: &Path) -> Folders {
    let wanted = key(worktree);
    let containers: Vec<String> = crate::disk::config::DEFAULT_CONTAINERS.iter().map(|s| (*s).to_string()).collect();
    let found = crate::disk::scan::discover_in(&[dev_targets.to_path_buf()], &containers);
    let mut unread = found.unread;
    let tmp = test_tmp_folder(dev_targets, worktree);
    let damaged = found.folders.iter().any(|f| f.record_error.is_some() && f.path == tmp);
    let mut out: Vec<PathBuf> = found
        .folders
        .into_iter()
        .filter_map(|f| f.record.map(|r| (f.path, r)))
        .filter(|(_, r)| matches!(r.kind, Kind::Build | Kind::Scratch) && !r.link.is_empty())
        .filter(|(_, r)| r.link == wanted || key(Path::new(&r.link)) == wanted)
        .map(|(p, _)| p)
        .collect();
    out.extend(damaged.then_some(tmp));
    let name = worktree_key(worktree);
    for base in std::iter::once(dev_targets.to_path_buf()).chain(containers.iter().map(|c| dev_targets.join(c))) {
        let p = base.join(&name);
        if out.contains(&p) {
            continue;
        }
        match there(p.metadata()) {
            There::Yes(m) if m.is_dir() => out.push(p),
            There::Yes(_) | There::No => {}
            There::NotKnown(e) => unread.push((p, format!("it cannot be looked at ({e})"))),
        }
    }
    Folders { folders: out, unread }
}

/// The most lookalikes one report names.
const MAX_LOOKALIKES: usize = 20;

/// Folders directly under `dev_targets` (and its `build` folder) named like `worktree` (`<name>` or `<name>-...`) that no owner
/// record links to it and that [`folders_of`] did not name: they may be its build folders (an agent's own `--config build.target-dir`),
/// but nothing proves it, so a drop leaves them and says so (ER-27). It names at most [`MAX_LOOKALIKES`] and counts the rest.
pub fn lookalikes(dev_targets: &Path, worktree: &Path) -> Vec<(PathBuf, String)> {
    let Some(name) = worktree
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
    else {
        return Vec::new();
    };
    let named = folders_of(dev_targets, worktree).folders;
    let wanted = key(worktree);
    let (mut out, mut more) = (Vec::new(), 0);
    for base in [dev_targets.to_path_buf(), dev_targets.join("build")] {
        let mut names = match there(crate::look::listing(&base)) {
            There::Yes(names) => names,
            There::No => continue,
            There::NotKnown(e) => {
                // Of `dev_targets` itself `folders_of` has said it.
                if base != dev_targets {
                    out.push((base, format!("it cannot be listed ({e})")));
                }
                continue;
            }
        };
        names.sort_by_key(std::fs::DirEntry::file_name);
        for e in names {
            let (p, n) = (e.path(), e.file_name().to_string_lossy().to_string());
            if named.contains(&p) || !(n == name || n.starts_with(&format!("{name}-"))) {
                continue;
            }
            match there(p.metadata()) {
                There::Yes(m) if m.is_dir() => {}
                There::Yes(_) | There::No => continue,
                There::NotKnown(e) => {
                    out.push((
                        p,
                        format!("named like {name}, and it cannot be looked at ({e}); check it and remove it by hand"),
                    ));
                    continue;
                }
            }
            let why = match record::read(&p) {
                // A record that links another worktree makes it that one's; none or an empty link proves nothing.
                Ok(Some(r)) if !r.link.is_empty() && r.link != wanted => continue,
                Ok(_) => "no owner record links it to this worktree, so it is not proven its".to_string(),
                Err(e) => format!("its owner record is unreadable ({e}), so whose it is is not known"),
            };
            if out.len() >= MAX_LOOKALIKES {
                more += 1;
                continue;
            }
            out.push((p, format!("named like {name}, but {why}; check it and remove it by hand")));
        }
    }
    if more > 0 {
        let at = dev_targets.to_path_buf();
        out.push((
            at,
            format!("{more} more folders here or in `build` are named like {name}; look at them by hand"),
        ));
    }
    out
}

/// What a drop of `worktree` would reclaim, removing nothing.
pub fn plan_for_worktree(dev_targets: &Path, worktree: &Path) -> Eviction {
    let found = folders_of(dev_targets, worktree);
    let mut kept = found.unread;
    let mut removed = Vec::new();
    for p in found.folders {
        match record::read(&p) {
            Ok(_) => removed.push(Evicted {
                bytes: folder_size(&p, MEASURE_LIMIT).bytes,
                path: p,
            }),
            Err(e) => kept.push((p.clone(), not_known_whose(&p, &e, Next::BeforeTheDrop))),
        }
    }
    kept.extend(lookalikes(dev_targets, worktree));
    Eviction { removed, kept }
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
    let found = folders_of(dev_targets, worktree);
    out.kept = found.unread;
    for p in found.folders {
        // A folder found by its name only has no record of its own (the one on its workspace folder does not count): the name's
        // hash proves it is this worktree's, so it takes the record the removal needs. One with a record nobody can read stays.
        let recorded = match record::read(&p) {
            Ok(Some(_)) => Ok(()),
            Ok(None) => record_owner(&p, "dev:keyed", worktree).map_err(|why| format!("{why}, then delete the folder by hand")),
            Err(why) => Err(not_known_whose(&p, &why, Next::ByHand)),
        };
        if let Err(why) = recorded {
            out.kept.push((p, why));
            continue;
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

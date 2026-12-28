//! The prune steps: `dev ci prune-folder`, `prune-build-folder` and `prune-agent-builds`.
//!
//! - **`prune-folder <folder> <max-gb>`**: a persistent CI build folder (host runners) stays within a cap so nothing piles up on the
//!   owner's machines. Over the cap the incremental-compilation caches go first (the bulk, and cheap to rebuild); still over, the
//!   folder is deleted. A missing folder, or a link, is fine and untouched (links are never followed). The size is the larger of
//!   the allocated size and the length of the files: a file system that allocates late (ZFS, btrfs, a compressed volume) reports
//!   next to nothing allocated for data written a moment ago, which once kept a full folder under the cap.
//!   `PADDOCK_PRUNE_UNIT=kb` makes the cap kilobytes instead of gigabytes (tests).
//! - **`prune-build-folder (--max-gb <n> | --no-cap) [--drop-bundles]`**: the CI form. Only the job's own kept build folder
//!   (`$PADDOCK_BUILD_FOLDER`), and only when `ci isolation owns <folder> target` says it is a `target-<name>-<slot>` folder of this
//!   job's slot directly in the CI home: a link, `$HOME`, `/`, a project folder, a path outside the CI home and another slot's folder
//!   (a concurrent job's) are refused with a notice. `--drop-bundles` first removes `<folder>/dist/bundle` (installers already
//!   uploaded). Always exits 0.
//! - **`prune-agent-builds --app <id> [--remove] [--keep <suffix>]...`**: lists the build folders agents left (`~/.<app>-target*` and
//!   `<repo>/target/*` except debug, release, rust-analyzer, doc, tmp and flycheck*) with their sizes; with `--remove` deletes those
//!   not kept (a `--keep 6c` keeps `~/.<app>-target-6c*` and `target/agent-6c*`). Ends with the free space of the repository's drive.
//!
//! Deletions go through [`safe_remove`](crate::safe_remove): only under the folder being capped, never through a link.

// conformance: file-layout-guess — the prune code never names `deps`; its tests use it only as filler data for a build folder to prune
use super::Step;
use crate::safe_remove::{self, RemoveError};
use clap::Args as ClapArgs;
use paddock_ci_config::settings::{PADDOCK_BUILD_FOLDER, PADDOCK_CI_SLOT, PADDOCK_PRUNE_UNIT};
use paddock_cli::note;
use paddock_env::{There, there};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

/// `dev ci prune-folder`.
#[derive(ClapArgs, Debug)]
pub struct FolderArgs {
    /// The folder to cap.
    pub folder: PathBuf,
    /// The cap in whole gigabytes (kilobytes with `PADDOCK_PRUNE_UNIT=kb`).
    pub max_gb: String,
}

/// `dev ci prune-build-folder`.
#[derive(ClapArgs, Debug)]
pub struct CiArgs {
    /// The cap in whole gigabytes.
    #[arg(long, default_value = "20")]
    pub max_gb: String,
    /// No size cap: the folder's size is `./dev health`'s to judge (its disk levels, decision 805). With `--drop-bundles` the bundles
    /// still go.
    #[arg(long)]
    pub no_cap: bool,
    /// First removes `<folder>/dist/bundle` (installers already uploaded as artifacts).
    #[arg(long)]
    pub drop_bundles: bool,
}

/// `dev ci prune-agent-builds`.
#[derive(ClapArgs, Debug)]
pub struct AgentArgs {
    /// The app id (lower-case letters, digits, dashes).
    #[arg(long)]
    pub app: String,
    /// The repository (default: the current folder).
    #[arg(long)]
    pub repo: Option<PathBuf>,
    /// Delete the folders not kept; without it only list them.
    #[arg(long)]
    pub remove: bool,
    /// Suffixes of build folders still in use (`6c` keeps `~/.<app>-target-6c*` and `target/agent-6c*`); repeat or comma-separate.
    #[arg(long, value_delimiter = ',')]
    pub keep: Vec<String>,
}

/// The size of a folder: the allocated bytes and the length of the regular files, both counted once per file (a hard link is one
/// file). Links are never followed. Folder and link lengths are not content and are not counted: GNU `du --apparent-size` counts
/// folders as 0 and BSD `du -A` counts them rounded up per entry, so this sums the file
/// lengths itself. Folders take no allocated bytes here either: ext4 gives each one 4 KiB, which made a folder of empty folders
/// 20 KiB (CI run 8138). What goes away meanwhile counts for nothing.
fn sizes(dir: &Path) -> Sizes {
    let mut seen: HashSet<(u64, u64)> = HashSet::new();
    let mut of = Sizes::default();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let below = std::fs::symlink_metadata(&d).and_then(|meta| {
            count(Entry::of(&meta), &mut seen, &mut of.allocated, &mut of.apparent);
            if meta.is_dir() { crate::look::listing(&d) } else { Ok(Vec::new()) }
        });
        match there(below) {
            There::Yes(below) => stack.extend(below.iter().map(std::fs::DirEntry::path)),
            There::No => {}
            There::NotKnown(why) => {
                of.unread.get_or_insert_with(|| format!("{} cannot be read: {why}", d.display()));
            }
        }
    }
    of
}

/// What [`sizes`] found.
#[derive(Debug, Default, PartialEq, Eq)]
struct Sizes {
    allocated: u64,
    apparent: u64,
    /// The first thing that could not be read and why: the folder holds at least the two numbers then.
    unread: Option<String>,
}

/// What [`sizes`] reads of one entry: a plain value, so a test can give a folder the 8 blocks ext4 gives it on any file system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    /// A regular file (not a folder, a link or anything else).
    is_file: bool,
    /// A folder.
    is_dir: bool,
    /// The allocated bytes: 512-byte blocks times 512 on Unix; the length on Windows, which reports no block count.
    allocated: u64,
    /// The length.
    len: u64,
    /// The number of names of the file (1 where the platform does not say).
    nlink: u64,
    /// The device and inode (`(0, 0)` where the platform does not say).
    id: (u64, u64),
}

impl Entry {
    fn of(meta: &std::fs::Metadata) -> Entry {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Entry {
                is_file: meta.is_file(),
                is_dir: meta.is_dir(),
                allocated: meta.blocks() * 512,
                len: meta.len(),
                nlink: meta.nlink(),
                id: (meta.dev(), meta.ino()),
            }
        }
        #[cfg(not(unix))]
        {
            Entry {
                is_file: meta.is_file(),
                is_dir: meta.is_dir(),
                allocated: meta.len(),
                len: meta.len(),
                nlink: 1,
                id: (0, 0),
            }
        }
    }
}

/// Adds one entry: only a regular file counts, once however many names it has. A folder's blocks and length are not content
/// (ext4 gives each folder 4 KiB, CI run 8138).
fn count(e: Entry, seen: &mut HashSet<(u64, u64)>, allocated: &mut u64, apparent: &mut u64) {
    if e.nlink > 1 && !e.is_dir && !seen.insert(e.id) {
        return;
    }
    if e.is_file {
        *allocated += e.allocated;
        *apparent += e.len;
    }
}

/// The folder's size in the cap's unit: the larger of the allocated size and the length of the files, in whole units (rounded
/// down, as the script's integer division was). `kb` counts kilobytes, else gigabytes of 1 048 576 KB. With it, why the folder may hold more.
fn size_in_units(dir: &Path, kb: bool) -> (u64, Option<String>) {
    let of = sizes(dir);
    let kib = |b: u64| b.div_ceil(1024);
    let used = kib(of.allocated).max(kib(of.apparent));
    (used / if kb { 1 } else { 1_048_576 }, of.unread)
}

fn cap_in_units(env: &HashMap<String, String>) -> bool {
    env.get(PADDOCK_PRUNE_UNIT.name).is_some_and(|u| u == "kb")
}

fn home_of(env: &HashMap<String, String>) -> Option<PathBuf> {
    env.get("HOME")
        .or_else(|| env.get("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// Every folder named `incremental` below `dir`, and what a stopped removal left of one (not looking inside one), never through a link, and a line for each thing that could not be
/// looked at: there may be one more in it.
pub(crate) fn incremental_folders(dir: &Path) -> (Vec<PathBuf>, Vec<String>) {
    let (mut found, mut unread) = (Vec::new(), Vec::new());
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let listed = crate::look::listing(&d).and_then(|all| {
            all.into_iter()
                .map(|e| Ok((e.file_type()?.is_dir(), e)))
                .collect::<std::io::Result<Vec<_>>>()
        });
        match listed {
            Ok(all) => {
                for (_, e) in all.into_iter().filter(|(is_dir, _)| *is_dir) {
                    let name = e.file_name();
                    if name == "incremental" || safe_remove::is_going(Path::new(&name)) {
                        found.push(e.path());
                    } else {
                        stack.push(e.path());
                    }
                }
            }
            Err(e) => unread.push(format!("{} cannot be read ({e})", d.display())),
        }
    }
    found.sort();
    (found, unread)
}

/// The cap itself: messages on `out`, `Err` only for a refusal of the guard. A folder of which a part can't be read stays when what was read is
/// under the cap.
pub fn cap_folder(env: &HashMap<String, String>, dir: &Path, max: u64, out: &mut dyn Write) -> Result<(), RemoveError> {
    let kb = cap_in_units(env);
    let home = home_of(env);
    let unknown = |why: &str| {
        format!(
            "::warning::prune: whether {} is over its cap of {max} is not known, so it stays: {why}. Next step: give this user the right to read it, or delete it by hand",
            dir.display()
        )
    };
    let parent = dir.parent().unwrap_or(Path::new(""));
    // What a removal that was stopped left of it counts for nobody's cap, and nobody may make the folder again.
    if let Err(e) = safe_remove::remove_rests(parent, dir, home.as_deref()) {
        note(
            out,
            &format!(
                "::warning::prune: whether an earlier removal left something beside {} is not known, or it stays: {e}",
                dir.display()
            ),
        );
    }
    match there(std::fs::symlink_metadata(dir)) {
        There::Yes(m) if m.is_dir() => {}
        There::Yes(_) | There::No => return Ok(()),
        There::NotKnown(why) => {
            note(out, &unknown(&why.to_string()));
            return Ok(());
        }
    }
    let (size, unread) = size_in_units(dir, kb);
    if size < max {
        if let Some(why) = unread {
            note(out, &unknown(&why));
        }
        return Ok(());
    }
    note(
        out,
        &format!("prune: {} is {size} (cap {max}); removing incremental caches", dir.display()),
    );
    let (caches, unread) = incremental_folders(dir);
    for why in unread {
        note(out, &format!("::warning::prune: {why}, so an incremental folder in it stays"));
    }
    for f in caches {
        if let Err(e) = safe_remove::remove_under(dir, &f, home.as_deref()) {
            note(out, &format!("::warning::prune: could not remove {}: {e}", f.display()));
        }
    }
    let (size, _) = size_in_units(dir, kb);
    if size >= max {
        note(out, &format!("prune: still {size}; removing {}", dir.display()));
        safe_remove::remove_under(parent, dir, home.as_deref())?;
    }
    Ok(())
}

/// `dev ci prune-folder`.
pub fn run_folder(env: &HashMap<String, String>, a: &FolderArgs, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let max = match a.max_gb.parse::<u64>() {
        Ok(n) if a.max_gb.bytes().all(|b| b.is_ascii_digit()) => n,
        _ => {
            note(err, &format!("prune: the cap must be a whole number, got '{}'", a.max_gb));
            return 2;
        }
    };
    match cap_folder(env, &a.folder, max, out) {
        Ok(()) => 0,
        Err(e) => {
            note(out, &format!("::warning::prune: {} was not removed: {e}", a.folder.display()));
            0
        }
    }
}

/// `dev ci prune-build-folder`: the CI form; always 0.
pub fn run_ci(env: &HashMap<String, String>, windows: bool, a: &CiArgs, out: &mut dyn Write) -> i32 {
    let mut step = Step {
        env,
        out,
        windows,
        name: "prune",
    };
    let Some(dir) = step.var(PADDOCK_BUILD_FOLDER.name).map(str::to_string) else {
        step.say("prune: no build folder was set in this job; nothing to prune");
        return 0;
    };
    let max = match a.max_gb.parse::<u64>() {
        _ if a.no_cap => None,
        Ok(n) if a.max_gb.bytes().all(|b| b.is_ascii_digit()) => Some(n),
        _ => {
            step.say(format!(
                "prune: the cap must be a whole number, got '{}'; nothing to prune",
                a.max_gb
            ));
            return 0;
        }
    };
    if let Err(why) = step.isolation(&["owns", &dir, "target"]) {
        let slot = step.var(PADDOCK_CI_SLOT.name).unwrap_or("<slot>").to_string();
        // It says no without a word.
        step.say(if why.is_empty() {
            format!("prune: {dir} is not a kept build folder of this job's slot (target-<name>-{slot} in the CI home); leaving it alone")
        } else {
            format!("prune: leaving {dir} alone: {why}")
        });
        return 0;
    }
    let real = match paddock_env::winpath::real(Path::new(&dir)) {
        Ok(p) => p,
        Err(e) => {
            step.say(format!("prune: cannot read {dir} ({e}); nothing to prune"));
            return 0;
        }
    };
    let home = home_of(env);
    if a.drop_bundles
        && let Err(e) = safe_remove::remove_under(&real, &real.join("dist").join("bundle"), home.as_deref())
    {
        step.say(format!("::warning::prune: could not remove the bundles: {e}"));
    }
    if let Some(max) = max
        && let Err(e) = cap_folder(env, &real, max, step.out)
    {
        step.say(format!("::warning::prune: {} was not removed: {e}", real.display()));
    }
    0
}

/// The match of a name against a prefix pattern, ignoring case (PowerShell's `-like 'prefix*'`).
fn like_prefix(name: &str, prefix: &str) -> bool {
    name.to_lowercase().starts_with(&prefix.to_lowercase())
}

/// The folders agents left, from the home folder and the repository's `target`, and a sentence for each place that can't be looked at: it stays,
/// and one more may lie in it.
fn agent_candidates(home: &Path, repo: &Path, app: &str) -> (Vec<(PathBuf, PathBuf)>, Vec<String>) {
    const PROTECTED: [&str; 5] = ["debug", "release", "rust-analyzer", "doc", "tmp"];
    let mut found = Vec::new();
    let mut unread = Vec::new();
    let mut dirs = |root: &Path| -> Vec<PathBuf> {
        let mut told = |path: &Path, why: std::io::Error| unread.push(format!("{} cannot be read ({why})", path.display()));
        let mut v: Vec<PathBuf> = match there(crate::look::listing(root)) {
            There::Yes(listed) => listed.iter().map(std::fs::DirEntry::path).collect(),
            There::No => Vec::new(),
            There::NotKnown(why) => {
                told(root, why);
                Vec::new()
            }
        };
        v.retain(|path| match there(path.metadata()) {
            There::Yes(m) => m.is_dir(),
            There::No => false,
            There::NotKnown(why) => {
                told(path, why);
                false
            }
        });
        v.sort();
        v
    };
    let prefix = format!(".{app}-target");
    for d in dirs(home) {
        if d.file_name().is_some_and(|n| like_prefix(&n.to_string_lossy(), &prefix)) {
            found.push((home.to_path_buf(), d));
        }
    }
    let target = repo.join("target");
    for d in dirs(&target) {
        let n = d.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if !PROTECTED.contains(&n.as_str()) && !like_prefix(&n, "flycheck") {
            found.push((target.clone(), d));
        }
    }
    (found, unread)
}

/// Whether `name` belongs to a build still in use.
pub fn is_kept(name: &str, app: &str, keep: &[String]) -> bool {
    keep.iter()
        .any(|k| like_prefix(name, &format!(".{app}-target-{k}")) || like_prefix(name, &format!("agent-{k}")))
}

/// `dev ci prune-agent-builds`.
pub fn run_agent(env: &HashMap<String, String>, a: &AgentArgs, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let valid = a.app.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && a.app.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !valid {
        note(
            err,
            &format!(
                "prune-agent-builds: --app must be lower-case letters, digits and dashes, starting with a letter, got '{}'",
                a.app
            ),
        );
        return 2;
    }
    let Some(home) = home_of(env) else {
        note(err, "prune-agent-builds: HOME is not set");
        return 2;
    };
    let repo = match a.repo.clone().map_or_else(std::env::current_dir, Ok) {
        Ok(repo) => repo,
        Err(why) => {
            note(
                err,
                &format!("prune-agent-builds: the current folder is not known ({why}). Name the repository with --repo."),
            );
            return 2;
        }
    };
    let mut code = 0;
    let (found, unread) = agent_candidates(&home, &repo, &a.app);
    for why in unread {
        note(err, &format!("::warning::prune-agent-builds: {why}"));
    }
    for (root, dir) in found {
        let of = sizes(&dir);
        if let Some(why) = of.unread {
            note(
                err,
                &format!("::warning::prune-agent-builds: {} holds more than shown: {why}", dir.display()),
            );
        }
        let gb = of.apparent as f64 / 1_073_741_824.0;
        let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let keep = is_kept(&name, &a.app, &a.keep);
        let action = if !a.remove {
            "found"
        } else if keep {
            "kept"
        } else {
            "removing"
        };
        note(out, &format!("{gb:>8.1} GB  {action:<9} {}", dir.display()));
        if a.remove && !keep {
            // The candidates are direct children of the home folder named `.<app>-target*` or of the repository's target folder,
            // so the home check is off for this one command (its root is the home folder).
            if let Err(e) = safe_remove::remove_under(&root, &dir, None) {
                note(
                    err,
                    &format!("::warning::prune-agent-builds: could not remove {}: {e}", dir.display()),
                );
                code = 1;
            }
        }
    }
    match free_gb(&repo) {
        Ok(g) => {
            note(out, &format!("Free on {}: {g:.1} GB", repo.display()));
        }
        Err(why) => {
            note(out, &format!("Free on {}: not known ({why})", repo.display()));
        }
    }
    code
}

/// The free space of the drive `p` is on, in GB (1 073 741 824 bytes).
fn free_gb(p: &Path) -> Result<f64, String> {
    // The one reader of the machine's disk (decision 805).
    crate::env_health::read::free_bytes(p, "df").map(|b| b as f64 / 1_073_741_824.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with ext4's 8 blocks and 4 KiB of length adds nothing; a file adds its blocks and length; a second name of a hard
    /// link adds nothing (CI run 8138: the folders' blocks made a folder of empty folders 20 KiB).
    #[test]
    fn a_folder_adds_nothing_a_file_its_own_blocks_and_a_hard_link_once() {
        let folder = Entry {
            is_file: false,
            is_dir: true,
            allocated: 8 * 512,
            len: 4096,
            nlink: 2,
            id: (1, 10),
        };
        let file = Entry {
            is_file: true,
            is_dir: false,
            allocated: 8 * 512,
            len: 3000,
            nlink: 2,
            id: (1, 11),
        };
        let (mut seen, mut allocated, mut apparent) = (HashSet::new(), 0, 0);
        for e in [folder, folder, file, file] {
            count(e, &mut seen, &mut allocated, &mut apparent);
        }
        assert_eq!((allocated, apparent), (4096, 3000));
    }

    fn big(root: &Path, path: &str, kb: usize) {
        let dir = root.join(path);
        std::fs::create_dir_all(&dir).unwrap();
        // Distinct bytes: a file system that compresses makes a run of equal bytes nearly free in the allocated size.
        let data: Vec<u8> = (0..kb * 1024).map(|i| (i.wrapping_mul(2_654_435_761usize) >> 7) as u8).collect();
        std::fs::write(dir.join("blob"), data).unwrap();
    }

    fn scratch() -> (tempfile::TempDir, PathBuf) {
        let d = crate::ci_host::canonical_tempdir();
        let root = d.path().join("ci").join("build");
        std::fs::create_dir_all(&root).unwrap();
        (d, root)
    }

    fn kb_env() -> HashMap<String, String> {
        [("PADDOCK_PRUNE_UNIT".to_string(), "kb".to_string())].into()
    }

    fn prune(dir: &Path, cap: &str) -> (i32, String, String) {
        let (mut o, mut e) = (Vec::new(), Vec::new());
        let code = run_folder(
            &kb_env(),
            &FolderArgs {
                folder: dir.to_path_buf(),
                max_gb: cap.into(),
            },
            &mut o,
            &mut e,
        );
        (code, String::from_utf8(o).unwrap(), String::from_utf8(e).unwrap())
    }

    #[test]
    fn under_the_cap_nothing_is_touched() {
        let (_d, dir) = scratch();
        big(&dir, "debug/incremental", 100);
        let (code, out, _) = prune(&dir, "100000");
        assert_eq!((code, out.as_str()), (0, ""));
        assert!(dir.join("debug/incremental/blob").try_exists().unwrap());
    }

    #[test]
    fn over_the_cap_the_incremental_caches_go_first_and_the_rest_stays() {
        let (_d, dir) = scratch();
        big(&dir, "debug/incremental", 400);
        big(&dir, "debug/deps", 50);
        let (code, out, _) = prune(&dir, "300");
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("removing incremental caches"), "{out}");
        assert!(!dir.join("debug/incremental").try_exists().unwrap());
        assert!(dir.join("debug/deps/blob").try_exists().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn the_length_of_the_files_counts_not_only_the_blocks_the_file_system_has_allocated_so_far() {
        let (_d, dir) = scratch();
        std::fs::create_dir_all(dir.join("debug/incremental")).unwrap();
        // A sparse file: 400 KB long, nothing allocated (a file system that allocates late reports the same).
        let f = std::fs::File::create(dir.join("debug/incremental/blob")).unwrap();
        f.set_len(400 * 1024).unwrap();
        big(&dir, "debug/deps", 1);
        let (code, out, _) = prune(&dir, "300");
        assert_eq!(code, 0);
        assert!(out.contains("removing incremental caches"), "{out}");
        assert!(!dir.join("debug/incremental").try_exists().unwrap());
    }

    #[test]
    fn still_over_after_that_the_folder_is_removed() {
        let (_d, dir) = scratch();
        big(&dir, "debug/incremental", 10);
        big(&dir, "debug/deps", 400);
        let (_, out, _) = prune(&dir, "300");
        assert!(out.contains("prune: still ") && out.contains("; removing "), "{out}");
        assert!(!dir.try_exists().unwrap());
    }

    /// What a removal that was stopped left goes, also when the folder itself is small.
    #[test]
    fn the_rest_of_a_removal_that_was_stopped_goes_with_the_next_look() {
        let (_d, dir) = scratch();
        big(&dir, "debug/deps", 1);
        let rest = safe_remove::going(&dir);
        big(&rest, "debug/deps", 1);
        big(&dir, "debug/incremental.going", 1);
        assert_eq!(incremental_folders(&dir).0, [dir.join("debug/incremental.going")]);
        assert_eq!(prune(&dir, "300").0, 0);
        assert!(!rest.try_exists().unwrap() && dir.join("debug/deps/blob").try_exists().unwrap());
        // The same when the folder itself is gone.
        std::fs::rename(&dir, &rest).unwrap();
        assert_eq!(prune(&dir, "300").0, 0);
        assert!(!rest.try_exists().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_folder_is_fine_a_link_is_never_followed_and_a_bad_cap_is_refused() {
        let (d, dir) = scratch();
        assert_eq!(prune(&d.path().join("nope"), "1").0, 0);
        big(&dir, "incremental", 500);
        let link = d.path().join("ci/link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        assert_eq!(prune(&link, "1").0, 0);
        assert!(
            dir.join("incremental/blob").try_exists().unwrap(),
            "the target of a link is left alone"
        );
        for bad in ["many", "-1", "+5", ""] {
            let (code, _, err) = prune(&dir, bad);
            assert_eq!(code, 2, "{bad}");
            assert!(err.contains("the cap must be a whole number"), "{err}");
        }
    }

    #[test]
    fn a_folder_directly_under_the_home_or_the_drive_root_is_refused_rather_than_removed() {
        let d = crate::ci_host::canonical_tempdir();
        let home = d.path().join("home");
        let dir = home.join("target-x");
        big(&dir, "debug/deps", 400);
        let mut env = kb_env();
        env.insert("HOME".into(), home.display().to_string());
        let (mut o, mut e) = (Vec::new(), Vec::new());
        let code = run_folder(
            &env,
            &FolderArgs {
                folder: dir.clone(),
                max_gb: "1".into(),
            },
            &mut o,
            &mut e,
        );
        assert_eq!(code, 0, "a prune never fails the job");
        assert!(String::from_utf8(o).unwrap().contains("::warning::prune:"), "the refusal is said");
        assert!(
            dir.join("debug/deps/blob").try_exists().unwrap(),
            "the folder whose parent is the home folder stays"
        );
    }

    // ---- the CI form ----

    struct Ci {
        /// Keeps the scratch folder alive; read only by the Unix tests.
        #[allow(dead_code)]
        d: tempfile::TempDir,
        home: PathBuf,
    }

    fn ci() -> Ci {
        let d = crate::ci_host::canonical_tempdir();
        let home = paddock_env::winpath::real(d.path()).unwrap().join("home");
        std::fs::create_dir_all(home.join(".paddock-ci")).unwrap();
        Ci { d, home }
    }

    fn ci_prune(c: &Ci, dir: &str, slot: &str, drop: bool) -> (i32, String) {
        ci_prune_with(c, dir, slot, drop, false)
    }

    fn ci_prune_with(c: &Ci, dir: &str, slot: &str, drop: bool, no_cap: bool) -> (i32, String) {
        let mut env = kb_env();
        env.insert("HOME".into(), c.home.display().to_string());
        env.insert("RUNNER_OS".into(), "macOS".into());
        if !slot.is_empty() {
            env.insert("PADDOCK_CI_SLOT".into(), slot.into());
        }
        if !dir.is_empty() {
            env.insert("PADDOCK_BUILD_FOLDER".into(), dir.into());
        }
        let mut out = Vec::new();
        let code = run_ci(
            &env,
            false,
            &CiArgs {
                max_gb: "1".into(),
                no_cap,
                drop_bundles: drop,
            },
            &mut out,
        );
        (code, String::from_utf8(out).unwrap())
    }

    #[test]
    fn a_target_folder_of_this_slot_in_the_ci_home_is_capped_and_its_bundles_go_with_drop_bundles() {
        let c = ci();
        let dir = c.home.join(".paddock-ci/target-app-app-s1");
        big(&dir, "debug/incremental", 3000);
        big(&dir, "dist/bundle", 10);
        let (code, out) = ci_prune(&c, &dir.display().to_string(), "s1", true);
        assert_eq!(code, 0, "{out}");
        assert!(!dir.join("debug/incremental").try_exists().unwrap(), "{out}");
        assert!(!dir.join("dist/bundle").try_exists().unwrap());
        // Another job's folder (another slot) is never pruned, even by name.
        let theirs = c.home.join(".paddock-ci/target-app-app-s2");
        big(&theirs, "debug/incremental", 3000);
        let (_, out) = ci_prune(&c, &theirs.display().to_string(), "s1", false);
        assert!(out.contains("leaving it alone"), "{out}");
        assert!(
            theirs.join("debug/incremental/blob").try_exists().unwrap(),
            "the other slot's build folder stays"
        );
        let (_, out) = ci_prune(&c, &dir.display().to_string(), "", false);
        assert!(
            out.starts_with("prune: leaving ") && out.contains("this job holds no slot"),
            "{out}"
        );
    }

    #[test]
    fn without_a_cap_a_folder_over_the_old_cap_keeps_its_incremental_data_and_only_the_bundles_go() {
        // Decision 805: the macOS kept paddock-dev folder grew past the fixed 20 GiB cap with incremental data, and the cap deleted it
        // on every run. `--no-cap` is the size left to `./dev health`.
        let c = ci();
        let dir = c.home.join(".paddock-ci/target-app-app-s1");
        big(&dir, "debug/incremental", 3000);
        big(&dir, "dist/bundle", 10);
        let (code, out) = ci_prune_with(&c, &dir.display().to_string(), "s1", true, true);
        assert_eq!(code, 0, "{out}");
        assert!(dir.join("debug/incremental/blob").try_exists().unwrap(), "{out}");
        assert!(
            !dir.join("dist/bundle").try_exists().unwrap(),
            "the uploaded installers still go: {out}"
        );
        let (code, out) = ci_prune_with(&c, &dir.display().to_string(), "s1", false, true);
        assert_eq!(code, 0, "{out}");
        assert!(dir.join("debug/incremental/blob").try_exists().unwrap(), "{out}");
    }

    #[cfg(unix)]
    #[test]
    fn anything_else_is_left_alone_with_a_notice() {
        let c = ci();
        let outside = paddock_env::winpath::real(c.d.path()).unwrap().join("outside");
        big(&outside, "target-x/debug/incremental", 3000);
        let real = c.home.join(".paddock-ci/target-real-s1");
        big(&real, "debug/incremental", 3000);
        std::os::unix::fs::symlink(&real, c.home.join(".paddock-ci/target-link")).unwrap();
        big(&c.home, ".paddock-ci/notes/debug/incremental", 3000);
        big(&c.home, "Documents/debug/incremental", 3000);
        let dotted = paddock_testkit::path::under(&c.home, ".paddock-ci/target-real-s1/../target-real-s1/../../Documents")
            .display()
            .to_string();
        let cases: Vec<(&str, String, PathBuf)> = vec![
            ("unset", String::new(), real.join("debug/incremental/blob")),
            (
                "home",
                c.home.display().to_string(),
                c.home.join("Documents/debug/incremental/blob"),
            ),
            ("root", "/".into(), c.home.join("Documents/debug/incremental/blob")),
            (
                "outside",
                outside.join("target-x").display().to_string(),
                outside.join("target-x/debug/incremental/blob"),
            ),
            (
                "symlink",
                c.home.join(".paddock-ci/target-link").display().to_string(),
                real.join("debug/incremental/blob"),
            ),
            (
                "not target-*",
                c.home.join(".paddock-ci/notes").display().to_string(),
                c.home.join(".paddock-ci/notes/debug/incremental/blob"),
            ),
            (
                "the CI home",
                c.home.join(".paddock-ci").display().to_string(),
                real.join("debug/incremental/blob"),
            ),
            ("a dotted path out of it", dotted, c.home.join("Documents/debug/incremental/blob")),
        ];
        for (name, dir, canary) in cases {
            let (code, out) = ci_prune(&c, &dir, "s1", false);
            assert_eq!(code, 0, "{name}: {out}");
            assert!(canary.try_exists().unwrap(), "{name} must not delete {}", canary.display());
            assert!(
                out.contains("nothing to prune") || out.contains("leaving it alone"),
                "{name}: {out}"
            );
        }
    }

    // ---- agent builds ----

    /// A file stands where the folder of the builds belongs.
    #[test]
    fn a_place_that_cannot_be_searched_for_agents_build_folders_is_named() {
        let d = crate::ci_host::canonical_tempdir();
        std::fs::write(d.path().join("target"), "").unwrap();
        let a = AgentArgs {
            app: "debrief".into(),
            repo: Some(d.path().to_path_buf()),
            keep: Vec::new(),
            remove: true,
        };
        let env = HashMap::from([("HOME".to_string(), d.path().display().to_string())]);
        let (mut o, mut e) = (Vec::new(), Vec::new());
        assert_eq!(run_agent(&env, &a, &mut o, &mut e), 0);
        let said = String::from_utf8(e).unwrap();
        assert!(
            said.starts_with("::warning::prune-agent-builds: ") && said.contains("target cannot be read"),
            "{said}"
        );
    }

    #[test]
    fn agents_build_folders_are_found_listed_and_removed_except_the_kept_and_protected_ones() {
        let d = crate::ci_host::canonical_tempdir();
        let home = d.path().join("u/home");
        let repo = d.path().join("repo");
        for p in [
            ".debrief-target-6c",
            ".debrief-target-6c2",
            ".debrief-target-sdk",
            ".other-target-1",
            "plain",
        ] {
            big(&home, p, 4);
        }
        for p in [
            "debug",
            "release",
            "rust-analyzer",
            "doc",
            "tmp",
            "flycheck0",
            "agent-6c1",
            "agent-7d",
        ] {
            big(&repo, &format!("target/{p}"), 4);
        }
        let env: HashMap<String, String> = [("HOME".to_string(), home.display().to_string())].into();
        let run = |remove: bool, keep: &[&str]| {
            let (mut o, mut e) = (Vec::new(), Vec::new());
            let a = AgentArgs {
                app: "debrief".into(),
                repo: Some(repo.clone()),
                remove,
                keep: keep.iter().map(|s| s.to_string()).collect(),
            };
            let code = run_agent(&env, &a, &mut o, &mut e);
            (code, String::from_utf8(o).unwrap(), String::from_utf8(e).unwrap())
        };
        let (code, out, _) = run(false, &[]);
        assert_eq!(code, 0);
        let listed: Vec<&str> = out.lines().filter(|l| l.contains(" GB  ")).collect();
        assert_eq!(listed.len(), 5, "{out}");
        assert!(listed.iter().all(|l| l.contains("found")), "{out}");
        assert!(out.lines().last().unwrap().starts_with("Free on "), "{out}");
        assert!(listed[0].starts_with("     0.0 GB  found     "), "{}", listed[0]);
        let (code, out, err) = run(true, &["6c", "sdk"]);
        assert_eq!(code, 0, "{err}");
        assert!(out.contains("kept") && out.contains("removing"), "{out}");
        assert!(
            home.join(".debrief-target-6c").try_exists().unwrap()
                && home.join(".debrief-target-6c2").try_exists().unwrap()
                && home.join(".debrief-target-sdk").try_exists().unwrap()
        );
        assert!(repo.join("target/agent-6c1").try_exists().unwrap(), "kept by suffix");
        assert!(!repo.join("target/agent-7d").try_exists().unwrap());
        for stays in [".other-target-1", "plain"] {
            assert!(home.join(stays).try_exists().unwrap(), "{stays}");
        }
        for protected in ["debug", "release", "rust-analyzer", "doc", "tmp", "flycheck0"] {
            assert!(repo.join("target").join(protected).try_exists().unwrap(), "{protected}");
        }
    }

    #[test]
    fn a_bad_app_id_is_refused() {
        let env: HashMap<String, String> = [("HOME".to_string(), "/x/y".to_string())].into();
        for bad in ["", "Debrief", "a b", "1x", "x_y"] {
            let (mut o, mut e) = (Vec::new(), Vec::new());
            let a = AgentArgs {
                app: bad.into(),
                repo: None,
                remove: false,
                keep: vec![],
            };
            assert_eq!(run_agent(&env, &a, &mut o, &mut e), 2, "{bad:?}");
        }
    }

    /// A part that can't be read may hold anything: the folder is neither under the cap nor over it.
    #[cfg(unix)]
    #[test]
    fn a_folder_of_which_a_part_cannot_be_read_stays_and_says_so() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let (d, dir) = scratch();
        big(&dir, "debug", 100);
        big(&dir, "secret", 1);
        let shut = paddock_testkit::shut_folder(&dir.join("secret"), 0o000);
        let (code, out, _) = prune(&dir, "10000");
        assert_eq!(code, 0);
        assert!(out.contains("is not known, so it stays") && out.contains("secret"), "{out}");
        assert!(dir.join("debug/blob").try_exists().unwrap());
        // Over the cap with what was read: the caches go, and the part that may hold one more is named.
        let (_, out, _) = prune(&dir, "50");
        assert!(
            out.contains("secret") && out.contains("so an incremental folder in it stays"),
            "{out}"
        );
        drop(shut);
        // The cap has renamed the folder, and nothing of it stays on the machine.
        d.close().unwrap();
    }

    /// The places where agents' build folders lie: one that can't be looked at is named, and so is a size that is only a part.
    #[cfg(unix)]
    #[test]
    fn agents_build_folders_that_cannot_be_read_whole_are_named() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let d = crate::ci_host::canonical_tempdir();
        let build = d.path().join(".debrief-target");
        std::fs::create_dir_all(build.join("secret")).unwrap();
        let a = AgentArgs {
            app: "debrief".into(),
            repo: Some(d.path().join("none")),
            keep: Vec::new(),
            remove: false,
        };
        let env = HashMap::from([("HOME".to_string(), d.path().display().to_string())]);
        let said = |shut: &Path, mode| {
            let shut = paddock_testkit::shut_folder(shut, mode);
            let (mut o, mut e) = (Vec::new(), Vec::new());
            assert_eq!(run_agent(&env, &a, &mut o, &mut e), 0);
            drop(shut);
            String::from_utf8(e).unwrap()
        };
        let part = said(&build.join("secret"), 0o000);
        assert!(part.contains(".debrief-target holds more than shown"), "{part}");
        // The names in the home folder can be read, and nothing about them.
        let none = said(d.path(), 0o600);
        assert!(none.contains(".debrief-target cannot be read"), "{none}");
    }

    /// Nothing can look at a path with a zero byte in it.
    #[test]
    fn a_folder_that_cannot_be_looked_at_is_not_one_that_is_missing() {
        assert!(prune(Path::new("a\0b"), "1").1.contains("is not known, so it stays"));
        let d = crate::ci_host::canonical_tempdir();
        assert_eq!(prune(&d.path().join("ci/not-there"), "1").1, "");
        let (found, unread) = agent_candidates(Path::new("a\0b"), Path::new("not-there"), "debrief");
        assert!(found.is_empty() && !unread.is_empty(), "{unread:?}");
        let (found, unread) = agent_candidates(Path::new("not-there"), Path::new("not-there"), "debrief");
        assert!(found.is_empty() && unread.is_empty(), "{unread:?}");
    }
}

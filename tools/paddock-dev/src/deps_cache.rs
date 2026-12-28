//! The shared, content-keyed cache for `npm ci` and the `ui/dist` build: `./dev deps install` and `./dev deps ui`.
//!
//! Every worktree and train used to reinstall `node_modules` and rebuild `ui/dist` from nothing. Here each result is built once
//! per key and every later worktree gets a fast copy-on-write clone of it (APFS `clonefile`, a reflink where the file system has
//! one, else a plain copy). A clone is a real folder of its own: never a symlink into the cache and never a shared mutable
//! folder, so Angular, Vitest and anything that resolves real paths see an ordinary install, and nothing one worktree does reaches
//! another.
//!
//! Keys (the content of the inputs, never a time):
//!  - `node_modules`: the hash of `package-lock.json`, the Node version and the platform (OS and architecture), because the
//!    installed native binaries (esbuild, rollup) depend on both ([`node_modules_key`]);
//!  - `ui/dist` and the generated css: the content hashes of `ui/scripts/source-hash.ts` (`sourceHash`, asked from Node, not
//!    re-implemented here: ER-22), the `node_modules` key and
//!    the hash of the other files a build reads ([`ui_key`]).
//!
//! The cache is `<dev-targets>/cache/npm/` (ER-51):
//!  - owner: this tool; `owner.json` there says so, with the cap and the eviction rule;
//!  - one kernel file lock per key (`<name>.lock`, `paddock_env::held_lock::HeldLock`) held for the whole use: exclusive while an entry is
//!    built, stored and cloned, shared while one is only cloned out, so a build is never cloned half made and an eviction never
//!    removes an entry being cloned. A second builder of the same key waits for the lock (bounded, ER-32), then hits;
//!  - an entry is `<name>/entry.json` plus `<name>/payload/<repo-relative folders>`, made in a staging folder and renamed into
//!    place, so there is never a half-written entry under its name. `entry.json` records the file count and the folders; a hit
//!    checks both, and an entry that fails the check is removed and rebuilt (never trusted, ER-33);
//!  - size: [`DEFAULT_CAP_GIB`] GiB (`PADDOCK_DEPS_CACHE_MAX_GIB` overrides it); when the entries pass it, the least recently used
//!    ones go first (their folder's modification time, set on every hit by [`crate::tool_cache::touch`]), never the entry just used
//!    and never one whose lock is held.
//!
//! Every deletion goes through [`crate::safe_remove::remove_under`].

use crate::ci_tool::{NETWORK_ENV, Output, ToolCall};
use crate::safe_remove::remove_under;
use clap::{Args, Subcommand};
use paddock_ci_config::settings::PADDOCK_DEPS_CACHE_MAX_GIB;
use paddock_cli::{CliError, Report};
use paddock_env::held_lock::{HeldLock, Mode};
use paddock_env::{There, there};
use paddock_proc::waiting_lock::{LockWait, NamedLock};
use paddock_run::programs::MissReason;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The size cap of the cache in GiB. Measured 2026-11-26 (docs/benchmarks.md, "Shared npm and ui/dist cache"): one `node_modules`
/// entry and one `ui/dist` entry are each well under 1 GiB, and a lockfile or ui change makes a new pair, so 10 GiB holds
/// about a week of changes before the least recently used go.
pub const DEFAULT_CAP_GIB: u64 = 10;
/// The variable that overrides [`DEFAULT_CAP_GIB`].
pub const CAP_ENV: &str = PADDOCK_DEPS_CACHE_MAX_GIB.name;

/// The cache folder below the dev-targets folder.
pub fn cache_root(dev_targets: &Path) -> PathBuf {
    dev_targets.join("cache").join("npm")
}

/// The entry name of the `node_modules` of this lockfile on this Node and platform. Pure: the inputs are passed in.
pub fn node_modules_key(lock: &[u8], node_version: &str, os: &str, arch: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"node-modules\0");
    h.update(lock);
    h.update(format!("\0node={node_version}\0os={os}\0arch={arch}\0"));
    format!("node-modules-{}", &hex(&h.finalize())[..32])
}

/// The entry name of the `ui/dist` and css build: the two source hashes of the build guard, the `node_modules` entry it was built
/// with and the hash of the other files the build reads. Pure. An entry of the older name holds the stamps too, so it is not used.
pub fn ui_key(dist_hash: &str, css_hash: &str, deps_name: &str, other_inputs: &str) -> String {
    let mut h = Sha256::new();
    h.update(format!(
        "ui-dist without stamps\0{dist_hash}\0{css_hash}\0{deps_name}\0{other_inputs}\0"
    ));
    format!("ui-dist-{}", &hex(&h.finalize())[..32])
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// What [`Cache::fetch`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fetched {
    /// The entry existed and was cloned into the tree: nothing was built.
    Hit,
    /// There was no usable entry: it was built in the tree and stored.
    Built,
    /// There is an entry that could not be looked at, so it stays: the result was built in the tree and not stored.
    BuiltOnly,
}

/// Files, relative to the tree root, that a complete result always has: how a stored entry is told from a damaged one. The folders
/// of a result are not named here: the build says which it made, and the entry records them.
pub type Markers<'a> = &'a [&'a str];

/// The cache folder and its size cap.
pub struct Cache {
    root: PathBuf,
    cap_bytes: u64,
    /// The longest a wait for a lock takes in a test.
    at_most: Option<Duration>,
}

impl Cache {
    /// The cache at `root` with a cap of `cap_gib` GiB (see [`cap_gib`]).
    pub fn new(root: PathBuf, cap_gib: u64) -> Cache {
        Cache {
            root,
            cap_bytes: cap_gib.saturating_mul(1 << 30),
            at_most: None,
        }
    }

    /// The same with a cap in bytes (tests).
    pub fn with_cap_bytes(root: PathBuf, cap_bytes: u64) -> Cache {
        Cache {
            root,
            cap_bytes,
            at_most: None,
        }
    }

    fn entry_dir(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn lock_path(&self, name: &str) -> PathBuf {
        self.root.join(format!("{name}.lock"))
    }

    /// Makes the folder and its `owner.json` (the owner, the cap and the eviction rule, ER-51) once.
    fn prepare(&self) -> Result<(), String> {
        std::fs::create_dir_all(&self.root)
            .map_err(|e| format!("cannot make {}: {e}. Next: make the folder writable", self.root.display()))?;
        let owner = self.root.join("owner.json");
        if matches!(there(owner.metadata()), There::No) {
            let text = json!({
                "owner": "./dev deps (tools/paddock-dev/src/deps_cache.rs)",
                "what": "content-keyed copies of node_modules and ui/dist; worktrees get copy-on-write clones",
                "cap_bytes": self.cap_bytes,
                "eviction": "least recently used entry first (folder modification time); never the entry just used or one whose lock is held",
            });
            // A concurrent first run writes the same text; a failure here is only a missing note.
            let _ = std::fs::write(&owner, format!("{text:#}\n"));
        }
        Ok(())
    }

    /// Takes the lock of `name`, alone or together with others that only read the entry.
    fn lock(&self, name: &str, exclusive: bool) -> Result<NamedLock, String> {
        let path = self.lock_path(name);
        let wait = LockWait::new(&path, "./dev deps").at_most(self.at_most);
        let wait = if exclusive { wait } else { wait.shared() };
        wait.take(&mut |line| eprintln!("deps: {line}")).map_err(|e| e.to_string())
    }

    /// The folders of the entry `name` when it is complete and undamaged; `None` when it is not there or damaged. `Err`: something of it could
    /// not be looked at, so it may be sound.
    fn valid(&self, name: &str, markers: Markers<'_>) -> Result<Option<Vec<String>>, String> {
        let dir = self.entry_dir(name);
        let unread = |what: &Path, e: std::io::Error| format!("{} cannot be looked at ({e})", what.display());
        let file = dir.join("entry.json");
        let text = match there(std::fs::read(&file)) {
            There::Yes(text) => text,
            There::No => return Ok(None),
            There::NotKnown(e) => return Err(unread(&file, e)),
        };
        // What is no JSON, and one that lacks a field, is a damaged entry.
        let entry: Value = serde_json::from_slice(&text).unwrap_or_default();
        let (Some(roots), Some(files)) = (entry["roots"].as_array(), entry["files"].as_u64()) else {
            return Ok(None);
        };
        let roots: Vec<String> = roots.iter().filter_map(|r| r.as_str().map(str::to_string)).collect();
        // Only plain relative folders: the entry is data from disk and names where a clone lands (PRINCIPLES: never trust input).
        let plain = |r: &String| !r.is_empty() && Path::new(r).components().all(|c| matches!(c, std::path::Component::Normal(_)));
        if entry["name"] != name || roots.is_empty() || !roots.iter().all(plain) {
            return Ok(None);
        }
        let payload = dir.join("payload");
        let wanted = roots.iter().map(|r| (r.as_str(), true)).chain(markers.iter().map(|m| (*m, false)));
        for (rel, folder) in wanted {
            let path = payload.join(rel);
            match there(path.metadata()) {
                There::Yes(m) if m.is_dir() || !folder => {}
                There::Yes(_) | There::No => return Ok(None),
                There::NotKnown(e) => return Err(unread(&path, e)),
            }
        }
        let (found, _) = tree_files(&payload).map_err(|e| unread(&payload, e))?;
        Ok((found == files).then_some(roots))
    }

    /// Without waiting: clones the entry `name` into `tree` when a complete one exists and nobody is building it. `Ok(false)`: no
    /// hit (nothing was changed). For `./dev worktree add`, which never pays a build.
    pub fn try_hit(&self, name: &str, markers: Markers<'_>, tree: &Path) -> Result<bool, String> {
        let file = match OpenOptions::new().read(true).write(true).open(self.lock_path(name)) {
            Ok(f) => f,
            Err(_) => return Ok(false),
        };
        let Ok(Some(_shared)) = HeldLock::try_lock(file, Mode::Shared) else {
            return Ok(false);
        };
        let Some(roots) = self.valid(name, markers)? else {
            return Ok(false);
        };
        self.clone_out(name, &roots, tree)?;
        Ok(true)
    }

    /// The entry `name` in `tree`: cloned from the cache when it is there, else made by `build` (which works in `tree`, where the
    /// result is wanted) and stored. The lock of `name` is held from the first look to the end, so concurrent callers build once.
    pub fn fetch(
        &self,
        name: &str,
        markers: Markers<'_>,
        tree: &Path,
        build: impl FnOnce() -> Result<Vec<String>, String>,
    ) -> Result<Fetched, String> {
        self.prepare()?;
        let shared = self.lock(name, false)?;
        // An entry that cannot be looked at now is looked at again below.
        if let Ok(Some(roots)) = self.valid(name, markers) {
            self.clone_out(name, &roots, tree)?;
            return Ok(Fetched::Hit);
        }
        // The upgrade is not atomic: release, take it exclusively and look again (another builder may have finished meanwhile).
        drop(shared);
        let _exclusive = self.lock(name, true)?;
        let entry = self.entry_dir(name);
        let looked = self.valid(name, markers).and_then(|roots| match there(entry.symlink_metadata()) {
            There::Yes(_) => Ok((roots, true)),
            There::No => Ok((roots, false)),
            There::NotKnown(e) => Err(format!("{} cannot be looked at ({e})", entry.display())),
        });
        match looked {
            Ok((Some(roots), _)) => {
                self.clone_out(name, &roots, tree)?;
                return Ok(Fetched::Hit);
            }
            Ok((None, false)) => {}
            Ok((None, true)) => {
                eprintln!("deps: the entry {name} is damaged or incomplete; removing it and building again");
                remove_entry(&self.root, &entry)?;
            }
            Err(why) => {
                eprintln!(
                    "::warning::deps: whether the entry {name} is sound is not known: {why}. It stays, and this tree gets a build of its own that is not stored. Next: give this user the right to read {}, or delete it",
                    entry.display()
                );
                build()?;
                return Ok(Fetched::BuiltOnly);
            }
        }
        let roots = build()?;
        self.store(name, &roots, markers, tree)?;
        // The result is stored: a cache over its cap fails nobody.
        if let Err(why) = self.evict(name) {
            eprintln!(
                "::warning::deps: nothing was evicted, so the cache may grow over its cap: {why}. Next: give this user the right to read it"
            );
        }
        Ok(Fetched::Built)
    }

    /// Clones the folders of the entry into `tree`, replacing what is there. A failure leaves nothing half-cloned in place.
    fn clone_out(&self, name: &str, roots: &[String], tree: &Path) -> Result<(), String> {
        let payload = self.entry_dir(name).join("payload");
        for rel in roots {
            // per-item: one clone per folder of the entry (at most a handful: the root and workspace node_modules, or ui/dist and css).
            let dest = tree.join(rel);
            remove_entry(tree, &dest)?;
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("cannot make {}: {e}", parent.display()))?;
            }
            if let Err(e) = clone_tree(tree, &payload.join(rel), &dest) {
                let _ = remove_entry(tree, &dest);
                return Err(e);
            }
        }
        crate::tool_cache::touch(&self.entry_dir(name));
        Ok(())
    }

    /// Stores the folders of `tree` as the entry `name`: clones them into a staging folder, writes `entry.json` last and renames the
    /// staging folder into place.
    fn store(&self, name: &str, roots: &[String], markers: Markers<'_>, tree: &Path) -> Result<(), String> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let staging = self.root.join(format!(".staging-{name}-{}-{nanos:x}", std::process::id()));
        let payload = staging.join("payload");
        let made = (|| {
            for rel in roots {
                // per-item: one clone per folder of the entry (see clone_out).
                let src = tree.join(rel);
                let left = src.metadata().map(|m| m.is_dir());
                if !left.map_err(|e| format!("the build left no {rel} in {}: {e}", tree.display()))? {
                    return Err(format!("the build left no folder {rel} in {}", tree.display()));
                }
                let dest = payload.join(rel);
                std::fs::create_dir_all(dest.parent().unwrap_or(&payload))
                    .map_err(|e| format!("cannot make a folder in {}: {e}", payload.display()))?;
                clone_tree(&staging, &src, &dest)?;
            }
            for m in markers {
                let whole = payload.join(m).try_exists();
                if !whole.map_err(|e| format!("whether the build is complete is not known, so it is not stored: {m}: {e}"))? {
                    return Err(format!("the build is incomplete: {m} is missing, so it is not stored"));
                }
            }
            let (files, bytes) = tree_files(&payload).map_err(|e| format!("cannot count the files in {}: {e}", payload.display()))?;
            let created = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let entry = json!({"name": name, "roots": roots, "files": files, "bytes": bytes, "created_unix": created});
            std::fs::write(staging.join("entry.json"), format!("{entry:#}\n")).map_err(|e| format!("cannot write entry.json: {e}"))?;
            std::fs::rename(&staging, self.entry_dir(name)).map_err(|e| format!("cannot move the entry into place: {e}"))
        })();
        if made.is_err() {
            let _ = remove_entry(&self.root, &staging);
        }
        made
    }

    /// Removes the least recently used entries until the cache is within its cap; never `keep` and never an entry whose lock
    /// another run holds. Staging folders older than a day (a killed run's) go too. One that cannot be deleted is said and passed by; its bytes still count.
    pub fn evict(&self, keep: &str) -> Result<(), String> {
        let mut entries: Vec<(SystemTime, u64, String)> = Vec::new();
        let read = std::fs::read_dir(&self.root).map_err(|e| format!("cannot read {}: {e}", self.root.display()))?;
        for e in read.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(meta) = e.metadata() else { continue };
            if name.starts_with(".staging-") || name.ends_with(crate::safe_remove::GOING) {
                let old = meta
                    .modified()
                    .ok()
                    .and_then(|m| m.elapsed().ok())
                    .is_some_and(|age| age > Duration::from_secs(24 * 3600));
                if old && let Err(why) = remove_entry(&self.root, &e.path()) {
                    eprintln!(
                        "::warning::deps: {name}, the rest of a run that was stopped, stays: {why}. Next: delete that folder by hand"
                    );
                }
            } else if meta.is_dir() {
                let bytes = std::fs::read_to_string(e.path().join("entry.json"))
                    .ok()
                    .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                    .and_then(|v| v["bytes"].as_u64())
                    .unwrap_or(0);
                entries.push((meta.modified().unwrap_or(UNIX_EPOCH), bytes, name));
            }
        }
        let mut total: u64 = entries.iter().map(|e| e.1).sum();
        entries.sort();
        for (_, bytes, name) in entries {
            if total <= self.cap_bytes {
                break;
            }
            if name == keep {
                continue;
            }
            let Ok(lock) = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(self.lock_path(&name))
            else {
                continue;
            };
            let Ok(Some(_held)) = HeldLock::try_lock(lock, Mode::Exclusive) else {
                continue; // someone is using it: not now
            };
            if let Err(why) = remove_entry(&self.root, &self.entry_dir(&name)) {
                eprintln!(
                    "::warning::deps: the entry {name} is due for eviction and could not be deleted: {why}. Next: delete that folder by hand"
                );
                continue;
            }
            // The lock file stays, empty: whoever waits for it has it open, and a new one could be locked beside it.
            eprintln!(
                "deps: evicted {name} ({} MiB) to stay within the {} GiB cap",
                bytes >> 20,
                self.cap_bytes >> 30
            );
            total = total.saturating_sub(bytes);
        }
        Ok(())
    }
}

/// Removes `target` below `root` through the one safe-remove path.
fn remove_entry(root: &Path, target: &Path) -> Result<(), String> {
    remove_under(root, target, std::env::var_os("HOME").map(PathBuf::from).as_deref())
        .map(|_| ())
        .map_err(|e| format!("cannot remove {}: {e:?}", target.display()))
}

/// Files and bytes under `dir`, links counted but not followed. `Err`: something in it could not be read, so the count is not known.
fn tree_files(dir: &Path) -> std::io::Result<(u64, u64)> {
    let (mut files, mut bytes) = (0u64, 0u64);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d)? {
            let e = e?;
            let meta = std::fs::symlink_metadata(e.path())?;
            if meta.is_dir() {
                stack.push(e.path());
            } else {
                files += 1;
                bytes += meta.len();
            }
        }
    }
    Ok((files, bytes))
}

/// `clonefile(2)` of `src` (a folder, with links kept as links) to the new `dest`.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // one FFI call with two NUL-terminated paths this function owns
fn clonefile(src: &Path, dest: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let cstr =
        |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e));
    let (s, d) = (cstr(src)?, cstr(dest)?);
    // SAFETY: both pointers are valid NUL-terminated strings that outlive the call; flags 0 follows no option.
    let r = unsafe { libc::clonefile(s.as_ptr(), d.as_ptr(), 0) };
    if r == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// A copy of `src` at `dest` (which must not exist) with links kept as links: a copy-on-write clone where the file system has one.
/// `root` is the folder under which a failed attempt's leftovers are removed. macOS: `clonefile(2)` of the whole folder, else
/// `cp -c`; elsewhere GNU `cp --reflink=auto`; a different volume or file system falls back to a plain copy, and a failed clone is
/// retried as a plain copy.
pub fn clone_tree(root: &Path, src: &Path, dest: &Path) -> Result<(), String> {
    if cfg!(windows) {
        return Err("the cache clone is not built for Windows (nothing runs it there); run npm ci".into());
    }
    // One `clonefile(2)` of the whole folder is about ten times faster than `cp -c` (0.5 s against 5.0 s for the 43,000 files of
    // node_modules, measured 2026-11-26: docs/benchmarks.md); it is atomic, so a failure leaves nothing to clean up.
    #[cfg(target_os = "macos")]
    if clonefile(src, dest).is_ok() {
        return Ok(());
    }
    let attempts: &[&[&str]] = if cfg!(target_os = "macos") {
        &[&["-cRP"], &["-RP"]]
    } else {
        &[&["-RP", "--reflink=auto"], &["-RP"]]
    };
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let mut last = String::new();
    for flags in attempts {
        // per-item: at most two attempts of one clone, the second only after the first failed.
        let ran = ToolCall::new("cp")
            .args(flags.iter().copied())
            .args([src.display().to_string(), dest.display().to_string()])
            .run(&env, &mut std::io::sink())?;
        if ran.success {
            return Ok(());
        }
        last = format!(
            "cp {}: {} {}",
            flags.join(" "),
            ran.how,
            crate::ci_tool::tail(&ran.stderr, 2).trim()
        );
        if dest.symlink_metadata().is_ok() {
            let _ = remove_entry(root, dest); // a partial copy of a failed attempt
        }
    }
    Err(format!("cannot copy {} to {}: {last}", src.display(), dest.display()))
}

// The clone is not built for Windows (`clone_tree` refuses there, nothing runs it), so its tests run where it is built.
#[cfg(test)]
#[cfg(not(windows))]
mod tests;

// ---- the commands -------------------------------------------------------------------------------------------------------------

/// A file that a complete `npm ci` always leaves (npm's hidden lockfile).
const NODE_MARKERS: Markers<'static> = &["node_modules/.package-lock.json"];
/// Files a complete `ui` build always leaves, besides its stamps.
const UI_MARKERS: Markers<'static> = &["ui/dist/paddock-ui/package.json", "ui/projects/paddock-ui/css/tokens.css"];
/// The sources that `ui/dist` and the css were built from (`source-hash.ts` writes both). They say that the build is whole, so an entry of
/// the cache has none, and a tree gets them after everything else: a copy that is stopped half way has no stamp.
const UI_STAMPS: [&str; 2] = ["ui/dist/.source-hash", "ui/projects/paddock-ui/css/.source-hash"];
/// What docs/prerequisites.toml calls the two things made here.
const NODE_ID: &str = "node-modules";
const UI_ID: &str = "ui-dist";
/// The folders a `ui` build makes.
const UI_ROOTS: [&str; 2] = ["ui/dist", "ui/projects/paddock-ui/css"];

/// `./dev deps ...`
#[derive(Subcommand)]
pub enum DepsCommand {
    /// `node_modules` for this lockfile, Node and platform: a copy-on-write clone from the shared cache, or `npm ci` once (then stored).
    Install(TreeArgs),
    /// `ui/dist` and the generated css for these sources: `install` first, then a clone from the shared cache, or `npm run build -w ui`
    /// once (then stored).
    Ui(TreeArgs),
}

/// The tree to work in.
#[derive(Args)]
pub struct TreeArgs {
    /// The worktree root (default: the repository of the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

/// `./dev deps ...`
pub fn command(c: DepsCommand) -> Result<Report, CliError> {
    let (ui, args) = match c {
        DepsCommand::Install(a) => (false, a),
        DepsCommand::Ui(a) => (true, a),
    };
    let root = match args.root {
        Some(r) => r,
        None => top_level(&std::env::current_dir().map_err(|e| CliError::failure(format!("cannot read the current folder: {e}.")))?)?,
    };
    let cache = cache_for(&root)?;
    let started = Instant::now();
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let mut lines = Vec::new();
    let mut data = serde_json::Map::new();
    let mut step = |what: &str, r: Result<(Fetched, String), String>| -> Result<(), CliError> {
        let (how, name) = r.map_err(|e| CliError::failure(format!("{what}: {e}")))?;
        let said = match how {
            Fetched::Hit => "cloned from the shared cache",
            Fetched::Built => "built, then stored in the shared cache",
            Fetched::BuiltOnly => "built and not stored: the shared cache's entry could not be looked at",
        };
        eprintln!("deps: {what} {said} ({name}, {:.1} s)", started.elapsed().as_secs_f64());
        // The entry's name ends with the hash of its inputs.
        if let Some((kind, key)) = name.rsplit_once('-') {
            let answer = match how {
                Fetched::Hit => Ok(None),
                Fetched::Built => Err(MissReason::NoRecord),
                Fetched::BuiltOnly => Err(MissReason::Unread),
            };
            crate::facts::tell(crate::facts::reuse(kind, key, answer));
        }
        lines.push(format!("{what}: {said} ({name})"));
        data.insert(what.to_string(), json!({"name": name, "hit": how == Fetched::Hit}));
        Ok(())
    };
    step("node_modules", install(&root, &cache, &env))?;
    if ui {
        step("ui", build_ui(&root, &cache, &env))?;
    }
    data.insert("seconds".into(), json!(started.elapsed().as_secs_f64()));
    Ok(Report::new(Value::Object(data), lines.join("\n")))
}

fn top_level(from: &Path) -> Result<PathBuf, CliError> {
    crate::worktree::git::git_at(from)
        .text(&["rev-parse", "--show-toplevel"])
        .map(|s| PathBuf::from(s.trim()))
        .map_err(|e| {
            CliError::failure(format!(
                "{} is not in a git repository ({e:?}). Next: pass --root <worktree>",
                from.display()
            ))
        })
}

/// The cache of this machine: `<dev-targets>/cache/npm`, with the cap from [`CAP_ENV`] or [`DEFAULT_CAP_GIB`].
fn cache_for(root: &Path) -> Result<Cache, CliError> {
    let targets = crate::places::dev_targets(crate::kept_names::For::Kept(crate::kept_names::Kept::DepsCache), root, &|k| {
        std::env::var(k).ok()
    })?;
    let cap = std::env::var(CAP_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|g| *g > 0)
        .unwrap_or(DEFAULT_CAP_GIB);
    Ok(Cache::new(cache_root(&targets), cap))
}

/// The environment variables an npm run keeps besides the restricting ones (as `./dev worktree add`'s install does).
const PASS: &[&str] = &["npm_config_*", "NPM_CONFIG_*", "NODE_*", "NG_*"];

fn tool(program: &str, root: &Path) -> ToolCall {
    ToolCall::new(program)
        .cwd(root)
        .pass(NETWORK_ENV.iter().copied().chain(PASS.iter().copied()))
}

/// `node --version`, the part of the key that says which native binaries `npm ci` fetched.
fn node_version(root: &Path, env: &HashMap<String, String>) -> Result<String, String> {
    let ran = tool("node", root).args(["--version"]).run(env, &mut std::io::sink())?;
    if !ran.success {
        return Err(format!(
            "`node --version` failed ({}). Next: install the Node version in .nvmrc",
            ran.how
        ));
    }
    Ok(ran.stdout?.trim().to_string())
}

/// The entry name for `root`'s `node_modules`.
pub fn npm_name(root: &Path, env: &HashMap<String, String>) -> Result<String, String> {
    let lock = std::fs::read(root.join("package-lock.json"))
        .map_err(|e| format!("cannot read {}: {e}", root.join("package-lock.json").display()))?;
    Ok(node_modules_key(
        &lock,
        &node_version(root, env)?,
        std::env::consts::OS,
        std::env::consts::ARCH,
    ))
}

/// The `node_modules` folders under `root` (the root's and each workspace's) that exist, relative to `root`.
pub fn node_roots(root: &Path) -> Vec<String> {
    let mut found = vec!["node_modules".to_string()];
    let patterns: Vec<String> = std::fs::read_to_string(root.join("package.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| {
            v["workspaces"]
                .as_array()
                .map(|a| a.iter().filter_map(|w| w.as_str().map(str::to_string)).collect())
        })
        .unwrap_or_default();
    for p in patterns {
        for ws in expand(root, &p) {
            if may_be_folder(&root.join(&ws).join("node_modules")) {
                found.push(format!("{ws}/node_modules"));
            }
        }
    }
    found.retain(|r| may_be_folder(&root.join(r)));
    found.sort();
    found.dedup();
    found
}

/// Whether a folder may be at `p`. One that cannot be looked at stays in the list: its copy fails and says why, where an entry without it
/// would be stored as a whole one.
fn may_be_folder(p: &Path) -> bool {
    match p.metadata() {
        Ok(m) => m.is_dir(),
        Err(e) => !matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory),
    }
}

/// The folders a workspace pattern names: literal segments and `*` for any folder.
fn expand(root: &Path, pattern: &str) -> Vec<String> {
    let mut paths = vec![String::new()];
    for seg in pattern.split('/').filter(|s| !s.is_empty()) {
        let mut next = Vec::new();
        for base in &paths {
            if seg == "*" {
                let Ok(read) = std::fs::read_dir(root.join(base)) else { continue };
                for e in read.flatten() {
                    if e.file_type().is_ok_and(|t| t.is_dir()) && e.file_name() != "node_modules" {
                        next.push(join_rel(base, &e.file_name().to_string_lossy()));
                    }
                }
            } else {
                next.push(join_rel(base, seg));
            }
        }
        paths = next;
    }
    paths.retain(|p| may_be_folder(&root.join(p)));
    paths
}

fn join_rel(base: &str, seg: &str) -> String {
    if base.is_empty() {
        seg.to_string()
    } else {
        format!("{base}/{seg}")
    }
}

/// `node_modules`: a hit clones it, a miss runs `npm ci` in `root` and stores the result.
pub fn install(root: &Path, cache: &Cache, env: &HashMap<String, String>) -> Result<(Fetched, String), String> {
    let name = npm_name(root, env)?;
    crate::prerequisites::forget(root, NODE_ID)?;
    let how = cache.fetch(&name, NODE_MARKERS, root, || {
        eprintln!("deps: no cached node_modules for {name}: running npm ci (once; the next worktree clones it)");
        let ran = tool("npm", root)
            .builds()
            .args(["ci", "--no-audit", "--no-fund"])
            .output(Output::Stream)
            .run(env, &mut std::io::stderr())?;
        if !ran.success {
            return Err(format!(
                "npm ci failed ({}). Next: run `npm ci` in {} and read its output",
                ran.how,
                root.display()
            ));
        }
        Ok(node_roots(root))
    })?;
    Ok((how, name))
}

/// The two content hashes of the ui build (dist, css), asked from Node so the one definition stays in `ui/scripts/source-hash.ts`.
fn source_hashes(root: &Path, env: &HashMap<String, String>) -> Result<(String, String), String> {
    const CODE: &str = "import { sourceHash } from './ui/scripts/source-hash.ts'; \
                        console.log(sourceHash('ui', 'dist')); console.log(sourceHash('ui', 'css'));";
    let ran = tool("node", root)
        .args(["--disable-warning=MODULE_TYPELESS_PACKAGE_JSON", "--input-type=module", "-e", CODE])
        .run(env, &mut std::io::sink())?;
    let printed = ran.stdout?;
    let out = printed.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>();
    match (ran.success, out.as_slice()) {
        (true, [d, c]) => Ok(((*d).to_string(), (*c).to_string())),
        _ => Err(format!(
            "the ui source hashes were not read ({}): {}",
            ran.how,
            crate::ci_tool::tail(&ran.stderr, 3).trim()
        )),
    }
}

/// The hash of the files, besides `projects/paddock-ui`, that the ui build reads.
fn other_inputs(root: &Path) -> String {
    let mut files: Vec<PathBuf> = ["ui/angular.json", "ui/package.json", "ui/tsconfig.json"]
        .iter()
        .map(|f| root.join(f))
        .collect();
    for dir in ["ui/scripts", "tsconfig"] {
        if let Ok(read) = std::fs::read_dir(root.join(dir)) {
            files.extend(
                read.flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                    .map(|e| e.path()),
            );
        }
    }
    files.sort();
    let mut h = Sha256::new();
    for f in files {
        h.update(f.strip_prefix(root).unwrap_or(&f).to_string_lossy().as_bytes());
        h.update([0]);
        h.update(std::fs::read(&f).unwrap_or_default());
        h.update([0]);
    }
    hex(&h.finalize())
}

/// `ui/dist` and the css: a hit clones them, a miss runs `npm run build -w ui` in `root` and stores the result. A tree whose
/// stamps already equal the sources' is left alone.
pub fn build_ui(root: &Path, cache: &Cache, env: &HashMap<String, String>) -> Result<(Fetched, String), String> {
    let deps = npm_name(root, env)?;
    let (dist, css) = source_hashes(root, env)?;
    let name = ui_key(&dist, &css, &deps, &other_inputs(root));
    if stamp_is(root, UI_STAMPS[0], &dist)
        && stamp_is(root, UI_STAMPS[1], &css)
        // One that cannot be looked at is not taken as built: it is fetched or built again.
        && matches!(there(root.join("ui/projects/paddock-ui/css/tokens.css").metadata()), There::Yes(m) if m.is_file())
    {
        return Ok((Fetched::Hit, name));
    }
    crate::prerequisites::forget(root, UI_ID)?;
    // A build or a copy that ends half way leaves files that no stamp describes, not even the old one.
    remove_stamps(root).map_err(|why| format!("the ui build was not started: {why}"))?;
    let how = cache.fetch(&name, UI_MARKERS, root, || {
        eprintln!("deps: no cached ui build for {name}: running npm run build -w ui (once; the next worktree clones it)");
        let ran = tool("npm", root)
            .builds()
            .args(["run", "build", "-w", "ui"])
            .output(Output::Stream)
            .run(env, &mut std::io::stderr())?;
        if !ran.success {
            return Err(format!(
                "the ui build failed ({}). Next: run `npm run build -w ui` in {} and read its output",
                ran.how,
                root.display()
            ));
        }
        if !(stamp_is(root, UI_STAMPS[0], &dist) && stamp_is(root, UI_STAMPS[1], &css)) {
            return Err(
                "the ui build left no stamp of the sources it was started for, so it is not stored. Did they change meanwhile? Next: run it again"
                    .into(),
            );
        }
        remove_stamps(root)?;
        Ok(UI_ROOTS.iter().map(|r| (*r).to_string()).collect())
    })?;
    for (stamp, hash) in UI_STAMPS.into_iter().zip([&dist, &css]) {
        std::fs::write(root.join(stamp), hash).map_err(|e| format!("the ui build is there, and {stamp} cannot be written: {e}"))?;
    }
    Ok((how, name))
}

fn remove_stamps(root: &Path) -> Result<(), String> {
    for stamp in UI_STAMPS {
        match std::fs::remove_file(root.join(stamp)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{stamp} cannot be removed: {e}")),
            _ => {}
        }
    }
    Ok(())
}

fn stamp_is(root: &Path, rel: &str, hash: &str) -> bool {
    std::fs::read_to_string(root.join(rel)).is_ok_and(|t| t == hash)
}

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
//! - an entry with no size limit or no eviction says so in `gap`; the number of gaps only shrinks ([`MAX_GAPS`], ER-46).
//!
//! The test in `kept_folders/tests.rs` scans the production code for the functions that derive such a root ([`RUST_MARKERS`]) and
//! the scripts for the variables that name one ([`TEXT_MARKERS`]) and fails when a file does so that the register does not name,
//! or names and no longer does (ER-42: a declared list read through its accessor, the code through the project's own lexer).

use crate::disk::measure::folder_size;
use crate::disk::record::{self, Kind, Record};
use crate::worktree::git::key;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The register, relative to the repository root.
pub const REGISTER: &str = crate::registers::KEPT_FOLDERS;

/// The most entries that may declare a gap (no size limit or no eviction). Lists only shrink: lower it when a gap is closed.
pub const MAX_GAPS: usize = 3;

/// Functions whose call in production Rust code derives a kept folder's root (read on the masked source, so a comment or a string
/// never counts).
pub const RUST_MARKERS: &[&str] = &[
    "dev_targets(",
    "trial_dir(",
    "state_dir(",
    "resolve_root(",
    "tool_cache::home(",
    "with_target_dir(",
];

/// Words that name a kept folder's root in scripts and the `dev` wrapper (comment lines are skipped).
pub const TEXT_MARKERS: &[&str] = &["PADDOCK_DEV_TARGET_DIR", "CARGO_TARGET_DIR", "SCCACHE_DIR", "PADDOCK_DEV_HOME"];

/// How long the size of a folder is measured for the report of an eviction.
const MEASURE_LIMIT: Duration = Duration::from_secs(120);

/// One declared kept folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The short name.
    pub id: String,
    /// Where it is, with `<...>` for the parts that vary.
    pub path: String,
    /// Who uses it: one worktree, every agent's pushes, the host, a job.
    pub shared_by: String,
    /// What keeps two users from meeting each other's state.
    pub key: String,
    /// Whether one lock is held for the whole build and use, and which.
    pub lock: String,
    /// The tool that owns it.
    pub owner: String,
    /// The size limit.
    pub cap: String,
    /// What removes it and when.
    pub eviction: String,
    /// The folder serves one worktree: its owner record names it and a drop removes it.
    pub per_worktree: bool,
    /// Why the cap or the eviction is missing (empty when both exist).
    pub gap: String,
    /// The files that derive the folder's root (repository-relative).
    pub sites: Vec<String>,
}

/// A file that matches a marker without creating a kept folder (it derives, reads or tests one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Derivation {
    /// The file.
    pub file: String,
    /// Why it is no kept folder of its own.
    pub why: String,
}

/// The parsed register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Register {
    /// The kept folders.
    pub entries: Vec<Entry>,
    /// The files that only derive or read.
    pub derivations: Vec<Derivation>,
}

fn text(t: &toml::Table, k: &str) -> Result<String, String> {
    match t.get(k) {
        Some(v) => v.as_str().map(str::to_string).ok_or_else(|| format!("`{k}` is not text")),
        None => Ok(String::new()),
    }
}

fn required(t: &toml::Table, k: &str) -> Result<String, String> {
    let v = text(t, k)?;
    if v.trim().is_empty() {
        Err(format!("`{k}` is empty"))
    } else {
        Ok(v)
    }
}

fn list(t: &toml::Table, k: &str) -> Result<Vec<String>, String> {
    match t.get(k) {
        None => Ok(Vec::new()),
        Some(v) => v
            .as_array()
            .ok_or_else(|| format!("`{k}` is not a list"))?
            .iter()
            .map(|x| x.as_str().map(str::to_string).ok_or_else(|| format!("`{k}` holds a non-text item")))
            .collect(),
    }
}

/// Reads the register text. Every entry names its id, path, sharing, key, lock and owner; its cap and eviction are named or the
/// entry says why not in `gap` (an entry with both and a gap, or with neither and no gap, is an error).
pub fn parse(source: &str) -> Result<Register, String> {
    let table: toml::Table = source.parse().map_err(|e| format!("not TOML: {e}"))?;
    let mut entries = Vec::new();
    for (i, e) in table.get("entry").and_then(|v| v.as_array()).into_iter().flatten().enumerate() {
        let t = e.as_table().ok_or_else(|| format!("entry {i} is not a table"))?;
        let id = required(t, "id").map_err(|m| format!("entry {i}: {m}"))?;
        let at = |m: String| format!("entry `{id}`: {m}");
        let entry = Entry {
            id: id.clone(),
            path: required(t, "path").map_err(&at)?,
            shared_by: required(t, "shared_by").map_err(&at)?,
            key: required(t, "key").map_err(&at)?,
            lock: required(t, "lock").map_err(&at)?,
            owner: required(t, "owner").map_err(&at)?,
            cap: text(t, "cap").map_err(&at)?,
            eviction: text(t, "eviction").map_err(&at)?,
            per_worktree: t.get("per_worktree").and_then(toml::Value::as_bool).unwrap_or(false),
            gap: text(t, "gap").map_err(&at)?,
            sites: list(t, "sites").map_err(&at)?,
        };
        let complete = !entry.cap.trim().is_empty() && !entry.eviction.trim().is_empty();
        if complete && !entry.gap.trim().is_empty() {
            return Err(at("it declares a cap and an eviction and also a gap: remove the gap".into()));
        }
        if !complete && entry.gap.trim().is_empty() {
            return Err(at("it names no cap or no eviction and gives no `gap` saying why (ER-51)".into()));
        }
        if entries.iter().any(|x: &Entry| x.id == id) {
            return Err(at("the id is used twice".into()));
        }
        entries.push(entry);
    }
    let mut derivations = Vec::new();
    for (i, d) in table.get("derivation").and_then(|v| v.as_array()).into_iter().flatten().enumerate() {
        let t = d.as_table().ok_or_else(|| format!("derivation {i} is not a table"))?;
        derivations.push(Derivation {
            file: required(t, "file").map_err(|m| format!("derivation {i}: {m}"))?,
            why: required(t, "why").map_err(|m| format!("derivation {i}: {m}"))?,
        });
    }
    Ok(Register { entries, derivations })
}

impl Register {
    /// The entries that declare a gap.
    pub fn gaps(&self) -> Vec<&Entry> {
        self.entries.iter().filter(|e| !e.gap.trim().is_empty()).collect()
    }

    /// Every file the register names, entries' sites and derivations together.
    pub fn named_files(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self
            .entries
            .iter()
            .flat_map(|e| e.sites.iter().map(String::as_str))
            .chain(self.derivations.iter().map(|d| d.file.as_str()))
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }
}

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
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    if matches!(record::read(dir), Ok(Some(_))) {
        record::touch(dir);
        return Ok(());
    }
    let mut r = Record::new(Kind::Build, owner);
    r.link = key(worktree);
    record::write(dir, &r)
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

/// The recorded folders under `dev_targets` (directly, and inside the containers of [`crate::disk::config::DEFAULT_CONTAINERS`])
/// whose owner record says they serve `worktree`: the build and scratch folders of that worktree. A folder with no record, with
/// another worktree's link or of another kind is never named here.
pub fn folders_of(dev_targets: &Path, worktree: &Path) -> Vec<PathBuf> {
    let wanted = key(worktree);
    let containers: Vec<String> = crate::disk::config::DEFAULT_CONTAINERS.iter().map(|s| (*s).to_string()).collect();
    crate::disk::scan::discover_in(&[dev_targets.to_path_buf()], &containers)
        .into_iter()
        .filter_map(|f| f.record.map(|r| (f.path, r)))
        .filter(|(_, r)| matches!(r.kind, Kind::Build | Kind::Scratch) && !r.link.is_empty())
        .filter(|(_, r)| r.link == wanted || key(Path::new(&r.link)) == wanted)
        .map(|(p, _)| p)
        .collect()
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
        kept: Vec::new(),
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
        let bytes = folder_size(&p, MEASURE_LIMIT).bytes;
        match crate::safe_remove::remove_with(&p, &roots, processes.clone()) {
            Ok(r) => out.removed.push(Evicted { path: r.path, bytes }),
            Err(why) => out.kept.push((p, why)),
        }
    }
    out
}

/// A scan of the source tree: the files that match a marker, repository-relative with `/`.
pub fn marker_files(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for top in ["tools/paddock-dev/src", "tools/throttle/src", "scripts", "tools"] {
        walk(&root.join(top), root, &mut found);
    }
    let dev = root.join("dev");
    if let Ok(t) = std::fs::read_to_string(&dev)
        && matches_text(&t)
    {
        found.push("dev".to_string());
    }
    found.sort();
    found.dedup();
    found
}

fn walk(dir: &Path, root: &Path, found: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(t) = e.file_type() else { continue };
        let name = e.file_name().to_string_lossy().to_string();
        if t.is_dir() {
            if !matches!(name.as_str(), "target" | "node_modules" | "tests" | "fixtures" | "golden" | ".git") {
                walk(&p, root, found);
            }
            continue;
        }
        let rel = p
            .strip_prefix(root)
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        if paddock_repo_graph::model::os::is_test_file(&rel) || name.ends_with(".test.mjs") {
            continue;
        }
        let Ok(source) = std::fs::read_to_string(&p) else { continue };
        let hit = if name.ends_with(".rs") {
            matches_rust(&source)
        } else if name.ends_with(".sh") {
            matches_text(&source)
        } else {
            false
        };
        if hit {
            found.push(rel);
        }
    }
}

/// Whether production Rust code in `source` calls a marker function: the masked text of the lines outside `#[cfg(test)]` items.
pub fn matches_rust(source: &str) -> bool {
    let masked = crate::check::lex::rust::mask(source);
    let production = crate::check::lex::rust::production_lines(source);
    masked
        .split('\n')
        .zip(production.iter())
        .any(|(m, p)| !p.is_empty() && RUST_MARKERS.iter().any(|k| m.contains(k)))
}

/// Whether a script names a marker outside its comment lines.
pub fn matches_text(source: &str) -> bool {
    source
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .any(|l| TEXT_MARKERS.iter().any(|k| l.contains(k)))
}

/// The register's problems against the files found in `root`: files that match a marker and no entry names, and names in the
/// register that match no marker any more (a stale line hides the next real one).
pub fn problems(register: &Register, found: &[String]) -> Vec<String> {
    let named = register.named_files();
    let mut out = Vec::new();
    for f in found {
        if !named.contains(&f.as_str()) {
            out.push(format!(
                "{f} derives a kept folder's root and {REGISTER} does not name it: add it to the `sites` of the folder it creates, or to a [[derivation]] when it only reads one"
            ));
        }
    }
    for n in named {
        if !found.iter().any(|f| f == n) {
            out.push(format!(
                "{REGISTER} names {n}, which no longer derives a kept folder's root: remove the line (lists only shrink, ER-46)"
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests;

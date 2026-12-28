//! The register `docs/kept-folders.toml` through its accessor and the scan that holds the code to it (test code only: nothing in the
//! tool reads the register at run time, the test is what keeps it true).

use std::path::Path;

/// The register, relative to the repository root.
pub const REGISTER: &str = crate::registers::KEPT_FOLDERS;

/// The most entries that may declare a gap (no size limit or no eviction). Lists only shrink: lower it when a gap is closed.
pub const MAX_GAPS: usize = 2;

/// Functions whose call in production Rust code derives a kept folder's root (read on the masked source, so a comment or a string
/// never counts).
pub const RUST_MARKERS: &[&str] = &[
    "dev_targets(",
    "dev_targets_in(",
    "trial_dir(",
    "state_dir(",
    "resolve_root(",
    "root_setting(",
    "tool_cache::home(",
    "with_target_dir(",
];

/// Words that name a kept folder's root in scripts and the `dev` wrapper (comment lines are skipped).
pub const TEXT_MARKERS: &[&str] = &["PADDOCK_DEV_TARGET_DIR", "SCCACHE_DIR", "PADDOCK_DEV_HOME"];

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

/// A scan of the source tree: the files that match a marker, repository-relative with `/`.
pub fn marker_files(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for top in [
        "tools/paddock-dev/src",
        "crates/paddock-run/src",
        "scripts",
        "tools",
        "conformance/ci",
    ] {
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
                "{REGISTER} names {n}, which no longer derives a kept folder's root by a call that RUST_MARKERS or TEXT_MARKERS names. \
                 Look first whether it now makes that root by another call: then name that call there and leave the line; else remove the line"
            ));
        }
    }
    out
}

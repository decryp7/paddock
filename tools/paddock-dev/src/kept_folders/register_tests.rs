//! The register `docs/kept-folders.toml` through its accessor and the scan that holds the code to it (test code only: nothing in the
//! tool reads the register at run time, the test is what keeps it true).

use std::path::Path;

/// The register, relative to the repository root.
pub const REGISTER: &str = crate::registers::KEPT_FOLDERS;

/// The most entries that may declare a gap (no size limit or no eviction). Lists only shrink: lower it when a gap is closed.
pub const MAX_GAPS: usize = 2;

/// Words that name a kept folder's root in scripts and the `dev` wrapper (comment lines are skipped).
pub const TEXT_MARKERS: &[&str] = &["PADDOCK_DEV_TARGET_DIR", "SCCACHE_DIR", "PADDOCK_DEV_HOME"];

/// The entries that no Rust code of this tool names with `Kept`, because it doesn't ask one of its functions for their root: each with the file
/// that makes the folder (or still clears it) and a text that stands there. It leaves the list with the folder.
pub const ELSEWHERE: &[(&str, &str, &str)] = &[
    // Hooks and scripts.
    ("recurring-guard", ".claude/hooks/recurring-guard.py", "NAME = \"recurring-guard\""),
    ("dev-self-build", "dev", "PADDOCK_DEV_TARGET_DIR"),
    ("run-latest", "scripts/run-latest.sh", "$common/paddock/run-latest"),
    (
        "windows-git-copy",
        "tools/paddock-dev/src/ci_isolation/git_copies.rs",
        "\"paddock-git-owner\"",
    ),
    // In a git folder: git is asked for it.
    ("worktree-ready", "tools/paddock-dev/src/prerequisites/mod.rs", "\"paddock-ready\""),
    ("wait-locks", "tools/paddock-dev/src/wait_lock.rs", ".join(\"waits\")"),
    // A CI runner's own folders, which its machine names.
    ("sccache-lane", "tools/paddock-dev/src/ci_setup_rust.rs", "{mount}/sccache-{lane}"),
    (
        "cargo-downloads",
        "tools/paddock-dev/src/ci_cargo_downloads.rs",
        "kept.join(\"registry\")",
    ),
    (
        "ci-runner-kept",
        "tools/paddock-dev/src/ci_isolation/slotflow.rs",
        ".join(\"slots\")",
    ),
    (
        "ci-runner-going",
        "tools/paddock-dev/src/ci_isolation/folders.rs",
        ".join(\".going\")",
    ),
    // The library of `run`, which knows nothing of this register.
    ("run-state", "tools/paddock-dev/src/run_step.rs", "below(\"run\")"),
    ("run-logs", "crates/paddock-run/src/config.rs", ".join(\"runs\")"),
    (
        "command-rules",
        "crates/paddock-run/src/rules/copy.rs",
        "devkit/agent-commands.toml",
    ),
    (
        "run-front",
        "crates/paddock-run/src/front/install.rs",
        "const COPY: &str = \"front-\"",
    ),
    // Beside another entry's folder, or only cleared.
    ("pre-push-trees", "tools/paddock-dev/src/pre_push/mod.rs", "base.join(\"trees\")"),
    (
        "gen-check-legacy",
        "tools/paddock-dev/src/safe_remove/leftover.rs",
        "GEN_CHECK_CONTAINER",
    ),
    ("orphan-build-outputs", "tools/paddock-dev/src/disk/clean.rs", "What::Build"),
];

/// The names in `ids` (as `Kept` writes them and as the register does) whose folder nothing makes any more: no code of `sources` says `Kept::<name>`,
/// the entry has no script, and [`ELSEWHERE`] doesn't show where it is; and the lines there that are not needed or not true.
pub fn nobodys(register: &Register, ids: &[(String, &str)], elsewhere: &[(&str, &str, &str)], sources: &[(String, String)]) -> Vec<String> {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let used = |name: &str| {
        let whole = format!("Kept::{name}");
        let after = |(_, text): &(String, String)| text.split(&whole).skip(1).any(|rest| !rest.starts_with(word));
        sources.iter().any(after)
    };
    let script = |id: &str| register.entries.iter().any(|e| e.id == id && !e.sites.is_empty());
    let mut out = Vec::new();
    for (name, id) in ids {
        let line = elsewhere.iter().find(|(i, _, _)| i == id);
        match (used(name) || script(id), line) {
            (true, None) => {}
            (true, Some(_)) => out.push(format!("`{id}` is named by the code: take its line out of ELSEWHERE")),
            (false, None) => out.push(format!(
                "nothing asks for the folder of `{id}` (`Kept::{name}`): if its code is gone, delete the entry and the name; else name it at the call, or add where it is made to ELSEWHERE"
            )),
            (false, Some((_, file, text))) if !sources.iter().any(|(f, t)| f == file && t.contains(text)) => out.push(format!(
                "`{id}`: {file} holds no `{text}` any more: if the folder is gone, delete the entry, the name and this line of ELSEWHERE; else correct the line"
            )),
            (false, Some(_)) => {}
        }
    }
    let known = |id: &&str| ids.iter().any(|(_, i)| i == id);
    out.extend(
        elsewhere
            .iter()
            .filter(|(id, _, _)| !known(id))
            .map(|(id, _, _)| format!("ELSEWHERE names `{id}`, which is no entry")),
    );
    out
}

/// The production code of this tool, and the files of [`ELSEWHERE`]: path and text, without their test modules.
pub fn sources(root: &Path) -> Vec<(String, String)> {
    let mut files: Vec<String> = ELSEWHERE.iter().map(|(_, f, _)| f.to_string()).collect();
    let mut left = vec![root.join("tools/paddock-dev/src")];
    while let Some(dir) = left.pop() {
        for e in std::fs::read_dir(&dir).unwrap() {
            let e = e.unwrap();
            let p = e.path();
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            if e.file_type().unwrap().is_dir() {
                left.push(p);
            } else if rel.ends_with(".rs") && !paddock_repo_graph::model::os::is_test_file(&rel) {
                files.push(rel);
            }
        }
    }
    files.sort();
    files.dedup();
    let read = |f: String| {
        let text = std::fs::read_to_string(root.join(&f)).unwrap_or_else(|e| panic!("{f} cannot be read: {e}"));
        // Each `mod ... {` of tests goes, up to the brace at the start of a line that ends it.
        let mut parts = text.split("\n#[cfg(test)]\nmod ");
        let mut code = parts.next().unwrap_or_default().to_string();
        for part in parts {
            let inline = part.lines().next().is_some_and(|l| l.ends_with('{'));
            code.push_str(if inline {
                part.split_once("\n}\n").map_or("", |(_, after)| after)
            } else {
                part
            });
        }
        (f, code)
    };
    files.into_iter().map(read).collect()
}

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
    /// The scripts that derive the folder's root (repository-relative); Rust code names the entry itself ([`crate::kept_names`]).
    pub sites: Vec<String>,
}

/// A script that matches a marker without creating a kept folder (it derives, reads or tests one).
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

/// A scan of the source tree: the scripts and the `dev` wrapper that name a marker, repository-relative with `/`.
pub fn marker_files(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for top in ["scripts", "tools", "conformance/ci"] {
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
        if !name.ends_with(".sh") {
            continue;
        }
        let source = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{} cannot be read: {e}", p.display()));
        if matches_text(&source) {
            found.push(rel);
        }
    }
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
                "{REGISTER} names {n}, which no longer derives a kept folder's root by a name in TEXT_MARKERS. \
                 Look first whether it now makes that root by another name: then add that name there and leave the line; else remove the line"
            ));
        }
    }
    out
}

/// What the register has and the code does not name, and the other way round.
pub fn unequal(register: &Register, code: &[&str]) -> Vec<String> {
    let has = |id: &str| register.entries.iter().any(|e| e.id == id);
    let named = |id: &str| code.contains(&id);
    let mut out: Vec<String> = register
        .entries
        .iter()
        .filter(|e| !named(&e.id))
        .map(|e| format!("{REGISTER} has `{}`, and kept_names.rs (`kept!`) does not: add it there", e.id))
        .collect();
    out.extend(
        code.iter()
            .filter(|id| !has(id))
            .map(|id| format!("kept_names.rs (`kept!`) names `{id}`, and {REGISTER} has no such entry: add the entry")),
    );
    out
}

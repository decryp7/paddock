//! `./dev port retire <old file | C-id>...` (user decisions 379, 399 and 402): everything a port leaves behind, found in one pass
//! through each register's own reader, and, with `--drop-claim` (the integrator, at landing), the claim dropped. The claim stays while the port's branch is pushed: the push row
//! `port guard` needs it there. It extends the harvest helper
//! (`tests/fixtures/check/harvest/retire.mjs`, now deleted): the same two rewrites (the `conformance/tooling-files.json` entries of
//! the retired files, which C173 calls stale; the `checkout-profiles.txt` `mention` a golden needs) plus the other registers that
//! name a path.
//!
//! Registers whose entry is only ever the old file are rewritten (`tooling-files.json`, every `conformance/c*-allow.json`, a
//! `mention` line of `checkout-profiles.txt`: lists only shrink, ER-46). Registers that carry a decision (`known-copies.toml`,
//! `kept-folders.toml`, other TOML registers, the CI contracts, goldens, docs) are listed with the place of each mention, never
//! rewritten: whether a copy entry leaves or a doc sentence changes is the porter's call. `--list` rewrites nothing.

use crate::input_hash::{Exec, Real};
use crate::port;
use paddock_cli::{CliError, Report};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The tooling-file allow list (C173).
pub const TOOLING: &str = "conformance/tooling-files.json";
/// The checkout profiles (conformance/test/kept-clone.test.mjs reads the `mention` lines).
pub const PROFILES: &str = "conformance/ci/checkout-profiles.txt";

/// What was done with one mention.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// The entry was removed (or would be, with `--list`).
    Dropped,
    /// A place a person decides about.
    Listed,
}

/// One mention of an old file in a register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The register's name.
    pub register: &'static str,
    /// The file that holds the mention.
    pub file: String,
    /// The old file it names.
    pub old: String,
    /// What was done.
    pub action: Action,
}

/// The repository as the retire pass reads it: the tracked files and their text.
pub trait Tree {
    /// Every tracked file, repository-relative.
    fn files(&self) -> &[String];
    /// The text of a file; `None` when it is not text or cannot be read.
    fn read(&self, path: &str) -> Option<String>;
    /// Writes a file.
    fn write(&self, path: &str, text: &str) -> Result<(), CliError>;
}

fn put(t: &dyn Tree, path: &str, text: &str, apply: bool) -> Result<(), CliError> {
    if apply { t.write(path, text) } else { Ok(()) }
}

fn is(path: &str, file: &str) -> bool {
    path == file
}

/// `conformance/tooling-files.json` through its JSON reader: drops the `allow` entries whose `path` is an old file.
pub fn tooling_files(t: &dyn Tree, olds: &[String], apply: bool) -> Result<Vec<Finding>, CliError> {
    drop_allow(t, TOOLING, "tooling-files", olds, apply, 2)
}

/// Every `conformance/c<n>-allow.json` (c186, c131, c135, c140, c30...): the same shape, the same rule.
pub fn allow_lists(t: &dyn Tree, olds: &[String], apply: bool) -> Result<Vec<Finding>, CliError> {
    let mut out = vec![];
    for f in t
        .files()
        .iter()
        .filter(|f| f.starts_with("conformance/c") && f.ends_with("-allow.json") && f.matches('/').count() == 1)
    {
        out.extend(drop_allow(t, f, "allow list", olds, apply, 0)?);
    }
    Ok(out)
}

/// Drops `allow` entries by path. `indent` 2 writes the file pretty as `JSON.stringify(list, null, 2)` did; 0 keeps a one-entry-a-line file
/// one entry a line by removing only the lines of the dropped entries.
fn drop_allow(
    t: &dyn Tree,
    file: &str,
    register: &'static str,
    olds: &[String],
    apply: bool,
    indent: usize,
) -> Result<Vec<Finding>, CliError> {
    let Some(text) = t.read(file) else { return Ok(vec![]) };
    let mut v: Value = serde_json::from_str(&text).map_err(|e| {
        CliError::failure(format!(
            "::error::port retire: {file} is not JSON ({e}). Next step: fix the file, then run it again."
        ))
    })?;
    let Some(allow) = v.get_mut("allow").and_then(Value::as_array_mut) else {
        return Ok(vec![]);
    };
    let mut found = vec![];
    allow.retain(|e| {
        let path = e.get("path").and_then(Value::as_str).unwrap_or("");
        match olds.iter().find(|o| is(path, o)) {
            Some(o) => {
                found.push(Finding {
                    register,
                    file: file.into(),
                    old: o.clone(),
                    action: Action::Dropped,
                });
                false
            }
            None => true,
        }
    });
    if found.is_empty() {
        return Ok(found);
    }
    let new = if indent == 2 {
        format!("{}\n", serde_json::to_string_pretty(&v).unwrap_or_default())
    } else {
        // One entry a line: keep every other line as written.
        let mut keep = String::new();
        for line in text.split_inclusive('\n') {
            let probe = line.trim().trim_end_matches(',');
            let hit = serde_json::from_str::<Value>(probe)
                .ok()
                .and_then(|e| e.get("path").and_then(Value::as_str).map(str::to_string))
                .is_some_and(|p| olds.iter().any(|o| is(&p, o)));
            if !hit {
                keep.push_str(line);
            }
        }
        fix_trailing_comma(&keep)
    };
    put(t, file, &new, apply)?;
    Ok(found)
}

/// After removing the last entry of a one-line-an-entry array, the line before `]` must not end with a comma.
fn fix_trailing_comma(text: &str) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out: Vec<String> = lines.iter().map(|l| (*l).to_string()).collect();
    for i in 1..out.len() {
        if out[i].trim_start().starts_with(']') && out[i - 1].trim_end().ends_with(',') {
            let l = out[i - 1].trim_end().trim_end_matches(',').to_string();
            out[i - 1] = format!("{l}\n");
        }
    }
    out.concat()
}

/// `checkout-profiles.txt`: a `mention <old file>` line is dropped (its file is gone); any other line that names the file is listed.
pub fn checkout_profiles(t: &dyn Tree, olds: &[String], apply: bool) -> Result<Vec<Finding>, CliError> {
    let Some(text) = t.read(PROFILES) else { return Ok(vec![]) };
    let mut found = vec![];
    let mut keep = String::new();
    for line in text.split_inclusive('\n') {
        let words: Vec<&str> = line.split_whitespace().collect();
        if words.first() == Some(&"mention") {
            if let Some(o) = olds.iter().find(|o| words.get(1) == Some(&o.as_str())) {
                found.push(Finding {
                    register: "checkout-profiles",
                    file: PROFILES.into(),
                    old: o.clone(),
                    action: Action::Dropped,
                });
                continue;
            }
        } else if let Some(o) = olds.iter().find(|o| words.iter().any(|w| w.trim_end_matches('/') == o.as_str())) {
            found.push(Finding {
                register: "checkout-profiles",
                file: PROFILES.into(),
                old: o.clone(),
                action: Action::Listed,
            });
        }
        keep.push_str(line);
    }
    if found.iter().any(|f| f.action == Action::Dropped) {
        put(t, PROFILES, &keep, apply)?;
    }
    Ok(found)
}

/// True when a string leaf of `v` names `old` as a whole path (the path is not followed by a name character).
fn names(s: &str, old: &str) -> bool {
    s.match_indices(old).any(|(i, _)| {
        let before = s[..i].chars().next_back();
        let after = s[i + old.len()..].chars().next();
        !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            && !after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    })
}

fn json_mentions(v: &Value, old: &str) -> bool {
    match v {
        Value::String(s) => names(s, old),
        Value::Array(a) => a.iter().any(|x| json_mentions(x, old)),
        Value::Object(o) => o.iter().any(|(k, x)| names(k, old) || json_mentions(x, old)),
        _ => false,
    }
}

fn toml_mentions(v: &toml::Value, old: &str) -> bool {
    match v {
        toml::Value::String(s) => names(s, old),
        toml::Value::Array(a) => a.iter().any(|x| toml_mentions(x, old)),
        toml::Value::Table(t) => t.iter().any(|(k, x)| names(k, old) || toml_mentions(x, old)),
        _ => false,
    }
}

fn listed(register: &'static str, file: &str, old: &str) -> Finding {
    Finding {
        register,
        file: file.into(),
        old: old.into(),
        action: Action::Listed,
    }
}

/// The TOML registers under `docs/` and the repository root (known-copies, kept-folders, repo-graph, gates, prerequisites...), read
/// with the TOML parser. The two named ones report under their own names.
pub fn toml_registers(t: &dyn Tree, olds: &[String]) -> Vec<Finding> {
    let mut out = vec![];
    for f in t
        .files()
        .iter()
        .filter(|f| f.ends_with(".toml") && (f.starts_with("docs/") || f.matches('/').count() == 0))
    {
        let Some(v) = t
            .read(f)
            .and_then(|s| toml::from_str::<toml::Table>(&s).ok())
            .map(toml::Value::Table)
        else {
            continue;
        };
        let register = match f.as_str() {
            "docs/known-copies.toml" => "known-copies",
            "docs/kept-folders.toml" => "kept-folders",
            _ => "toml register",
        };
        out.extend(olds.iter().filter(|o| toml_mentions(&v, o)).map(|o| listed(register, f, o)));
    }
    out
}

/// The CI contracts (`paddock.ci.json` of the repository, each app, the crates, the tools) and the workflow files.
pub fn contracts(t: &dyn Tree, olds: &[String]) -> Vec<Finding> {
    let mut out = vec![];
    for f in t.files().iter().filter(|f| f.ends_with("paddock.ci.json")) {
        let Some(v) = t.read(f).and_then(|s| serde_json::from_str::<Value>(&s).ok()) else {
            continue;
        };
        out.extend(olds.iter().filter(|o| json_mentions(&v, o)).map(|o| listed("contract", f, o)));
    }
    for f in t
        .files()
        .iter()
        .filter(|f| f.starts_with(".gitea/") && (f.ends_with(".yml") || f.ends_with(".yaml")))
    {
        if let Some(s) = t.read(f) {
            out.extend(olds.iter().filter(|o| names(&s, o)).map(|o| listed("contract", f, o)));
        }
    }
    out
}

/// Recorded answers: goldens and fixtures under a `golden` or `fixtures` folder.
pub fn goldens(t: &dyn Tree, olds: &[String]) -> Vec<Finding> {
    let mut out = vec![];
    for f in t
        .files()
        .iter()
        .filter(|f| (f.contains("/golden/") || f.contains("/fixtures/")) && !f.ends_with(".rs"))
    {
        if let Some(s) = t.read(f) {
            out.extend(olds.iter().filter(|o| names(&s, o)).map(|o| listed("golden", f, o)));
        }
    }
    out
}

/// Prose: every Markdown file.
pub fn docs(t: &dyn Tree, olds: &[String]) -> Vec<Finding> {
    let mut out = vec![];
    for f in t.files().iter().filter(|f| f.ends_with(".md")) {
        if let Some(s) = t.read(f) {
            out.extend(olds.iter().filter(|o| names(&s, o)).map(|o| listed("docs", f, o)));
        }
    }
    out
}

/// The `mention` line a golden needs when its text names a path the lean checkout leaves out (the harvest helper's second step).
pub fn mention_golden(t: &dyn Tree, golden: &str, apply: bool) -> Result<Option<String>, CliError> {
    let Some(profiles) = t.read(PROFILES) else { return Ok(None) };
    let Some(text) = t.read(golden) else {
        return Err(CliError::failure(format!(
            "::error::port retire: the golden {golden} cannot be read. Next step: write the golden first."
        )));
    };
    let tails: Vec<String> = profiles
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>())
        .filter(|p| p.len() > 2 && p[0] == "exclude" && p[1] == "lean")
        .map(|p| {
            let parts: Vec<&str> = p[2].trim_end_matches('/').split('/').collect();
            parts[parts.len().saturating_sub(2)..].join("/")
        })
        .collect();
    let Some(tail) = tails.iter().find(|tl| names(&text, tl)).cloned() else {
        return Ok(None);
    };
    let covered = profiles.lines().map(|l| l.split_whitespace().collect::<Vec<_>>()).any(|p| {
        p.first() == Some(&"mention")
            && p.get(1)
                .is_some_and(|m| *m == golden || (m.ends_with('/') && golden.starts_with(m)))
    });
    if covered {
        return Ok(None);
    }
    let line = format!(
        "mention {golden} a frozen copy of source files whose text names {tail}; the frozen-tree test writes them to a temporary folder and reads no folder of the checkout"
    );
    let mut lines: Vec<&str> = profiles.split('\n').collect();
    let at = lines
        .iter()
        .rposition(|l| l.starts_with("mention "))
        .map_or(lines.len().saturating_sub(usize::from(lines.last() == Some(&""))), |i| i + 1);
    lines.insert(at, &line);
    put(t, PROFILES, &lines.join("\n"), apply)?;
    Ok(Some(tail))
}

/// The tracked tree of a repository on disk.
pub struct Disk {
    root: PathBuf,
    files: Vec<String>,
}

impl Disk {
    /// Lists the tracked files with one `git ls-files`.
    pub fn open(exec: &dyn Exec, root: &Path) -> Result<Disk, CliError> {
        let out = exec.run("git", &["ls-files", "-z"], root, None)?;
        Ok(Disk {
            root: root.into(),
            files: out.split('\0').filter(|f| !f.is_empty()).map(String::from).collect(),
        })
    }
}

impl Tree for Disk {
    fn files(&self) -> &[String] {
        &self.files
    }
    fn read(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(self.root.join(path)).ok()
    }
    fn write(&self, path: &str, text: &str) -> Result<(), CliError> {
        std::fs::write(self.root.join(path), text).map_err(|e| {
            CliError::failure(format!(
                "::error::port retire: {path} cannot be written: {e}. Next step: fix the file's rights and run it again."
            ))
        })
    }
}

/// The old files a retire argument names: a check id (`C06`) is every `conformance/src/checks/C06-*.mjs` and `conformance/test/c06-*.test.mjs`
/// still tracked or already gone, so it names the two patterns' tracked and registered paths; a path is itself.
pub fn olds_of(t: &dyn Tree, what: &str) -> Vec<String> {
    let key = port::key_of(what).unwrap_or_default();
    let Some(n) = key.strip_prefix('C').filter(|n| n.chars().all(|c| c.is_ascii_digit())) else {
        return vec![what.trim_start_matches("./").to_string()];
    };
    let (m, tn) = (format!("conformance/src/checks/C{n}-"), format!("conformance/test/c{n}-"));
    let mut v: Vec<String> = t
        .files()
        .iter()
        .filter(|f| (f.starts_with(&m) && f.ends_with(".mjs")) || (f.starts_with(&tn) && f.ends_with(".test.mjs")))
        .cloned()
        .collect();
    // Already deleted: the registers still name them.
    for reg in [TOOLING] {
        if let Some(Value::Object(o)) = t.read(reg).and_then(|s| serde_json::from_str(&s).ok()) {
            for e in o.get("allow").and_then(Value::as_array).into_iter().flatten() {
                let p = e.get("path").and_then(Value::as_str).unwrap_or("");
                if (p.starts_with(&m) && p.ends_with(".mjs") && !p[m.len()..].contains('/'))
                    || (p.starts_with(&tn) && p.ends_with(".test.mjs") && !p[tn.len()..].contains('/'))
                {
                    v.push(p.to_string());
                }
            }
        }
    }
    v.sort();
    v.dedup();
    v
}

/// What the pass found, and the goldens that got a `mention` (golden, excluded path it names).
pub type Retired = (Vec<Finding>, Vec<(String, String)>);

/// The whole pass over `t`: every register, then the golden mentions. `apply` false rewrites nothing.
pub fn retire_tree(t: &dyn Tree, whats: &[String], goldens_given: &[String], apply: bool) -> Result<Retired, CliError> {
    let olds: Vec<String> = whats.iter().flat_map(|w| olds_of(t, w)).collect();
    let mut found = tooling_files(t, &olds, apply)?;
    found.extend(allow_lists(t, &olds, apply)?);
    found.extend(checkout_profiles(t, &olds, apply)?);
    found.extend(toml_registers(t, &olds));
    found.extend(contracts(t, &olds));
    found.extend(goldens(t, &olds));
    found.extend(docs(t, &olds));
    let mut mentioned = vec![];
    for g in goldens_given {
        if let Some(tail) = mention_golden(t, g, apply)? {
            mentioned.push((g.clone(), tail));
        }
    }
    Ok((found, mentioned))
}

/// `./dev port retire`.
pub fn command(
    whats: &[String],
    goldens_given: &[String],
    list: bool,
    drop_claim: bool,
    root: Option<PathBuf>,
) -> Result<Report, CliError> {
    let root = match root {
        Some(r) => r,
        None => {
            let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("The current folder cannot be read: {e}.")))?;
            PathBuf::from(Real.run("git", &["rev-parse", "--show-toplevel"], &cwd, None)?.trim())
        }
    };
    let tree = Disk::open(&Real, &root)?;
    let (found, mentioned) = retire_tree(&tree, whats, goldens_given, !list)?;
    let mut lines: Vec<String> = found
        .iter()
        .map(|f| {
            let verb = match f.action {
                Action::Dropped if list => "would drop",
                Action::Dropped => "dropped",
                Action::Listed => "mentioned, your call",
            };
            format!("{}: {verb}: {} in {}", f.register, f.old, f.file)
        })
        .collect();
    lines.extend(
        mentioned
            .iter()
            .map(|(g, t)| format!("{g}: mention added to {PROFILES} (names {t})")),
    );
    if !list && drop_claim {
        for w in whats {
            lines.push(port::release(&Real, &root, w)?.text);
        }
    }
    if lines.is_empty() {
        lines.push("nothing names the retired files".into());
    }
    Ok(Report::new(
        json!({ "findings": found.iter().map(|f| json!({"register": f.register, "file": f.file, "old": f.old, "dropped": f.action == Action::Dropped})).collect::<Vec<_>>() }),
        lines.join("\n"),
    ))
}

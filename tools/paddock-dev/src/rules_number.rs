//! `./dev rules number`: gives every `NEW-<slug>` rule of docs/rules.md the next free number and rewrites what names it, in one step
//! (user decision 332, 2026-12-08; ER-21: the land-train step "number each NEW- rule" was done by hand, and a hand edit that missed a
//! citation or a check's rule field left the tree disagreeing with itself).
//!
//! A branch writes a new rule as `NEW-<slug>. **Title.**` and cites it as `rule NEW-<slug>`. A Rust check whose rule is still unnumbered
//! has `const RULE: u32 = 0;` and, on that line or in the comment lines directly above it, `rule NEW-<slug>`; a JavaScript check has
//! `rule: 0,` the same way. The tool:
//! 1. numbers the placeholders in file order, from one more than the highest numbered rule (`^N. **`);
//! 2. sets the rule field of each check file (the `src/check/c<n>.rs` files the registry is generated from, and the
//!    `conformance/src/checks/C<n>-*.mjs` files) whose marker names an assigned slug;
//! 3. replaces every `rule NEW-<slug>` citation of a tracked text file with `rule <N>` (an `ADR NEW-<slug>` names an ADR, never a rule, and
//!    stays);
//! 4. runs rustfmt on the Rust files it changed, then `./dev check lists` and `./dev gen check` (a train's pre-push would otherwise find
//!    the lists stale).
//!
//! The planning ([`plan`]) is pure: a map of path to text in, the new texts out. C31 refuses what a hand edit leaves behind: a
//! `rule NEW-<slug>` citation with no `NEW-<slug>.` placeholder in docs/rules.md.

use paddock_cli::{CliError, Report};
use regex::Regex;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The rules file.
pub const RULES_FILE: &str = "docs/rules.md";
/// Largest file the tool reads (a bound on one input, PRINCIPLES.md).
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Files that are data about packages, not text a rule is cited in.
const SKIPPED: &[&str] = &["package-lock.json", "Cargo.lock"];

/// One placeholder that got its number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Numbered {
    /// The slug after `NEW-`.
    pub slug: String,
    /// The number it received.
    pub number: u32,
}

/// What [`plan`] decided.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// The numbers handed out, in file order.
    pub numbered: Vec<Numbered>,
    /// The new text of every file that changes, by path.
    pub edits: BTreeMap<String, String>,
    /// `NEW-<slug>` mentions of an assigned slug that remain, not as `ADR NEW-<slug>` (a form the tool does not rewrite): `path:line`.
    pub leftovers: Vec<String>,
}

/// A regular expression from a pattern this module builds itself (a constant, or a constant with an escaped slug): always valid.
#[allow(clippy::expect_used)]
fn rx(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a pattern this module builds is valid")
}

fn placeholder() -> Regex {
    rx(r"(?m)^NEW-([a-z0-9]+(?:-[a-z0-9]+)*)\. \*\*")
}

fn numbered_rule() -> Regex {
    rx(r"(?m)^(\d+)\. \*\*")
}

fn is_rust_check(path: &str) -> bool {
    path.strip_prefix("tools/paddock-dev/src/check/").is_some_and(|f| {
        f.strip_prefix('c')
            .and_then(|r| r.strip_suffix(".rs"))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

fn is_js_check(path: &str) -> bool {
    path.strip_prefix("conformance/src/checks/")
        .is_some_and(|f| f.ends_with(".mjs") && f.strip_prefix('C').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())))
}

/// Plans the numbering of the placeholders of `files` (path to text). Nothing to number gives an empty plan, never an error.
pub fn plan(files: &BTreeMap<String, String>) -> Result<Plan, String> {
    let Some(rules) = files.get(RULES_FILE) else {
        return Err(format!("{RULES_FILE} is not among the files read"));
    };
    let slugs: Vec<String> = placeholder().captures_iter(rules).map(|c| c[1].to_string()).collect();
    let mut seen = std::collections::BTreeSet::new();
    if let Some(twice) = slugs.iter().find(|s| !seen.insert(s.as_str())) {
        return Err(format!("the placeholder NEW-{twice} is written twice in {RULES_FILE}"));
    }
    let max = numbered_rule()
        .captures_iter(rules)
        .filter_map(|c| c[1].parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    let numbered: Vec<Numbered> = slugs
        .iter()
        .zip(max + 1..)
        .map(|(slug, number)| Numbered {
            slug: slug.clone(),
            number,
        })
        .collect();
    if numbered.is_empty() {
        return Ok(Plan::default());
    }
    let number_of: BTreeMap<&str, u32> = numbered.iter().map(|n| (n.slug.as_str(), n.number)).collect();
    // Compiled once per slug, never per file (the tree has thousands of files).
    let per_slug: Vec<(Regex, Regex, String)> = numbered
        .iter()
        .map(|n| {
            let slug = regex::escape(&n.slug);
            (
                rx(&format!(r"(?m)^NEW-{slug}\. \*\*")),
                rx(&format!(r"(?i)\b(rules?\s+)NEW-{slug}([^a-z0-9-]|$)")),
                n.number.to_string(),
            )
        })
        .collect();
    let rust_field = rx(r"(?m)^((?:[ \t]*//[^\n]*\n){0,6})([ \t]*(?:pub )?const RULE: u32 = )0;([^\n]*)");
    let js_field = rx(r"(?m)^((?:[ \t]*//[^\n]*\n){0,6})([ \t]*rule: )0,([^\n]*)");
    let mut edits = BTreeMap::new();
    for (path, text) in files {
        let mut new = text.clone();
        if path == RULES_FILE {
            for (line, _, number) in &per_slug {
                new = line.replace_all(&new, format!("{number}. **").as_str()).into_owned();
            }
        }
        if is_rust_check(path) {
            new = set_rule_fields(&new, path, &number_of, &rust_field, ";")?;
        } else if is_js_check(path) {
            new = set_rule_fields(&new, path, &number_of, &js_field, ",")?;
        }
        if new.contains("NEW-") {
            for (_, cite, number) in &per_slug {
                new = cite.replace_all(&new, format!("${{1}}{number}${{2}}").as_str()).into_owned();
            }
        }
        if new != *text {
            edits.insert(path.clone(), new);
        }
    }
    let mut leftovers = Vec::new();
    for (path, text) in files {
        let after = edits.get(path).unwrap_or(text);
        for (i, line) in after.lines().enumerate() {
            for n in &numbered {
                let at = format!("NEW-{}", n.slug);
                let mut from = 0;
                while let Some(p) = line[from..].find(&at) {
                    let start = from + p;
                    let end = start + at.len();
                    let boundary = line[end..].chars().next().is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '-'));
                    if boundary && !line[..start].ends_with("ADR ") {
                        leftovers.push(format!("{path}:{}", i + 1));
                    }
                    from = end;
                }
            }
        }
    }
    leftovers.dedup();
    Ok(Plan {
        numbered,
        edits,
        leftovers,
    })
}

/// Sets `RULE`/`rule` from 0 to the number of the assigned slug named in the comment lines above or on the same line.
fn set_rule_fields(text: &str, path: &str, number_of: &BTreeMap<&str, u32>, re: &Regex, end: &str) -> Result<String, String> {
    let marker = rx(r"(?i)\brule\s+NEW-([a-z0-9]+(?:-[a-z0-9]+)*)");
    let mut error = None;
    let out = re.replace_all(text, |c: &regex::Captures| {
        let window = format!("{}{}", &c[1], &c[3]);
        let found: Vec<u32> = marker
            .captures_iter(&window)
            .filter_map(|m| number_of.get(&m[1]).copied())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        match found.as_slice() {
            [] => c[0].to_string(),
            [n] => format!("{}{}{n}{end}{}", &c[1], &c[2], &c[3]),
            _ => {
                error = Some(format!(
                    "{path}: the rule field names more than one new rule ({found:?}); it can hold one"
                ));
                c[0].to_string()
            }
        }
    });
    match error {
        Some(e) => Err(e),
        None => Ok(out.into_owned()),
    }
}

/// Reads the tracked text files under `root` (bounded per file; binary and package lock files are left out).
pub fn read_tree(root: &Path) -> Result<BTreeMap<String, String>, String> {
    let out = crate::git_env::git()
        .current_dir(root)
        .args(["ls-files", "-z"])
        .output()
        .map_err(|e| format!("git could not be started: {e}"))?;
    if !out.status.success() {
        return Err(format!("git ls-files failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let mut files = BTreeMap::new();
    for rel in String::from_utf8_lossy(&out.stdout).split('\0').filter(|p| !p.is_empty()) {
        if SKIPPED.iter().any(|s| rel == *s || rel.ends_with(&format!("/{s}"))) {
            continue;
        }
        let path = root.join(rel);
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&path) {
            files.insert(rel.to_string(), text);
        }
    }
    Ok(files)
}

/// Writes the plan's edits under `root`. A file that changed since it was read (its text is not the one planned from) stops the run
/// before anything is written, so a half-applied numbering never happens.
pub fn apply(root: &Path, files: &BTreeMap<String, String>, plan: &Plan) -> Result<(), String> {
    for path in plan.edits.keys() {
        let now = std::fs::read_to_string(root.join(path)).map_err(|e| format!("{path} could not be read again: {e}"))?;
        if files.get(path) != Some(&now) {
            return Err(format!(
                "{path} changed while the plan was made; nothing was written. Run the command again."
            ));
        }
    }
    for (path, text) in &plan.edits {
        paddock_env::write_atomic(&root.join(path), text.as_bytes(), false).map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(())
}

/// Runs rustfmt over the changed Rust files of `plan`, in `root`.
pub fn format_rust(root: &Path, plan: &Plan) -> Result<(), String> {
    let rust: Vec<&String> = plan.edits.keys().filter(|p| p.ends_with(".rs")).collect();
    if rust.is_empty() {
        return Ok(());
    }
    // One start for all the files (bulk, PRINCIPLES.md).
    let out = paddock_proc::command("rustfmt")
        .current_dir(root)
        .args(["--edition", "2024"])
        .args(&rust)
        .output()
        .map_err(|e| format!("rustfmt could not be started: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("rustfmt failed: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// `./dev rules number [--dry-run] [--no-follow-up]`.
pub fn command(root: Option<PathBuf>, dry_run: bool, follow_up: bool) -> Result<Report, CliError> {
    let fail = |why: String| CliError::failure(format!("::error::rules number: {why}"));
    let root = match root {
        Some(r) => r,
        None => {
            let cwd = std::env::current_dir().map_err(|e| fail(format!("the current folder cannot be read: {e}")))?;
            let out = crate::git_env::git()
                .current_dir(&cwd)
                .args(["rev-parse", "--show-toplevel"])
                .output()
                .map_err(|e| fail(format!("git could not be started: {e}")))?;
            if !out.status.success() {
                return Err(fail(format!(
                    "`git rev-parse --show-toplevel` failed ({}): {}. Next step: run it inside the repository, or pass --root.",
                    out.status,
                    String::from_utf8_lossy(&out.stderr).trim()
                )));
            }
            PathBuf::from(String::from_utf8_lossy(&out.stdout).trim())
        }
    };
    let files = read_tree(&root).map_err(|e| fail(e).with_hint("Run it inside a clone of the repository."))?;
    let plan = plan(&files).map_err(|e| fail(e).with_hint("Fix docs/rules.md, then run it again."))?;
    let list: Vec<String> = plan.numbered.iter().map(|n| format!("NEW-{} -> {}", n.slug, n.number)).collect();
    let data = json!({ "numbered": list, "files": plan.edits.keys().collect::<Vec<_>>(), "leftovers": plan.leftovers, "dryRun": dry_run });
    if plan.numbered.is_empty() {
        return Ok(Report::new(data, "rules number: no NEW- rule in docs/rules.md; nothing to do."));
    }
    let mut text = format!(
        "rules number: {} rule(s), {} file(s)\n  {}",
        plan.numbered.len(),
        plan.edits.len(),
        list.join("\n  ")
    );
    if !plan.leftovers.is_empty() {
        text.push_str(&format!(
            "\n::warning::rules number: {} mention(s) of a numbered slug are not in the `rule NEW-<slug>` form and stay: {}",
            plan.leftovers.len(),
            plan.leftovers.iter().take(10).cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    if dry_run {
        return Ok(Report::new(data, format!("{text}\n(dry run: nothing written)")));
    }
    apply(&root, &files, &plan).map_err(fail)?;
    format_rust(&root, &plan).map_err(|e| fail(e).with_hint("The numbers are written; format the changed files by hand."))?;
    if follow_up {
        let exe = crate::tool_cache::self_exe().map_err(|e| fail(format!("the tool's own path cannot be read: {e}")))?;
        for args in [["check", "lists"], ["gen", "check"]] {
            let status = paddock_proc::command(&exe)
                .current_dir(&root)
                .args(args)
                .status()
                .map_err(|e| fail(format!("`./dev {}` could not be started: {e}", args.join(" "))))?;
            if !status.success() {
                return Err(fail(format!("`./dev {}` ended with {status}", args.join(" ")))
                    .with_hint("The numbers are written; fix what it names."));
            }
        }
    }
    Ok(Report::new(data, text))
}

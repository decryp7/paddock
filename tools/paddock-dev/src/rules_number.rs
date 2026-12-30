//! `./dev rules number`: gives every `NEW-<slug>` rule of docs/rules.md the next free number and rewrites what names it, in one step
//! (user decision 332, 2026-12-08; ER-21: the landing step "number each NEW- rule" was done by hand, and a hand edit that missed a
//! citation or a check's rule field left the tree disagreeing with itself).
//!
//! A branch writes a new rule as `NEW-<slug>. **Title.**` and cites it as `rule NEW-<slug>`. A Rust check whose rule is still unnumbered
//! has `const RULE: u32 = 0;` and, on that line or in the comment lines directly above it, `rule NEW-<slug>`; a JavaScript check has
//! `rule: 0,` the same way. The tool:
//! 1. numbers the placeholders in file order, from one more than the highest number used by this tree, by `origin/main` or by any open
//!    branch of origin (`docs/rules.md` of each, read live with git: [`taken_numbers`]), so two branches never take one number;
//! 2. sets the rule field of each check file (the `src/check/c<n>.rs` files the registry is generated from, and the
//!    `conformance/src/checks/C<n>-*.mjs` files) whose marker names an assigned slug;
//! 3. replaces every mention of an assigned `NEW-<slug>` in a tracked text file (`rule NEW-<slug>`, `rules NEW-<slug>`, a bare one, in
//!    Rust, JavaScript, TOML, Markdown) with its number; an `ADR NEW-<slug>` names an ADR, never a rule, and stays;
//! 4. runs rustfmt on the Rust files it changed, then `./dev check lists` and `./dev gen check` (a train's pre-push would otherwise find
//!    the lists stale).
//!
//! `./dev land` calls the same planning on the merged tree ([`number_tree`]), so a placeholder never reaches main.
//! The planning ([`plan`]) is pure: a map of path to text and the taken numbers in, the new texts out. C31 refuses what a hand edit leaves behind: a
//! `rule NEW-<slug>` citation with no `NEW-<slug>.` placeholder in docs/rules.md.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::input_hash::Exec;
use paddock_cli::{CliError, Report};
use paddock_env::{There, there};
use regex::Regex;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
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
}

/// A regular expression from a pattern this module builds itself (a constant, or a constant with an escaped slug): always valid.
#[allow(clippy::expect_used)]
fn rx(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a pattern this module builds is valid")
}

fn placeholder() -> Regex {
    rx(r"(?m)^NEW-([a-z0-9]+(?:-[a-z0-9]+)*)\. \*\*")
}

/// The numbered rules of the rules file `text`: each number with its text, up to the next rule.
pub fn numbered(text: &str) -> BTreeMap<u32, &str> {
    let rule = rx(r"(?m)^(\d+)\. ");
    let found: Vec<(u32, usize)> = rule
        .captures_iter(text)
        .filter_map(|c| Some((c[1].parse().ok()?, c.get(0)?.start())))
        .collect();
    let ends = found.iter().skip(1).map(|(_, at)| *at).chain([text.len()]);
    found.iter().zip(ends).map(|((n, at), end)| (*n, &text[*at..end])).collect()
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

/// Rewrites every mention of an assigned slug in `text` with its number: `rule NEW-<slug>`, a bare `NEW-<slug>` and the placeholder's own
/// line start alike. A longer slug (`NEW-<slug>-more`), a mention glued to a word and an `ADR NEW-<slug>` (an ADR, never a rule) stay.
fn replace_mentions(text: &str, mention: &Regex, number_of: &BTreeMap<&str, u32>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for c in mention.captures_iter(text) {
        let (Some(whole), Some(slug)) = (c.get(0), c.get(1)) else {
            continue;
        };
        let Some(number) = number_of.get(slug.as_str()) else { continue };
        let before = &text[..whole.start()];
        let glued_before = before
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
        let glued_after = text[whole.end()..]
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
        if glued_before || glued_after || before.ends_with("ADR ") {
            continue;
        }
        out.push_str(&text[from..whole.start()]);
        out.push_str(&number.to_string());
        from = whole.end();
    }
    out.push_str(&text[from..]);
    out
}

/// Plans the numbering of the placeholders of `files` (path to text), above every number in `taken` (the numbers other branches use,
/// [`taken_numbers`]) and in the rules file itself. Nothing to number gives an empty plan, never an error.
pub fn plan(files: &BTreeMap<String, String>, taken: &BTreeSet<u32>) -> Result<Plan, String> {
    let Some(rules) = files.get(RULES_FILE) else {
        return Err(format!("{RULES_FILE} is not among the files read"));
    };
    let slugs: Vec<String> = placeholder().captures_iter(rules).map(|c| c[1].to_string()).collect();
    let mut seen = BTreeSet::new();
    if let Some(twice) = slugs.iter().find(|s| !seen.insert(s.as_str())) {
        return Err(format!("the placeholder NEW-{twice} is written twice in {RULES_FILE}"));
    }
    let max = numbered(rules).into_keys().chain(taken.iter().copied()).max().unwrap_or(0);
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
    let mention = rx(r"NEW-([a-z0-9]+(?:-[a-z0-9]+)*)");
    let rust_field = rx(r"(?m)^((?:[ \t]*//[^\n]*\n){0,6})([ \t]*(?:pub )?const RULE: u32 = )0;([^\n]*)");
    let js_field = rx(r"(?m)^((?:[ \t]*//[^\n]*\n){0,6})([ \t]*rule: )0,([^\n]*)");
    let mut edits = BTreeMap::new();
    for (path, text) in files {
        let mut new = text.clone();
        if is_rust_check(path) {
            new = set_rule_fields(&new, path, &number_of, &rust_field, ";")?;
        } else if is_js_check(path) {
            new = set_rule_fields(&new, path, &number_of, &js_field, ",")?;
        }
        if new.contains("NEW-") {
            new = replace_mentions(&new, &mention, &number_of);
        }
        if new != *text {
            edits.insert(path.clone(), new);
        }
    }
    Ok(Plan { numbered, edits })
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

/// The rule numbers used on `origin/main` and on every other open branch of origin: the `N. **` lines of each one's `docs/rules.md`,
/// read with git only (one `git ls-remote --heads`, at most one `git fetch` of tips this clone lacks, each version of the file once), live
/// as `./dev check new-id` reads its ids, so a branch pushed a minute ago counts. Nothing is written. A remote that cannot be read, or a
/// scan in which not one rules file was read, is an error: a partial scan would hand out a taken number (ER-33). A branch that has no
/// rules file takes none; a `NEW-` placeholder holds none.
pub fn taken_numbers(exec: &dyn Exec, root: &Path) -> Result<BTreeSet<u32>, String> {
    let started = std::time::Instant::now();
    let branches = crate::check_ids::remote_branches(exec, root).map_err(|e| e.text())?;
    let remote = crate::check_ids::REMOTE;
    let mut tips: BTreeMap<String, String> = BTreeMap::new();
    for (sha, name) in &branches {
        tips.entry(sha.clone()).or_insert_with(|| format!("{remote}/{name}"));
    }
    if tips.len() > crate::check_ids::MAX_REFS {
        return Err(format!(
            "{} distinct branch tips on {remote}, more than the limit {}; delete merged branches and run it again",
            tips.len(),
            crate::check_ids::MAX_REFS
        ));
    }
    crate::check_ids::fetch_missing(exec, root, &tips).map_err(|e| e.text())?;
    let commits: Vec<&String> = tips.keys().collect();
    let versions = crate::check_ids::blobs_at(exec, root, &commits, RULES_FILE).map_err(|e| e.text())?;
    let wanted: Vec<&String> = versions.iter().collect();
    let texts = crate::check_ids::read_blobs(exec, root, &wanted).map_err(|e| e.text())?;
    if let Some(gone) = versions.iter().find(|id| !texts.contains_key(*id)) {
        return Err(format!(
            "git gave no text for {gone}, a version of {RULES_FILE}, so its numbers are not known"
        ));
    }
    if texts.is_empty() {
        return Err(format!(
            "no {RULES_FILE} could be read from any of {} branch tip(s) of {remote}, so the numbers other branches use are not known",
            tips.len()
        ));
    }
    let taken: BTreeSet<u32> = texts.values().flat_map(|t| numbered(t).into_keys()).collect();
    eprintln!(
        "rules number: read {} version(s) of {RULES_FILE} in {} distinct branch tip(s) of {remote} ({} branch(es)) in {} ms: {} number(s) taken, highest {}",
        texts.len(),
        tips.len(),
        branches.len(),
        started.elapsed().as_millis(),
        taken.len(),
        taken.iter().next_back().copied().unwrap_or(0)
    );
    Ok(taken)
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
        let unread = |e: std::io::Error| format!("{rel} cannot be read ({e}), so whether a rule's name stands in it is not known");
        match there(std::fs::metadata(&path)) {
            There::Yes(meta) if meta.is_file() && meta.len() <= MAX_FILE_BYTES => {}
            // Deleted and not committed yet, a folder, or too large.
            There::Yes(_) | There::No => continue,
            There::NotKnown(e) => return Err(unread(e)),
        }
        // A file that is no text holds no rule.
        if let Ok(text) = String::from_utf8(std::fs::read(&path).map_err(unread)?) {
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

/// Writes `plan` and what follows from it in the same files: the Rust files' format, and the rules that each app's documents hold as a copy.
pub fn write(exec: &dyn Exec, root: &Path, files: &BTreeMap<String, String>, plan: &Plan) -> Result<(), String> {
    apply(root, files, plan)?;
    format_rust(root, plan)?;
    copy_blocks(exec, root, files)
}

/// Writes the shared blocks of each app again (docs/generators.toml, `app-doc-blocks`). Each has the mark of the text it was copied from, so
/// a number in docs/rules.md leaves every copy outdated, also where the numbering put the same number into it.
fn copy_blocks(exec: &dyn Exec, root: &Path, files: &BTreeMap<String, String>) -> Result<(), String> {
    let apps: BTreeSet<&str> = files
        .iter()
        .filter(|(_, text)| text.lines().any(|l| l.starts_with("<!-- paddock:block ")))
        .filter_map(|(path, _)| path.strip_prefix("apps/")?.split('/').next())
        .collect();
    for app in apps {
        let folder = format!("apps/{app}");
        // per-item: `sync` takes one app, and there are seven
        let args = ["conformance/bin/paddock-conformance.mjs", "sync", "--app", app, "--root", &folder];
        let args = [&args[..], &["--paddock", ".", "--blocks-only", "--write"]].concat();
        exec.run("node", &args, root, None)
            .map_err(|e| format!("the shared blocks of {folder} are not written again: {}", e.message))?;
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

/// The `NEW-<slug>` placeholders of the rules file `text`, in its order.
pub fn placeholders(text: &str) -> Vec<String> {
    placeholder().captures_iter(text).map(|c| format!("NEW-{}", &c[1])).collect()
}

/// Whether the rules file of the tree at `root` holds a `NEW-<slug>` placeholder: the one question that decides whether numbering reads
/// the remote at all ([`number_tree`] asks it of the same text), for a caller that must take a lock only then.
pub fn has_placeholder(root: &Path) -> Result<bool, String> {
    match std::fs::read_to_string(root.join(RULES_FILE)) {
        Ok(t) => Ok(!placeholders(&t).is_empty()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("{RULES_FILE}: {e}")),
    }
}

/// Numbers the placeholders of the tree at `root` (the one function: `./dev rules number` and `./dev land` both call it): reads the tree,
/// the numbers other branches use ([`taken_numbers`]), plans and writes ([`write`]). `dry_run` writes nothing. Nothing to
/// number is an empty plan.
pub fn number_tree(exec: &dyn Exec, root: &Path, dry_run: bool) -> Result<(Plan, BTreeMap<String, String>), String> {
    let files = read_tree(root)?;
    let has_placeholder = files.get(RULES_FILE).is_some_and(|t| placeholder().is_match(t));
    // No placeholder, no need to read the remote.
    let taken = if has_placeholder {
        taken_numbers(exec, root)?
    } else {
        BTreeSet::new()
    };
    let plan = plan(&files, &taken)?;
    if !dry_run && !plan.numbered.is_empty() {
        write(exec, root, &files, &plan)?;
    }
    Ok((plan, files))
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
    let (plan, files) = number_tree(&crate::input_hash::Real, &root, dry_run).map_err(|e| {
        fail(e)
            .with_hint("Fix what it names (docs/rules.md, the network, or a rustfmt error: the files may be written), then run it again.")
    })?;
    let list: Vec<String> = plan.numbered.iter().map(|n| format!("NEW-{} -> {}", n.slug, n.number)).collect();
    let data = json!({ "numbered": list, "files": plan.edits.keys().collect::<Vec<_>>(), "dryRun": dry_run });
    if plan.numbered.is_empty() {
        // An earlier run may have stopped between the numbers and the copies.
        if !dry_run {
            copy_blocks(&crate::input_hash::Real, &root, &files).map_err(&fail)?;
        }
        return Ok(Report::new(data, "rules number: no NEW- rule in docs/rules.md; nothing to number."));
    }
    let text = format!(
        "rules number: {} rule(s), {} file(s)\n  {}",
        plan.numbered.len(),
        plan.edits.len(),
        list.join("\n  ")
    );
    if dry_run {
        return Ok(Report::new(data, format!("{text}\n(dry run: nothing written)")));
    }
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

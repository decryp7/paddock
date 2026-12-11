//! C104: a relative Markdown link in the rules and docs points at a file that exists. Rules name scripts, hooks and checklists by link; a
//! link to a file that was never built or was moved is a rule naming a mechanism that does not exist (ER-21, 2026-11-12).
//!
//! Reads docs/rules.md, AGENTS.md and docs/**/*.md under the checked root, and RULES.md of the engineering-playbook repository when it
//! sits beside the repository (`../engineering-playbook/RULES.md`); links in RULES.md resolve against that repository's root. Skips links
//! with a scheme, `#anchors`, absolute paths, fenced code and code spans. A folder target is fine. Dead links that existed when the check
//! was added sit in `conformance/baselines/C104.json` (`{file, target}`); it may only shrink: a listed link that works or is gone is a
//! warning to remove, and an entry the baseline at the merge base lacks is an error (the user may approve it, [`growth_approval`]).
//!
//! Second part (named mechanisms): in RULES.md, docs/rules.md and AGENTS.md a backticked `./dev <cmd>` (the top-level commands of
//! tools/paddock-dev/src/cli.rs), `.claude/hooks/*` or `scripts/*` path, and a C-number (a check file under conformance/src/checks, or
//! C100 and C170, or an id in `conformance.rust` of conformance/paddock.ci.json) must exist, unless its own clause says "planned". One
//! error per miss; today's misses sit in the baseline's `mentions` list, shrink-only like `links`. A root without docs/rules.md (an app
//! folder) is not checked.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C104-doc-links.mjs`, retired with decision 371): its answers are recorded in
//! `tests/fixtures/check/recorded/c104-*.json` and `tests/it/check_c104.rs` holds this check to them. A file the check needs and finds
//! listed or present (a doc, AGENTS.md, cli.rs, the contract, the baseline) that cannot be read is not measured (`Ctx::read_needed`), where
//! the JavaScript check skipped it; a baseline that is not JSON is "check broken" there as here. The JavaScript `--rules-md` option is gone from both hosts:
//! RULES.md is the sibling repository's file. The fences and lines of a document are split at `\n` only (a lone CR or U+2028 is
//! no line break here).

use super::baseline::{self, Growth};
use super::finding::Finding;
use super::growth_approval::{self, Standing};
use super::jsre::{is_js_space, rx};
use super::outcome::Outcome;
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::collections::HashSet;
use std::path::Path;
use std::sync::LazyLock;

const RULE: u32 = 40;
const BASELINE_PATH: &str = "conformance/baselines/C104.json";
/// The `./dev` checks (`CHECKS` in tools/paddock-dev/src/gates/checks.rs), not in conformance/src/checks.
const EXTRA_CHECK_IDS: [&str; 2] = ["C100", "C170"];
/// `conformance.rust`: the checks that only the Rust host has (pair P3, ADR 0022 amendment 2026-11-19).
const CONTRACT: &str = "conformance/paddock.ci.json";

static DEV_MENTION: LazyLock<Regex> = LazyLock::new(|| rx(r"`(\./dev [a-z][a-z-]*)[^`]*`"));
static PATH_MENTION: LazyLock<Regex> = LazyLock::new(|| rx(r"`((?:\.claude/hooks|scripts)/[^`\s*<>]+)`"));
static CHECK_MENTION: LazyLock<Regex> = LazyLock::new(|| rx(r"\bC(\d{2,3})\b"));
static PLANNED: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)\bplanned\b"));
static COMMAND_ENUM: LazyLock<Regex> = LazyLock::new(|| rx(r"enum Command \{([\s\S]*?)\n\}"));
static COMMAND_NAME: LazyLock<Regex> = LazyLock::new(|| rx(r#"^ {4}#\[command\([^\]]*\bname\s*=\s*"([^"]+)""#));
static VARIANT: LazyLock<Regex> = LazyLock::new(|| rx(r"^ {4}([A-Z][A-Za-z0-9_]*)\b"));
static CHECK_FILE: LazyLock<Regex> = LazyLock::new(|| rx(r"^conformance/src/checks/(C\d+)-"));
static CODE_SPAN: LazyLock<Regex> = LazyLock::new(|| rx(r"`[^`\n]+`"));
static LINK: LazyLock<Regex> = LazyLock::new(|| rx(r#"\[[^\]\n]*\]\(\s*<?([^)\s>]+)>?(?:\s+"[^"]*")?\s*\)"#));
static SCHEME: LazyLock<Regex> = LazyLock::new(|| rx(r"^[a-zA-Z][a-zA-Z0-9+.-]*:"));

/// Sentences of `text` as `(text, start)` (the byte offset of the first character): split at a full stop, colon, semicolon, `!` or `?`
/// before white space, and at blank lines.
fn sentences(text: &str) -> Vec<(&str, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (at, c) = chars[i];
        let mut matched = None; // (end of the match, i after it)
        if matches!(c, '.' | ';' | ':' | '!' | '?') && chars.get(i + 1).is_some_and(|&(_, n)| is_js_space(n)) {
            matched = Some((at + c.len_utf8(), i + 1));
        } else if c == '\n' {
            // `\n\s*\n`: the greedy run of white space gives back to its last line break.
            let mut last = None;
            let mut j = i + 1;
            while j < chars.len() && is_js_space(chars[j].1) {
                if chars[j].1 == '\n' {
                    last = Some(j);
                }
                j += 1;
            }
            if let Some(k) = last {
                matched = Some((chars[k].0 + 1, k + 1));
            }
        }
        match matched {
            Some((end, next)) => {
                out.push((&text[start..at + c.len_utf8()], start));
                start = end;
                i = next;
            }
            None => i += 1,
        }
    }
    out.push((&text[start..], start));
    out
}

fn kebab(name: &str) -> String {
    let mut out = String::new();
    let mut prev: Option<char> = None;
    for c in name.chars() {
        if c.is_ascii_uppercase() && prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit()) {
            out.push('-');
        }
        out.push(c.to_ascii_lowercase());
        prev = Some(c);
    }
    out
}

/// The top-level `./dev` command names of `enum Command` (kebab-case variant names, or `#[command(name = "...")]`), or `None` when cli.rs
/// has no such enum.
fn dev_commands(cli_rs: &str) -> Option<Vec<String>> {
    let body = COMMAND_ENUM.captures(cli_rs)?.get(1)?.as_str().to_string();
    let mut out = Vec::new();
    let mut name: Option<String> = None;
    for line in body.split('\n') {
        if let Some(n) = COMMAND_NAME.captures(line) {
            name = Some(n[1].to_string());
        }
        if let Some(v) = VARIANT.captures(line) {
            out.push(name.take().unwrap_or_else(|| kebab(&v[1])));
        }
    }
    Some(out)
}

/// Whether "planned" stands in the clause of the mention at `at` (`len` long): since the last `,` `;` `(` `)` before it, or in the 40
/// characters after it up to a `,` `;` or `)`.
fn planned_near(sentence: &str, at: usize, len: usize) -> bool {
    let before = &sentence[..at];
    let cut = before.rfind([',', ';', '(', ')']).map_or(0, |i| i + 1);
    if PLANNED.is_match(&before[cut..]) {
        return true;
    }
    let after: String = sentence.get(at + len..).unwrap_or("").chars().take(40).collect();
    let clause = after.split([';', ')', ',']).next().unwrap_or("");
    PLANNED.is_match(clause)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Dev,
    Path,
    Check,
}

/// The mechanisms a text names that are not "planned" in their own clause: `(token, kind, line)`, each token once.
fn named_mechanisms(text: &str) -> Vec<(String, Kind, usize)> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (sentence, start) in sentences(text) {
        let mut found: Vec<(String, Kind, usize)> = Vec::new();
        for m in DEV_MENTION.captures_iter(sentence) {
            found.push((m[1].to_string(), Kind::Dev, m.get(0).map_or(0, |g| g.start())));
        }
        for m in PATH_MENTION.captures_iter(sentence) {
            found.push((m[1].to_string(), Kind::Path, m.get(0).map_or(0, |g| g.start())));
        }
        for m in CHECK_MENTION.captures_iter(sentence) {
            found.push((format!("C{}", &m[1]), Kind::Check, m.get(0).map_or(0, |g| g.start())));
        }
        for (token, kind, at) in found {
            if planned_near(sentence, at, token.len()) || !seen.insert(token.clone()) {
                continue;
            }
            let line = text[..start + at].matches('\n').count() + 1;
            out.push((token, kind, line));
        }
    }
    out
}

/// `text` with fenced blocks and code spans blanked (newlines kept). A fence opens at a line starting with three backticks or three
/// tildes and closes at the next line starting with the same three; an unclosed one blanks nothing.
fn mask_code(text: &str) -> String {
    let blank = |s: &str| s.chars().map(|c| if c == '\n' { '\n' } else { ' ' }).collect::<String>();
    let lines: Vec<&str> = text.split('\n').collect();
    let mut kept: Vec<String> = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let opener = ["```", "~~~"].into_iter().find(|f| lines[i].starts_with(f));
        let closing = opener.and_then(|f| lines.iter().enumerate().skip(i + 1).find(|(_, l)| l.starts_with(f)).map(|(j, _)| j));
        match closing {
            Some(j) => {
                kept.extend(lines[i..=j].iter().map(|l| blank(l)));
                i = j + 1;
            }
            None => {
                kept.push(lines[i].to_string());
                i += 1;
            }
        }
    }
    CODE_SPAN
        .replace_all(&kept.join("\n"), |c: &regex::Captures| blank(&c[0]))
        .into_owned()
}

/// Percent-decoding as `decodeURIComponent` does it: `None` when a `%` is not followed by two hex digits or the bytes are not UTF-8.
fn decode_uri_component(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The relative link targets of a Markdown text: `(target, line)`, the fragment and query removed.
fn relative_links(text: &str) -> Vec<(String, usize)> {
    let masked = mask_code(text);
    let mut out = Vec::new();
    for m in LINK.captures_iter(&masked) {
        let mut t = m[1].to_string();
        if SCHEME.is_match(&t) || t.starts_with('#') || t.starts_with('/') {
            continue;
        }
        if let Some(i) = t.find(['#', '?']) {
            t.truncate(i);
        }
        if t.is_empty() {
            continue;
        }
        let t = decode_uri_component(&t).unwrap_or(t);
        let at = m.get(0).map_or(0, |g| g.start());
        out.push((t, masked[..at].matches('\n').count() + 1));
    }
    out
}

/// POSIX `path.normalize` of a relative path: `.` and empty parts dropped, `a/..` collapsed, a leading `..` kept.
fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." if parts.last().is_some_and(|l| *l != "..") => {
                parts.pop();
            }
            _ => parts.push(p),
        }
    }
    if parts.is_empty() { ".".to_string() } else { parts.join("/") }
}

fn dirname(file: &str) -> &str {
    file.rsplit_once('/').map_or(".", |(d, _)| d)
}

/// Whether `rel` exists below `repo` with exactly this case in every component; a path that leaves `repo` does not.
fn exists_in(repo: &Path, rel: &str) -> bool {
    let n = normalize(rel);
    !(n == ".." || n.starts_with("../")) && crate::pathfind::exists_exact(repo, &n)
}

/// A dead link or a missing named mechanism: `(file, what it names, line, the repository path it was looked for at, if it is one)`.
type Dead = (String, String, usize, Option<String>);

/// The paths of `candidates` that the commit HEAD has: in a sparse or partial checkout a target the repository has is not on disk, and
/// that is not a dead link. Empty when git cannot say (not a repository: a fixture folder), the stricter reading.
fn tracked_at_head(root: &Path, candidates: &[&str]) -> HashSet<String> {
    if candidates.is_empty() {
        return HashSet::new();
    }
    let mut args = vec!["ls-tree", "--name-only", "-z", "HEAD", "--"];
    args.extend(candidates);
    baseline::git(root, &args)
        .map(|t| t.split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect())
        .unwrap_or_default()
}

/// One entry of the baseline: a file and what it names.
type Entry = (String, String);

fn entries_of(json: &serde_json::Value, key: &str) -> Vec<Entry> {
    json.get(key)
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .map(|e| {
                    let s = |k: &str| e.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
                    (s("file"), s("target"))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Matches today's findings against the baseline's entries: `(fresh, stale)`. An entry is used once.
fn split(found: Vec<Dead>, listed: &[Entry]) -> (Vec<Dead>, Vec<Entry>) {
    let mut left: Vec<Entry> = listed.to_vec();
    let mut fresh = Vec::new();
    for d in found {
        match left.iter().position(|b| b.0 == d.0 && b.1 == d.1) {
            Some(i) => {
                left.remove(i);
            }
            None => fresh.push(d),
        }
    }
    (fresh, left)
}

/// The check.
pub struct C104;

impl C104 {
    fn answer(findings: Vec<Finding>, probes: usize, detail: String) -> CheckOutput {
        CheckOutput {
            findings,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition { met: true, detail },
        }
    }

    /// The growth of one baseline list against the merge base, as findings.
    fn growth(ctx: &Ctx, key: &str, list: &[Entry], out: &mut Vec<Finding>) {
        if list.is_empty() || ctx.is_in_memory() {
            return;
        }
        let of = |text: &str| -> Option<Vec<Entry>> {
            let j: serde_json::Value = serde_json::from_str(text).ok()?;
            Some(entries_of(&j, key))
        };
        let exact = |e: &Entry| format!("{}\0{}", e.0, e.1);
        // An entry follows its document's rename (not growth, ER-46).
        let rekey = |e: Entry, map: &baseline::Renames| -> Entry { (map.get(&e.0).cloned().unwrap_or(e.0), e.1) };
        match baseline::growth_following(ctx.root(), &ctx.base_ref(), BASELINE_PATH, list, &of, &exact, None, Some(&rekey)) {
            Growth::Unmeasured(why) => out.push(baseline::unmeasured_finding(
                ctx.in_ci(),
                "C104",
                RULE,
                BASELINE_PATH,
                "the baseline",
                &why,
            )),
            Growth::Added { added: 0, .. } => out.extend(growth_approval::stale_finding(ctx, "C104", RULE)),
            Growth::Added { base, fresh, .. } => match growth_approval::standing(ctx, "C104", &fresh) {
                Standing::Approved => {}
                Standing::Stands { detail, ask, severity } => {
                    for k in &fresh {
                        let (file, target) = k.split_once('\0').unwrap_or((k, ""));
                        out.push(growth_approval::at_severity(
                            Finding::error(
                                "C104",
                                RULE,
                                BASELINE_PATH,
                                1,
                                format!(
                                    "the baseline grew: `{target}` in {file} is not in the baseline at the merge base {}{detail}",
                                    &base[..base.len().min(9)]
                                ),
                                format!("Remove the entry and fix the text; growing the baseline needs the user's approval. {ask}"),
                            )
                            .as_base_growth(),
                            severity,
                        ));
                    }
                }
            },
        }
    }
}

impl Check for C104 {
    fn id(&self) -> &'static str {
        "C104"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "Relative links in rules and docs resolve"
    }

    fn mode(&self) -> super::Mode {
        super::Mode::Gate
    }

    fn scope(&self) -> super::CheckScope {
        super::CheckScope::Root
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "docs/rules.md",
                    "# Rules\n\nSee [the plan](plan.md) and [gone](missing.md#x).\n\n```\n[fenced](nothing.md)\n```\n\nUse `[span](nothing.md)` and [web](https://example.invalid/x).\n",
                ),
                ("docs/plan.md", "# Plan\n"),
            ],
            expect: vec![("docs/rules.md", 3)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        if !ctx.exists("docs/rules.md") {
            return CheckOutput::not_applicable("no docs/rules.md: not the Paddock root");
        }
        let docs: Vec<String> = ctx
            .files()
            .iter()
            .filter(|f| *f == "AGENTS.md" || *f == "docs/rules.md" || (f.starts_with("docs/") && f.ends_with(".md")))
            .cloned()
            .collect();
        let rules_md = (!ctx.is_in_memory()).then(|| ctx.root().join("..").join("engineering-playbook").join("RULES.md"));
        let rules_text = rules_md.as_ref().filter(|p| p.exists()).map(|p| std::fs::read_to_string(p).ok());
        let rules_read: Option<&String> = rules_text.as_ref().and_then(|t| t.as_ref());
        let rules_repo = rules_md
            .as_ref()
            .filter(|_| rules_read.is_some())
            .and_then(|p| p.parent().map(Path::to_path_buf));

        let mut dead: Vec<Dead> = Vec::new();
        for file in &docs {
            let Ok(text) = ctx.read_needed(file) else { continue };
            for (target, line) in relative_links(&text) {
                let at = normalize(&format!("{}/{target}", dirname(file)));
                if at == ".." || at.starts_with("../") || !ctx.exists(&at) {
                    dead.push((file.clone(), target, line, Some(at)));
                }
            }
        }
        if let (Some(text), Some(repo)) = (rules_read, rules_repo.as_ref()) {
            for (target, line) in relative_links(text) {
                if !exists_in(repo, &target) {
                    dead.push(("RULES.md".to_string(), target, line, None));
                }
            }
        }

        // What the named mechanisms are checked against; a file that is there and cannot be read is not measured.
        let read_if_present =
            |rel: &str| -> Option<String> { ctx.exists(rel).then(|| ctx.read_needed(rel).ok().map(|t| t.to_string())).flatten() };
        let commands = read_if_present("tools/paddock-dev/src/cli.rs").and_then(|c| dev_commands(&c));
        let rust_ids: Vec<String> = read_if_present(CONTRACT)
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|j| j.get("conformance")?.get("rust")?.as_array().cloned())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str())
                    .filter(|id| id.starts_with('C') && id.len() > 1 && id[1..].bytes().all(|b| b.is_ascii_digit()))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let mut check_ids: HashSet<String> = EXTRA_CHECK_IDS.iter().map(|s| s.to_string()).collect();
        check_ids.extend(rust_ids.iter().cloned());
        check_ids.extend(ctx.files().iter().filter_map(|f| CHECK_FILE.captures(f).map(|c| c[1].to_string())));
        let have_checks = check_ids.len() > EXTRA_CHECK_IDS.len() + rust_ids.len();
        let present = |rel: &str| ctx.exists(rel) || rules_repo.as_ref().is_some_and(|r| exists_in(r, rel));

        let mut named: Vec<(&str, String)> = Vec::new();
        for f in ["AGENTS.md", "docs/rules.md"] {
            if let Some(t) = read_if_present(f) {
                named.push((f, t));
            }
        }
        if let Some(t) = rules_read {
            named.push(("RULES.md", t.clone()));
        }
        let mut missing: Vec<Dead> = Vec::new();
        for (file, text) in &named {
            for (token, kind, line) in named_mechanisms(text) {
                let ok = match kind {
                    Kind::Path => present(&token),
                    Kind::Check => !have_checks || check_ids.contains(&token),
                    Kind::Dev => commands.as_ref().is_none_or(|c| c.iter().any(|n| n == &token[6..])),
                };
                if !ok {
                    let at = (kind == Kind::Path && *file != "RULES.md").then(|| normalize(&token));
                    missing.push((file.to_string(), token, line, at));
                }
            }
        }

        let mut out = Vec::new();
        // A target that is not on disk but is in this commit is a sparse checkout's gap, not a dead link: not measured (ER-33).
        let mut unchecked: Vec<(String, String, usize)> = Vec::new();
        if !ctx.is_in_memory() {
            let wanted: Vec<&str> = dead.iter().chain(missing.iter()).filter_map(|d| d.3.as_deref()).collect();
            let have = tracked_at_head(ctx.root(), &wanted);
            let mut keep = |list: &mut Vec<Dead>| {
                list.retain(|d| {
                    let there = d.3.as_deref().is_some_and(|p| have.contains(p));
                    if there {
                        unchecked.push((d.0.clone(), d.1.clone(), d.2));
                    }
                    !there
                });
            };
            keep(&mut dead);
            keep(&mut missing);
        }
        if let Some((file, target, line)) = unchecked.first() {
            out.push(Finding::warn(
                "C104",
                RULE,
                file,
                *line,
                format!(
                    "not measured: {} target(s) are in this commit but not checked out here (a sparse checkout), so their links and names were not judged; first: `{target}` in {file}:{line}",
                    unchecked.len()
                ),
                "Run the check in a full checkout: CI's Linux job and `./dev check --pre-push` do.",
            ));
        }
        // ER-33: RULES.md is a second repository; when it was not read, nothing was measured for it (CI has no copy beside the repo).
        let skip_rules = rules_read.is_none() && !ctx.is_in_memory();
        if skip_rules {
            out.push(Finding::warn(
                "C104",
                RULE,
                "RULES.md",
                1,
                "RULES.md: not measured (the file was not found or not readable, so its links and named mechanisms were not checked)",
                "Check out engineering-playbook beside this repository (as ../engineering-playbook).",
            ));
        }
        let (mut base_links, mut base_mentions) = (Vec::new(), Vec::new());
        if ctx.exists(BASELINE_PATH) {
            let Ok(raw) = ctx.read_needed(BASELINE_PATH) else {
                return Self::answer(
                    out,
                    docs.len(),
                    "the baseline could not be read (reported as not measured)".to_string(),
                );
            };
            if !raw.is_empty() {
                match serde_json::from_str::<serde_json::Value>(&raw) {
                    Ok(j) => {
                        base_links = entries_of(&j, "links");
                        base_mentions = entries_of(&j, "mentions");
                    }
                    Err(e) => {
                        out.push(
                            Finding::error(
                                "C104",
                                RULE,
                                BASELINE_PATH,
                                1,
                                format!("check broken: the baseline is not JSON ({e})"),
                                "Fix the file; it is a list of {file, target} entries under `links` and `mentions`.",
                            )
                            .unwaivable()
                            .with_outcome(Outcome::CheckBroken),
                        );
                        return Self::answer(out, docs.len(), "the baseline is not JSON (reported as check broken)".to_string());
                    }
                }
            }
        }
        let measured = |list: Vec<Entry>| -> Vec<Entry> { list.into_iter().filter(|e| !(skip_rules && e.0 == "RULES.md")).collect() };
        let (base_links, base_mentions) = (measured(base_links), measured(base_mentions));
        let (links_fresh, links_stale) = split(dead, &base_links);
        let (mentions_fresh, mentions_stale) = split(missing, &base_mentions);
        for (file, target, line, _) in links_fresh {
            out.push(Finding::error(
                "C104",
                RULE,
                &file,
                line,
                format!("{file}:{line}: the link target `{target}` does not exist in this tree"),
                "Fix the path, build the file the text names, or reword the sentence so it does not name a file that is not there (the baseline only shrinks).",
            ));
        }
        for (file, target, line, _) in mentions_fresh {
            out.push(Finding::error(
                "C104",
                RULE,
                &file,
                line,
                format!("{file}:{line}: `{target}` is named but does not exist in this tree and its clause does not say \"planned\""),
                "Build it, correct the name, or write \"planned\" in the same clause (the baseline only shrinks).",
            ));
        }
        for (file, target) in mentions_stale {
            out.push(Finding::warn(
                "C104",
                RULE,
                &file,
                1,
                format!(
                    "{BASELINE_PATH} lists `{target}` as named but missing, and it now exists or is gone; the baseline may only shrink"
                ),
                "Remove the entry from the baseline.",
            ));
        }
        for (file, target) in links_stale {
            out.push(Finding::warn(
                "C104",
                RULE,
                &file,
                1,
                format!("{BASELINE_PATH} lists a dead link to `{target}` that now works or is gone; the baseline may only shrink"),
                "Remove the entry from the baseline.",
            ));
        }
        // Shrink-only against the merge base with the target branch, one list at a time.
        Self::growth(ctx, "links", &base_links, &mut out);
        Self::growth(ctx, "mentions", &base_mentions, &mut out);
        Self::answer(out, docs.len(), format!("{} documents read", docs.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_split_at_punctuation_before_white_space_and_at_blank_lines() {
        let texts: Vec<&str> = sentences("One. Two;three: four\n\n\nFive").into_iter().map(|(t, _)| t).collect();
        assert_eq!(texts, ["One.", " Two;three:", " four\n", "Five"]);
        assert_eq!(sentences("a.b").len(), 1);
    }

    #[test]
    fn code_is_masked_and_links_found_with_their_lines() {
        let text = "[a](x.md)\n```\n[b](y.md)\n```\n`[c](z.md)` [d](dir/w.md#frag) [e](https://h/x) [f](#top) [g](/abs) [h](a%20b.md)\n~~~\n[i](open.md)\n";
        let links = relative_links(text);
        assert_eq!(
            links,
            [
                ("x.md".to_string(), 1),
                ("dir/w.md".to_string(), 5),
                ("a b.md".to_string(), 5),
                ("open.md".to_string(), 7)
            ]
        );
    }

    #[test]
    fn paths_normalize_like_posix_and_never_leave_the_root() {
        assert_eq!(normalize("./docs/../a/./b/"), "a/b");
        assert_eq!(normalize("../x"), "../x");
        assert_eq!(normalize("a/../.."), "..");
        assert_eq!(dirname("AGENTS.md"), ".");
        assert_eq!(dirname("docs/adr/x.md"), "docs/adr");
    }

    #[test]
    fn a_mention_is_planned_in_its_own_clause_only() {
        let m = named_mechanisms("Run `./dev gone` now, and `./dev later` (planned). See C999, and C998 planned.");
        let tokens: Vec<&str> = m.iter().map(|(t, _, _)| t.as_str()).collect();
        assert_eq!(tokens, ["./dev gone", "C999"]);
    }

    #[test]
    fn dev_commands_come_from_the_enum_in_kebab_case_or_their_own_name() {
        let cli = "enum Command {\n    /// doc\n    WorktreeAdd,\n    #[command(name = \"ci\")]\n    Ci,\n    Check2x,\n}\n";
        assert_eq!(dev_commands(cli).unwrap(), ["worktree-add", "ci", "check2x"]);
        assert!(dev_commands("struct X;").is_none());
    }
}

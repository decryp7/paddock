//! C85 (ADR 0052 §1.4, WP-A4; report-only: warnings, `--strict C85` makes them errors): every user-facing feature of an app is a row
//! of `apps/<app>/features.toml`, and each row names the real-engine test that exercises it and, where it depends on a platform, a
//! vm-smoke step for each OS. A source check: nothing is built or run. The port of `conformance/src/checks/C85-features-register.mjs`.
//!
//! Row: `[[feature]] id title surfaces wires platforms tests = { tauri, vm, outcome, layout }`, with the extensions ADR 0052 does not
//! spell out yet: `owed` with `owed_why` and `owed_until` (a tag `<app>-vX.Y.Z` that does not exist yet and is no later than the next
//! release line, or a real date at most 60 days after the commit that wrote the entry, `git blame`; today where git cannot say), `na`
//! with `na_why` (outcome and layout only; `tauri` is never not-applicable), `privileged:` wires, `settings:` surfaces,
//! `supporting` tests (looked up, never counted), `[[unlisted]]` surfaces (capped, default 5) and `wiring.toml`'s `[[unwired]]`.
//! In a release run (`--version`) the owed findings are still warnings: C85 never blocks a tag (ADR 0052 amendment, user 2026-11-12).
//!
//! What it reads, from the shell app layout (a source it cannot find is "not measured", a reader that finds nothing in a file that
//! exists is "check broken"; both are unwaivable errors, ER-33): routes from `shell/nav.ts`, dialogs from the generated
//! `dialog-contracts.ts` (compared both ways with `contributions.ts`), Settings pages from `contributions.ts`, job kinds from
//! `src-tauri/src/app_commands.rs` outside `#[cfg(test)]` items, request kinds from the generated `app-commands.ts`. Panes, tray
//! popovers and widget kinds are checked for their spelling only (docs/gates.toml records that gap).

use super::finding::Finding;
use super::jsre::{DOT, LineIndex, is_js_space, rx, trim};
use super::outcome::Outcome;
use super::record::Precondition;
use super::util::mini_toml::{self, Row};
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::LazyLock;

const ID: &str = "C85";
const RULE: u32 = 0;
const OS: [&str; 3] = ["macos", "windows", "linux"];
const DEFAULT_UNLISTED_CAP: i64 = 5;
const MAX_DATE_AHEAD_DAYS: i64 = 60;
const TEST_KINDS: [&str; 3] = ["tauri", "outcome", "layout"];
const NA_KINDS: [&str; 2] = ["outcome", "layout"];
const FILE: &str = "features.toml";
/// The surface kinds a row may name (ADR 0052 §3.3's list).
pub const SURFACE_KINDS: [&str; 8] = ["route", "dialog", "settings", "job", "pane", "tray", "widget", "http"];
/// The wire kinds (the app's wires, §1.1).
pub const WIRE_KINDS: [&str; 5] = ["app-command", "app-agent", "agent-helper", "plugin", "privileged"];
/// How long a `git tag` or `git blame` may take.
const GIT_LIMIT: std::time::Duration = std::time::Duration::from_secs(20);

fn w(file: &str, line: usize, message: impl Into<String>, fix: impl Into<String>) -> Finding {
    Finding::warn(ID, RULE, file, line, message, fix)
}

fn not_measured(file: &str, line: usize, message: impl Into<String>, fix: impl Into<String>) -> Finding {
    Finding::error(ID, RULE, file, line, message, fix)
        .unwaivable()
        .with_outcome(Outcome::NotMeasured)
}

fn broken(file: &str, line: usize, message: impl Into<String>, fix: impl Into<String>) -> Finding {
    Finding::error(ID, RULE, file, line, message, fix)
        .unwaivable()
        .with_outcome(Outcome::CheckBroken)
}

/// JavaScript's `Array.isArray(v) && v.every(x => typeof x === 'string')`.
fn strings(v: Option<&Value>) -> Option<Vec<String>> {
    v?.as_array()?.iter().map(|x| x.as_str().map(str::to_string)).collect()
}

fn kind_of(name: &str) -> &str {
    name.find(':').map_or("", |i| &name[..i])
}

/// A name found in a source and its 1-based line.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// `kind:name`.
    pub name: String,
    /// Its line.
    pub line: usize,
}

/// The names `re` captures in `text` from byte `from` on, in order and without repeats, each with its line.
fn captures(text: &str, re: &Regex, from: usize) -> Vec<Found> {
    let lines = LineIndex::new(text);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for m in re.captures_iter(&text[from..]) {
        let name = m[1].to_string();
        if seen.insert(name.clone()) {
            out.push(Found {
                name,
                line: lines.line(from + m.get(0).map_or(0, |g| g.start())),
            });
        }
    }
    out
}

/// The index just past the `{ ... }` block that starts at or after `i` (skipping strings, comments and char literals), or the length
/// when it never closes.
fn block_end(t: &[char], i: usize) -> usize {
    let mut depth = 0i64;
    let mut j = i;
    while j < t.len() {
        let c = t[j];
        let at = |k: usize| t.get(k).copied();
        if c == '"' {
            j += 1;
            while j < t.len() && t[j] != '"' {
                if t[j] == '\\' {
                    j += 1;
                }
                j += 1;
            }
        } else if c == '/' && at(j + 1) == Some('/') {
            while j < t.len() && t[j] != '\n' {
                j += 1;
            }
        } else if c == '/' && at(j + 1) == Some('*') {
            match (j + 2..t.len().saturating_sub(1)).find(|&k| t[k] == '*' && t[k + 1] == '/') {
                Some(k) => j = k + 1,
                None => return t.len(),
            }
        } else if c == '\'' && at(j + 2) == Some('\'') {
            j += 2;
        } else if c == '\'' && at(j + 1) == Some('\\') && at(j + 3) == Some('\'') {
            j += 3;
        } else if c == '{' {
            depth += 1;
        } else if c == '}' {
            depth -= 1;
            if depth == 0 {
                return j + 1;
            }
        }
        j += 1;
    }
    t.len()
}

/// The Rust source with every `#[cfg(test)]` item blanked (spaces; newlines kept so lines stay true): test items are not features.
pub fn rust_production(text: &str) -> String {
    const ATTR: &str = "#[cfg(test)]";
    let t: Vec<char> = text.chars().collect();
    let attr: Vec<char> = ATTR.chars().collect();
    let mut out = t.clone();
    let mut at = 0;
    let mut line_start = 0;
    while line_start <= t.len() {
        let mut k = line_start;
        while k < t.len() && (t[k] == ' ' || t[k] == '\t') {
            k += 1;
        }
        if line_start >= at && t.len() >= k + attr.len() && t[k..k + attr.len()] == attr[..] {
            let mut i = k + attr.len();
            // Further attributes, then the item: up to its `;` or through its `{ }` block.
            loop {
                let window = &t[i..(i + 400).min(t.len())];
                let mut p = 0;
                while p < window.len() && is_js_space(window[p]) {
                    p += 1;
                }
                if window.get(p) != Some(&'#') || window.get(p + 1) != Some(&'[') {
                    break;
                }
                match window[p + 2..].iter().position(|c| *c == ']') {
                    Some(close) => i += p + 2 + close + 1,
                    None => break,
                }
            }
            let brace = t[i..].iter().position(|c| *c == '{').map(|p| p + i);
            let semi = t[i..].iter().position(|c| *c == ';').map(|p| p + i);
            let end = match (brace, semi) {
                (None, None) => t.len(),
                (None, Some(s)) => s + 1,
                (Some(b), Some(s)) if s < b => s + 1,
                (Some(b), _) => block_end(&t, b),
            };
            for c in out.iter_mut().take(end).skip(line_start) {
                if *c != '\n' {
                    *c = ' ';
                }
            }
            // The blanked text keeps the indentation's characters as spaces too, as the JavaScript `slice(m.index)` did.
            at = end;
        }
        match t[line_start..].iter().position(|c| *c == '\n') {
            Some(p) => line_start += p + 1,
            None => break,
        }
    }
    out.into_iter().collect()
}

/// Reads the names of one kind from a source's text.
type Reader = fn(&str) -> Vec<Found>;

/// One source the app's surfaces are read from.
struct Source {
    kind: &'static str,
    file: String,
    ids: Reader,
    cross: Option<(String, Reader)>,
}

fn tag(kind: &str, list: Vec<Found>) -> Vec<Found> {
    list.into_iter()
        .map(|f| Found {
            name: format!("{kind}:{}", f.name),
            line: f.line,
        })
        .collect()
}

static NAV_ID: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^\s*\{\s*id:\s*'([A-Za-z0-9_-]+)'"));
static DIALOG_ID: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^ {2}'([A-Za-z0-9_.-]+)':\s*\{"));
static DIALOG_CONTRACT: LazyLock<Regex> = LazyLock::new(|| rx(r"DIALOG_CONTRACTS\['([A-Za-z0-9_.-]+)'\]"));
static SETTINGS_PAGE: LazyLock<Regex> = LazyLock::new(|| rx(r"defineSettingsPage\(\{\s*id:\s*'([A-Za-z0-9_.-]+)'"));
static JOB_SPEC: LazyLock<Regex> = LazyLock::new(|| rx(r#"\b(?:os_prompt_)?spec\(\s*"([A-Za-z0-9_-]+)""#));
static JOB_STRUCT: LazyLock<Regex> = LazyLock::new(|| rx(r#"\bJobSpec\s*\{\s*kind:\s*"([A-Za-z0-9_-]+)""#));
static APP_COMMAND: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^\s{2}([a-z][a-z0-9_]*):\s*\{\s*kind:"));

fn routes(t: &str) -> Vec<Found> {
    match t.find("NAV") {
        None => Vec::new(),
        Some(nav) => captures(t, &NAV_ID, nav)
            .into_iter()
            .map(|f| Found {
                name: format!("route:/{}", f.name),
                line: f.line,
            })
            .collect(),
    }
}

fn jobs(t: &str) -> Vec<Found> {
    let prod = rust_production(t);
    // A JavaScript Map keyed by name: the first one's place, the last one's line, then sorted by line.
    let mut order: Vec<Found> = Vec::new();
    for f in captures(&prod, &JOB_SPEC, 0).into_iter().chain(captures(&prod, &JOB_STRUCT, 0)) {
        match order.iter_mut().find(|x| x.name == f.name) {
            Some(x) => x.line = f.line,
            None => order.push(f),
        }
    }
    order.sort_by_key(|f| f.line);
    tag("job", order)
}

/// Where each surface kind is read, and how; a kind with a `cross` list is compared with it, both ways.
fn sources(app_dir: &str) -> Vec<Source> {
    let contributions = format!("{app_dir}/src/app/shell/contributions.ts");
    vec![
        Source {
            kind: "route",
            file: format!("{app_dir}/src/app/shell/nav.ts"),
            ids: routes,
            cross: None,
        },
        Source {
            kind: "dialog",
            file: format!("{app_dir}/src/app/generated/dialog-contracts.ts"),
            ids: |t| tag("dialog", captures(t, &DIALOG_ID, 0)),
            cross: Some((contributions.clone(), |t| tag("dialog", captures(t, &DIALOG_CONTRACT, 0)))),
        },
        Source {
            kind: "settings",
            file: contributions,
            ids: |t| tag("settings", captures(t, &SETTINGS_PAGE, 0)),
            cross: None,
        },
        Source {
            kind: "job",
            file: format!("{app_dir}/src-tauri/src/app_commands.rs"),
            ids: jobs,
            cross: None,
        },
        Source {
            kind: "app-command",
            file: format!("{app_dir}/src/app/generated/app-commands.ts"),
            ids: |t| tag("app-command", captures(t, &APP_COMMAND, 0)),
            cross: None,
        },
    ]
}

static RUST_TITLE: LazyLock<Regex> = LazyLock::new(|| rx(r"^[A-Za-z_]\w*$"));
static BLOCK_COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(r"(?s)/\*.*?\*/"));
static LINE_COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"(?m)^[ \t]*//{DOT}*$")));
static TEST_FILE: LazyLock<Regex> = LazyLock::new(|| rx(r"\.(ts|tsx|js|mjs)$"));

/// The title as a pattern: special characters escaped, and a quote may be written escaped (`\'`).
fn escape_title(title: &str) -> String {
    regex::escape(title)
        .chars()
        .map(|c| {
            if matches!(c, '\'' | '"' | '`') {
                format!("\\\\?{c}")
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// Whether a test call matching `re` stands on its own: not after a word character, `$`, `.` or a quote (JavaScript's lookbehind).
fn standalone_match(code: &str, re: &Regex) -> bool {
    re.find_iter(code).any(|m| {
        !code[..m.start()]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || "_$.'\"`".contains(c))
    })
}

/// Whether a `path#title` test exists, read through `read`: `Ok(())`, or why not. A TypeScript title is the start of a `test(` or
/// `it(` call's first argument (`.only` too), and a `.skip` or `.fixme` one does not count; a Rust title is a `fn` under a
/// `#[test]`-style attribute. A file type it cannot read is refused, never waved through.
pub fn test_exists(spec: &str, read: &dyn Fn(&str) -> Option<String>) -> Result<(), String> {
    let (path, title) = spec.split_once('#').unwrap_or((spec, ""));
    if path.is_empty() || title.is_empty() {
        return Err("it must be written path#title".into());
    }
    let Some(text) = read(path) else {
        return Err(format!("{path} does not exist"));
    };
    if path.ends_with(".rs") {
        if !RUST_TITLE.is_match(title) {
            return Err(format!("{path}#{title}: a Rust test is named by its fn name"));
        }
        let re = rx(&format!(
            r"#\[[A-Za-z0-9_:]*test\b[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*(?:pub\s+)?(?:async\s+)?fn\s+{title}\b"
        ));
        return if re.is_match(&text) {
            Ok(())
        } else {
            Err(format!("{path} has no test titled \"{title}\""))
        };
    }
    if !TEST_FILE.is_match(path) {
        return Err(format!("{path} is not a file type C85 can read tests in (.ts, .rs)"));
    }
    // Comments are not tests, and neither is a call named inside a string or after a dot (`foo.test(`).
    let code = BLOCK_COMMENT.replace_all(&text, |c: &regex::Captures| {
        c[0].chars().map(|ch| if ch == '\n' { '\n' } else { ' ' }).collect::<String>()
    });
    let code = LINE_COMMENT.replace_all(&code, "");
    let t = escape_title(title);
    let live = rx(&format!(r#"\b(?:test|it)(?:\.only)?\(\s*['"`]{t}"#));
    if standalone_match(&code, &live) {
        return Ok(());
    }
    let skipped = rx(&format!(r#"\b(?:test|it)\.(?:skip|fixme)\(\s*['"`]{t}"#));
    if standalone_match(&code, &skipped) {
        return Err(format!("{path} has the test \"{title}\" but it is skipped (.skip or .fixme)"));
    }
    Err(format!("{path} has no test titled \"{title}\""))
}

static VM_ROW: LazyLock<Regex> = LazyLock::new(|| rx(r"\brow\(\s*'([A-Za-z0-9_:-]+)'"));

/// The step ids of `scripts/vm-smoke/manifest.mjs` (`row('<id>', ...)`).
pub fn vm_step_ids(manifest: &str) -> HashSet<String> {
    VM_ROW.captures_iter(manifest).map(|m| m[1].to_string()).collect()
}

/// `<app>-vX.Y.Z` as its three numbers.
fn tag_parts(app: &str, tag: &str) -> Option<[u64; 3]> {
    let rest = tag.strip_prefix(app)?.strip_prefix("-v")?;
    let parts: Vec<&str> = rest.split('.').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    Some([parts[0].parse().ok()?, parts[1].parse().ok()?, parts[2].parse().ok()?])
}

fn version_text(v: [u64; 3]) -> String {
    format!("{}.{}.{}", v[0], v[1], v[2])
}

/// A real calendar date `YYYY-MM-DD` (month 13 and 30 February are not dates).
pub fn parse_date(s: &str) -> Option<jiff::civil::Date> {
    let b = s.as_bytes();
    let shape = b.len() == 10 && b[4] == b'-' && b[7] == b'-' && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
    if !shape {
        return None;
    }
    let d: jiff::civil::Date = s.parse().ok()?;
    (d.to_string() == s).then_some(d)
}

/// Why an `owed_until` is not open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UntilKind {
    /// Not a tag or date, or not a real date.
    Bad,
    /// The tag exists or the date is today or past.
    Reached,
    /// Past the next release line, or more than 60 days.
    TooFar,
    /// No tags to compare with.
    NotMeasured,
}

/// Whether an `owed_until` is bounded and still open: `Ok(())`, or why not. `tags` is the app's existing release tags (`None` when git
/// could not say), `today` the run's date, `since` the date the entry was written (the 60 days count from it; `today` when unknown).
pub fn until_state(
    until: Option<&Value>,
    app: &str,
    today: jiff::civil::Date,
    tags: Option<&[String]>,
    since: Option<jiff::Timestamp>,
) -> Result<(), (UntilKind, String)> {
    let until = match until.and_then(Value::as_str) {
        Some(u) if !u.is_empty() => u,
        _ => return Err((UntilKind::Bad, "it names no `owed_until`".into())),
    };
    if let Some(tag) = tag_parts(app, until) {
        let have: Vec<[u64; 3]> = tags.unwrap_or_default().iter().filter_map(|t| tag_parts(app, t)).collect();
        let Some(latest) = have.iter().copied().max() else {
            return Err((
                UntilKind::NotMeasured,
                format!("the existing {app}-v* tags are not known, so `owed_until` {until} cannot be checked"),
            ));
        };
        if tags.unwrap_or_default().iter().any(|t| t == until) || tag <= latest {
            return Err((
                UntilKind::Reached,
                format!(
                    "`owed_until` {until} is not past the latest tag {app}-v{}: its tests were due",
                    version_text(latest)
                ),
            ));
        }
        let limit = [latest[0], latest[1] + 1, 0];
        if tag > limit {
            return Err((
                UntilKind::TooFar,
                format!(
                    "`owed_until` {until} is past the next release line ({app}-v{})",
                    version_text(limit)
                ),
            ));
        }
        return Ok(());
    }
    let shape = until.len() == 10
        && until
            .bytes()
            .enumerate()
            .all(|(i, c)| if i == 4 || i == 7 { c == b'-' } else { c.is_ascii_digit() });
    if !shape {
        return Err((
            UntilKind::Bad,
            format!("`owed_until` \"{until}\" is neither {app}-vX.Y.Z nor a date (YYYY-MM-DD)"),
        ));
    }
    if parse_date(until).is_none() {
        return Err((UntilKind::Bad, format!("`owed_until` \"{until}\" is not a real date")));
    }
    let today_text = today.to_string();
    if until < today_text.as_str() {
        return Err((UntilKind::Reached, format!("`owed_until` {until} has passed")));
    }
    if until == today_text {
        return Err((UntilKind::Reached, format!("`owed_until` {until} is today: its tests are due")));
    }
    let utc = jiff::tz::TimeZone::UTC;
    let (since_day, since_seconds) = match since {
        Some(t) => (t.to_zoned(utc.clone()).date(), t.as_second()),
        None => (today, today.to_zoned(utc.clone()).map_or(0, |z| z.timestamp().as_second())),
    };
    let limit = jiff::Timestamp::from_second(since_seconds + MAX_DATE_AHEAD_DAYS * 86_400)
        .map_or_else(|_| today_text.clone(), |t| t.to_zoned(utc).date().to_string());
    if until > limit.as_str() {
        return Err((
            UntilKind::TooFar,
            format!("`owed_until` {until} is more than {MAX_DATE_AHEAD_DAYS} days after the entry was written ({since_day})"),
        ));
    }
    Ok(())
}

/// The owed count and the nearest expiry of a register, for the job summary (ADR 0052 §1.1).
pub fn owed_summary(features: &[Row], app: &str) -> String {
    let mut tests = 0;
    let mut rows = HashSet::new();
    let mut dates: Vec<String> = Vec::new();
    let mut tag_list: Vec<String> = Vec::new();
    for f in features {
        let owed = strings(f.keys.get("owed")).unwrap_or_default();
        if owed.is_empty() {
            continue;
        }
        tests += owed.len();
        rows.insert(f.keys.get("id").map(|v| v.to_string()).unwrap_or_default());
        if let Some(u) = f.keys.get("owed_until").and_then(Value::as_str) {
            if tag_parts(app, u).is_some() {
                tag_list.push(u.to_string());
            } else if parse_date(u).is_some() {
                dates.push(u.to_string());
            }
        }
    }
    let mut nearest = Vec::new();
    if let Some(d) = dates.iter().min() {
        nearest.push(d.clone());
    }
    if let Some(t) = tag_list.iter().min_by_key(|t| tag_parts(app, t)) {
        nearest.push(t.clone());
    }
    format!(
        "C85 {app}: owed {tests} tests on {} features; nearest expiry: {}; not measured: panes, tray popovers, widget kinds",
        rows.len(),
        if nearest.is_empty() {
            "none".to_string()
        } else {
            nearest.join(", ")
        }
    )
}

fn privileged(wires: &[String]) -> bool {
    wires.iter().any(|x| x.starts_with("agent-helper:") || x.starts_with("privileged:"))
}

/// JavaScript's `String(v)` for a template.
fn js_text(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// An insertion-ordered set of names (a JavaScript `Set`).
#[derive(Default)]
struct Names(Vec<String>, HashSet<String>);

impl Names {
    fn add(&mut self, s: &str) {
        if self.1.insert(s.to_string()) {
            self.0.push(s.to_string());
        }
    }
    fn has(&self, s: &str) -> bool {
        self.1.contains(s)
    }
}

/// What `wiring.toml` adds: its `[[unwired]]` rows and `[caps] unlisted`.
#[derive(Default)]
pub struct Caps {
    /// The `[[unwired]]` rows.
    pub unwired: Vec<Row>,
    /// `[caps] unlisted`, when set.
    pub unlisted: Option<Value>,
}

/// The inputs of [`judge`].
pub struct Judge<'a> {
    /// The app's name.
    pub app: &'a str,
    /// The app's UI folder.
    pub app_dir: &'a str,
    /// Reads a file of the app.
    pub read: &'a dyn Fn(&str) -> Option<String>,
    /// The run's date.
    pub today: jiff::civil::Date,
    /// `scripts/vm-smoke/manifest.mjs`, when read.
    pub vm_manifest: Option<&'a str>,
    /// What wiring.toml says.
    pub caps: Caps,
    /// The app's release tags, when known.
    pub tags: Option<Vec<String>>,
    /// When the line of features.toml was written, when known.
    pub since: &'a dyn Fn(usize) -> Option<jiff::Timestamp>,
    /// A release run (`--version`).
    pub release: bool,
}

/// Judges the register against what the app has: the findings.
pub fn judge(j: &Judge) -> Vec<Finding> {
    let mut out = Vec::new();
    let Some(text) = (j.read)(FILE) else {
        return vec![w(
            FILE,
            1,
            format!(
                "{} has no features.toml: none of its features says which real-engine test covers it (ADR 0052 §1.4)",
                j.app
            ),
            "Add apps/<app>/features.toml with one [[feature]] row per user-facing feature (see apps/pitwall/features.toml).",
        )];
    };
    let parsed = mini_toml::parse(&text, &mut 0);
    for p in &parsed.problems {
        out.push(w(
            FILE,
            p.line,
            format!("features.toml: {}", p.message),
            "Fix the line; the reader supports strings, arrays, inline tables, integers and booleans.",
        ));
    }
    let features = parsed.rows("feature");
    let unlisted = parsed.rows("unlisted");
    if features.is_empty() {
        out.push(w(
            FILE,
            1,
            "features.toml has no [[feature]] row",
            "Add the app's features, one row each.",
        ));
    }
    let release = j.release;
    let owed_finding = |line: usize, message: String, fix: &str| {
        w(
            FILE,
            line,
            if release {
                format!("{message} (reported at the release; it does not block the tag)")
            } else {
                message
            },
            fix,
        )
    };
    let text_lines: Vec<&str> = text.split('\n').collect();
    let key_line = |row: &Row, key: &str| {
        let mut n = row.line;
        while n < text_lines.len() && !text_lines[n].starts_with('[') {
            let l = text_lines[n];
            if let Some(rest) = l.strip_prefix(key)
                && rest.trim_start_matches(is_js_space).starts_with('=')
            {
                return n + 1;
            }
            n += 1;
        }
        row.line
    };

    let mut ids = HashSet::new();
    let mut covered = Names::default();
    let mut wired = Names::default();
    let step_ids = j.vm_manifest.map(vm_step_ids);
    let mut vm_unread = false;
    let mut tags_unknown = false;
    let unwired_kinds: HashSet<String> = j
        .caps
        .unwired
        .iter()
        .map(|u| format!("{}:{}", js_text(u.keys.get("wire")), js_text(u.keys.get("kind"))))
        .collect();
    let kind_finding = |out: &mut Vec<Finding>, at: usize, name: &str, what: &str, list: &[&str], items: &[String]| {
        for x in items {
            let spelled = x.find(':').is_some_and(|i| {
                i > 0
                    && x[..i].chars().all(|c| c.is_ascii_lowercase() || c == '-')
                    && x[i + 1..].chars().next().is_some_and(|c| !is_js_space(c))
            });
            if !spelled || !list.contains(&kind_of(x)) {
                out.push(w(
                    FILE,
                    at,
                    format!(
                        "feature {name}: {what} \"{x}\" is not written kind:name with a kind of {}",
                        list.join(", ")
                    ),
                    format!(
                        "Fix the spelling, or add the new kind to {} in C85 with its reader.",
                        if what == "surface" { "SURFACE_KINDS" } else { "WIRE_KINDS" }
                    ),
                ));
            }
        }
    };
    static FEATURE_ID: LazyLock<Regex> = LazyLock::new(|| rx(r"^[a-z0-9]+([.-][a-z0-9]+)*$"));
    static VM_STEP: LazyLock<Regex> = LazyLock::new(|| rx(r"^(macos|windows|linux):([A-Za-z0-9_:-]+)$"));
    let valid_owed: Vec<String> = TEST_KINDS
        .iter()
        .map(|k| k.to_string())
        .chain(OS.iter().map(|o| format!("vm:{o}")))
        .collect();
    let nonblank = |v: Option<&Value>| v.and_then(Value::as_str).is_some_and(|s| !trim(s).is_empty());
    for f in features {
        let at = f.line;
        let k = &f.keys;
        let id = k.get("id").and_then(Value::as_str);
        let name = id.unwrap_or("(no id)").to_string();
        match id {
            Some(i) if FEATURE_ID.is_match(i) => {
                if !ids.insert(i.to_string()) {
                    out.push(w(FILE, at, format!("feature id {i} appears twice"), "Ids are unique."));
                }
            }
            _ => out.push(w(
                FILE,
                at,
                format!("a feature row has no valid id (lower case words joined by \".\" or \"-\"): {name}"),
                "Give the row an id like \"models.load\".",
            )),
        }
        if !k.get("title").and_then(Value::as_str).is_some_and(|t| !t.is_empty()) {
            out.push(w(
                FILE,
                at,
                format!("feature {name} has no title"),
                "Add `title = \"...\"` (what the user sees it as).",
            ));
        }
        match strings(k.get("surfaces")) {
            Some(s) if !s.is_empty() => {
                kind_finding(&mut out, at, &name, "surface", &SURFACE_KINDS, &s);
                for x in &s {
                    covered.add(x);
                }
            }
            _ => out.push(w(
                FILE,
                at,
                format!("feature {name} names no surfaces"),
                "List where the user meets it: route:/x, dialog:id, settings:id, job:kind, or another surface.",
            )),
        }
        let wires = strings(k.get("wires"));
        match &wires {
            None => out.push(w(
                FILE,
                at,
                format!("feature {name} has no `wires` list"),
                "List the request kinds it sends, e.g. app-command:overview ([] only for a feature with none).",
            )),
            Some(list) => kind_finding(&mut out, at, &name, "wire", &WIRE_KINDS, list),
        }
        let wires = wires.unwrap_or_default();
        for x in &wires {
            wired.add(x);
        }
        let platforms = strings(k.get("platforms")).filter(|p| !p.is_empty());
        match &platforms {
            None => out.push(w(
                FILE,
                at,
                format!("feature {name} has no `platforms` list"),
                format!("Say which of {} it works on.", OS.join(", ")),
            )),
            Some(list) => {
                for p in list {
                    if !OS.contains(&p.as_str()) {
                        out.push(w(
                            FILE,
                            at,
                            format!("feature {name}: unknown platform \"{p}\""),
                            format!("Use {}.", OS.join(", ")),
                        ));
                    }
                }
            }
        }
        let empty = Map::new();
        let tests = match k.get("tests") {
            Some(Value::Object(m)) => m,
            Some(_) => {
                out.push(w(
                    FILE,
                    at,
                    format!("feature {name}: `tests` must be an inline table"),
                    "tests = { tauri = \"path#title\", vm = [\"os:step\"] }",
                ));
                &empty
            }
            None => &empty,
        };

        // Owed entries: what does not exist yet, said on the row.
        let owed = strings(k.get("owed")).unwrap_or_default();
        if k.get("owed").is_some() && strings(k.get("owed")).is_none() {
            out.push(w(
                FILE,
                at,
                format!("feature {name}: `owed` must be a list of strings"),
                "owed = [\"tauri\", \"vm:windows\"]",
            ));
        }
        for o in &owed {
            if !valid_owed.contains(o) {
                out.push(w(
                    FILE,
                    at,
                    format!("feature {name}: owed \"{o}\" is not one of {}", valid_owed.join(", ")),
                    "Name the missing test kind exactly.",
                ));
            }
        }
        if !owed.is_empty() {
            if !nonblank(k.get("owed_why")) {
                out.push(w(
                    FILE,
                    at,
                    format!("feature {name} owes tests but gives no `owed_why`"),
                    "Say why the test does not exist yet.",
                ));
            }
            let line = key_line(f, "owed_until");
            match until_state(k.get("owed_until"), j.app, j.today, j.tags.as_deref(), (j.since)(line)) {
                Ok(()) => {}
                Err((UntilKind::NotMeasured, _)) => tags_unknown = true,
                Err((_, why)) => out.push(owed_finding(
                    line,
                    format!("feature {name} owes tests and {why}"),
                    "Name a release-line tag that does not exist yet (at most the next line) or a date within 60 days of writing the entry; moving it later needs the approval trailer of ADR 0052 §1.1. A due test is written, not moved.",
                )),
            }
        }
        // Kinds of test that do not apply to the feature.
        let na = strings(k.get("na")).unwrap_or_default();
        if k.get("na").is_some() && strings(k.get("na")).is_none() {
            out.push(w(
                FILE,
                at,
                format!("feature {name}: `na` must be a list of strings"),
                "na = [\"outcome\", \"layout\"]",
            ));
        }
        // `tauri` is never not-applicable: `na` has no bound, so it would hide the real-engine test for good.
        for kind in &na {
            if kind == "tauri" {
                out.push(owed_finding(
                    key_line(f, "na"),
                    format!("feature {name}: na \"tauri\" hides the real-engine test with no bound"),
                    "Put \"tauri\" in `owed` with owed_why and owed_until (a bounded entry); na is for outcome and layout only.",
                ));
            } else if !NA_KINDS.contains(&kind.as_str()) {
                out.push(w(
                    FILE,
                    at,
                    format!("feature {name}: na \"{kind}\" is not one of {}", NA_KINDS.join(", ")),
                    "Name the kind of test exactly.",
                ));
            }
        }
        if !na.is_empty() && !nonblank(k.get("na_why")) {
            out.push(w(
                FILE,
                at,
                format!("feature {name} marks tests not applicable but gives no `na_why`"),
                "Say why the kind of test does not apply.",
            ));
        }
        // A test that is named is looked up; one that is both named and owed (or not applicable) is a contradiction.
        let has = |list: &[String], s: &str| list.iter().any(|x| x == s);
        for kind in TEST_KINDS {
            let v = tests.get(kind);
            if v.is_some_and(|v| !v.is_string()) {
                out.push(w(
                    FILE,
                    at,
                    format!("feature {name}: tests.{kind} must be \"path#title\""),
                    "One string.",
                ));
            }
            match v.and_then(Value::as_str).filter(|s| !s.is_empty()) {
                Some(spec) => {
                    if let Err(why) = test_exists(spec, j.read) {
                        out.push(w(
                            FILE,
                            at,
                            format!("feature {name}: tests.{kind} names a test that does not exist: {why}"),
                            "Name an existing spec title, or move the entry to `owed` with a reason.",
                        ));
                    }
                    if has(&owed, kind) {
                        out.push(w(
                            FILE,
                            at,
                            format!("feature {name} names tests.{kind} and also owes it"),
                            "Keep one of the two.",
                        ));
                    }
                    if has(&na, kind) {
                        out.push(w(
                            FILE,
                            at,
                            format!("feature {name} names tests.{kind} and also marks it not applicable"),
                            "Keep one of the two.",
                        ));
                    }
                }
                None if has(&owed, kind) && has(&na, kind) => out.push(w(
                    FILE,
                    at,
                    format!("feature {name} owes tests.{kind} and also marks it not applicable"),
                    "Keep one of the two.",
                )),
                None if !has(&owed, kind) && !(has(&na, kind) && kind != "tauri") => out.push(w(
                    FILE,
                    at,
                    format!("feature {name} has no tests.{kind}: neither a test nor an `owed` entry for it"),
                    format!(
                        "Add tests.{kind} = \"path#title\", put \"{kind}\" in `owed` with owed_why and owed_until, or in `na` with na_why."
                    ),
                )),
                None => {}
            }
        }
        let vm = strings(tests.get("vm")).unwrap_or_default();
        if tests.get("vm").is_some() && strings(tests.get("vm")).is_none() {
            out.push(w(
                FILE,
                at,
                format!("feature {name}: tests.vm must be a list of \"os:step-id\""),
                "vm = [\"windows:step-id\"]",
            ));
        }
        let mut vm_os = HashSet::new();
        for s in &vm {
            let Some(m) = VM_STEP.captures(s) else {
                out.push(w(
                    FILE,
                    at,
                    format!("feature {name}: vm step \"{s}\" must be written os:step-id (os is macos, windows or linux)"),
                    "e.g. windows:helper-smart",
                ));
                continue;
            };
            let os = m[1].to_string();
            if let Some(p) = &platforms
                && !p.contains(&os)
            {
                out.push(w(
                    FILE,
                    at,
                    format!("feature {name}: vm step {s} is for an OS the feature does not list"),
                    "Add the OS to `platforms` or drop the step.",
                ));
            }
            vm_os.insert(os);
            match &step_ids {
                None => vm_unread = true,
                Some(ids) if !ids.contains(&m[2]) => out.push(w(
                    FILE,
                    at,
                    format!("feature {name}: vm step {s} names a step that does not exist in scripts/vm-smoke/manifest.mjs"),
                    "Name an existing step id, or move the OS to `owed` with a reason.",
                )),
                Some(_) => {}
            }
        }
        if let Some(p) = &platforms
            && (p.len() < OS.len() || privileged(&wires))
        {
            for os in p {
                let owes = has(&owed, &format!("vm:{os}"));
                if vm_os.contains(os) {
                    if owes {
                        out.push(w(
                            FILE,
                            at,
                            format!("feature {name} names a {os} vm step and also owes it"),
                            "Keep one of the two.",
                        ));
                    }
                } else if !owes {
                    let why = if privileged(&wires) {
                        "a privileged wire".to_string()
                    } else {
                        format!("platforms {}", p.join(", "))
                    };
                    out.push(w(
                        FILE,
                        at,
                        format!("feature {name} depends on a platform ({why}) and has no vm-smoke step for {os}"),
                        format!(
                            "Add \"{os}:<step-id>\" to tests.vm, or put \"vm:{os}\" in `owed` with owed_why and owed_until.{}",
                            if os == "windows" { " Windows is never left out." } else { "" }
                        ),
                    ));
                }
            }
        }
        if k.get("supporting").is_some() && strings(k.get("supporting")).is_none() {
            out.push(w(
                FILE,
                at,
                format!("feature {name}: `supporting` must be a list of \"path#title\" strings"),
                "supporting = [\"app/e2e/x.e2e.ts#title\"]",
            ));
        }
        for s in strings(k.get("supporting")).unwrap_or_default() {
            if let Err(why) = test_exists(&s, j.read) {
                out.push(w(
                    FILE,
                    at,
                    format!("feature {name}: supporting test does not exist: {why}"),
                    "Remove it or fix the path#title; a row never names a test it does not have.",
                ));
            }
        }
    }
    // Said once, whatever the number of rows: an input that was not read is "not measured".
    if vm_unread {
        out.push(not_measured(
            FILE,
            1,
            "not measured: scripts/vm-smoke/manifest.mjs was not read (no --paddock checkout given, or it has no manifest), so no vm step could be looked up",
            "Run with --paddock <repository root>.",
        ));
    }
    if tags_unknown {
        out.push(not_measured(
            FILE,
            1,
            format!(
                "not measured: no {}-v* tag is known (no --paddock checkout given, git cannot list them, or the clone has no tags), so owed_until tags cannot be checked",
                j.app
            ),
            "Run with --paddock <repository root> in a clone that has the tags (fetch-depth 0).",
        ));
    }

    // 2. [[unlisted]] rows are capped and say why.
    let cap = j.caps.unlisted.as_ref().and_then(Value::as_i64).unwrap_or(DEFAULT_UNLISTED_CAP);
    if unlisted.len() as i64 > cap {
        let line = usize::try_from(cap).ok().and_then(|c| unlisted.get(c)).map_or(1, |r| r.line);
        out.push(w(
            FILE,
            line,
            format!("{} [[unlisted]] rows exceed the cap of {cap}", unlisted.len()),
            "Give each surface a feature row; raising the cap needs an Escape-hatch trailer (ADR 0052 §1.1).",
        ));
    }
    let mut unlisted_surfaces = HashSet::new();
    for u in unlisted {
        match (
            u.keys.get("surface").and_then(Value::as_str),
            u.keys.get("why").and_then(Value::as_str),
        ) {
            (Some(surface), Some(why)) if !trim(why).is_empty() => {
                kind_finding(
                    &mut out,
                    u.line,
                    &format!("[[unlisted]] {surface}"),
                    "surface",
                    &SURFACE_KINDS,
                    &[surface.to_string()],
                );
                unlisted_surfaces.insert(surface.to_string());
            }
            _ => out.push(w(
                FILE,
                u.line,
                "[[unlisted]] needs `surface` and a non-empty `why`",
                "unlisted = a surface that is deliberately not a feature, with the reason.",
            )),
        }
    }

    // 3. What the app has must be in the register (the source readers).
    for src in sources(j.app_dir) {
        let Some(body) = (j.read)(&src.file) else {
            out.push(not_measured(
                &src.file,
                1,
                format!(
                    "not measured: {} does not exist, so the app's {}s were not checked against features.toml",
                    src.file, src.kind
                ),
                "Say where this app keeps them (a source reader for its layout); a missing source never passes.",
            ));
            continue;
        };
        let found = (src.ids)(&body);
        if found.is_empty() {
            out.push(broken(
                &src.file,
                1,
                format!(
                    "check broken: no {kind} was found in {file}, so a {kind} with no feature would not be seen",
                    kind = src.kind,
                    file = src.file
                ),
                format!(
                    "Fix the reader for {} in tools/paddock-dev/src/check/c85.rs, or the file's shape.",
                    src.kind
                ),
            ));
            continue;
        }
        for x in &found {
            if src.kind == "app-command" {
                let kind = &x.name["app-command:".len()..];
                if !wired.has(&x.name) && !unwired_kinds.contains(&format!("app-command:{kind}")) {
                    out.push(w(
                        &src.file,
                        x.line,
                        format!("request kind {} belongs to no feature and is not [[unwired]]", x.name),
                        "Add it to a feature's `wires`, or declare it in wiring.toml with a reason and an `until`.",
                    ));
                }
            } else if !covered.has(&x.name) && !unlisted_surfaces.contains(&x.name) {
                out.push(w(
                    &src.file,
                    x.line,
                    format!("{} {} maps to no feature (and is not [[unlisted]])", src.kind, x.name),
                    "Add it to a feature's `surfaces`, or list it under [[unlisted]] with a reason.",
                ));
            }
        }
        // A second list of the same thing must agree with the authoritative one.
        if let Some((cross_file, cross_ids)) = &src.cross
            && let Some(other) = (j.read)(cross_file)
        {
            let mine: HashSet<&str> = found.iter().map(|x| x.name.as_str()).collect();
            let theirs = cross_ids(&other);
            for x in &theirs {
                if !mine.contains(x.name.as_str()) {
                    out.push(w(
                        cross_file,
                        x.line,
                        format!(
                            "{} is defined in {cross_file} but {} (generated from Rust) does not list it",
                            x.name, src.file
                        ),
                        "Regenerate the contracts (PADDOCK_WRITE_TS=1 cargo test --test shell) or fix the id.",
                    ));
                }
            }
            let their_names: HashSet<&str> = theirs.iter().map(|x| x.name.as_str()).collect();
            for x in &found {
                if !their_names.contains(x.name.as_str()) {
                    out.push(w(
                        &src.file,
                        x.line,
                        format!(
                            "{} is in {} but {cross_file} does not define it ({} {}s here, {} there)",
                            x.name,
                            src.file,
                            found.len(),
                            src.kind,
                            theirs.len()
                        ),
                        "Define the dialog in contributions.ts or drop it from the Rust table.",
                    ));
                }
            }
        }
        // A row that names a surface or wire of an enumerated kind that the app no longer has is stale.
        let have: HashSet<&str> = found.iter().map(|x| x.name.as_str()).collect();
        let names = if src.kind == "app-command" { &wired } else { &covered };
        let prefix = format!("{}:", src.kind);
        for s in &names.0 {
            if s.starts_with(&prefix) && !have.contains(s.as_str()) {
                let line = text.find(&format!("\"{s}\"")).map_or(1, |i| super::jsre::line_at(&text, i));
                out.push(w(
                    FILE,
                    line,
                    format!("features.toml names {s}, which {} does not have", src.file),
                    "Remove the stale name or fix its spelling.",
                ));
            }
        }
    }
    out
}

/// `wiring.toml`'s `[[unwired]]` rows and `[caps]`, when the file exists.
fn wiring_of(read: &dyn Fn(&str) -> Option<String>) -> Caps {
    let Some(text) = read("wiring.toml") else {
        return Caps::default();
    };
    let parsed = mini_toml::parse(&text, &mut 0);
    Caps {
        unwired: parsed.rows("unwired").to_vec(),
        unlisted: parsed.table("caps").and_then(|c| c.keys.get("unlisted").cloned()),
    }
}

/// The app's release tags of the checkout at `paddock` (`git tag -l '<app>-v*'`), or `None` when git cannot say.
pub fn git_tags(paddock: &Path, app: &str) -> Option<Vec<String>> {
    let mut cmd = paddock_proc::command("git");
    cmd.arg("-C").arg(paddock).args(["tag", "-l", &format!("{app}-v*")]);
    let out = paddock_proc::run_bounded(cmd, paddock_proc::Limits::new(GIT_LIMIT)).ok()?;
    if !out.success() {
        return None;
    }
    Some(
        out.stdout_text()
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect(),
    )
}

/// When each committed line of `features.toml` under `root` was written: one `git blame --porcelain` for the file (the JavaScript host
/// asked once per owed row). A line not committed yet, or no git, has no date.
pub fn git_blame(root: &Path) -> BTreeMap<usize, jiff::Timestamp> {
    let mut cmd = paddock_proc::command("git");
    cmd.arg("-C").arg(root).args(["blame", "--porcelain", "--", FILE]);
    let Ok(out) = paddock_proc::run_bounded(cmd, paddock_proc::Limits::new(GIT_LIMIT).max_output(64 << 20)) else {
        return BTreeMap::new();
    };
    if !out.success() {
        return BTreeMap::new();
    }
    blame_dates(&out.stdout_text())
}

/// The commit time of each final line in `git blame --porcelain` output; lines of the uncommitted pseudo-commit are left out.
pub fn blame_dates(porcelain: &str) -> BTreeMap<usize, jiff::Timestamp> {
    const UNCOMMITTED: &str = "0000000000000000000000000000000000000000";
    let mut time: BTreeMap<String, i64> = BTreeMap::new();
    let mut lines: Vec<(usize, String)> = Vec::new();
    let mut current: Option<String> = None;
    for l in porcelain.lines() {
        if l.starts_with('\t') {
            continue;
        }
        let parts: Vec<&str> = l.split(' ').collect();
        if parts.len() >= 3 && parts[0].len() == 40 && parts[0].bytes().all(|b| b.is_ascii_hexdigit()) {
            if let Ok(final_line) = parts[2].parse::<usize>() {
                lines.push((final_line, parts[0].to_string()));
            }
            current = Some(parts[0].to_string());
        } else if let (Some(sha), Some(t)) = (&current, l.strip_prefix("committer-time "))
            && let Ok(secs) = t.trim().parse::<i64>()
        {
            time.insert(sha.clone(), secs);
        }
    }
    lines
        .into_iter()
        .filter(|(_, sha)| sha != UNCOMMITTED)
        .filter_map(|(n, sha)| time.get(&sha).and_then(|s| jiff::Timestamp::from_second(*s).ok()).map(|t| (n, t)))
        .collect()
}

/// Reads the app's tags for a `--paddock` checkout.
pub type TagsFn = Box<dyn Fn(&Path, &str) -> Option<Vec<String>>>;
/// Reads when each line of the app's features.toml was written.
pub type BlameFn = Box<dyn Fn(&Path) -> BTreeMap<usize, jiff::Timestamp>>;

/// The check's reach outside the tree: git for the tags and the dates.
pub struct Inputs {
    /// The app's release tags.
    pub tags: TagsFn,
    /// The commit time of each line of features.toml.
    pub blame: BlameFn,
}

/// C85 over stand-in inputs (tests).
pub struct C85With(pub Inputs);

/// C85.
pub struct C85;

fn control() -> Control {
    Control {
        files: vec![
            (
                "features.toml",
                "[[feature]]\nid = \"home\"\ntitle = \"Home\"\nsurfaces = [\"route:/home\", \"dialog:about\", \"settings:general\", \"job:scan\"]\nwires = [\"app-command:overview\"]\nplatforms = [\"macos\", \"windows\", \"linux\"]\ntests = { tauri = \"e2e/a.e2e.ts#home works\", outcome = \"e2e/a.e2e.ts#home works\", layout = \"e2e/a.e2e.ts#home works\" }\n",
            ),
            (
                "app/src/app/shell/nav.ts",
                "export const NAV = [\n  { id: 'home' },\n  { id: 'extra' },\n];\n",
            ),
            (
                "app/src/app/generated/dialog-contracts.ts",
                "export const DIALOGS = {\n  'about': {\n  },\n};\n",
            ),
            (
                "app/src/app/shell/contributions.ts",
                "DIALOG_CONTRACTS['about'];\ndefineSettingsPage({ id: 'general' });\n",
            ),
            (
                "app/src-tauri/src/app_commands.rs",
                "fn f() { spec(\"scan\", 1); }\n#[cfg(test)]\nfn t() { spec(\"probe\", 1); }\n",
            ),
            (
                "app/src/app/generated/app-commands.ts",
                "export const C = {\n  overview: { kind: 'x' },\n};\n",
            ),
            ("e2e/a.e2e.ts", "test('home works', () => {});\n"),
        ],
        expect: vec![("app/src/app/shell/nav.ts", 3)],
    }
}

fn run(ctx: &Ctx, inputs: &Inputs) -> CheckOutput {
    let config = ctx.config();
    let app = config.app().to_string();
    let read = |rel: &str| ctx.read(rel).map(|t| t.to_string());
    let paddock = config.get("paddock").as_str().filter(|p| !p.is_empty()).map(Path::new);
    let (vm_manifest, tags) = match paddock {
        None => (None, None),
        Some(p) => {
            let manifest = std::fs::read_to_string(p.join("scripts").join("vm-smoke").join("manifest.mjs")).ok();
            let tags = match config.get("tags") {
                Value::Array(_) => strings(Some(config.get("tags"))),
                _ => (inputs.tags)(p, &app),
            };
            (manifest, tags)
        }
    };
    let today = parse_date(ctx.today()).unwrap_or_else(|| jiff::Zoned::now().date());
    // Asked at most once, and only when a row owes something (git blame runs only then).
    let blamed: std::cell::OnceCell<BTreeMap<usize, jiff::Timestamp>> = std::cell::OnceCell::new();
    let since = |line: usize| blamed.get_or_init(|| (inputs.blame)(ctx.root())).get(&line).copied();
    let release = config.get("version").as_str().is_some_and(|v| !v.is_empty());
    let findings = judge(&Judge {
        app: &app,
        app_dir: config.str("appDir"),
        read: &read,
        today,
        vm_manifest: vm_manifest.as_deref(),
        caps: wiring_of(&read),
        tags,
        since: &since,
        release,
    });
    // The job summary (ADR 0052 §1.1): the owed count and the nearest expiry, so growth is visible. The CLI names the file
    // (`GITHUB_STEP_SUMMARY`); a summary that cannot be written never fails the check.
    if let (Some(text), Some(path)) = (read(FILE), config.get("stepSummary").as_str().filter(|p| !p.is_empty())) {
        let line = owed_summary(mini_toml::parse(&text, &mut 0).rows("feature"), &app);
        let _ = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .and_then(|mut f| std::io::Write::write_all(&mut f, format!("{line}\n\n").as_bytes()));
    }
    CheckOutput {
        findings,
        probes: 1,
        completed: true,
        precondition: Precondition {
            met: true,
            detail: "features.toml and the app's sources read".into(),
        },
    }
}

fn real_inputs() -> Inputs {
    Inputs {
        tags: Box::new(git_tags),
        blame: Box::new(git_blame),
    }
}

impl Check for C85 {
    fn id(&self) -> &'static str {
        ID
    }
    fn rule(&self) -> u32 {
        RULE
    }
    fn title(&self) -> &'static str {
        "Every feature has a row with its real-engine test and VM steps (features.toml, report-only)"
    }
    fn scope(&self) -> CheckScope {
        CheckScope::Apps
    }
    fn mode(&self) -> Mode {
        Mode::ReportOnly
    }
    fn control(&self) -> Control {
        control()
    }
    fn control_config(&self) -> Vec<(&'static str, Value)> {
        vec![("appDir", Value::from("app"))]
    }
    fn run(&self, ctx: &Ctx) -> CheckOutput {
        run(ctx, &real_inputs())
    }
}

impl Check for C85With {
    fn id(&self) -> &'static str {
        ID
    }
    fn rule(&self) -> u32 {
        RULE
    }
    fn title(&self) -> &'static str {
        C85.title()
    }
    fn scope(&self) -> CheckScope {
        CheckScope::Apps
    }
    fn mode(&self) -> Mode {
        Mode::ReportOnly
    }
    fn control(&self) -> Control {
        control()
    }
    fn control_config(&self) -> Vec<(&'static str, Value)> {
        C85.control_config()
    }
    fn own_source(&self) -> String {
        C85.own_source()
    }
    fn run(&self, ctx: &Ctx) -> CheckOutput {
        run(ctx, &self.0)
    }
}

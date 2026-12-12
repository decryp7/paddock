//! C114: every Cargo workspace bounds every test in nextest's default profile (rule 5; ER-21: the class "an unbounded wait on a condition
//! that never comes" hung runs three times, ADR 0071). A workspace is a folder with a Cargo.lock that git lists (tracked, or untracked and
//! not ignored) beside a Cargo.toml that has a `[workspace]` table, except fuzz, vendored, spike, research and test-fixture folders. Its
//! nextest config is `<folder>/.config/nextest.toml`, or the file a `paddock.ci.json` names in `nextestConfig` (the demos share one).
//! `[profile.default]` must set `slow-timeout = { period = "...", terminate-after = N }` with period * N at most 120 s. A test that needs
//! longer is a named `[[profile.default.overrides]]` with a `# waiver:` line, never a longer default. Every `[[profile.<p>.overrides]]`
//! that sets a `slow-timeout` (the `ci` profile's included) needs a `terminate-after` with period * N at most 3600 s and a `# waiver:`
//! comment in the comment block directly above its header; the `bench` profile is exempt from the cap, not from the `terminate-after`.
//! Outside a git checkout the files cannot be listed: an error says "not measured" (ER-33). A manifest or config that cannot be read is
//! not measured too.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C114-nextest-hang-bound.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c114-*.json` and `tests/it/check_c114.rs` holds this check to them. A tree of memory (the
//! check's own control) has no git: the text of [`LISTING_STAND_IN`] is its `git ls-files -co --exclude-standard` listing.

use super::baseline;
use super::finding::Finding;
use super::jsre::{DOT, rx, trim};
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx};
use regex::Regex;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::LazyLock;

/// The most a test may run in the default profile before nextest stops it and fails it, in seconds.
pub const MAX_DEFAULT_SECONDS: f64 = 120.0;
/// The most an override of a non-bench profile may allow, in seconds: Bazel's longest test timeout tier, `eternal` (ADR 0121).
pub const MAX_OVERRIDE_SECONDS: f64 = 3600.0;
/// A tree of memory's stand-in for `git ls-files -co --exclude-standard`: the listing, one path a line.
pub const LISTING_STAND_IN: &str = "git-ls-files-co.txt";

static EXCLUDED: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|/)(?:fuzz|vendor|spikes|research|fixture|fixtures|node_modules|target)/"));
static DURATION: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*(\d+(?:\.\d+)?)\s*(ms|s|m|min|h)\s*$"));
static DEFAULT_HEAD: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"^\s*\[profile\.default\]\s*(#{DOT}*)?$")));
static TABLE: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*\["));
static SLOW: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*slow-timeout\s*="));
static AFTER: LazyLock<Regex> = LazyLock::new(|| rx(r"terminate-after\s*=\s*(\d+)"));
static PERIOD: LazyLock<Regex> = LazyLock::new(|| rx(r#"period\s*=\s*"([^"]*)""#));
static OVERRIDE: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*\[\[profile\.([^.\]]+)\.overrides\]\]"));
static COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*#"));
static WAIVER: LazyLock<Regex> = LazyLock::new(|| rx(r"#\s*waiver:\s*\S"));
static WORKSPACE: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^\[workspace\]"));
static CONFIG: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|/)\.config/nextest[^/]*\.toml$"));
static CONTRACT: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|/)paddock\.ci\.json$"));
static LOCK: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|/)Cargo\.lock$"));

const RULE: u32 = 5;
const NEXT: &str = "Add `[profile.default]` with `slow-timeout = { period = \"30s\", terminate-after = 4 }` (stops a hung test after 120 s) to the config, and give a test that needs longer a named `[[profile.default.overrides]]` with a `# waiver:` line saying why (see tools/paddock-dev/.config/nextest.toml); do not raise the default.";
const OVERRIDE_FIX: &str = "Put a `# waiver: <why this test needs longer>` comment directly above the `[[profile.<p>.overrides]]` header and give its slow-timeout a `terminate-after` (period * N at most 3600 s); a benchmark goes in the `bench` profile. Never raise the default.";

/// The seconds in a nextest duration such as `30s`, `2m` or `500ms` (NaN when it is not one).
pub fn duration_seconds(text: &str) -> f64 {
    let Some(c) = DURATION.captures(text) else { return f64::NAN };
    let n: f64 = c[1].parse().unwrap_or(f64::NAN);
    let unit = match &c[2] {
        "ms" => 0.001,
        "s" => 1.0,
        "m" | "min" => 60.0,
        _ => 3600.0,
    };
    n * unit
}

/// A number as JavaScript's template literal writes it (`120`, `1.5`).
fn js_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e21 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// period * terminate-after of a `slow-timeout = ...` line, with the terminate-after's presence.
fn bound_of(line: &str) -> (Option<f64>, f64) {
    let Some(after) = AFTER.captures(line) else {
        return (None, f64::NAN);
    };
    let n: f64 = after[1].parse().unwrap_or(f64::NAN);
    let seconds = PERIOD.captures(line).map_or(f64::NAN, |p| duration_seconds(&p[1]) * n);
    (Some(n), seconds)
}

/// The lines of the `[profile.default]` table (up to the next table header), or `None` when there is none.
pub fn default_profile(toml: &str) -> Option<Vec<&str>> {
    let lines: Vec<&str> = toml.split('\n').collect();
    let at = lines.iter().position(|l| DEFAULT_HEAD.is_match(l))?;
    let rest = &lines[at + 1..];
    let end = rest.iter().position(|l| TABLE.is_match(l)).unwrap_or(rest.len());
    Some(rest[..end].to_vec())
}

/// What is wrong with a config's default profile (a sentence), or `None` when it bounds every test within [`MAX_DEFAULT_SECONDS`].
pub fn bound_problem(toml: &str) -> Option<String> {
    let Some(profile) = default_profile(toml) else {
        return Some("has no [profile.default] table".into());
    };
    let Some(line) = profile.iter().find(|l| SLOW.is_match(l)) else {
        return Some("[profile.default] sets no slow-timeout".into());
    };
    let (after, seconds) = bound_of(line);
    if after.is_none() {
        return Some(format!(
            "[profile.default] slow-timeout has no terminate-after (nextest only reports a slow test, it never stops it): {}",
            trim(line)
        ));
    }
    if seconds.is_nan() || seconds <= 0.0 {
        return Some(format!(
            "[profile.default] slow-timeout is not period * terminate-after: {}",
            trim(line)
        ));
    }
    if seconds > MAX_DEFAULT_SECONDS {
        return Some(format!(
            "[profile.default] slow-timeout stops a test only after {} s (more than {} s): {}",
            js_number(seconds),
            js_number(MAX_DEFAULT_SECONDS),
            trim(line)
        ));
    }
    None
}

/// What is wrong with each `[[profile.<p>.overrides]]` that sets a slow-timeout: (1-based line of the header, sentence).
pub fn override_problems(toml: &str) -> Vec<(usize, String)> {
    let lines: Vec<&str> = toml.split('\n').collect();
    let mut problems = Vec::new();
    for (at, header) in lines.iter().enumerate() {
        let Some(h) = OVERRIDE.captures(header) else { continue };
        let rest = &lines[at + 1..];
        let end = rest.iter().position(|l| TABLE.is_match(l)).unwrap_or(rest.len());
        let Some(line) = rest[..end].iter().find(|l| SLOW.is_match(l)) else {
            continue;
        };
        let profile = &h[1];
        let mut above = at;
        while above > 0 && COMMENT.is_match(lines[above - 1]) {
            above -= 1;
        }
        let comment = lines[above..at].join("\n");
        if !WAIVER.is_match(&comment) {
            problems.push((
                at + 1,
                format!("the {profile} override sets a slow-timeout without a \"# waiver: <why>\" comment directly above it"),
            ));
        }
        let (after, seconds) = bound_of(line);
        if after.is_none() {
            problems.push((
                at + 1,
                format!("the {profile} override's slow-timeout has no terminate-after: {}", trim(line)),
            ));
            continue;
        }
        if seconds.is_nan() || seconds <= 0.0 {
            problems.push((
                at + 1,
                format!(
                    "the {profile} override's slow-timeout is not period * terminate-after: {}",
                    trim(line)
                ),
            ));
        } else if profile != "bench" && seconds > MAX_OVERRIDE_SECONDS {
            problems.push((
                at + 1,
                format!(
                    "the {profile} override stops a test only after {} s (more than {} s): {}",
                    js_number(seconds),
                    js_number(MAX_OVERRIDE_SECONDS),
                    trim(line)
                ),
            ));
        }
    }
    problems
}

/// Node's `path.posix.normalize` for a relative path: `.` and empty segments dropped, `..` taken back, `.` for nothing left.
fn normalize(p: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." if out.last().is_some_and(|s| *s != "..") => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    let mut s = out.join("/");
    if s.is_empty() {
        s = ".".into();
    }
    if p.ends_with('/') && s != "." {
        s.push('/');
    }
    s
}

/// Node's `path.dirname` of a slash path (`.` for a bare name).
fn dirname(p: &str) -> &str {
    p.rfind('/').map_or(".", |i| &p[..i])
}

/// Node's `path.posix.join(dir, rel)` for the folder of a workspace.
fn join(dir: &str, rel: &str) -> String {
    normalize(&format!("{dir}/{rel}"))
}

/// The check.
pub struct C114;

impl Check for C114 {
    fn id(&self) -> &'static str {
        "C114"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "Every Cargo workspace bounds every test in nextest"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (LISTING_STAND_IN, "a/Cargo.toml\na/Cargo.lock\na/.config/nextest.toml\n"),
                ("a/Cargo.toml", "[workspace]\nmembers = []\n"),
                ("a/Cargo.lock", ""),
                ("a/.config/nextest.toml", "[profile.default]\ntest-threads = -1\n"),
            ],
            expect: vec![("a/.config/nextest.toml", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let listing = if ctx.is_in_memory() {
            ctx.read(LISTING_STAND_IN).map(|t| t.to_string()).unwrap_or_default()
        } else {
            let root = ctx.root();
            match baseline::git(root, &["rev-parse", "--show-toplevel"])
                .and_then(|_| baseline::git(root, &["ls-files", "-co", "--exclude-standard", "--", "."]))
            {
                Ok(t) => t,
                Err(_) => {
                    return CheckOutput {
                        findings: vec![Finding::error(
                            "C114",
                            RULE,
                            ".",
                            1,
                            "not measured: this folder is not a git checkout, so its Cargo workspaces and nextest configs cannot be listed (ER-33: a check that did not look does not pass)",
                            "Run the check in a git checkout (clone the repository; an export or a tarball has no file list).",
                        )],
                        probes: 1,
                        completed: true,
                        precondition: Precondition {
                            met: true,
                            detail: "not a git checkout".to_string(),
                        },
                    };
                }
            }
        };
        let tracked: Vec<&str> = listing.split('\n').filter(|l| !l.is_empty()).collect();
        let files: HashSet<&str> = tracked.iter().copied().collect();
        let mut unread: Vec<String> = Vec::new();
        // [config path, the paddock.ci.json that names it]; a broken paddock.ci.json is another check's finding.
        let mut named: Vec<(String, &str)> = Vec::new();
        for f in tracked.iter().copied().filter(|p| CONTRACT.is_match(p)) {
            match ctx.read(f) {
                Some(t) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&t)
                        && let Some(cfg) = v.get("nextestConfig").and_then(Value::as_str)
                    {
                        named.push((normalize(cfg), f));
                    }
                }
                None if ctx.exists(f) => unread.push(f.to_string()),
                None => {}
            }
        }
        let mut workspaces: Vec<String> = Vec::new();
        for p in tracked.iter().copied().filter(|p| LOCK.is_match(p) && !EXCLUDED.is_match(p)) {
            let ws = dirname(p).to_string();
            let manifest = join(&ws, "Cargo.toml");
            if !ctx.exists(&manifest) {
                continue;
            }
            match ctx.read(&manifest) {
                Some(t) if WORKSPACE.is_match(&t) => workspaces.push(ws),
                Some(_) => {}
                None => unread.push(manifest),
            }
        }
        let mut findings = Vec::new();
        let mut configs: Vec<String> = Vec::new();
        for ws in &workspaces {
            let own = join(ws, ".config/nextest.toml");
            let shared = named
                .iter()
                .find(|(c, ci)| files.contains(c.as_str()) && ws.starts_with(&format!("{}/", dirname(ci))))
                .map(|(c, _)| c.clone());
            let config = if files.contains(own.as_str()) { Some(own.clone()) } else { shared };
            match config {
                Some(c) => {
                    if !configs.contains(&c) {
                        configs.push(c);
                    }
                }
                None => findings.push(Finding::error(
                    "C114",
                    RULE,
                    ws,
                    1,
                    format!("Cargo workspace {ws} has no nextest config ({own}), so its tests have no time bound"),
                    format!("Create {own} (copy tools/throttle/.config/nextest.toml) or name a shared config in this app's paddock.ci.json `nextestConfig`. {NEXT}"),
                )),
            }
        }
        for p in tracked.iter().filter(|p| CONFIG.is_match(p)) {
            if !configs.iter().any(|c| c == p) {
                configs.push(p.to_string());
            }
        }
        for config in &configs {
            if !ctx.exists(config) {
                findings.push(Finding::error(
                    "C114",
                    RULE,
                    config,
                    1,
                    format!("{config}: file is gone from the working tree but still listed by git, so its workspace's tests have no time bound"),
                    format!("Restore it (`git checkout -- {config}`) or remove it from git (`git rm {config}`) together with the workspace it served."),
                ));
                continue;
            }
            let Some(text) = ctx.read(config) else {
                unread.push(config.clone());
                continue;
            };
            for (line, what) in override_problems(&text) {
                findings.push(Finding::error(
                    "C114",
                    RULE,
                    config,
                    line,
                    format!("{config}: {what}"),
                    OVERRIDE_FIX,
                ));
            }
            if let Some(problem) = bound_problem(&text) {
                findings.push(Finding::error(
                    "C114",
                    RULE,
                    config,
                    1,
                    format!("{config} {problem}: a test that waits on something that never comes hangs the run"),
                    NEXT,
                ));
            }
        }
        CheckOutput {
            findings,
            probes: configs.len().max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{} workspace(s), {} nextest config(s)", workspaces.len(), configs.len()),
            },
        }
        .unless_unread(&unread)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_join_and_normalize_as_node_does() {
        assert_eq!(join(".", ".config/nextest.toml"), ".config/nextest.toml");
        assert_eq!(join("apps/a", ".config/nextest.toml"), "apps/a/.config/nextest.toml");
        assert_eq!(normalize("./a/../b//c"), "b/c");
        assert_eq!(dirname("Cargo.lock"), ".");
        assert_eq!(dirname("apps/a/paddock.ci.json"), "apps/a");
    }

    #[test]
    fn numbers_print_as_javascript_does() {
        assert_eq!(js_number(300.0), "300");
        assert_eq!(js_number(1.5), "1.5");
    }
}

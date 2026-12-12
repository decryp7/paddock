//! C37: one integration-test binary per crate, and every workspace member wired up (rule 40, docs/dev-setup.md "Tests" and "Builds").
//! Recurring pattern: new test files landed as `tests/<name>.rs` (a binary each, linked separately), and new crates landed without a CI
//! step or the workspace-hack dependency, noticed only by publish.test.mjs or a slow build.
//!
//! (a) A crate's integration tests are modules of `tests/it/main.rs`. A `tests/<name>.rs` beside it is an error unless `ownTestBinaries`
//!     of `paddock.conformance.json` names it with the reason it needs a process of its own (a feature it needs, a process-wide log or
//!     hook, no test harness). A listed file that no longer exists warns.
//! (b) Every member of a Cargo workspace is tested by a workflow step (`-p <name>` in a cargo test/nextest/llvm-cov command, or a
//!     `--workspace` one that does not `--exclude` it, unless the workspace is in `perCrateSteps`), and, in a workspace with cargo-hakari
//!     (`.config/hakari.toml`), depends on the workspace-hack crate.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C37-test-binaries.mjs`, retired with decision 371): its answers are recorded
//! in `tests/fixtures/check/recorded/c37-*.json` and `tests/it/check_c37.rs` holds this check to them. The members of `crates/` are asked
//! of the one crate-coverage query ([`crate::packages`], what `./dev gates crate-coverage` prints), now in the same process.

use super::finding::Finding;
use super::jsre::{is_js_space, rx, trim};
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

static TEST_COMMAND: LazyLock<Regex> = LazyLock::new(|| rx(r"cargo\s+(?:\+\S+\s+)?(?:test|nextest\s+run|llvm-cov)\b[^\n]*"));
static PACKAGE: LazyLock<Regex> = LazyLock::new(|| rx(r#"(?m)^\[package\][^\[]*?^name\s*=\s*"([^"]+)""#));
static WORKSPACE_HEAD: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^\[workspace\]"));
static NEXT_TABLE: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^\[[^\]]+\]\s*$"));
static MEMBERS: LazyLock<Regex> = LazyLock::new(|| rx(r"members\s*=\s*\[([\s\S]*?)\]"));
static COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(r"#[^\n]*"));
static QUOTED: LazyLock<Regex> = LazyLock::new(|| rx(r#""([^"]+)""#));
static HAKARI: LazyLock<Regex> = LazyLock::new(|| rx(r#"(?m)^hakari-package\s*=\s*"([^"]+)""#));
static WORKSPACE_FLAG: LazyLock<Regex> = LazyLock::new(|| rx(r"\s--workspace\b"));

/// The `[package] name` of a Cargo.toml text, or `None` (a virtual workspace manifest has none).
pub fn package_name(text: &str) -> Option<String> {
    PACKAGE.captures(text).map(|c| c[1].to_string())
}

/// The member paths (globs as written) of a `[workspace]` table, or `None` when the manifest has no workspace.
pub fn workspace_members(text: &str) -> Option<Vec<String>> {
    let head = WORKSPACE_HEAD.find(text)?;
    // The table runs to the next table header line, or the end of the text.
    let end = NEXT_TABLE.find_at(text, head.end()).map_or(text.len(), |m| m.start());
    let ws = &text[head.end()..end];
    let Some(members) = MEMBERS.captures(ws) else {
        return Some(Vec::new());
    };
    let body = COMMENT.replace_all(&members[1], "");
    Some(QUOTED.captures_iter(&body).map(|c| c[1].to_string()).collect())
}

/// The `hakari-package` of a `.config/hakari.toml` text, or `None`.
pub fn hakari_package(text: &str) -> Option<String> {
    HAKARI.captures(text).map(|c| c[1].to_string())
}

/// Whether `command` (text, from `at`) continues with whitespace or ends: the `(?=\s|$)` after a package name.
fn name_ends(command: &str, end: usize) -> bool {
    command[end..].chars().next().is_none_or(is_js_space)
}

/// Whether a workflow command text tests package `name` (`-p name`, `--package name`, `--package=name`).
pub fn names_package(command: &str, name: &str) -> bool {
    let re = rx(&format!(r"(?:^|\s)(?:-p|--package)(?:\s+|=){}", regex::escape(name)));
    re.find_iter(command).any(|m| name_ends(command, m.end()))
}

/// Whether a `--workspace` workflow command text tests package `name`: it does unless it names it in `--exclude`.
pub fn workspace_tests(command: &str, name: &str) -> bool {
    if !WORKSPACE_FLAG.is_match(command) {
        return false;
    }
    let re = rx(&format!(r"(?:^|\s)--exclude(?:\s+|=){}", regex::escape(name)));
    !re.find_iter(command).any(|m| name_ends(command, m.end()))
}

/// The query for the members of the crates workspace that no gated nextest command with `--all-features` covers (member names, or the
/// first line of why it failed), set once by the developer tool; a library run without it reads the workflow text (a fixture).
pub type CrateCoverage = fn(&std::path::Path) -> Result<Vec<String>, String>;

static CRATE_COVERAGE: std::sync::OnceLock<CrateCoverage> = std::sync::OnceLock::new();

/// Registers the crate-coverage query (the first call wins; later calls are ignored).
pub fn set_crate_coverage(ask: CrateCoverage) {
    let _ = CRATE_COVERAGE.set(ask);
}

/// The members of the crates workspace that no gated nextest command with `--all-features` covers, from the one query that answers it, or
/// `None` when it cannot be asked: the tree has no developer tool (a fixture), or the tool failed (the reason is the second element, never
/// silently ignored: ER-33). The config key `crateCoverage` replaces the query in tests.
fn crate_coverage(ctx: &Ctx) -> (Option<HashSet<String>>, Option<String>) {
    if let Some(list) = ctx.config().get("crateCoverage").as_array() {
        return (Some(list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()), None);
    }
    if !ctx.exists("tools/paddock-dev/Cargo.toml") || !ctx.exists("dev") {
        return (None, None);
    }
    // The query itself lives in a later layer (`packages`, layers.toml): the developer tool registers it at start (`set_crate_coverage`).
    let Some(ask) = CRATE_COVERAGE.get() else {
        return (None, None);
    };
    let asked = || -> Result<HashSet<String>, String> { Ok(ask(ctx.root())?.into_iter().collect()) };
    match asked() {
        Ok(names) => (Some(names), None),
        Err(e) => (None, Some(e.lines().next().unwrap_or("").to_string())),
    }
}

fn join(dir: &str, p: &str) -> String {
    if dir.is_empty() { p.to_string() } else { format!("{dir}/{p}") }
}

fn dir_of(f: &str) -> &str {
    f.rfind('/').map_or("", |i| &f[..i])
}

/// The check.
pub struct C37;

impl Check for C37 {
    fn id(&self) -> &'static str {
        "C37"
    }

    fn rule(&self) -> u32 {
        40
    }

    fn title(&self) -> &'static str {
        "One integration-test binary per crate; every workspace member tested in CI and on the workspace hack"
    }

    fn scope(&self) -> super::CheckScope {
        super::CheckScope::Root
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                ("crates/Cargo.toml", "[workspace]\nmembers = [\"alpha\"]\n"),
                ("crates/alpha/Cargo.toml", "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\n"),
                ("crates/alpha/tests/it/main.rs", "mod one;\n"),
                ("crates/alpha/tests/loose.rs", "#[test]\nfn t() {}\n"),
                (
                    ".gitea/workflows/ci.yml",
                    "jobs:\n  crate:\n    steps:\n      - run: cargo nextest run -p alpha\n",
                ),
            ],
            expect: vec![("crates/alpha/tests/loose.rs", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut out = Vec::new();
        let files = ctx.files();
        let manifests: Vec<&String> = files.iter().filter(|f| *f == "Cargo.toml" || f.ends_with("/Cargo.toml")).collect();
        let allowed = ctx.config().get("ownTestBinaries").as_object().cloned().unwrap_or_default();

        // (a) tests/<name>.rs outside tests/it.
        let mut unread: Vec<String> = Vec::new();
        for m in &manifests {
            match ctx.read(m) {
                None => {
                    unread.push(m.to_string());
                    continue;
                }
                Some(t) if package_name(&t).is_none() => continue,
                Some(_) => {}
            }
            let prefix = join(dir_of(m), "tests/");
            for f in files.iter() {
                if !f.starts_with(&prefix) || !f.ends_with(".rs") || f[prefix.len()..].contains('/') {
                    continue;
                }
                match allowed.get(f.as_str()) {
                    Some(serde_json::Value::String(r)) if !trim(r).is_empty() => continue,
                    Some(_) => {
                        out.push(Finding::error(
                            "C37",
                            40,
                            "paddock.conformance.json",
                            1,
                            format!("ownTestBinaries lists {f} without a reason"),
                            "Say why it needs a test binary of its own (a feature it needs, a process-wide log or hook, no test harness).",
                        ));
                        continue;
                    }
                    None => {}
                }
                out.push(Finding::error(
                    "C37",
                    40,
                    f,
                    1,
                    format!("{f} is a test binary of its own: a crate's integration tests are modules of {prefix}it/main.rs"),
                    format!(
                        "Move it to {prefix}it/ and add a `mod` line to main.rs; if it needs a process of its own, list it in ownTestBinaries of paddock.conformance.json with the reason."
                    ),
                ));
            }
        }
        for f in allowed.keys() {
            if !ctx.exists(f) {
                out.push(Finding::warn(
                    "C37",
                    40,
                    "paddock.conformance.json",
                    1,
                    format!("ownTestBinaries lists {f}, which does not exist"),
                    "Remove the entry.",
                ));
            }
        }

        // (b) workspace members: a CI step, the workspace-hack dependency.
        let workflows = ctx.workflows();
        let commands: Vec<&str> = workflows
            .iter()
            .flat_map(|w| TEST_COMMAND.find_iter(&w.text).map(|m| m.as_str()))
            .collect();
        let per_crate: HashSet<String> = ctx.config().strings("perCrateSteps").into_iter().collect();
        let (coverage, why) = if manifests.iter().any(|m| m.as_str() == "crates/Cargo.toml") {
            crate_coverage(ctx)
        } else {
            (None, None)
        };
        if let Some(why) = why {
            out.push(Finding::warn(
                "C37",
                40,
                "crates/Cargo.toml",
                1,
                format!("the crate-coverage query could not run ({why}); the members of crates/ are read from the workflow text this time"),
                "Run `./dev gates crate-coverage --json` and fix what it prints.",
            ));
        }
        for root in &manifests {
            let Some(text) = ctx.read(root) else {
                unread.push(root.to_string());
                continue;
            };
            let Some(members) = workspace_members(&text) else {
                continue;
            };
            let ws_dir = dir_of(root);
            let hack = ctx.read(&join(ws_dir, ".config/hakari.toml")).and_then(|t| hakari_package(&t));
            let member_dirs: Vec<String> = members
                .iter()
                .flat_map(|p| {
                    let full = join(ws_dir, p);
                    match full.strip_suffix("/*") {
                        None => vec![full],
                        Some(base) => manifests
                            .iter()
                            .filter(|x| dir_of(dir_of(x)) == base)
                            .map(|x| dir_of(x).to_string())
                            .collect(),
                    }
                })
                .collect();
            let whole_workspace = !per_crate.contains(ws_dir);
            for d in member_dirs {
                let manifest = join(&d, "Cargo.toml");
                let text = ctx.read(&manifest);
                if text.is_none() {
                    unread.push(manifest.clone());
                }
                let Some(name) = text.as_deref().and_then(|t| package_name(t)) else {
                    continue;
                };
                if hack.as_deref() == Some(name.as_str()) {
                    continue;
                }
                // crates/ asks the query (one definition of "tested": gated, branch level, --all-features); every other workspace reads the text.
                let tested = match (&coverage, ws_dir) {
                    (Some(gaps), "crates") => !gaps.contains(&name),
                    _ => commands
                        .iter()
                        .any(|c| names_package(c, &name) || (whole_workspace && workspace_tests(c, &name))),
                };
                if !tested {
                    out.push(Finding::error(
                        "C37",
                        40,
                        &manifest,
                        1,
                        format!("{name} is a workspace member that no workflow tests"),
                        format!("Add a CI step for it (`cargo nextest run -p {name}`, as the other members have)."),
                    ));
                }
                if let Some(hack) = &hack {
                    let dep = rx(&format!(r"(?m)^{}(?:\.workspace)?\s*=", regex::escape(hack)));
                    if !dep.is_match(text.as_deref().map_or("", |t| t.as_str())) {
                        out.push(Finding::error(
                            "C37",
                            40,
                            &manifest,
                            1,
                            format!("{name} does not depend on {hack}, so it builds its dependencies with its own feature set"),
                            "Run `cargo hakari generate && cargo hakari manage-deps` in the workspace.",
                        ));
                    }
                }
            }
        }
        CheckOutput {
            findings: out,
            probes: manifests.len().max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{} Cargo.toml files read", manifests.len()),
            },
        }
        .unless_unread(&unread)
    }
}

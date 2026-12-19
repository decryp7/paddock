//! C79: every binary that can start supervised children calls `paddock_proc::guardian::run_if_requested()` in `main` (ADR 0076
//! amendment 2026-11-09, the orphan guardian). The guardian is that binary run again with a reserved variable; a binary without the call
//! never starts one (it logs that the guard is off), so if it is killed its children's trees run on (a headless browser left by a killed
//! test process on CI ran for 2.5 h).
//!
//! Which binaries: every `src/main.rs`, `src/bin/*.rs`, `src/bin/*/main.rs` and `[[bin]] path` of a package whose dependency closure in
//! its workspace's `Cargo.lock` reaches `paddock-proc` through a dependency that is not dev-only (a binary never links its
//! dev-dependencies). The call must be the first statement of `fn main` (comments do not count): the guardian must start before the app
//! does anything else. Test binaries (whose `main` is the harness) opt in with `enable_in_test_binary` and are not checked here.
//! [`ADOPTING`] lists the mains that do not call it yet; it may only shrink: a main missing from it is an error, a listed one is a
//! warning, and a listed one that calls it already is an error until it leaves the list. A `#![no_main]` binary (a fuzz target) has no
//! `main` and is skipped.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C79-orphan-guard-hooks.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c79-*.json` and `tests/it/check_c79.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::rx;
use super::mask::mask_rust;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx};
use regex::Regex;
use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

/// Mains that reach paddock-proc and do not call the guardian yet, each with why; adoption is per app, in its release window. The list
/// only shrinks (ER-46): a main that calls the guardian leaves it in the same change, and growth needs the user.
pub const ADOPTING: [(&str, &str); 46] = [
    ("apps/debrief/app/src-tauri/src/main.rs", "Debrief app: adopts in 1.2"),
    ("apps/debrief/crates/cargo-debrief-plugin/src/main.rs", "Debrief: adopts in 1.2"),
    (
        "apps/debrief/crates/debrief-agent/src/bin/debrief-agent.rs",
        "Debrief: adopts in 1.2",
    ),
    (
        "apps/debrief/crates/debrief-ai-worker/src/bin/fake_llama_server.rs",
        "Debrief test fixture: adopts in 1.2",
    ),
    ("apps/debrief/crates/debrief-ai-worker/src/main.rs", "Debrief: adopts in 1.2"),
    (
        "apps/debrief/crates/debrief-ai/src/bin/fake_worker.rs",
        "Debrief test fixture: adopts in 1.2",
    ),
    ("apps/debrief/crates/debrief-cli/src/bin/debrief.rs", "Debrief: adopts in 1.2"),
    (
        "apps/debrief/crates/debrief-collect/src/bin/debrief-collect.rs",
        "Debrief: adopts in 1.2",
    ),
    (
        "apps/debrief/crates/debrief-ipc/src/bin/fake_child.rs",
        "Debrief test fixture: adopts in 1.2",
    ),
    (
        "apps/debrief/crates/debrief-monitor/src/bin/debrief-monitor.rs",
        "Debrief: adopts in 1.2",
    ),
    (
        "apps/debrief/crates/debrief-plugin-e2e/src/kv.rs",
        "Debrief test plugin: adopts in 1.2",
    ),
    (
        "apps/debrief/crates/debrief-plugin-e2e/src/store_worker.rs",
        "Debrief test plugin: adopts in 1.2",
    ),
    (
        "apps/debrief/crates/debrief-plugin-host/src/bin/fake_plugin.rs",
        "Debrief test fixture: adopts in 1.2",
    ),
    (
        "apps/debrief/crates/debrief-plugin-test/src/bin/fixture.rs",
        "Debrief test fixture: adopts in 1.2",
    ),
    ("apps/debrief/crates/debrief-plugins/src/main.rs", "Debrief: adopts in 1.2"),
    ("apps/debrief/crates/debrief-store-worker/src/main.rs", "Debrief: adopts in 1.2"),
    (
        "apps/debrief/crates/debrief-video/src/bin/fake_ffmpeg.rs",
        "Debrief test fixture: adopts in 1.2",
    ),
    (
        "apps/debrief/examples/plugins/annotator-example/src/main.rs",
        "Debrief example plugin: adopts in 1.2",
    ),
    (
        "apps/debrief/examples/plugins/collector-example/src/main.rs",
        "Debrief example plugin: adopts in 1.2",
    ),
    (
        "apps/debrief/examples/plugins/importer-example/src/main.rs",
        "Debrief example plugin: adopts in 1.2",
    ),
    (
        "apps/debrief/examples/plugins/tool-example/src/main.rs",
        "Debrief example plugin: adopts in 1.2",
    ),
    (
        "apps/debrief/examples/plugins/transform-example/src/main.rs",
        "Debrief example plugin: adopts in 1.2",
    ),
    ("apps/dyno/app/src-tauri/src/main.rs", "Dyno app: adopts in its next release"),
    ("apps/dyno/crates/dyno-agent/src/main.rs", "Dyno: adopts in its next release"),
    ("apps/dyno/crates/dyno-cli/src/main.rs", "Dyno: adopts in its next release"),
    (
        "apps/dyno/crates/dyno-helper/src/main.rs",
        "Dyno helper runs as root: the guardian is off for root binaries (ADR 0076 amendment 2026-11-09), so it does not adopt",
    ),
    (
        "apps/dyno/crates/dyno-plugin-host/src/bin/test_plugin.rs",
        "Dyno test fixture: adopts in its next release",
    ),
    (
        "apps/dyno/plugins/dyno-plugin-example/src/main.rs",
        "Dyno example plugin: adopts in its next release",
    ),
    ("apps/pitcrew/app/src-tauri/src/main.rs", "Pitcrew app: adopts in 1.1"),
    ("apps/pitcrew/crates/pitcrew-service/src/main.rs", "Pitcrew: adopts in 1.1"),
    ("apps/pitwall/app/src-tauri/src/main.rs", "Pitwall app: adopts in 1.1"),
    ("apps/pitwall/crates/pitwall-cli/src/main.rs", "Pitwall: adopts in 1.1"),
    (
        "apps/pitwall/crates/pitwall-server/src/fake_engine_main.rs",
        "Pitwall test fixture (async main): adopts in 1.1",
    ),
    (
        "apps/pitwall/crates/pitwall-server/src/main.rs",
        "Pitwall (async main, needs a plain fn main first): adopts in 1.1",
    ),
    (
        "apps/shell-demo/src-tauri/agent/src/main.rs",
        "shell demo: adopts with the next shared batch",
    ),
    (
        "apps/shell-demo/src-tauri/src/main.rs",
        "shell demo: adopts with the next shared batch",
    ),
    ("apps/spotter/app/src-tauri/src/main.rs", "Spotter app: adopts in its next release"),
    (
        "apps/workbench-demo/src-tauri/src/main.rs",
        "workbench demo: adopts with the next shared batch",
    ),
    (
        "crates/cargo-paddock-plugin/src/main.rs",
        "shared tool: adopts with the next shared batch",
    ),
    (
        "crates/paddock-ipc/src/bin/test_child.rs",
        "shared test fixture: adopts with the next shared batch",
    ),
    (
        "crates/paddock-plugin-test/src/bin/fixture.rs",
        "shared test fixture: adopts with the next shared batch",
    ),
    (
        "crates/paddock-plugin-test/src/bin/fixture_v1.rs",
        "shared test fixture: adopts with the next shared batch",
    ),
    (
        "crates/paddock-plugin-test/src/bin/misbehaving.rs",
        "shared test fixture: adopts with the next shared batch",
    ),
    ("crates/paddock-setup/src/main.rs", "shared tool: adopts with the next shared batch"),
    ("tools/throttle/src/main.rs", "throttle tool: adopts with the next tooling batch"),
    ("tools/paddock-dev/src/main.rs", "paddock-dev: adopts with the next shared batch"),
];

/// `fn main` (any attributes, `async`, a return type), then its body's first statement.
static MAIN_FN: LazyLock<Regex> = LazyLock::new(|| rx(r"\bfn\s+main\s*\(\s*\)[^{;]*\{"));
static FIRST_CALL: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*(?:::)?paddock_proc\s*::\s*guardian\s*::\s*run_if_requested\s*\(\s*\)\s*;"));
/// An `async fn main`, or a `main` under an attribute that wraps it (`#[tokio::main]`, `#[async_std::main]`, ...).
static WRAPPED_MAIN: LazyLock<Regex> =
    LazyLock::new(|| rx(r"(?:#\[[^\]]*\bmain\b[^\]]*\]\s*)+(?:pub\s+)?(?:async\s+)?fn\s+main\b|\basync\s+fn\s+main\b"));
static MAIN: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)src/(main\.rs|bin/[^/]+\.rs|bin/[^/]+/main\.rs)$"));
static NO_MAIN: LazyLock<Regex> = LazyLock::new(|| rx(r"(?mR)^\s*#!\[no_main\]"));
static PACKAGE_NAME: LazyLock<Regex> = LazyLock::new(|| rx(r#"(?mR)^\[package\](?s:.)*?^name\s*=\s*"([^"]+)""#));
static PACKAGE_HEAD: LazyLock<Regex> = LazyLock::new(|| rx(r"(?mR)^\[\[package\]\]\s*$"));
static LOCK_NAME: LazyLock<Regex> = LazyLock::new(|| rx(r#"(?mR)^name = "([^"]+)""#));
static LOCK_DEPS: LazyLock<Regex> = LazyLock::new(|| rx(r"(?mR)^dependencies = \[((?s:.)*?)\]"));
static LOCK_DEP: LazyLock<Regex> = LazyLock::new(|| rx(r#""([^" ]+)[^"]*""#));
static SECTION: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*\[([^\]]+)\]\s*$"));
static DEV_SECTION: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|\.)dev-dependencies$"));
static NORMAL_SECTION: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|\.)(build-)?dependencies$"));
static KEY: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*([A-Za-z0-9_-]+)\s*(?:\.|=)"));
static BIN_HEAD: LazyLock<Regex> = LazyLock::new(|| rx(r"(?mR)^\[\[bin\]\]\s*$"));
static TABLE_START: LazyLock<Regex> = LazyLock::new(|| rx(r"(?mR)^\["));
static BIN_PATH: LazyLock<Regex> = LazyLock::new(|| rx(r#"(?mR)^path\s*=\s*"([^"]+)""#));
static LINE_SPLIT: LazyLock<Regex> = LazyLock::new(|| rx(r"\r?\n"));

/// How a `main` calls the guardian.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainState {
    /// A plain `fn main` whose first statement is the call.
    Hooked,
    /// An `async` or attribute-wrapped `main`: a runtime starts before its body, so the call must move to a plain `fn main`.
    Wrapped,
    /// No call first in `main`.
    Missing,
}

/// How `text`'s `main` calls the guardian (comments and strings masked, so a commented-out call does not count).
pub fn main_state(text: &str) -> MainState {
    let masked = mask_rust(text);
    if WRAPPED_MAIN.is_match(&masked) {
        return MainState::Wrapped;
    }
    match MAIN_FN.find(&masked) {
        Some(m) if FIRST_CALL.is_match(&masked[m.end()..]) => MainState::Hooked,
        _ => MainState::Missing,
    }
}

/// Whether `text`'s plain `fn main` begins with the call.
pub fn calls_first(text: &str) -> bool {
    main_state(text) == MainState::Hooked
}

/// `{ name: [dependency names] }` from a `Cargo.lock` text; a name listed twice (two versions) keeps its last entry.
pub fn lock_graph(text: &str) -> HashMap<String, Vec<String>> {
    let mut graph = HashMap::new();
    for block in PACKAGE_HEAD.split(text).skip(1) {
        let Some(name) = LOCK_NAME.captures(block).map(|c| c[1].to_string()) else {
            continue;
        };
        let deps = LOCK_DEPS.captures(block).map(|c| c[1].to_string()).unwrap_or_default();
        graph.insert(name, LOCK_DEP.captures_iter(&deps).map(|c| c[1].to_string()).collect());
    }
    graph
}

/// The dependencies a manifest names only as dev-dependencies (`[dev-dependencies]`, `[target.'...'.dev-dependencies]`): a binary never
/// links them, so a path to paddock-proc through them alone is not one its `main` can take.
pub fn dev_only(manifest: &str) -> BTreeSet<String> {
    let mut dev = BTreeSet::new();
    let mut normal = BTreeSet::new();
    // 0: neither, 1: dev, 2: normal
    let mut into = 0;
    for line in LINE_SPLIT.split(manifest) {
        if let Some(c) = SECTION.captures(line) {
            let name = super::jsre::trim(&c[1]);
            into = if DEV_SECTION.is_match(name) {
                1
            } else if NORMAL_SECTION.is_match(name) {
                2
            } else {
                0
            };
            continue;
        }
        if let Some(k) = KEY.captures(line) {
            match into {
                1 => dev.insert(k[1].to_string()),
                2 => normal.insert(k[1].to_string()),
                _ => false,
            };
        }
    }
    dev.difference(&normal).cloned().collect()
}

/// Whether `name` reaches `target` in `graph`, leaving out the edges `skip` names for a package (its dev-only dependencies: the lock lists a
/// workspace member's dev-dependencies with its normal ones).
pub fn reaches(
    graph: &HashMap<String, Vec<String>>,
    name: &str,
    target: &str,
    seen: &mut BTreeSet<String>,
    skip: &HashMap<String, BTreeSet<String>>,
) -> bool {
    if name == target {
        return true;
    }
    if !seen.insert(name.to_string()) {
        return false;
    }
    let left = skip.get(name);
    let Some(deps) = graph.get(name) else { return false };
    deps.iter()
        .any(|d| !left.is_some_and(|l| l.contains(d)) && reaches(graph, d, target, seen, skip))
}

fn dir_of(p: &str) -> &str {
    p.rfind('/').map_or("", |i| &p[..i])
}

/// The `[[bin]] path` entries of a `Cargo.toml`, relative to its folder.
pub fn bin_paths(manifest: &str) -> Vec<String> {
    BIN_HEAD
        .split(manifest)
        .skip(1)
        .filter_map(|block| {
            let head = TABLE_START.find(block).map_or(block, |m| &block[..m.start()]);
            BIN_PATH.captures(head).map(|c| c[1].to_string())
        })
        .collect()
}

fn package_name(manifest: &str) -> Option<String> {
    PACKAGE_NAME.captures(manifest).map(|c| c[1].to_string())
}

/// `{ package name: its dev-only dependencies }` for the workspace members whose manifests are under `root`.
fn member_dev_only(files: &[String], read: &dyn Fn(&str) -> Option<String>, root: &str) -> HashMap<String, BTreeSet<String>> {
    let mut out = HashMap::new();
    for m in files
        .iter()
        .filter(|f| f.ends_with("Cargo.toml") && (root.is_empty() || f.starts_with(&format!("{root}/"))))
    {
        let text = read(m).unwrap_or_default();
        if let Some(name) = package_name(&text) {
            out.insert(name, dev_only(&text));
        }
    }
    out
}

/// A main that must call the guardian.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuardedMain {
    /// The path.
    pub file: String,
    /// Its first statement is the call.
    pub hooked: bool,
    /// An `async` or attribute-wrapped `main`.
    pub wrapped: bool,
}

/// The mains (paths) that must call the guardian. `read(path)` gives a file's text or `None`.
pub fn guarded_mains(files: &[String], read: &dyn Fn(&str) -> Option<String>) -> Vec<GuardedMain> {
    let have: BTreeSet<&str> = files.iter().map(String::as_str).collect();
    let nearest = |dir: &str, name: &str| -> Option<String> {
        let mut d = dir;
        loop {
            let p = if d.is_empty() { name.to_string() } else { format!("{d}/{name}") };
            if have.contains(p.as_str()) {
                return Some(p);
            }
            if d.is_empty() {
                return None;
            }
            d = dir_of(d);
        }
    };
    let mut graphs: HashMap<String, HashMap<String, Vec<String>>> = HashMap::new();
    let mut devs: HashMap<String, HashMap<String, BTreeSet<String>>> = HashMap::new();
    let mut out = Vec::new();
    // Mains by convention, then those a manifest names with `[[bin]] path`.
    let named: Vec<String> = files
        .iter()
        .filter(|f| f.ends_with("Cargo.toml"))
        .flat_map(|m| {
            bin_paths(&read(m).unwrap_or_default()).into_iter().map(|p| {
                let joined = if dir_of(m).is_empty() { p } else { format!("{}/{p}", dir_of(m)) };
                joined.replace("/./", "/")
            })
        })
        .collect();
    let mut mains: Vec<String> = Vec::new();
    for f in files
        .iter()
        .filter(|f| MAIN.is_match(f))
        .chain(named.iter().filter(|f| have.contains(f.as_str())))
    {
        if !mains.contains(f) {
            mains.push(f.clone());
        }
    }
    for f in mains {
        if f.contains("/tests/") || f.contains("/fixture/") {
            continue;
        }
        let text = read(&f).unwrap_or_default();
        // A `#![no_main]` binary (a fuzz target: libfuzzer brings `main`) has no `main` to call it from.
        if NO_MAIN.is_match(&mask_rust(&text)) {
            continue;
        }
        let Some(manifest) = nearest(dir_of(&f), "Cargo.toml") else {
            continue;
        };
        let Some(pkg) = package_name(&read(&manifest).unwrap_or_default()) else {
            continue;
        };
        let Some(lock) = nearest(dir_of(&manifest), "Cargo.lock") else {
            continue;
        };
        let graph = graphs
            .entry(lock.clone())
            .or_insert_with(|| lock_graph(&read(&lock).unwrap_or_default()));
        if pkg == "paddock-proc" {
            continue;
        }
        let skip = devs
            .entry(lock.clone())
            .or_insert_with(|| member_dev_only(files, read, dir_of(&lock)));
        if !reaches(graph, &pkg, "paddock-proc", &mut BTreeSet::new(), skip) {
            continue;
        }
        let state = main_state(&text);
        out.push(GuardedMain {
            file: f,
            hooked: state == MainState::Hooked,
            wrapped: state == MainState::Wrapped,
        });
    }
    out
}

/// The findings over `files`, with `adopting` as the list of mains that may still lack the call.
pub fn judge(files: &[String], read: &dyn Fn(&str) -> Option<String>, adopting: &[(&str, &str)]) -> (Vec<Finding>, usize) {
    let fix = "Call `paddock_proc::guardian::run_if_requested();` first thing in `main` (ADR 0076 amendment 2026-11-09).";
    // Paths are relative to the checked root (the repo, or an app's folder in it): a listed path matches by its end.
    let reason = |file: &str| -> Option<&str> {
        adopting
            .iter()
            .find(|(k, _)| *k == file)
            .or_else(|| adopting.iter().find(|(k, _)| k.ends_with(&format!("/{file}"))))
            .map(|(_, why)| *why)
    };
    let mut out = Vec::new();
    let mains = guarded_mains(files, read);
    for GuardedMain { file, hooked, wrapped } in &mains {
        let why = reason(file);
        match (why, *hooked, *wrapped) {
            (Some(_), true, _) => out.push(Finding::error(
                "C79",
                53,
                file,
                1,
                "calls the orphan guardian but is still on ADOPTING",
                "Remove it from ADOPTING in C79 (the list only shrinks).",
            )),
            (Some(why), false, _) => out.push(Finding::warn(
                "C79",
                53,
                file,
                1,
                format!("does not call the orphan guardian yet ({why})"),
                fix,
            )),
            (None, _, true) => out.push(Finding::error(
                "C79",
                53,
                file,
                1,
                "`main` is async or wrapped by an attribute (`#[tokio::main]`, `#[async_std::main]`): a runtime starts before its first statement, so the orphan guardian cannot be called first",
                "Write a plain `fn main` that calls `paddock_proc::guardian::run_if_requested();` first, then builds the runtime and runs the async body on it.",
            )),
            (None, false, false) => out.push(Finding::error(
                "C79",
                53,
                file,
                1,
                "can start supervised children but does not call the orphan guardian first in main: if it is killed, they run on",
                fix,
            )),
            (None, true, false) => {}
        }
    }
    (out, mains.len())
}

/// The check.
pub struct C79;

impl Check for C79 {
    fn id(&self) -> &'static str {
        "C79"
    }

    fn rule(&self) -> u32 {
        53
    }

    fn title(&self) -> &'static str {
        "Binaries that start supervised children call the orphan guardian"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "Cargo.lock",
                    "[[package]]\nname = \"app\"\ndependencies = [\n \"paddock-proc\",\n]\n\n[[package]]\nname = \"paddock-proc\"\n",
                ),
                ("Cargo.toml", "[package]\nname = \"app\"\n"),
                ("src/main.rs", "fn main() {\n    run();\n}\n"),
                ("src/bin/ok.rs", "fn main() {\n    paddock_proc::guardian::run_if_requested();\n}\n"),
            ],
            expect: vec![("src/main.rs", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let files = ctx.files();
        let unread = std::cell::RefCell::new(Vec::<String>::new());
        let read = |p: &str| {
            let text = ctx.read(p).map(|t| t.to_string());
            if text.is_none() && !unread.borrow().iter().any(|u| u == p) {
                unread.borrow_mut().push(p.to_string());
            }
            text
        };
        let (findings, mains) = judge(&files, &read, &ADOPTING);
        let unread: Vec<String> = unread
            .into_inner()
            .into_iter()
            .map(|p| format!("{p} is listed but could not be read"))
            .collect();
        CheckOutput {
            findings,
            probes: mains.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{mains} main(s) that reach paddock-proc read"),
            },
        }
        // The JavaScript check read an unreadable lock, manifest or main as an empty one (no graph, no package, no call): the main was
        // skipped or judged unhooked on no evidence. Blind, never a verdict (ER-33).
        .unless_blind(&unread)
    }
}

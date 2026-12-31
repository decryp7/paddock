//! C99 (ADR 0057, rule 72): no shipped Paddock process uses the macOS Keychain. Ad-hoc and self-signed builds lose silent Keychain
//! access on every update; a read or write of an older build's item raises a password dialog and a blocked call waits with no time limit
//! and no window.
//!
//! 1. Manifest scan of every Cargo.toml that ships (fuzz targets, research harnesses, tools/paddock-dev and conformance fixtures
//!    are not shipped). A table names a crate in its body (a dependency, a renamed one with `package`, a feature entry such as
//!    `paddock-secrets/keyring` or `paddock-secrets?/keyring`) or in its header (`[dependencies.keyring]`). Outside paddock-secrets,
//!    `keyring`, `keyring-core` and the keyring store crates fail under any cfg; on macOS the `paddock-secrets/keyring` feature,
//!    `security-framework`, `security-framework-sys` and `objc2-security` fail unless the table's cfg is one of
//!    `not(target_os = "macos")`, `windows`, `target_os = "windows"`, `target_os = "linux"` (or a Windows or Linux triple).
//!    paddock-secrets itself and paddock-workspace-hack are exempt.
//! 2. Source scan of the code a release ships (.rs .c .cc .cpp .m .mm .h .swift, the .ts under app/src and ui/projects, and the Tauri
//!    capability files): the SecItem/SecKeychain symbols, a `security` subcommand that touches a keychain, and a capability shell scope
//!    that runs `security`. GPUI's functions for passwords (`write_credentials` and its like) are findings too, in our code and in every
//!    dependency but GPUI itself: only while nobody calls them may GPUI's own keychain file be in the build ([`kg::GPUI_KEYCHAIN`]).
//! 3. and 4. For each workspace a paddock.ci.json names, and crates/: `cargo fetch`, `cargo metadata` and `cargo tree` on both Apple
//!    triples ([`keychain_graph`]). A graph finding has its own path (`<dir>/Cargo.lock#<key>`) so a waiver names exactly that finding.
//! 5. The Clippy entries (lint/clippy.toml, compared by C13) ban the Keychain API in the app's own code; a probed workspace with no
//!    clippy.toml at or above it (the two demos, ADR 0057 §3.5) is a warning at `Cargo.lock#clippy-not-measured`.
//!
//! `--scope apps/<app>` (the release path): only that app's files, crates/ and the UI projects it ships are read, so another app's finding
//! cannot block this app's release; a scope matching no file is not measured. `--no-graph` leaves layers 3 and 4 out with a warning. The
//! check's own control is a tree of memory, where cargo can't run: there they are left out too.
//!
//! Never a pass, and no waiver covers it: a tree with a Cargo.toml but no source file, a tree with no Cargo.toml whose CI contract does not
//! say "no Rust", a file or contract that cannot be read, a probe that fails, and a graph without security-framework (the scan was never
//! shown a real call).
//!
//! `tests/it/check_c99.rs` holds the check to the JavaScript answers recorded in `tests/fixtures/check/recorded/c99-*.json`. The JavaScript
//! check read past a contract it could not parse and past a dependency's file it could not read; this one says "not measured".
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use super::finding::Finding;
use super::jsre::{DOT, rx, trim};
use super::outcome::Outcome;
use super::record::Precondition;
use super::util::keychain_graph::{self as kg, MACOS_ONLY_BANNED, ONE_DOOR, Probe, ProbeArgs, Sources};
use super::util::scope;
use super::{Check, CheckOutput, CheckScope, Control, Ctx};
use regex::Regex;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::LazyLock;

const ID: &str = "C99";
const RULE: u32 = 72;
/// An app's CI contract.
const CONTRACT: &str = "paddock.ci.json";

/// Paths that never ship: their manifests and sources are not checked.
static NOT_SHIPPED: LazyLock<Regex> =
    LazyLock::new(|| rx(r"(^|/)fuzz/|^tools/paddock-dev/|(^|/)harness/|^conformance/|(^|/)node_modules/"));
const OFF_MACOS: [&str; 4] = [
    "not(target_os = \"macos\")",
    "windows",
    "target_os = \"windows\"",
    "target_os = \"linux\"",
];
const EXEMPT: [&str; 2] = ["paddock-secrets", "paddock-workspace-hack"];
static SOURCE: LazyLock<Regex> = LazyLock::new(|| rx(r"\.(rs|c|cc|cpp|m|mm|h|swift)$"));
static TS: LazyLock<Regex> = LazyLock::new(|| rx(r"^(.*/)?(app/src|ui/projects)/.*\.ts$"));
static CAPABILITY: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)src-tauri/capabilities/[^/]+\.json$"));
static SUBCOMMANDS: LazyLock<Regex> = LazyLock::new(|| {
    rx(
        r"\b((?:find|add|delete)-(?:generic|internet)-password|find-certificate|find-identity|delete-certificate|delete-identity|add-trusted-cert|create-keychain|unlock-keychain|dump-keychain)\b",
    )
});
/// `import` and `export` are common words: only right after `security` (as in `security export` or `["security", "export"]`).
static IMPORT_EXPORT: LazyLock<Regex> = LazyLock::new(|| rx(r#"\bsecurity\b["'`]?\s*[,)]?\s*["'`]?(import|export)\b"#));
static CFG_QUOTED: LazyLock<Regex> = LazyLock::new(|| rx(r#"^\[target\.(['"])(.*)(['"])\."#));
static CFG_BARE: LazyLock<Regex> = LazyLock::new(|| rx(r"^\[target\.([\w-]+)\."));
static CFG_CALL: LazyLock<Regex> = LazyLock::new(|| rx(r"^cfg\((.*)\)$"));
static OFF_TRIPLE: LazyLock<Regex> = LazyLock::new(|| rx(r"^[\w]+-[\w]+-(windows|linux)[\w-]*$"));
static PACKAGE_NAME: LazyLock<Regex> = LazyLock::new(|| rx(r#"^\s*name\s*=\s*"([^"]+)""#));
static HEADER_CRATE: LazyLock<Regex> = LazyLock::new(|| rx(r"dependencies\.([\w-]+)\]$"));
static KEY: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*([\w-]+)(\.workspace)?\s*="));
static PACKAGE: LazyLock<Regex> = LazyLock::new(|| rx(r#"\bpackage\s*=\s*"([^"]+)""#));
static HEADER_PACKAGE: LazyLock<Regex> = LazyLock::new(|| rx(r#"^\s*package\s*=\s*"([^"]+)""#));
static KEYRING_FEATURE: LazyLock<Regex> = LazyLock::new(|| rx(r#"\bfeatures\s*=\s*\[[^\]]*"keyring""#));
static HEADER_KEYRING_FEATURE: LazyLock<Regex> = LazyLock::new(|| rx(r#"^\s*features\s*=\s*\[[^\]]*"keyring""#));
static FEATURE_ENTRY: LazyLock<Regex> = LazyLock::new(|| rx(r#""paddock-secrets\??/keyring""#));
static SHELL_SECURITY: LazyLock<Regex> = LazyLock::new(|| rx(r#""(cmd|name)"\s*:\s*"(/usr/bin/)?security""#));
static COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(r"#[^\n]*$"));
static TABLE_HEAD: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"^\[[^\]]+\]\s*(?:#{DOT}*)?$")));
static ARRAY_HEAD: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"^\[\[[^\]]+\]\]\s*(?:#{DOT}*)?$")));
static HEAD_COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"\s*#{DOT}*$")));

/// One table of a TOML text.
struct Table<'a> {
    /// The header line, its comment stripped and trimmed.
    header: String,
    /// The table's lines, the header first.
    lines: Vec<&'a str>,
}

/// The tables of a manifest by their header lines. Line based on purpose: a finding names the line.
fn toml_tables(text: &str) -> Vec<Table<'_>> {
    let mut tables: Vec<Table> = Vec::new();
    for l in text.split('\n') {
        if TABLE_HEAD.is_match(l) || ARRAY_HEAD.is_match(l) {
            tables.push(Table {
                header: trim(&HEAD_COMMENT.replace(l, "")).to_string(),
                lines: vec![l],
            });
        } else if let Some(t) = tables.last_mut() {
            t.lines.push(l);
        }
    }
    tables
}

/// The cfg of a table header (`[target.'cfg(windows)'.dependencies]` gives `windows`), or `None` for every target.
fn cfg_of(header: &str) -> Option<String> {
    match CFG_QUOTED.captures(header).filter(|m| m[1] == m[3]) {
        Some(m) => Some(
            CFG_CALL
                .captures(&m[2])
                .map_or_else(|| m[2].to_string(), |c| c[1].trim().to_string()),
        ),
        // A bare target triple.
        None => CFG_BARE.captures(header).map(|m| m[1].to_string()),
    }
}

/// Whether a table's cfg (or target triple) can never be macOS.
fn off_macos(cfg: Option<&str>) -> bool {
    cfg.is_some_and(|c| OFF_MACOS.contains(&c) || OFF_TRIPLE.is_match(c))
}

/// One name a table holds: a crate or a feature, with its line.
enum Named {
    Crate(usize, String),
    Feature(usize),
}

/// The crates and features a table names, each with its 1-based line in the file; `start` is the 0-based line of the table's header.
fn named(header: &str, lines: &[&str], start: usize) -> Vec<Named> {
    let mut out = Vec::new();
    let is_deps = header.contains("dependencies");
    let header_crate = HEADER_CRATE.captures(header).map(|m| m[1].to_string());
    if let Some(c) = &header_crate {
        out.push(Named::Crate(start + 1, c.clone()));
    }
    for (i, raw) in lines.iter().enumerate().skip(1) {
        let l = COMMENT.replace(raw, "");
        let line = start + i + 1;
        if is_deps && header_crate.is_none() {
            let key = KEY.captures(&l).map(|m| m[1].to_string());
            if let Some(k) = &key {
                out.push(Named::Crate(line, k.clone()));
            }
            if let Some(p) = PACKAGE.captures(&l).map(|m| m[1].to_string())
                && Some(&p) != key.as_ref()
            {
                out.push(Named::Crate(line, p));
            }
            // `paddock-secrets = { ..., features = ["keyring"] }`
            if key.as_deref() == Some("paddock-secrets") && KEYRING_FEATURE.is_match(&l) {
                out.push(Named::Feature(line));
            }
        }
        if let Some(c) = &header_crate {
            let pkg = HEADER_PACKAGE.captures(&l).map(|m| m[1].to_string());
            if let Some(p) = &pkg {
                out.push(Named::Crate(line, p.clone()));
            }
            if pkg.as_deref().unwrap_or(c) == "paddock-secrets" && HEADER_KEYRING_FEATURE.is_match(&l) {
                out.push(Named::Feature(line));
            }
        }
        for _ in FEATURE_ENTRY.find_iter(&l) {
            out.push(Named::Feature(line));
        }
    }
    out
}

/// What a manifest names that rule 72 forbids, as `(line, what)`.
pub fn manifest_findings(text: &str) -> Vec<(usize, String)> {
    let tables = toml_tables(text);
    let package = tables
        .iter()
        .find(|t| t.header == "[package]")
        .and_then(|t| t.lines.iter().find_map(|l| PACKAGE_NAME.captures(l).map(|m| m[1].to_string())));
    if package.is_some_and(|p| EXEMPT.contains(&p.as_str())) {
        return Vec::new();
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::new();
    let mut from = 0;
    for t in &tables {
        // The header's own line, found from where the last one was (the JavaScript host's `indexOf` from `from`).
        let start = lines.iter().skip(from).position(|l| *l == t.lines[0]).map_or(from, |i| i + from);
        from = start + 1;
        let off = off_macos(cfg_of(&t.header).as_deref());
        for n in named(&t.header, &t.lines, start) {
            match n {
                Named::Crate(line, c) if ONE_DOOR.contains(&c.as_str()) => {
                    out.push((line, format!("{c} (only paddock-secrets may use it)")))
                }
                Named::Crate(line, c) if !off && MACOS_ONLY_BANNED.contains(&c.as_str()) => out.push((line, format!("{c} on macOS"))),
                Named::Feature(line) if !off => out.push((line, "paddock-secrets/keyring on macOS".to_string())),
                _ => {}
            }
        }
    }
    out
}

/// The Keychain uses in one source or capability file, as `(line, what)`, sorted by line.
pub fn source_findings(file: &str, text: &str) -> Vec<(usize, String)> {
    let line_at = |i: usize| text[..i].matches('\n').count() + 1;
    let mut out = Vec::new();
    if CAPABILITY.is_match(file) {
        if SHELL_SECURITY.is_match(text) && text.contains("shell:") {
            out.push((1, "a shell scope that runs security".to_string()));
        }
        return out;
    }
    for m in kg::SYMBOLS.captures_iter(text).chain(kg::GPUI_CREDENTIALS.captures_iter(text)) {
        out.push((line_at(m.get(0).map_or(0, |g| g.start())), m[1].to_string()));
    }
    for m in SUBCOMMANDS.captures_iter(text) {
        out.push((line_at(m.get(0).map_or(0, |g| g.start())), format!("security {}", &m[1])));
    }
    for m in IMPORT_EXPORT.captures_iter(text) {
        out.push((line_at(m.get(0).map_or(0, |g| g.start())), format!("security {}", &m[1])));
    }
    out.sort_by_key(|(l, _)| *l);
    out
}

fn shipped(f: &str) -> bool {
    !NOT_SHIPPED.is_match(f)
}

fn error(file: &str, message: impl Into<String>, fix: &str) -> Finding {
    Finding::error(ID, RULE, file, 1, message, fix)
}

/// An input the check could not read (a file, cargo, the network, a scope with no file): "not measured", which no waiver covers.
fn cannot_read(f: Finding) -> Finding {
    f.unwaivable().with_outcome(Outcome::NotMeasured)
}

/// A failed positive control: "check broken", which no waiver covers.
fn control_failed(f: Finding) -> Finding {
    f.unwaivable().with_outcome(Outcome::CheckBroken)
}

/// Probes one workspace: its folder, and whether `--all-features` is on.
pub type ProbeFn = Box<dyn Fn(&Path, bool) -> Probe>;

/// How the graph layers get their inputs: the probe of each workspace and the source scan's reads. The check uses cargo and the disk;
/// a test gives stand-ins.
pub struct Inputs {
    /// Probes one workspace.
    pub probe: ProbeFn,
    /// The scan's reads.
    pub sources: Sources,
}

impl Inputs {
    /// Cargo on both Apple triples, with the flags `extra` (a test passes `--offline`), and the disk.
    pub fn real(extra: Vec<String>) -> Inputs {
        let probe = move |dir: &Path, all_features: bool| {
            let args = ProbeArgs {
                extra: &extra,
                targets: &kg::MACOS_TARGETS,
                all_features,
            };
            kg::probe_workspace(dir, &args, &kg::cargo, &|k: &str| std::env::var_os(k).is_some())
        };
        Inputs {
            probe: Box::new(probe),
            sources: kg::disk(),
        }
    }
}

/// The check.
pub struct C99;

impl Check for C99 {
    fn id(&self) -> &'static str {
        ID
    }
    fn rule(&self) -> u32 {
        RULE
    }
    fn title(&self) -> &'static str {
        "No shipped process uses the macOS Keychain (rule 72)"
    }
    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }
    fn control(&self) -> Control {
        control()
    }
    fn run(&self, ctx: &Ctx) -> CheckOutput {
        run(ctx, &Inputs::real(Vec::new()))
    }
}

/// The positive control: a keyring dependency and a Keychain call are found, a shipped tree passes, a fuzz manifest is not read.
fn control() -> Control {
    Control {
        files: vec![
            ("Cargo.toml", "[workspace]\nmembers = [\"app\"]\n"),
            ("app/Cargo.toml", "[package]\nname = \"a\"\n\n[dependencies]\nkeyring = \"4\"\n"),
            ("app/src/lib.rs", "fn f() { unsafe { SecItemAdd(q, p) }; }\nfn g() {}\n"),
            ("fuzz/Cargo.toml", "[package]\nname = \"f\"\n\n[dependencies]\nkeyring = \"4\"\n"),
        ],
        expect: vec![("app/Cargo.toml", 5), ("app/src/lib.rs", 1)],
    }
}

/// The CI contract `file`, parsed; `None` when there is none (one that can't be opened is named by the engine).
fn contract(ctx: &Ctx, file: &str) -> Option<Result<Value, Finding>> {
    let parsed = crate::ci_run::contract::parse(file, &ctx.read(file)?);
    Some(parsed.map_err(|why| Finding::not_looked_at(ID, RULE, file, 1, &why)))
}

/// The check over `ctx` with `inputs`. A file that can't be read is not said here: the engine names it and the run is not measured.
pub fn run(ctx: &Ctx, inputs: &Inputs) -> CheckOutput {
    let done = |findings: Vec<Finding>, probes: usize| CheckOutput {
        findings,
        probes: probes.max(1),
        completed: true,
        precondition: Precondition {
            met: true,
            detail: format!("{probes} files read"),
        },
    };
    let scope = scope::normalize(ctx.scope());
    let all: Vec<String> = ctx.files().iter().filter(|f| shipped(f)).cloned().collect();
    if let Some(s) = &scope
        && !all.iter().any(|f| f.starts_with(&format!("{s}/")))
    {
        return done(
            vec![cannot_read(error(
                ".",
                format!("not measured: --scope {s} matches no file, so nothing was checked"),
                "Name the app folder as it is in the repository (apps/<app>).",
            ))],
            0,
        );
    }
    let files: Vec<String> = all.into_iter().filter(|f| scope::in_scope(scope.as_deref(), f)).collect();
    let manifests: Vec<&String> = files.iter().filter(|f| *f == "Cargo.toml" || f.ends_with("/Cargo.toml")).collect();
    if manifests.is_empty() {
        // No Rust is a pass only when the app's CI contract says so (no `cargo` field); otherwise the scan saw nothing (ER-33).
        let found = match contract(ctx, CONTRACT) {
            Some(Ok(v)) if v.get("cargo").is_none() => Vec::new(),
            Some(Err(not_known)) => vec![not_known],
            _ => vec![cannot_read(error(
                ".",
                "not measured: no Cargo.toml was found, so the manifest scan read nothing",
                "Run the check from the app or repository root, or state \"no Rust\" by leaving `cargo` out of paddock.ci.json.",
            ))],
        };
        return done(found, 0);
    }
    let mut out = Vec::new();
    let mut probes = 0;
    for file in &manifests {
        probes += 1;
        let Some(text) = ctx.read(file) else { continue };
        for (line, what) in manifest_findings(&text) {
            out.push(Finding::error(
                ID,
                RULE,
                file,
                line,
                format!("{file} names {what}: a shipped process must not reach the macOS Keychain"),
                "Use the paddock-secrets Secrets port (an owner-only file on macOS); enable paddock-secrets/keyring only under cfg(not(target_os = \"macos\")) and never depend on keyring or the Keychain crates directly (ADR 0057).",
            ));
        }
    }
    if !files.iter().any(|f| f.ends_with(".rs")) {
        out.push(cannot_read(error(
            manifests[0],
            "not measured: there are Cargo manifests but the source scan read no .rs file, so it cannot see a Keychain call",
            "Run the check from the folder that holds the sources (the app or the repository root).",
        )));
    }
    for file in files
        .iter()
        .filter(|f| SOURCE.is_match(f) || TS.is_match(f) || CAPABILITY.is_match(f))
    {
        probes += 1;
        let Some(text) = ctx.read(file) else { continue };
        for (line, what) in source_findings(file, &text) {
            out.push(Finding::error(
                ID,
                RULE,
                file,
                line,
                format!("{file} uses {what}: a shipped process must not reach the macOS Keychain"),
                "Keep the secret in an owner-only file through paddock-secrets (FileSecrets or SecretFile) instead (ADR 0057, rule 72).",
            ));
        }
    }
    out.extend(graph_layers(ctx, &files, inputs));
    done(out, probes)
}

/// The Cargo workspace folders to probe, with whether `--all-features` is on: each contract's `cargo` folder, and crates/ (the shared
/// libraries, without it). A contract that says nothing usable is a finding, never one workspace less.
fn workspaces(ctx: &Ctx, files: &[String]) -> (Vec<(String, bool)>, Vec<Finding>) {
    let mut dirs: Vec<(String, bool)> = Vec::new();
    let mut unknown = Vec::new();
    for f in files.iter().filter(|x| *x == CONTRACT || x.ends_with(&format!("/{CONTRACT}"))) {
        let cargo = match contract(ctx, f) {
            None => continue,
            Some(Err(not_known)) => {
                unknown.push(not_known);
                continue;
            }
            Some(Ok(v)) => v.get("cargo").cloned(),
        };
        let dir = match cargo {
            None => continue,
            Some(Value::String(dir)) => normalize(&format!("{}/{dir}", f.rsplit_once('/').map_or("", |(d, _)| d))),
            Some(_) => {
                unknown.push(Finding::not_looked_at(ID, RULE, f, 1, "`cargo` is not the name of a folder"));
                continue;
            }
        };
        if !dirs.iter().any(|(d, _)| *d == dir) {
            dirs.push((dir, true));
        }
    }
    if files.iter().any(|f| f == "crates/Cargo.toml" || f == "crates/Cargo.lock") {
        dirs.retain(|(d, _)| d != "crates");
        dirs.push(("crates".into(), false));
    }
    (dirs, unknown)
}

/// `posix.normalize` of a relative path without a trailing slash (`.` for the root).
fn normalize(p: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for s in p.split('/') {
        match s {
            "" | "." => {}
            ".." if parts.last().is_some_and(|l| *l != "..") => {
                parts.pop();
            }
            _ => parts.push(s),
        }
    }
    if parts.is_empty() { ".".into() } else { parts.join("/") }
}

/// Whether `dir` or a folder above it holds a clippy.toml (Clippy reads the nearest one).
fn has_clippy_config(files: &[String], dir: &str) -> bool {
    let mut d = dir.to_string();
    loop {
        let prefix = if d == "." { String::new() } else { format!("{d}/") };
        if files
            .iter()
            .any(|f| *f == format!("{prefix}clippy.toml") || *f == format!("{prefix}.clippy.toml"))
        {
            return true;
        }
        if d == "." || d == "/" {
            return false;
        }
        d = d
            .rsplit_once('/')
            .map_or(".".to_string(), |(p, _)| if p.is_empty() { "/".into() } else { p.to_string() });
    }
}

/// Layers 3 and 4 over the macOS graph of every declared workspace, on both Apple triples.
fn graph_layers(ctx: &Ctx, files: &[String], inputs: &Inputs) -> Vec<Finding> {
    if ctx.is_in_memory() {
        return Vec::new();
    }
    if !ctx.config().graph() {
        return vec![Finding::warn(
            ID,
            RULE,
            ".",
            1,
            "not measured: the macOS dependency graph layers were skipped (--no-graph); only the manifest and source scans ran",
            "Run without --no-graph where the cargo registry is reachable; CI never skips them.",
        )];
    }
    let lock_of = |dir: &str| {
        if dir == "." {
            "Cargo.lock".to_string()
        } else {
            format!("{dir}/Cargo.lock")
        }
    };
    let (spaces, mut out) = workspaces(ctx, files);
    let broken = |lock: &str, dir: &str, why: &str| {
        cannot_read(error(
            lock,
            format!(
                "not measured: the macOS dependency graph of {dir} could not be read ({why}), so a Keychain use in a dependency cannot be seen"
            ),
            "Fix the cause (network to the registry, a Cargo.lock that is out of date, cargo on PATH) and run the check again.",
        ))
    };
    let not_measured = |what: &str, fix: &str| {
        cannot_read(error(
            ".",
            format!("not measured: {what}, so the macOS dependency graph was not probed"),
            fix,
        ))
    };
    if spaces.is_empty() && out.is_empty() {
        return vec![not_measured(
            "no paddock.ci.json names a Cargo workspace",
            "Name the workspace in the app's paddock.ci.json (`cargo`).",
        )];
    }
    let mut control = false;
    for (dir, all_features) in &spaces {
        let lock = lock_of(dir);
        if !files.contains(&lock) {
            out.push(not_measured(
                &format!("{lock} does not exist"),
                "Commit the Cargo.lock of every app workspace (CI installs from it).",
            ));
            continue;
        }
        // per-item: one probe (cargo fetch, metadata and tree) per declared workspace, the graph of each is its own
        let (meta, runs) = match (inputs.probe)(&ctx.root().join(dir), *all_features) {
            Probe::Broken(why) => {
                out.push(broken(&lock, dir, &why));
                continue;
            }
            Probe::Resolved { meta, runs } => (meta, runs),
        };
        let mut merged: BTreeMap<String, kg::Package> = BTreeMap::new();
        let mut merged_order: Vec<String> = Vec::new();
        let mut findings: Vec<(kg::KeyFinding, String)> = Vec::new();
        let mut bad = false;
        for (target, tree) in &runs {
            let graph = match kg::read_graph(&meta, tree) {
                Ok(g) => g,
                Err(why) => {
                    out.push(broken(&lock, dir, &format!("{target}: {why}")));
                    bad = true;
                    break;
                }
            };
            for p in &graph.crates {
                let k = p.label();
                if !merged.contains_key(&k) {
                    merged_order.push(k.clone());
                }
                merged.insert(k, p.clone());
            }
            for f in kg::graph_findings(&graph) {
                if !findings.iter().any(|(x, _)| x.key == f.key) {
                    findings.push((f, target.clone()));
                }
            }
        }
        if bad {
            continue;
        }
        for (f, target) in &findings {
            out.push(error(
                &format!("{lock}#{}", f.key),
                format!("{dir}: {} ({target})", f.what),
                "Keep the Keychain out of the macOS build: use paddock-secrets (an owner-only file on macOS); for a new reviewed TLS or OS parent, add it to BINDING_PARENTS in tools/paddock-dev/src/check/util/keychain_graph.rs after reading what it calls (ADR 0057). Another version of GPUI's keychain file is a question to the user first (GPUI_KEYCHAIN). A waiver names this exact path.",
            ));
        }
        let crates: Vec<kg::Package> = merged_order.iter().filter_map(|k| merged.get(k).cloned()).collect();
        let scan = kg::source_scan(&crates, &inputs.sources, false);
        if let Some(first) = scan.unread.first() {
            out.push(broken(
                &lock,
                dir,
                &format!(
                    "{} of its dependencies could not be read whole, for example {first}",
                    scan.unread.len()
                ),
            ));
        }
        if !scan.unfetched.is_empty() {
            let some: Vec<&str> = scan.unfetched.iter().take(3).map(String::as_str).collect();
            out.push(broken(
                &lock,
                dir,
                &format!(
                    "the sources of {} crates were not downloaded, for example {}",
                    scan.unfetched.len(),
                    some.join(", ")
                ),
            ));
        } else if crates.iter().any(|p| p.source.is_some()) && scan.read == 0 {
            out.push(broken(&lock, dir, "the source scan read no file of any dependency"));
        }
        for f in &scan.findings {
            out.push(error(
                &format!("{lock}#{}", f.key),
                format!("{dir}: dependency {}: a shipped process must not reach the macOS Keychain", f.what),
                "Remove or replace the dependency (or its feature) that calls the Keychain; a binding that only evaluates TLS trust never uses SecItem or SecKeychain symbols.",
            ));
        }
        for b in &scan.binaries {
            out.push(error(
                &format!("{lock}#{}", b.key),
                format!("{dir}: binary, not scanned: {}", b.what),
                "A prebuilt binary cannot be read for Keychain calls: read what it is, then add the crate and series to REVIEWED_BINARIES (tools/paddock-dev/src/check/util/keychain_graph.rs), or waive this exact path with a reason.",
            ));
        }
        // Positive control (ER-33), on the real sources of every probe: the scan must see a Keychain call in security-framework (it binds
        // SecKeychainSetUserInteractionAllowed), or it cannot be trusted to see one elsewhere.
        if let Some(sf) = crates.iter().find(|p| p.name == "security-framework") {
            let seen = kg::source_scan(std::slice::from_ref(sf), &inputs.sources, true);
            if seen
                .findings
                .iter()
                .any(|f| f.key.ends_with(":SecKeychainSetUserInteractionAllowed"))
            {
                control = true;
            } else {
                out.push(control_failed(error(
                    &lock,
                    format!(
                        "check broken: the macOS dependency graph of {dir}: the source scan did not find SecKeychainSetUserInteractionAllowed in {}, so it cannot be trusted to see a Keychain call",
                        sf.label()
                    ),
                    "Probe a workspace whose graph has security-framework, or fix the source scan so it sees the call.",
                )));
            }
        }
        if !has_clippy_config(files, dir) {
            out.push(Finding::warn(
                ID,
                RULE,
                &format!("{lock}#clippy-not-measured"),
                1,
                format!("{dir}: Clippy on macOS: not measured (no clippy.toml at {dir} or above it), so the Keychain API bans (layer 5) do not apply to its own code"),
                "Add a clippy.toml with the Keychain entries of lint/clippy.toml, or leave this recorded deviation (the demos, ADR 0057 §3.5).",
            ));
        }
    }
    // Fail closed: if no probed graph holds security-framework, the scan was never shown a real Keychain call (ER-33).
    if !control && !out.iter().any(|f| f.unwaivable) {
        out.push(control_failed(error(
            ".",
            "check broken: no probed macOS graph contains security-framework, so the source scan was never shown to see a real Keychain call (SecKeychainSetUserInteractionAllowed)",
            "Probe a workspace whose graph has security-framework (every app with TLS does), or fix the probe so it reads the dependency graph.",
        )));
    }
    out
}

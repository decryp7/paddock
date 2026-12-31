//! C99 layers 3 and 4 (ADR 0057 §3): what the dependencies of a shipped macOS build can reach. The port of
//! `conformance/src/util/keychain-graph.mjs`.
//!
//! Layer 4, the graph probe: `cargo tree --target <Apple triple> --all-features` (features resolved per target) for each workspace a
//! `paddock.ci.json` names, plus `crates/` (without `--all-features`: its crates define the optional features), on both Apple triples.
//! `cargo metadata` supplies the packages and their folders. In the macOS graph:
//! - the keyring crates are not allowed at all (the one door, paddock-secrets, enables `keyring` off macOS only);
//! - a Keychain binding crate (security-framework, security-framework-sys, objc2-security) is allowed only below a parent reviewed for
//!   it, at the reviewed major series ([`BINDING_PARENTS`]), so a new parent or a new series is a finding until somebody reads what it
//!   calls;
//! - objc2-security must not have a Sec* Keychain feature on (the SecItem/SecKeychain items are feature-gated).
//!
//! One exception to these two and to the scan below: the one file of GPUI that [`GPUI_KEYCHAIN`] names, in exactly that version, because
//! nobody calls it.
//!
//! Layer 3, the dependency source scan: every non-binding crate of that graph is read for the SecItem/SecKeychain symbols (.rs .c .cc
//! .cpp .m .mm .h .swift; a dependency's tests, examples and benches at its crate root do not ship). A crate that ships a prebuilt
//! binary (.a .dylib .framework ...) cannot be read: it is listed as "binary, not scanned".
//!
//! Never a pass: a tree that does not parse or names a package the metadata lacks, two packages with one name@version, no workspace
//! member, a registry crate that was not fetched, a folder or file of a dependency that can't be read.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::check::jsre::rx;
use paddock_proc::{Limits, Output, command, run_bounded};
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::process::Command;
use std::sync::LazyLock;

/// The Apple triples the probe resolves (both resolve the same cfgs today; a cfg on the architecture would differ).
pub const MACOS_TARGETS: [&str; 2] = ["aarch64-apple-darwin", "x86_64-apple-darwin"];

/// The Keychain symbols of Security.framework (SecItem, SecKeychain, certificate and PKCS12 import into a keychain).
pub static SYMBOLS: LazyLock<Regex> = LazyLock::new(|| {
    rx(
        r"\b(SecItemCopyMatching|SecItemAdd|SecItemUpdate|SecItemDelete|SecItemImport|SecKeychain[A-Z]\w*|SecCertificateAddToKeychain|SecPKCS12Import)\b",
    )
});

/// GPUI's ways to the Keychain (`App` and its platforms have them). Nobody may use them: [`GPUI_KEYCHAIN`] rests on that.
pub static GPUI_CREDENTIALS: LazyLock<Regex> = LazyLock::new(|| rx(r"\b((?:write|read|delete)_credentials(?:_\w+)?)\b"));

/// Crates only paddock-secrets may use (and only off macOS).
pub const ONE_DOOR: [&str; 5] = [
    "keyring",
    "keyring-core",
    "apple-native-keyring-store",
    "windows-native-keyring-store",
    "zbus-secret-service-keyring-store",
];

/// Crates that bind the Keychain API.
pub const MACOS_ONLY_BANNED: [&str; 3] = ["security-framework", "security-framework-sys", "objc2-security"];

/// The parents reviewed to depend on each binding crate without touching a keychain item (2026-11-08), with the reviewed series of the
/// parent ("0.7" for 0.7.x, "3" for 3.x): rustls-platform-verifier (SecTrust evaluation), objc2-service-management (SMAppService login
/// items), paddock-workspace-hack (a feature list, no code), and the bindings on each other. A parent outside its row, or at another
/// series, is a finding.
pub const BINDING_PARENTS: [(&str, &[(&str, &str)]); 3] = [
    ("security-framework", &[("rustls-platform-verifier", "0.7")]),
    (
        "security-framework-sys",
        &[
            ("security-framework", "3"),
            ("rustls-platform-verifier", "0.7"),
            ("paddock-workspace-hack", "0.1"),
        ],
    ),
    ("objc2-security", &[("objc2-service-management", "0.3")]),
];

/// Crates reviewed to ship prebuilt binaries that cannot hold a Keychain call (2026-11-08), at the reviewed series: ring's pregenerated
/// assembler objects of its crypto routines, evtx's and vcpkg's sample Windows DLLs. Any other crate or series with a binary is an error
/// "binary, not scanned" (waivable by its exact path, `Cargo.lock#bin:<name>@<version>`).
pub const REVIEWED_BINARIES: [(&str, &str); 3] = [("ring", "0.17"), ("evtx", "0.15"), ("vcpkg", "0.2")];

/// Exact files reviewed to be test fixtures, not shipped code (2026-11-09): system-deps 6.x keeps a zero-byte
/// `src/tests/lib/libteststatic.a` that only its own unit tests point pkg-config at. A fixture is skipped only while the file is still
/// empty (an archive with content cannot be assumed harmless), at the reviewed series, at that exact path.
pub const REVIEWED_FIXTURES: [(&str, &str, &[&str]); 1] = [("system-deps", "6", &["src/tests/lib/libteststatic.a"])];

/// The one dependency file that may hold Keychain calls, because nobody calls it (decided by the user, 31 December 2026, for exactly this
/// file and this version): the crate, its version and the file. In return [`GPUI_CREDENTIALS`] are findings everywhere else, and it
/// holds for the crate of crates.io alone, whose text the lockfile pins. Another version is a new question to the user.
pub const GPUI_KEYCHAIN: (&str, &str, &str) = ("gpui_platform_apple", "0.3.0", "src/keychain.rs");

/// The one feature of objc2-security that [`GPUI_KEYCHAIN`] switches on.
const GPUI_FEATURE: &str = "SecItem";

/// GPUI's own crates of the macOS build that pass [`GPUI_CREDENTIALS`] on, at the version of [`GPUI_KEYCHAIN`].
const GPUI_CRATES: [&str; 3] = ["gpui", "gpui_platform_macos", GPUI_KEYCHAIN.0];

const CRATES_IO: &str = "registry+https://github.com/rust-lang/crates.io-index";

/// Whether `p` is one of GPUI's own crates, as they were read.
fn of_gpui(p: &Package) -> bool {
    GPUI_CRATES.contains(&p.name.as_str()) && p.version == GPUI_KEYCHAIN.1 && p.source.as_deref() == Some(CRATES_IO)
}

/// The objc2-security features that switch a Keychain item on (ADR 0057 §3.2); the crate gates each Sec* item behind its own.
static KEYCHAIN_FEATURE: LazyLock<Regex> =
    LazyLock::new(|| rx(r"^(SecItem|SecKeychain|SecKeychainItem|SecKeychainSearch|SecImportExport|SecIdentitySearch)$"));
static SOURCE: LazyLock<Regex> = LazyLock::new(|| rx(r"\.(rs|c|cc|cpp|m|mm|h|swift)$"));
static BINARY: LazyLock<Regex> = LazyLock::new(|| rx(r"\.(a|dylib|so|lib|o|dll|framework|xcframework)$"));
static TREE_LINE: LazyLock<Regex> = LazyLock::new(|| rx(r"^(\d+)([^\s]+) v(\S+)(?: \([^)]*\))?\|(.*?)(?: \(\*\))?$"));
static NETWORK: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)spurious network error|transfer too slow|Couldn't resolve host|timed out"));
const SKIP_ROOT_DIRS: [&str; 4] = ["tests", "examples", "benches", "target"];

/// The reviewed series of a version: 0.y.z gives "0.y", x.y.z gives "x".
pub fn series(version: &str) -> String {
    if version.starts_with("0.") {
        version.split('.').take(2).collect::<Vec<_>>().join(".")
    } else {
        version.split('.').next().unwrap_or("").to_string()
    }
}

/// The files of one crate that `accept` takes; none when its folder is not there (it was not fetched).
fn walk_crate(dir: &Path, accept: &Regex, binaries: bool) -> Result<Vec<String>, String> {
    fn walk(d: &Path, rel: &str, accept: &Regex, binaries: bool, out: &mut Vec<String>) -> std::io::Result<()> {
        for e in std::fs::read_dir(d)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            if name == ".git" {
                continue;
            }
            let kind = e.file_type()?;
            if kind.is_dir() {
                if rel.is_empty() && SKIP_ROOT_DIRS.contains(&name.as_str()) {
                    continue;
                }
                // A bundle (.framework, .xcframework) is a binary of its own.
                if binaries && accept.is_match(&name) {
                    out.push(format!("{rel}{name}"));
                }
                walk(&d.join(&name), &format!("{rel}{name}/"), accept, binaries, out)?;
            } else if kind.is_file() && accept.is_match(&name) {
                out.push(format!("{rel}{name}"));
            }
        }
        Ok(())
    }
    let cannot = |e: std::io::Error| format!("{} could not be listed: {e}", dir.display());
    if !dir.try_exists().map_err(cannot)? {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    walk(dir, "", accept, binaries, &mut out).map_err(cannot)?;
    out.sort();
    Ok(out)
}

/// The source files of one crate (relative POSIX paths); tests, examples and benches only count below `src/` and friends.
pub fn crate_sources(dir: &Path) -> Result<Vec<String>, String> {
    walk_crate(dir, &SOURCE, false)
}

/// The prebuilt binaries one crate ships (relative POSIX paths), which no text scan can read.
pub fn crate_binaries(dir: &Path) -> Result<Vec<String>, String> {
    walk_crate(dir, &BINARY, true)
}

/// One package of `cargo metadata`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    /// Its package id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its version.
    pub version: String,
    /// Where it comes from (`None` for a path package).
    pub source: Option<String>,
    /// Its manifest.
    pub manifest_path: String,
}

impl Package {
    /// `name@version`.
    pub fn label(&self) -> String {
        format!("{}@{}", self.name, self.version)
    }
}

/// The macOS graph of one workspace: the non-member packages of the tree, for each key (name@version) the keys of the packages that
/// depend on it, and its enabled features.
#[derive(Debug, Default)]
pub struct Graph {
    /// The packages of the tree that are not workspace members, in tree order.
    pub crates: Vec<Package>,
    /// The parents of each key.
    pub parents: HashMap<String, BTreeSet<String>>,
    /// The enabled features of each key.
    pub features: HashMap<String, Vec<String>>,
}

fn packages_of(meta: &Value) -> Vec<Package> {
    let text = |p: &Value, k: &str| p[k].as_str().unwrap_or_default().to_string();
    meta["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| Package {
            id: text(p, "id"),
            name: text(p, "name"),
            version: text(p, "version"),
            source: p["source"].as_str().map(str::to_string),
            manifest_path: text(p, "manifest_path"),
        })
        .collect()
}

/// Reads the two documents of a probe: `meta` (cargo metadata: packages, folders, workspace members) and `tree` (the text of
/// `cargo tree --prefix depth --format "{p}|{f}"` for one Apple target, which resolves features per target: `cargo metadata` unifies
/// them across targets, so a `keyring` feature enabled for Windows only would show up in it). An error says why they cannot be trusted.
pub fn read_graph(meta: &Value, tree: &str) -> Result<Graph, String> {
    let packages = packages_of(meta);
    let mut by_key: HashMap<String, &Package> = HashMap::new();
    for p in &packages {
        let k = p.label();
        if let Some(had) = by_key.get(&k)
            && had.id != p.id
        {
            return Err(format!(
                "two packages are named {k} ({} and {}), so the tree cannot say which one it means",
                had.id, p.id
            ));
        }
        by_key.insert(k, p);
    }
    let members: BTreeSet<String> = meta["workspace_members"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|id| packages.iter().find(|p| p.id == id))
        .map(Package::label)
        .collect();
    if members.is_empty() {
        return Err("the metadata lists no workspace member".into());
    }
    let mut stack: Vec<String> = Vec::new();
    let mut graph = Graph::default();
    let mut seen: Vec<String> = Vec::new();
    for line in tree.split('\n').filter(|l| !l.is_empty()) {
        let Some(m) = TREE_LINE.captures(line) else {
            let shown: String = line.chars().take(80).collect();
            return Err(format!("the cargo tree output has a line this probe cannot read: {shown}"));
        };
        // A dependency stands one step below its parent at most, so the depth never runs ahead of the lines before it.
        let depth: usize = match m[1].parse() {
            Ok(depth) if depth <= stack.len() => depth,
            _ => {
                return Err(format!(
                    "the cargo tree output jumps to depth {} below {} parents",
                    &m[1],
                    stack.len()
                ));
            }
        };
        let key = format!("{}@{}", &m[2], &m[3]);
        stack.truncate(depth);
        stack.push(key.clone());
        if depth > 0 {
            graph.parents.entry(key.clone()).or_default().insert(stack[depth - 1].clone());
        }
        if !by_key.contains_key(&key) {
            return Err(format!("{key} is in the cargo tree but not in the cargo metadata"));
        }
        if !seen.contains(&key) {
            seen.push(key.clone());
        }
        let f = graph.features.entry(key).or_default();
        for x in m[4].split(',').filter(|x| !x.is_empty()) {
            if !f.iter().any(|have| have == x) {
                f.push(x.to_string());
            }
        }
    }
    if !seen.iter().any(|k| members.contains(k)) {
        return Err("the cargo tree contains no workspace member".into());
    }
    graph.crates = seen
        .iter()
        .filter(|k| !members.contains(*k))
        .filter_map(|k| by_key.get(k).map(|p| (*p).clone()))
        .collect();
    Ok(graph)
}

/// One finding of the graph layers: `key` names it (the waiver path suffix, `Cargo.lock#<key>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyFinding {
    /// The key.
    pub key: String,
    /// What was found.
    pub what: String,
}

fn name_of(key: &str) -> &str {
    key.rfind('@').map_or(key, |i| &key[..i])
}

/// Layer 4: the keyring crates, unreviewed parents of a binding crate and Keychain features of objc2-security in the macOS graph.
pub fn graph_findings(graph: &Graph) -> Vec<KeyFinding> {
    let mut out = Vec::new();
    for p in &graph.crates {
        let k = p.label();
        let parents: Vec<&String> = graph.parents.get(&k).map(|s| s.iter().collect()).unwrap_or_default();
        if ONE_DOOR.contains(&p.name.as_str()) {
            let by: Vec<&str> = parents.iter().map(|x| name_of(x)).collect();
            let by = if by.is_empty() {
                "the workspace".to_string()
            } else {
                by.join(", ")
            };
            out.push(KeyFinding {
                key: p.name.clone(),
                what: format!("{k} is in the macOS build (pulled in by {by}); only paddock-secrets may use it, and only off macOS"),
            });
        } else if MACOS_ONLY_BANNED.contains(&p.name.as_str()) {
            let reviewed: &[(&str, &str)] = BINDING_PARENTS.iter().find(|(n, _)| *n == p.name).map_or(&[], |(_, r)| r);
            let gpui = graph
                .crates
                .iter()
                .find(|x| x.name == GPUI_KEYCHAIN.0 && of_gpui(x))
                .map(Package::label);
            let below_gpui = p.name == "objc2-security" && gpui.is_some_and(|x| parents.contains(&&x));
            for par in &parents {
                let (pn, pv) = (name_of(par), par.rfind('@').map_or("", |i| &par[i + 1..]));
                if below_gpui && pn == GPUI_KEYCHAIN.0 {
                    continue;
                }
                match reviewed.iter().find(|(n, _)| *n == pn) {
                    None => out.push(KeyFinding {
                        key: format!("{}<-{pn}", p.name),
                        what: format!("{k} is in the macOS build below {par}, which has not been reviewed to leave keychain items alone"),
                    }),
                    Some((_, s)) if *s != series(pv) => out.push(KeyFinding {
                        key: format!("{}<-{pn}", p.name),
                        what: format!("{k} is in the macOS build below {par}; only the {s} series of {pn} was reviewed"),
                    }),
                    Some(_) => {}
                }
            }
            if p.name == "objc2-security" {
                let on: Vec<&str> = graph
                    .features
                    .get(&k)
                    .into_iter()
                    .flatten()
                    .map(String::as_str)
                    .filter(|f| KEYCHAIN_FEATURE.is_match(f) && !(below_gpui && *f == GPUI_FEATURE))
                    .collect();
                if !on.is_empty() {
                    out.push(KeyFinding {
                        key: "objc2-security:features".into(),
                        what: format!("{k} has the Keychain features {} on in the macOS build", on.join(", ")),
                    });
                }
            }
        }
    }
    out
}

/// A crate's `(file, text)` sources or its binaries, by its manifest path; an error names what could not be read.
pub type Reader<T> = Box<dyn Fn(&str) -> Result<Vec<T>, String>>;

/// What the source scan reads: the source files of a crate by its manifest, and its prebuilt binaries (both injectable for tests).
pub struct Sources {
    /// `(file, text)` of a crate's sources.
    pub read: Reader<(String, String)>,
    /// A crate's prebuilt binaries.
    pub binaries: Reader<String>,
}

/// The folder of a crate, by its manifest path.
fn folder(manifest_path: &str) -> &Path {
    Path::new(manifest_path).parent().unwrap_or(Path::new("."))
}

/// Reads a crate's sources from disk. A file in another encoding is searched too: the symbols are plain ASCII.
pub fn read_sources(manifest_path: &str) -> Result<Vec<(String, String)>, String> {
    let dir = folder(manifest_path);
    let mut out = Vec::new();
    // per-item: one read per source file of a dependency, the scan's input itself
    for f in crate_sources(dir)? {
        let bytes = std::fs::read(dir.join(&f)).map_err(|e| format!("{} could not be read: {e}", dir.join(&f).display()))?;
        out.push((f, String::from_utf8_lossy(&bytes).into_owned()));
    }
    Ok(out)
}

/// Lists a crate's binaries from disk.
pub fn list_binaries(manifest_path: &str) -> Result<Vec<String>, String> {
    crate_binaries(folder(manifest_path))
}

/// The scan of the files on disk.
pub fn disk() -> Sources {
    Sources {
        read: Box::new(read_sources),
        binaries: Box::new(list_binaries),
    }
}

/// What layer 3 found.
#[derive(Debug, Default)]
pub struct Scan {
    /// The Keychain symbols in a dependency's sources.
    pub findings: Vec<KeyFinding>,
    /// How many source files it read.
    pub read: usize,
    /// The registry crates with no source (not fetched).
    pub unfetched: Vec<String>,
    /// What is there and could not be read, and why.
    pub unread: Vec<String>,
    /// The prebuilt binaries no text scan can read.
    pub binaries: Vec<KeyFinding>,
}

/// True for a binary that is a reviewed fixture of its crate and has no bytes.
fn reviewed_empty_fixture(p: &Package, rel: &str) -> bool {
    let Some((_, s, files)) = REVIEWED_FIXTURES.iter().find(|(n, _, _)| *n == p.name) else {
        return false;
    };
    if *s != series(&p.version) || !files.contains(&rel) {
        return false;
    }
    // conformance: dropped-error — a size that nobody can read is not "empty": the file then counts as a binary, which is an error
    matches!(std::fs::metadata(folder(&p.manifest_path).join(rel)), Ok(m) if m.len() == 0)
}

/// Layer 3: the Keychain symbols, and calls of GPUI's functions for them, in the sources of the graph's crates. The binding crates define the symbols and are skipped unless
/// `scan_bindings` is set (the positive control scans them to prove the scan sees a real call).
pub fn source_scan(crates: &[Package], src: &Sources, scan_bindings: bool) -> Scan {
    let mut scan = Scan::default();
    for p in crates {
        let reviewed = REVIEWED_BINARIES.iter().any(|(n, s)| *n == p.name && *s == series(&p.version));
        let mut bins = Vec::new();
        if !reviewed {
            match (src.binaries)(&p.manifest_path) {
                Ok(all) => bins.extend(all.into_iter().filter(|b| !reviewed_empty_fixture(p, b))),
                Err(why) => scan.unread.push(why),
            }
        }
        if !bins.is_empty() {
            let more = if bins.len() > 3 {
                format!(" and {} more", bins.len() - 3)
            } else {
                String::new()
            };
            scan.binaries.push(KeyFinding {
                key: format!("bin:{}", p.label()),
                what: format!(
                    "{}: {}{more}",
                    p.label(),
                    bins.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
                ),
            });
        }
        // Their parents are reviewed in graph_findings.
        if !scan_bindings && MACOS_ONLY_BANNED.contains(&p.name.as_str()) {
            continue;
        }
        let files = match (src.read)(&p.manifest_path) {
            Ok(files) => files,
            Err(why) => {
                scan.unread.push(why);
                continue;
            }
        };
        if files.is_empty() {
            if p.source.is_some() {
                scan.unfetched.push(p.label());
            }
            continue;
        }
        scan.read += files.len();
        for (file, text) in &files {
            let mut seen: Vec<&str> = Vec::new();
            let theirs = of_gpui(p);
            let sys = SYMBOLS
                .captures_iter(text)
                .filter(|_| !(theirs && p.name == GPUI_KEYCHAIN.0 && file == GPUI_KEYCHAIN.2));
            for m in sys.chain(GPUI_CREDENTIALS.captures_iter(text).filter(|_| !theirs)) {
                let s = m.get(1).map_or("", |g| g.as_str());
                if !seen.contains(&s) {
                    seen.push(s);
                }
            }
            for s in seen {
                scan.findings.push(KeyFinding {
                    key: format!("src:{}:{s}", p.label()),
                    what: format!("{} ({file}) uses {s}", p.label()),
                });
            }
        }
    }
    scan
}

/// What a probe of one workspace gave: the metadata and one tree per Apple target, or why it could not be trusted.
#[derive(Debug)]
pub enum Probe {
    /// The documents.
    Resolved {
        /// `cargo metadata`.
        meta: Value,
        /// `(target, cargo tree text)`.
        runs: Vec<(String, String)>,
    },
    /// Why not.
    Broken(String),
}

/// How the probe runs cargo: `extra` flags (a test passes `--offline`), the targets, and whether `--all-features` is on (off for
/// `crates/`).
pub struct ProbeArgs<'a> {
    /// Extra cargo flags.
    pub extra: &'a [String],
    /// The targets (the Apple triples; a test gives the Windows one as a control).
    pub targets: &'a [&'a str],
    /// `--all-features`.
    pub all_features: bool,
}

/// Runs a command to its end, or says why it did not run.
pub type Spawn<'a> = &'a dyn Fn(Command) -> Result<Output, String>;

/// Starts cargo for real.
pub fn cargo(c: Command) -> Result<Output, String> {
    let args: Vec<String> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    crate::test_cost::charge_argv("check::util::keychain_graph::cargo", "cargo", &args)?;
    run_bounded(c, Limits::hang_guarded().max_output(256 << 20)).map_err(|why| format!("it did not run: {why}"))
}

/// Fetches and resolves one workspace for each target. Needs a Cargo.lock (`--locked`: a lock that would change is an error).
/// `inherited` says whether the caller's environment has a variable: its own network limits for cargo win.
pub fn probe_workspace(dir: &Path, args: &ProbeArgs, spawn: Spawn, inherited: &dyn Fn(&str) -> bool) -> Probe {
    match resolve(dir, args, spawn, inherited) {
        Ok((meta, runs)) => Probe::Resolved { meta, runs },
        Err(why) => Probe::Broken(why),
    }
}

/// The metadata and the trees of [`Probe::Resolved`].
type Documents = (Value, Vec<(String, String)>);

fn resolve(dir: &Path, args: &ProbeArgs, spawn: Spawn, inherited: &dyn Fn(&str) -> bool) -> Result<Documents, String> {
    let cargo = |words: &[&str]| {
        let mut c = command("cargo");
        // A check never installs a toolchain.
        c.current_dir(dir).args(words).args(args.extra).env("RUSTUP_AUTO_INSTALL", "0");
        c
    };
    let resolving = |words: &[&str]| {
        let mut c = cargo(words);
        if args.all_features {
            c.arg("--all-features");
        }
        c
    };
    let text_of = |what: &str, out: Output| -> Result<String, String> {
        if out.success() {
            return out.stdout().text().map_err(|cut| format!("{what}: {cut}"));
        }
        let how = out.unfinished().map_or_else(|| "failed".to_string(), str::to_string);
        let text = out.stderr().last_words();
        let lines: Vec<&str> = text.trim().lines().collect();
        Err(format!("{what} {how}: {}", lines[lines.len().saturating_sub(3)..].join(" | ")))
    };
    // One fetch for every target, with cargo's own network limits: how often it tries again, and how long a request may crawl
    // (https://doc.rust-lang.org/cargo/reference/config.html#nethttp). The other calls find everything there.
    let mut fetch = cargo(&["fetch", "--locked"]);
    for t in args.targets {
        fetch.args(["--target", t]);
    }
    for (k, v) in [("CARGO_NET_RETRY", "1"), ("CARGO_HTTP_TIMEOUT", "20")] {
        if !inherited(k) {
            fetch.env(k, v);
        }
    }
    let fetched = spawn(fetch).map_err(|why| format!("cargo fetch: {why}"))?;
    text_of("cargo fetch", fetched).map_err(|why| {
        if NETWORK.is_match(&why) {
            "cargo fetch: network timeout talking to the registries (crates.io and the project's own); retry the job".to_string()
        } else {
            why
        }
    })?;
    let run = |what: &str, c: Command| spawn(c).map_err(|why| format!("{what}: {why}")).and_then(|out| text_of(what, out));
    let meta = run("cargo metadata", resolving(&["metadata", "--locked", "--format-version", "1"]))?;
    let meta = serde_json::from_str(&meta).map_err(|e| format!("cargo metadata printed no JSON ({e})"))?;
    let mut runs = Vec::new();
    for t in args.targets {
        let words = [
            "tree",
            "--workspace",
            "--locked",
            "--target",
            t,
            "--edges",
            "normal,build",
            "--prefix",
            "depth",
            "--format",
            "{p}|{f}",
        ];
        runs.push(((*t).to_string(), run(&format!("cargo tree --target {t}"), resolving(&words))?));
    }
    Ok((meta, runs))
}

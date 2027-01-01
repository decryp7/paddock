//! C155: the declared `hostTests` exceptions are consistent with the OS placement derived from the code (OS-scoped tests, user decision
//! 2026-11-22: "a test runs on an OS only if its code behaves differently there"; ADR 0117 §7, WP-6).
//!
//! The placement is derived, not declared ([`crate::os_placement`] reads the `os` edges of the repository graph: an OS `cfg` and
//! `cfg!`, an OS-API crate, an entry point of the portable layer, `CARGO_CFG_TARGET_OS` in a build script, `env::consts::OS`,
//! `process.platform`, an OS-behaviour dependency, and the import edge from a host module to the module it calls). A package or module
//! with a mark runs on the Windows and macOS legs, one without runs on Linux only, so "OS code that nobody listed" cannot happen any
//! more. What is declared are the exceptions (`hostTests.add`, `skip`, `only` of `crates/paddock.ci.json`,
//! `apps/<app>/paddock.ci.json`, `tools/paddock-dev/paddock.ci.json`, read through [`crate::host_tests`], ER-42), each with a reason,
//! and this check reports where an exception contradicts the code:
//!
//! 1. **bad-contract**: a `hostTests` the reader refuses (an unknown key, an exception without a reason).
//! 2. **stale-entry**: an exception that names no package of the workspace and no module of paddock-dev (a typo or a deleted crate).
//! 3. **redundant-exception**: an `add` the code already derives, or a `skip` that names code with no OS mark: the entry can go, the list
//!    only shrinks.
//! 4. **skipped-os-code**: a module that `skip.modules` keeps on Linux holds an OS signal: it is not pure logic.
//! 5. **os-code-windows**: a package or module that `only` gives to macOS holds Windows code: that code would never run on Windows.
//! 6. **os-removal**: an entry of `skip` or `only`, or a `fullRun`, that the contract at the merge base does not have. Taking an OS away from code that
//!    runs there is the unsafe direction and needs the user's approval (ER-46): the check compares every `skip` and `only` entry with the
//!    contract at the merge base (the one comparison [`super::baseline::growth`], the reader C53 and the allow lists use) and reports the
//!    added ones as one unwaivable finding at the contract. `add` is free and is not compared. The comparison runs on a checkout only: an
//!    in-memory tree has nothing to compare, and where git gives no merge base it warns (an error in CI), never silence. An entry the
//!    user approved is recorded in [`APPROVALS`] (`docs/os-removals.toml`: the contract, the removal keys, `by = "user"`, the date and
//!    why) and is not counted; an approval that is not the user's, or a register the check cannot read, is a finding of its own. The
//!    register is itself shrink-only (ER-46): an approval its merge-base copy lacks is one unwaivable finding (so writing `by = "user"`
//!    approves nothing unseen), and an approval of an entry the merge base already has, or the contract no longer has, is stale.
//!
//! Positive controls ([`Check::control`], ER-33): a `skip` over a module with an OS signal, an `only` over Windows code, a stale name
//! and a redundant `add` each go red, and `tests/it/os_scoped.rs` shows the same on the real tree and sources, and that the derived
//! placement is exactly what the contracts resolve to.
//!
//! **Blocking (errors, mode gate) since its first green run on the real tree, ci.yml run 9065 (11cd82593, 2026-11-25; ER-41).**

use super::baseline::{self, Growth};
use super::finding::Finding;
use super::growth_approval::{self, Reverts, Standing, UNDO_NEEDS_THE_USER};
use super::outcome::Outcome;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use crate::host_tests::{Derived, Exception, Exceptions, resolved_covers};
use crate::os_placement::{self, Placement, RustcLex};
use paddock_approvals::{OsRemovals, Severity, Verdict, parse_os_removals};
use paddock_repo_graph::model::extract::BulkRead;
use paddock_repo_graph::model::mounts::CrateModules;
use paddock_repo_graph::model::os::{is_test_file, rust_sites};
use std::collections::BTreeSet;

const RULE: u32 = 3;

/// The files of a check's tree, in the one bulk call the extractor makes.
struct CtxBulk<'a>(&'a Ctx<'a>);

impl BulkRead for CtxBulk<'_> {
    fn read_all(&self, paths: &[String]) -> Vec<paddock_repo_graph::model::extract::Read> {
        // The check's tree reader answers present or not; it has no read error of its own to pass on.
        paths.iter().map(|p| Ok(self.0.read(p).map(|t| (*t).clone()))).collect()
    }
}

/// Whether a test-name prefix (`ci_host::`) covers `module`, or `module` covers the prefix: the entry and the module are on one branch.
fn on_branch(prefix: &str, module: &str) -> bool {
    module.starts_with(prefix) || prefix.starts_with(module)
}

fn is_prefix(name: &str) -> bool {
    name.ends_with("::")
}

/// Whether an entry's name belongs to the workspace: a member package, or a prefix of some module (or a module below it).
fn known(name: &str, derived: &Derived) -> bool {
    if is_prefix(name) {
        derived.known_modules.iter().any(|m| on_branch(name, m))
    } else {
        derived.known_packages.contains(name)
    }
}

/// The marks of the derived names an entry covers: a package itself, or every derived module on its branch.
fn covered_marks<'a>(name: &str, p: &'a Placement) -> Vec<&'a (String, String)> {
    let keys: Vec<&String> = if is_prefix(name) {
        p.derived.modules.iter().filter(|m| m.starts_with(name)).collect()
    } else {
        p.derived.packages.iter().filter(|x| x.as_str() == name).collect()
    };
    keys.into_iter().flat_map(|k| p.why.get(k).into_iter().flatten()).collect()
}

/// The `skip` and `only` entries and `fullRun` as the keys the merge-base comparison counts: an entry that is new takes an OS away. The groups
/// that come back in a full run are part of its key, so taking one out is a new key.
fn removal_keys(ex: &Exceptions) -> Vec<String> {
    keys_with(ex, &[])
}

/// [`removal_keys`], where a `fullRun` that one of the `known` keys allows has that key: the same host, and every group of the key comes back. A
/// group more that comes back takes nothing away, so it needs nobody.
fn keys_with(ex: &Exceptions, known: &[&String]) -> Vec<String> {
    let mut out = Vec::new();
    for s in &ex.skip {
        if s.modules.is_empty() {
            out.push(format!("skip {}", s.name));
        }
        out.extend(s.modules.iter().map(|m| format!("skip {} {m}", s.name)));
    }
    for o in &ex.only {
        out.push(format!("only {} {}", o.os.as_deref().unwrap_or(""), o.name));
    }
    if let Some(f) = &ex.full_run {
        let own = format!("full {}, and also {}", f.os, f.add.join(" ")).trim_end().to_string();
        let start = format!("full {}, and also", f.os);
        let allows = |key: &str| {
            key.strip_prefix(&start)
                .is_some_and(|groups| groups.split_whitespace().all(|g| f.add.iter().any(|a| a == g)))
        };
        let of_known = known.iter().find(|k| allows(k)).map(|k| k.to_string());
        out.push(of_known.unwrap_or(own));
    }
    out.sort();
    out.dedup();
    out
}

/// The register of the user's approvals of `skip` and `only` entries (os-removal, ER-46).
pub const APPROVALS: &str = "docs/os-removals.toml";

/// One workspace under check.
struct Workspace<'a> {
    root: &'a str,
    contract: &'a str,
}

/// The check.
pub struct C155;

impl C155 {
    fn workspace(&self, ctx: &Ctx, w: &Workspace, ex: &Exceptions, register: &OsRemovals, out: &mut Vec<Finding>, probes: &mut usize) {
        let files = ctx.tree_files();
        let prefix = format!("{}/", w.root);
        *probes += files.iter().filter(|f| f.starts_with(&prefix) && f.ends_with(".rs")).count();
        let placement = match os_placement::derive(w.root, &files, &CtxBulk(ctx)) {
            Ok(p) => p,
            Err(why) => {
                out.push(Finding::error(
                    "C155",
                    RULE,
                    w.contract,
                    1,
                    format!("the OS placement of {} cannot be derived: {why}", w.root),
                    "fix the file the reason names (it must be readable text), then run the check again",
                ));
                return;
            }
        };
        let d = &placement.derived;
        let finding = |msg: String, fix: String| Finding::error("C155", RULE, w.contract, 1, msg, fix);
        let all: Vec<(&str, &Exception)> = ex
            .add
            .iter()
            .map(|e| ("add", e))
            .chain(ex.skip.iter().map(|e| ("skip", e)))
            .chain(ex.only.iter().map(|e| ("only", e)))
            .collect();
        for (key, e) in &all {
            if !known(&e.name, d) {
                out.push(finding(
                    format!(
                        "[stale-entry] `hostTests.{key}` names `{}`, which is no member package of {} and no module of it",
                        e.name, w.root
                    ),
                    "Delete the entry or fix its spelling: a typo here silently drops that code's host tests.".into(),
                ));
            }
        }
        for name in ex.full_run.iter().flat_map(|f| &f.add).filter(|n| !known(n, d)) {
            out.push(finding(
                format!(
                    "[stale-entry] `hostTests.fullRun.add` names `{name}`, which is no module of {}",
                    w.root
                ),
                "Fix its spelling: a typo here silently drops that code's tests from the full run.".into(),
            ));
        }
        for (i, e) in ex.add.iter().enumerate() {
            // Redundant: without this entry the resolved placement already runs the name on every host.
            let mut without = ex.clone();
            without.add.remove(i);
            let derived_already = resolved_covers(&without.resolved(d), &e.name);
            if known(&e.name, d) && derived_already {
                out.push(finding(
                    format!(
                        "[redundant-exception] `hostTests.add` lists `{}`, which the code already marks as OS-specific",
                        e.name
                    ),
                    format!(
                        "Delete the entry from {}: the placement is derived, only what the code cannot say is declared.",
                        w.contract
                    ),
                ));
            }
        }
        for e in ex.skip.iter().filter(|e| e.modules.is_empty()) {
            if known(&e.name, d) && covered_marks(&e.name, &placement).is_empty() {
                out.push(finding(
                    format!(
                        "[redundant-exception] `hostTests.skip` keeps `{}` on Linux, which the code does not mark as OS-specific",
                        e.name
                    ),
                    format!("Delete the entry from {}: unmarked code runs on Linux only already.", w.contract),
                ));
            }
        }
        // `skip.modules`: a module of a host package that holds an OS signal is not pure logic.
        for e in ex.skip.iter().filter(|e| !e.modules.is_empty()) {
            let Some(dir) = placement.dirs.get(&e.name) else { continue };
            let src = format!("{dir}/src/");
            let mine = files.iter().filter(|f| f.starts_with(&src) && f.ends_with(".rs"));
            let texts: Vec<(&String, _)> = mine.filter_map(|f| Some((f, ctx.read(f)?))).collect();
            let not_known = |(file, why): (String, String)| {
                finding(
                    format!(
                        "which modules `hostTests.skip` keeps on Linux for `{}` is not known: {file}: {why}",
                        e.name
                    ),
                    "Repair the file, then run the check again.".into(),
                )
            };
            let modules = match CrateModules::read(dir, texts.iter().map(|(f, t)| (f.as_str(), t.as_str())), &RustcLex) {
                Ok(modules) => modules,
                Err(why) => {
                    out.push(not_known(why));
                    continue;
                }
            };
            for (f, text) in &texts {
                let module = match modules.of(f) {
                    Ok(Some(module)) => module,
                    Ok(None) => continue,
                    Err(why) => {
                        out.push(not_known((f.to_string(), why)));
                        continue;
                    }
                };
                if !e.modules.iter().any(|p| format!("{module}::").starts_with(p.as_str())) {
                    continue;
                }
                *probes += 1;
                let sites = rust_sites(text, is_test_file(f), f.ends_with("build.rs"), &RustcLex);
                if let Some(s) = sites.first() {
                    out.push(Finding::error(
                        "C155",
                        RULE,
                        f,
                        s.line,
                        format!(
                            "[skipped-os-code] `{}` keeps `{module}::` on Linux (`hostTests.skip`) but it has an OS-specific site: {f}:{} ({})",
                            e.name,
                            s.line,
                            s.kind.name()
                        ),
                        format!("Remove `{module}::` from `hostTests.skip` for `{}` in {}.", e.name, w.contract),
                    ));
                }
            }
        }
        let resolved = ex.resolved(d);
        for e in &ex.only {
            if e.os.as_deref() == Some("windows-latest") {
                continue;
            }
            // Windows code a more specific entry puts back on every host (an `add` of the module the host code calls) is tested there.
            let on_windows = |m: &&String| !resolved_covers(&resolved, m);
            let holder = if is_prefix(&e.name) {
                placement.windows.iter().filter(on_windows).find(|m| m.starts_with(&e.name))
            } else {
                placement.windows.get(&e.name).filter(on_windows)
            };
            if let Some(holder) = holder {
                out.push(finding(
                    format!(
                        "[os-code-windows] `{}` is tested only on macOS (`hostTests.only`) but `{holder}` holds Windows code: it would never run on Windows",
                        e.name
                    ),
                    format!(
                        "Remove the `only` entry for `{}` in {} (it then runs on every host), or remove the Windows code.",
                        e.name, w.contract
                    ),
                ));
            }
        }
        // Taking an OS away needs the user (ER-46): every `skip` and `only` entry the merge base lacks and the user's register does not
        // approve. The merge base's entries come from the one comparison (`baseline::growth`); an approval the merge base already
        // covers, or of an entry the contract no longer has, is stale: the register only shrinks.
        let current = removal_keys(ex);
        if (current.is_empty() && !register.records.iter().any(|r| r.contract == w.contract))
            || ctx.is_in_memory()
            || !baseline::is_work_tree(ctx.root())
        {
            return;
        }
        let old: std::cell::RefCell<BTreeSet<String>> = Default::default();
        let entries_of = |text: &str| -> Result<Vec<String>, String> {
            // An older commit's contract: parsed leniently (`contract::parse_text` says why).
            let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
            let parsed = Exceptions::parse(&v, w.contract)?;
            let keys = parsed.map(|e| removal_keys(&e)).unwrap_or_default();
            *old.borrow_mut() = keys.iter().cloned().collect();
            Ok(keys)
        };
        let exact = |k: &String| k.clone();
        match baseline::growth(ctx.root(), &ctx.base_ref(), w.contract, &current, &entries_of, &exact, None) {
            Growth::Unmeasured(why) => out.push(baseline::unmeasured_finding(
                ctx.must_see_its_target(),
                "C155",
                RULE,
                w.contract,
                "the OS removals of hostTests",
                &why,
            )),
            Growth::Added { base, .. } => {
                let old = old.into_inner();
                let short = &base[..base.len().min(9)];
                let approved = register
                    .records
                    .iter()
                    .filter(|r| r.contract == w.contract)
                    .flat_map(|r| &r.entries);
                let known: Vec<&String> = old.iter().chain(approved).collect();
                let current_set: BTreeSet<String> = keys_with(ex, &known).into_iter().collect();
                // What the branch adds: the entries the merge base lacks (one comparison, the caller's: ER-46).
                let added_set: BTreeSet<String> = current_set.iter().filter(|k| !old.contains(*k)).cloned().collect();
                let stage = ctx.stage();
                // An approval the merge base's register already carries is spent for the tree that inherits it, never stale (decision 811).
                let inherited = match inherited_approvals(ctx) {
                    Ok(keys) => keys,
                    Err(why) => {
                        out.push(*why);
                        return;
                    }
                };
                let mut missing = 0;
                for kv in paddock_approvals::judge_os_removals(register, w.contract, &current_set, &added_set) {
                    let Some(severity) = paddock_approvals::severity(stage, &kv.verdict, true) else {
                        continue;
                    };
                    match &kv.verdict {
                        Verdict::Missing { .. } => missing += 1,
                        Verdict::Mismatch { why } => {
                            // Not approved: it still counts among the entries the branch adds without the user's approval.
                            missing += 1;
                            out.push(
                                Finding::error(
                                    "C155",
                                    RULE,
                                    APPROVALS,
                                    1,
                                    format!("[os-removal] the approval of `{}` in {APPROVALS} does not count: {why}", kv.key),
                                    "Remove the entry, or get the user's own approval for the removal (ER-46).",
                                )
                                .unwaivable(),
                            );
                        }
                        // Quiet only while the contract still has the entry: an approval of an entry the branch removed must go.
                        // It asks whether the approval allows the contract, not for the same key: main's own may have a group more by now.
                        Verdict::Stale { .. }
                            if keys_with(ex, &[&kv.key]).contains(&kv.key) && inherited.contains(&format!("{} {}", w.contract, kv.key)) => {
                        }
                        Verdict::Stale { why } => {
                            out.push(growth_approval::at_severity(stale_approval(w.contract, &kv.key, why), severity))
                        }
                        Verdict::Approved => {}
                    }
                }
                if missing > 0 {
                    // Every Missing key has the same severity at one stage.
                    let severity = paddock_approvals::severity(
                        stage,
                        &Verdict::Missing {
                            line_to_add: String::new(),
                        },
                        true,
                    )
                    .unwrap_or(Severity::Error);
                    out.push(growth_approval::at_severity(
                        finding(
                            format!(
                                "[os-removal] {missing} `skip`, `only` or `fullRun` entr{} not in {} at the merge base {short}: it takes an operating system away from code the derivation puts there",
                                if missing == 1 { "y is" } else { "ies are" },
                                w.contract,
                            ),
                            format!("Remove the entries, or get the user's approval for the removal in {APPROVALS} (ER-46); `add` needs none. {UNDO_NEEDS_THE_USER}"),
                        )
                        .unwaivable()
                        .as_base_growth(),
                        severity,
                    ));
                }
            }
        }
    }
}

/// The approvals that the merge base's register has.
///
/// # Errors
/// They are not known, so no approval is judged: the finding that refuses the run.
fn inherited_approvals(ctx: &Ctx) -> Result<BTreeSet<String>, Box<Finding>> {
    let refused = |why: String, next: &str| {
        let message = format!("[os-removal] not measured: which approvals {APPROVALS} has at the merge base: {why}");
        Box::new(Finding::error("C155", RULE, APPROVALS, 1, message, next).with_outcome(Outcome::NotMeasured))
    };
    let bytes = growth_approval::register_at_merge_base(ctx, APPROVALS).map_err(|why| refused(why, crate::base_ref::NOT_READ))?;
    // No older version stands in here, as it does for the gates' register: it may hold an approval that the user took back since.
    let person = "Main's own file got there past C155, so no branch can repair it alone: ask the user, who decides which approvals hold.";
    let text = String::from_utf8(bytes.unwrap_or_default()).map_err(|_| refused("it is not UTF-8".into(), person))?;
    text.parse::<toml::Table>()
        .map_err(|why| refused(format!("it is no TOML: {why}"), person))?;
    let form = "Let `paddock_approvals::parse_os_removals` read the form that the merge base has, here or in a landing before this one.";
    let register = parse_os_removals(&text).map_err(|why| refused(why.to_string(), form))?;
    Ok(register.keys().into_iter().collect())
}

/// The finding for an approval the register no longer needs (it only shrinks, ER-46).
fn stale_approval(contract: &str, key: &str, why: &str) -> Finding {
    Finding::error(
        "C155",
        RULE,
        APPROVALS,
        1,
        format!("[os-removal] stale approval `{key}` of {contract}: {why}"),
        format!("Remove `{key}` from {APPROVALS} (the register only shrinks; an approval leaves once the merge base has its entry)."),
    )
}

/// The register is itself a shrink-only list (ER-46, final review P1-2): an approval the merge base's register lacks is growth, one
/// unwaivable finding, so no agent can approve a removal by writing `by = "user"`. The user's approval of growth is the shared
/// reader's ([`growth_approval`]: one `[[register_growth]]` entry in docs/gates.toml). An undo never brings an approval back by itself: it is a
/// right (ER-41), and the user who took it back decides again.
fn register_growth(ctx: &Ctx, register: &OsRemovals) -> Option<Finding> {
    let current = register.keys();
    if current.is_empty() || ctx.is_in_memory() || !baseline::is_work_tree(ctx.root()) {
        return None;
    }
    let entries_of = |text: &str| parse_os_removals(text).map(|a| a.keys()).map_err(|e| e.to_string());
    let exact = |k: &String| k.clone();
    match baseline::growth(ctx.root(), &ctx.base_ref(), APPROVALS, &current, &entries_of, &exact, None) {
        Growth::Unmeasured(why) => Some(baseline::unmeasured_finding(
            ctx.must_see_its_target(),
            "C155",
            RULE,
            APPROVALS,
            "the register of approvals",
            &why,
        )),
        Growth::Added { added: 0, .. } => growth_approval::stale_finding(ctx, "C155", RULE),
        Growth::Added { base, added, fresh, .. } => {
            let (detail, ask, severity) = match growth_approval::standing(ctx, "C155", &fresh, &Reverts::NeedTheUser) {
                Standing::Approved => return None,
                Standing::Stands { detail, ask, severity } => (detail, ask, severity),
            };
            Some(growth_approval::at_severity(
                Finding::error(
                    "C155",
                    RULE,
                    APPROVALS,
                    1,
                    format!(
                        "[os-removal] the register of approvals grew: {added} approval{} not in {APPROVALS} at the merge base {}; only the user approves a removal{detail}",
                        if added == 1 { " is" } else { "s are" },
                        &base[..base.len().min(9)]
                    ),
                    format!("Remove the added approvals. {ask}"),
                )
                .unwaivable()
                .as_base_growth(),
                severity,
            ))
        }
    }
}

impl Check for C155 {
    fn id(&self) -> &'static str {
        "C155"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "hostTests exceptions agree with the OS placement derived from the code"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn mode(&self) -> Mode {
        Mode::Gate
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "crates/paddock.ci.json",
                    r#"{"hostTests": {
  "add": [{"name": "paddock-ghost", "reason": "a name that is no package"}, {"name": "paddock-c", "reason": "already marked by its cfg"}],
  "skip": [{"name": "paddock-a", "modules": ["model::"], "reason": "claimed to be pure logic"}],
  "only": [{"os": "macos-latest", "name": "paddock-b", "reason": "claimed to be a dev Mac tool"}]
}}"#,
                ),
                (
                    "crates/Cargo.toml",
                    "[workspace]\nmembers = [\"paddock-a\", \"paddock-b\", \"paddock-c\", \"paddock-d\"]\n",
                ),
                ("crates/paddock-a/Cargo.toml", "[package]\nname = \"paddock-a\"\n"),
                ("crates/paddock-a/src/lib.rs", "mod model;\n"),
                ("crates/paddock-a/src/model.rs", "fn pure() {}\n#[cfg(windows)]\nfn win() {}\n"),
                ("crates/paddock-b/Cargo.toml", "[package]\nname = \"paddock-b\"\n"),
                (
                    "crates/paddock-b/src/lib.rs",
                    "fn f() {\n    let _ = windows_sys::Win32::Foundation::CloseHandle;\n}\n",
                ),
                ("crates/paddock-c/Cargo.toml", "[package]\nname = \"paddock-c\"\n"),
                ("crates/paddock-c/src/lib.rs", "#[cfg(unix)]\nfn u() {}\n"),
                ("crates/paddock-d/Cargo.toml", "[package]\nname = \"paddock-d\"\n"),
                (
                    "crates/paddock-d/src/lib.rs",
                    "// cfg(windows) in a comment\nfn f() { let _ = \"std::process::Command\"; }\n",
                ),
            ],
            // (file, line) of each finding: the module with a cfg (skipped-os-code), and at the contract the stale entry, the redundant
            // add and the macOS-only package with Windows code.
            expect: vec![
                ("crates/paddock-a/src/model.rs", 2),
                ("crates/paddock.ci.json", 1),
                ("crates/paddock.ci.json", 1),
                ("crates/paddock.ci.json", 1),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let mut probes = 0;
        let files = ctx.tree_files();
        let mut declared = 0;
        // The user's approvals; a register that cannot be read approves nothing and is a finding (fail closed).
        let own = match ctx.read(APPROVALS) {
            Some(text) => parse_os_removals(&text).map_err(|why| why.to_string()),
            None if ctx.exists(APPROVALS) => Err("it is there and can't be read as UTF-8 text".into()),
            None => Ok(OsRemovals::default()),
        };
        let register = match own {
            Ok(a) => a,
            Err(why) => {
                findings.push(
                    Finding::error(
                        "C155",
                        RULE,
                        APPROVALS,
                        1,
                        format!("[os-removal] the register of approvals cannot be used: {why}"),
                        "Fix the register: it is UTF-8 text, and each [[approved]] names contract, by = \"user\", date, why and entries (the keys C155 reports).",
                    )
                    .unwaivable(),
                );
                OsRemovals::default()
            }
        };
        findings.extend(register_growth(ctx, &register));
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for (root, contract) in os_placement::workspaces(&files) {
            let Some(text) = ctx.read(&contract) else { continue };
            let value: serde_json::Value = match crate::ci_run::contract::parse_text(&text) {
                Ok(v) => v,
                Err(e) => {
                    findings.push(Finding::error(
                        "C155",
                        RULE,
                        &contract,
                        1,
                        format!("[bad-contract] {e}"),
                        "Fix the file.",
                    ));
                    continue;
                }
            };
            let ex = match Exceptions::parse(&value, &contract) {
                Ok(Some(e)) => e,
                Ok(None) => continue,
                Err(e) => {
                    findings.push(Finding::error(
                        "C155",
                        RULE,
                        &contract,
                        1,
                        format!("[bad-contract] {e}"),
                        "Fix `hostTests` (docs/research/2026-11-22-os-scoped-tests.md; the shape is in tools/paddock-dev/src/host_tests/mod.rs).",
                    ));
                    continue;
                }
            };
            declared += 1;
            seen.insert(contract.clone());
            self.workspace(
                ctx,
                &Workspace {
                    root: &root,
                    contract: &contract,
                },
                &ex,
                &register,
                &mut findings,
                &mut probes,
            );
        }
        // An approval of a contract that declares no hostTests approves nothing any more.
        if !ctx.is_in_memory() {
            // An approval is stale by the stage's policy like any other (a warning on a branch, an error at landing).
            let sev = paddock_approvals::severity(ctx.stage(), &Verdict::Stale { why: String::new() }, false).unwrap_or(Severity::Error);
            for r in register.records.iter().filter(|r| !seen.contains(&r.contract)) {
                for k in &r.entries {
                    findings.push(growth_approval::at_severity(
                        stale_approval(&r.contract, k, "the contract declares no hostTests"),
                        sev,
                    ));
                }
            }
        }
        CheckOutput {
            findings,
            probes,
            completed: true,
            precondition: Precondition {
                met: declared > 0 || ctx.is_in_memory(),
                detail: format!("{declared} hostTests declared, {probes} source files read"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ex(v: serde_json::Value) -> Exceptions {
        Exceptions::parse(&json!({ "hostTests": v }), "x.json").unwrap().unwrap()
    }

    #[test]
    fn removal_keys_name_every_skip_and_only_entry_and_never_an_add() {
        let e = ex(json!({
            "add": [{"name": "a", "reason": "a reason here"}],
            "skip": [{"name": "p", "modules": ["m::", "n::"], "reason": "pure logic"}, {"name": "q", "reason": "no tests at all"}],
            "only": [{"os": "macos-latest", "name": "t::", "reason": "a dev Mac tool"}]
        }));
        assert_eq!(removal_keys(&e), ["only macos-latest t::", "skip p m::", "skip p n::", "skip q"]);
        assert!(removal_keys(&ex(json!({"add": [{"name": "a", "reason": "a reason here"}]}))).is_empty());
        // The groups that come back are part of the key, in one order: with one of them gone it is another key, which nobody approved.
        let full = |add: &[&str]| {
            let full = json!({"os": "windows-latest", "add": add, "reason": "no system in them"});
            removal_keys(&ex(json!({"fullRun": full})))
        };
        assert_eq!(full(&["runs::", "next::"]), ["full windows-latest, and also next:: runs::"]);
        assert_eq!(full(&["runs::"]), ["full windows-latest, and also runs::"]);
        // A known key allows more that comes back, never less, and never another host.
        let with = |add: &[&str], known: &str| {
            let full = json!({"os": "windows-latest", "add": add, "reason": "no system in them"});
            keys_with(&ex(json!({"fullRun": full})), &[&known.to_string()]) == [known]
        };
        assert!(with(&["a::", "b::"], "full windows-latest, and also b::"));
        assert!(with(&["a::"], "full windows-latest, and also"));
        assert!(!with(&["a::"], "full windows-latest, and also a:: b::"));
        assert!(!with(&["a::", "b::"], "full macos-latest, and also b::"));
    }

    #[test]
    fn a_prefix_is_known_when_it_is_on_a_branch_with_a_module() {
        let d = Derived {
            known_modules: ["ci_host::kept_clone::".to_string()].into(),
            known_packages: ["p".to_string()].into(),
            ..Derived::default()
        };
        assert!(known("ci_host::", &d), "a folder prefix above a module");
        assert!(known("ci_host::kept_clone::", &d));
        assert!(
            known("ci_host::kept_clone::deep::", &d),
            "a prefix below a file module names its items"
        );
        assert!(!known("other::", &d));
        assert!(known("p", &d) && !known("q", &d));
    }
}

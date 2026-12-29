//! `./dev check run` (RT-5): the Rust host and its first checks, held to the answers the JavaScript host gave before C39, C53 and
//! C124 were retired from it (pair P3, ADR 0022 amendment 2026-11-19).
//!
//! - `fixture_*`: the recorded answers of the JS runner on `tests/fixtures/check/cases` (`expected.json`, written by `generate.mjs`
//!   before the JS modules were retired, and `masked.json`); these need no node.
//! - the recorded cases of `tests/fixtures/check/recorded` (`c39-c53-*`, `c124-*`): token soup, baselines against a merge base, this
//!   tree's findings as a ceiling. `live_mask_*` still runs the JS `maskRust` helper (`conformance/src/util/mask-rust.mjs`, which the
//!   checks left on the JS host share) over every tracked `.rs` file; when node is missing: a note on a workstation, a failure in CI on
//!   Linux (so a missing oracle cannot let the comparison pass unseen), a `::notice::` on the other CI legs.
//! - the host: `--only`, `--files`, run records, `not measured`, `check broken`, the report shape and the CLI.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::check::mask::mask_rust;
use paddock_dev::check::tree::Tree;
use paddock_dev::check::{RunOptions, registry, run_checks, run_checks_in};
use paddock_testkit::TestCommand;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The checks the recorded JS findings cover (C39 and C53); later checks have their own parity tests (check_c120.rs).
fn legacy_registry() -> Vec<Box<dyn paddock_dev::check::Check>> {
    registry().into_iter().filter(|c| matches!(c.id(), "C39" | "C53")).collect()
}

fn manifest() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

pub(crate) fn repo_root() -> PathBuf {
    crate::full_tree(manifest().ancestors().nth(2).unwrap())
}

/// The base of a test over the LIVE tree, as a commit id read from the clone's own refs, with no network (ER-14: a test never asks the
/// real server, and `base_ref::resolve` refuses it under a test run): the merge base of HEAD and the clone's `origin/main`, else `HEAD`
/// (a clone that has no `origin/main` compares a commit with its first parent). The checks themselves, run by the gates on the real
/// tree, resolve against the real remote.
pub(crate) fn live_base(root: &Path) -> String {
    let git = paddock_dev::git::Git::new(root);
    git.text(&["merge-base", "HEAD", "origin/main"])
        .map(|t| t.trim().to_string())
        .ok()
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "HEAD".to_string())
}

fn fixtures() -> PathBuf {
    manifest().join("tests/fixtures/check")
}

pub(crate) fn skip(reason: &str) {
    let ci = ["CI", "GITHUB_ACTIONS"].iter().any(|k| std::env::var(k).is_ok_and(|v| v == "true"));
    if ci && cfg!(target_os = "linux") {
        panic!("the live comparison cannot run in CI: {reason}");
    }
    if ci {
        println!("::notice::the live comparison against the conformance host was skipped on this host: {reason}. The Linux leg runs it.");
    } else {
        eprintln!("skipped: {reason}");
    }
}

pub(crate) fn has_node() -> bool {
    TestCommand::new("node").arg("--version").output().is_ok_and(|o| o.status.success())
}

/// The fixture cases materialized into a scratch tree (`a__b__c.rs.txt` is `a/b/c.rs`).
fn materialize() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for e in std::fs::read_dir(fixtures().join("cases")).unwrap() {
        let name = e.unwrap().file_name().to_string_lossy().into_owned();
        let rel = name.trim_end_matches(".txt").replace("__", "/");
        let to = d.path().join(&rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(fixtures().join("cases").join(&name), to).unwrap();
    }
    d
}

fn options(root: &Path) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::bare("fixture"),
        scope: None,
        only: Some(vec!["C39".into(), "C53".into()]),
        files: None,
        today: "2026-11-10".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
        main_run: false,
    }
}

fn read_json(p: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

/// The findings as the JS host writes them. The Rust host's growth finding adds the line the user writes to approve the growth
/// (`check::growth_approval`, the one reader, Rust only: tested in `check_growth_approval.rs`); the JS port has no such reader, so that
/// sentence of a `fix` is left out of a comparison.
pub fn js_findings(findings: &Value) -> Value {
    let mut findings = findings.clone();
    for f in findings.as_array_mut().into_iter().flatten() {
        if let Some(fix) = f["fix"]
            .as_str()
            .and_then(|t| t.split(" The user records it in docs/gates.toml:").next())
        {
            f["fix"] = json!(fix);
        }
    }
    findings
}

/// The part of a report the JS host also writes.
fn shared_part(v: &Value) -> Value {
    json!({"app": v["app"], "checks": v["checks"], "findings": js_findings(&v["findings"]), "waived": v["waived"], "errors": v["errors"], "warnings": v["warnings"]})
}

#[test]
fn fixture_findings_equal_the_recorded_js_findings_exactly() {
    let tree = materialize();
    let r = run_checks(&options(tree.path()), &legacy_registry()).unwrap();
    let got = shared_part(&r.json());
    if crate::golden::bless() {
        // A reviewed bless (refused in CI): the recorded answer becomes what the Rust host answers now, in the file's own format.
        std::fs::write(
            fixtures().join("expected.json"),
            format!("{}\n", serde_json::to_string_pretty(&got).unwrap()),
        )
        .unwrap();
    }
    let want = shared_part(&read_json(&fixtures().join("expected.json")));
    // Same values and, as text, the same key order and finding order.
    assert_eq!(got, want);
    assert_eq!(
        serde_json::to_string_pretty(&got).unwrap(),
        serde_json::to_string_pretty(&want).unwrap()
    );
    assert!(
        r.errors() > 40 && r.waived.iter().filter(|w| !w.inline).count() == 3 && r.waived.iter().filter(|w| w.inline).count() == 10,
        "the fixture must exercise many findings, the dated waivers and the inline ones (listed under waived, ER-33)"
    );
}

/// The tree reports its work: once when the listing is done and once per file read from disk (a cached read is no new work), so a
/// run over a slow disk can be judged on progress (ADR 0071).
#[test]
fn a_tree_reports_the_listing_and_every_file_it_reads_once() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "fn a() {}").unwrap();
    std::fs::write(dir.path().join("b.rs"), "fn b() {}").unwrap();
    let ticks = std::rc::Rc::new(std::cell::Cell::new(0u32));
    let seen = ticks.clone();
    let tree = Tree::open(dir.path()).with_progress(move || seen.set(seen.get() + 1));
    assert_eq!(ticks.get(), 0, "nothing is read until asked");
    assert_eq!(tree.files().len(), 2);
    assert_eq!(ticks.get(), 1, "the listing");
    tree.files();
    assert_eq!(ticks.get(), 1, "a listing is made once");
    tree.read("a.rs").unwrap();
    tree.read("b.rs").unwrap();
    tree.read("a.rs").unwrap();
    assert_eq!(ticks.get(), 3, "two files read from disk, the repeat served from the cache");
}

/// The mask of `text` as JavaScript's twin writes it: there a character counts UTF-16 units, here bytes.
fn mask_as_in_js(text: &str) -> String {
    let masked = mask_rust(text);
    assert_eq!(masked.len(), text.len(), "a blank for each byte");
    let mut out = String::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        if masked[i..].starts_with(c) {
            out.push(c);
        } else {
            out.extend(std::iter::repeat_n(' ', c.len_utf16()));
        }
    }
    out
}

#[test]
fn fixture_masks_equal_the_recorded_js_masks() {
    let want = read_json(&fixtures().join("masked.json"));
    let tree = materialize();
    let mut n = 0;
    for (rel, masked) in want.as_object().unwrap() {
        let text = String::from_utf8_lossy(&std::fs::read(tree.path().join(rel)).unwrap()).into_owned();
        assert_eq!(mask_as_in_js(&text), masked.as_str().unwrap(), "{rel}");
        n += 1;
    }
    assert!(n >= 14, "{n} cases masked");
}

/// Runs a node program (an ES module given on the command line) in the repository and returns its standard output.
pub(crate) fn node(driver: &str, env: &[(&str, String)]) -> String {
    let mut c = TestCommand::new("node");
    c.args(["--input-type=module", "-e", driver]).current_dir(repo_root());
    // The parity runs measure growth against `origin/main` of their own repository, whatever the caller's environment says.
    c.env_remove("PADDOCK_BASE_REF");
    for (k, v) in env {
        c.env(k, v);
    }
    let out = c.output().expect("node");
    assert!(out.status.success(), "node failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// The longest a whole-repository live run may finish no unit of work (a file read, parsed or masked) before it is called hung
/// (ADR 0071). A slow disk or a loaded host stretches the run, never this: 42-49 s quiet against over 240 s under I/O load, and
/// every one of those seconds finished files. nextest's slow-timeout (`.config/nextest.toml`) is only the backstop.
// conformance: hang-guard
pub(crate) const LIVE_STALL: std::time::Duration = std::time::Duration::from_secs(120);

/// A report's findings split into the findings about the base of a shrink-only list and the check's own findings: `(base, own)`.
///
/// A checkout with no merge base (a shallow nightly checkout has no `HEAD^1`, a missing target ref) cannot compare a baseline or allow list
/// with it and says so as a finding about the checkout, not about the code (ER-21: C186 forgot to filter it and went red on nightlies 9578
/// and 9661; C173 and others each filtered it on their own); a branch that adds the list or an entry has growth to show the user. A live or
/// fixture test of a baseline-type check judges only `own`. The two kinds are told by the typed marker a finding carries
/// (`Finding::base`, set by `baseline::unmeasured_finding` and the allow list), never by its message (ER-42). `base` stays in the result,
/// so a test can still say the base was reported and not hidden.
pub(crate) fn split_base_findings(
    r: &paddock_dev::check::RunResult,
) -> (
    Vec<&paddock_dev::check::finding::Finding>,
    Vec<&paddock_dev::check::finding::Finding>,
) {
    split_base_findings_of(&r.findings)
}

/// [`split_base_findings`] over findings a test already holds (a `CheckOutput`'s, say).
pub(crate) fn split_base_findings_of(
    findings: &[paddock_dev::check::finding::Finding],
) -> (
    Vec<&paddock_dev::check::finding::Finding>,
    Vec<&paddock_dev::check::finding::Finding>,
) {
    findings.iter().partition(|f| f.base.is_some())
}

/// [`node`] for a driver that prints a `.` line per unit of work: every such line is a tick of `progress`, and everything else it
/// prints is the answer, returned. The child's end (its exit status) ends the wait; a hang ends it through the progress guard
/// around the call.
pub(crate) fn node_ticking(driver: &str, env: &[(&str, String)], progress: &paddock_testkit::Progress) -> String {
    use std::io::{BufRead, Read};
    let mut c = TestCommand::new("node");
    c.args(["--input-type=module", "-e", driver])
        .current_dir(repo_root())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for (k, v) in env {
        c.env(k, v);
    }
    let mut child = c.spawn().expect("node");
    let mut stderr = child.stderr.take().unwrap();
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        drop(stderr.read_to_string(&mut text));
        text
    });
    let mut answer = String::new();
    for line in std::io::BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok) {
        if line == "." {
            progress.tick();
        } else {
            answer.push_str(&line);
            answer.push('\n');
        }
    }
    let status = child.wait().unwrap();
    let errors = errors.join().unwrap();
    assert!(status.success(), "node failed: {errors}");
    answer
}

#[test]
fn tree_live_tree_run_is_sound() {
    let root = repo_root();
    // The Rust host reports every file it reads: a slow disk passes, a run that reads nothing for LIVE_STALL does not.
    let r = paddock_testkit::guarded("the Rust check host over the live tree", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let opts = RunOptions {
                config: paddock_dev::check::config::Config::bare("paddock"),
                scope: None,
                today: paddock_dev::check::today_utc(),
                base_ref: Some(live_base(&root)),
                ci: Some(false),
                main_run: false,
                ..options(&root)
            };
            let tree = Tree::open(&root).with_progress(move || progress.tick());
            run_checks_in(&tree, &opts, &legacy_registry()).unwrap()
        }
    });
    crate::recorded::assert_live_tree_sound("c39-c53", &r.json());
    assert!(r.waived.len() > 5, "the tree's own waivers must be exercised");
}

#[test]
fn tree_live_mask_equals_the_js_mask_on_every_tracked_rust_file() {
    if !has_node() {
        return skip("node is not installed");
    }
    let root = repo_root();
    #[expect(
        clippy::disallowed_methods,
        reason = "git lists the files of this repository; the test waits for it"
    )]
    let listed = Command::new("git")
        .args(["ls-files", "-z", "--", "*.rs"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(listed.status.success());
    let files: Vec<String> = String::from_utf8_lossy(&listed.stdout)
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    assert!(files.len() > 1000, "the golden needs every tracked .rs file, found {}", files.len());
    // The JS side masks every file and prints a line per file; the Rust side then masks and compares each file. Both count as
    // progress, so a disk that is slow under load passes and one that finishes no file for LIVE_STALL does not.
    let differ = paddock_testkit::guarded("masking every tracked .rs file in JS and in Rust", LIVE_STALL, move |progress| {
        let out = tempfile::tempdir().unwrap();
        const DRIVER: &str = r#"
import { pathToFileURL } from 'node:url';
import { join } from 'node:path';
import { readFileSync, writeFileSync } from 'node:fs';
const { maskRust } = await import(pathToFileURL(join(process.cwd(), 'conformance/src/util/mask-rust.mjs')).href);
const files = JSON.parse(readFileSync(process.env.RT5_LIST, 'utf8'));
files.forEach((f, i) => { writeFileSync(join(process.env.RT5_OUT, `${i}.txt`), maskRust(readFileSync(f, 'utf8')), 'utf8'); process.stdout.write('.\n'); });
"#;
        let list = out.path().join("list.json");
        std::fs::write(&list, serde_json::to_string(&files).unwrap()).unwrap();
        node_ticking(
            DRIVER,
            &[
                ("RT5_LIST", list.display().to_string()),
                ("RT5_OUT", out.path().display().to_string()),
            ],
            &progress,
        );
        let mut differ = Vec::new();
        for (i, f) in files.iter().enumerate() {
            let text = String::from_utf8_lossy(&std::fs::read(root.join(f)).unwrap()).into_owned();
            let want = std::fs::read(out.path().join(format!("{i}.txt"))).unwrap();
            if mask_as_in_js(&text).as_bytes() != want.as_slice() {
                differ.push(f.clone());
            }
            progress.tick();
        }
        (differ, files.len())
    });
    let (differ, total) = differ;
    assert!(
        differ.is_empty(),
        "{} of {} files are masked differently from the JS maskRust: {:?}",
        differ.len(),
        total,
        &differ[..differ.len().min(5)]
    );
}

#[test]
fn only_selects_checks_and_an_unknown_id_is_refused() {
    let tree = materialize();
    let mut o = options(tree.path());
    o.only = Some(vec!["C53".into()]);
    let r = run_checks(&o, &legacy_registry()).unwrap();
    assert_eq!(r.checks, ["C53"]);
    assert!(r.findings.iter().all(|f| f.check != "C39"));
    o.only = Some(vec!["C39".into(), "C999".into()]);
    assert_eq!(run_checks(&o, &legacy_registry()).err().unwrap().0, ["C999"]);
}

#[test]
fn files_scopes_the_run_and_the_record_says_so() {
    let tree = materialize();
    let mut o = options(tree.path());
    o.files = Some(vec![
        "crates/a/src/c53_bad.rs".into(),
        "./crates/a/tests/c39_good.rs".into(),
        "crates/a/src/gone.rs".into(),
    ]);
    let r = run_checks(&o, &legacy_registry()).unwrap();
    let files: std::collections::BTreeSet<&str> = r
        .findings
        .iter()
        .filter(|f| f.check.starts_with('C'))
        .map(|f| f.file.as_str())
        .collect();
    assert_eq!(files, ["crates/a/src/c53_bad.rs"].into_iter().collect());
    let (c39, kept39) = (&r.runs[0].record, r.runs[0].kept);
    assert_eq!((c39.scope.name(), c39.probes, kept39), ("files", 2, 0));
    assert!(c39.measured(), "the two .rs files in scope were read");
    // No waiver warning for waivers of files outside the scope.
    assert!(
        r.findings.iter().all(|f| f.check != "W003"),
        "{:?}",
        r.findings.iter().filter(|f| f.check == "W003").collect::<Vec<_>>()
    );
}

/// A tree with no waiver problems: `a.rs` (a file C39 and C53 read, with no findings) and `notes.md` (one they do not).
fn small_tree() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("a.rs"), "fn a() {}\n").unwrap();
    std::fs::write(d.path().join("notes.md"), "x").unwrap();
    d
}

#[test]
fn a_scoped_run_that_reads_no_rust_file_is_not_applicable_and_not_an_error() {
    let tree = small_tree();
    let mut o = options(tree.path());
    o.only = Some(vec!["C39".into()]);
    o.files = Some(vec!["notes.md".into()]);
    let r = run_checks(&o, &legacy_registry()).unwrap();
    for e in &r.runs {
        assert_eq!(e.record.status(e.kept > 0).name(), "not applicable", "{}", e.record.check);
    }
    assert_eq!(r.errors(), 0, "a push gate on a docs change must not fail: {:?}", r.findings);
    assert!(r.findings.iter().all(|f| !f.check.starts_with('C')));
}

#[test]
fn files_that_are_all_unknown_are_an_unwaivable_error_and_each_is_a_warning() {
    let tree = small_tree();
    let mut o = options(tree.path());
    o.only = Some(vec!["C39".into()]);
    o.files = Some(vec!["typo/one.rs".into(), "typo/two.rs".into()]);
    let r = run_checks(&o, &legacy_registry()).unwrap();
    assert_eq!(r.warnings(), 2, "one counted warning per unknown entry: {:?}", r.findings);
    let broken: Vec<_> = r.findings.iter().filter(|f| f.unwaivable).collect();
    assert_eq!(broken.len(), 1, "{:?}", r.findings);
    assert!(broken[0].message.contains("--files"), "{}", broken[0].message);
    assert_eq!(r.runs[0].record.status(true).name(), "not measured");
    assert!(r.errors() >= 1);
}

#[test]
fn a_whole_tree_run_that_looks_at_nothing_is_an_error_no_waiver_covers() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("readme.md"), "x").unwrap();
    std::fs::write(
        d.path().join("paddock.waivers.toml"),
        "[[waiver]]\ncheck = \"C39\"\npath = \"*\"\nreason = \"try\"\n",
    )
    .unwrap();
    let r = run_checks(&options(d.path()), &legacy_registry()).unwrap();
    let broken: Vec<_> = r.findings.iter().filter(|f| f.unwaivable).collect();
    assert_eq!(broken.len(), 2, "{:?}", r.findings);
    assert!(broken[0].message.starts_with("not measured"));
    assert!(r.waived.is_empty());
    assert_eq!(r.runs[0].record.status(true).name(), "not measured");
}

#[test]
fn an_empty_tree_fails_the_precondition() {
    let d = tempfile::tempdir().unwrap();
    let r = run_checks(&options(d.path()), &legacy_registry()).unwrap();
    assert!(r.runs.iter().all(|e| !e.record.precondition.met));
    assert!(r.errors() >= 2);
}

#[test]
fn the_report_has_the_js_shape_and_the_run_records() {
    let tree = materialize();
    let v = run_checks(&options(tree.path()), &legacy_registry()).unwrap().json();
    for k in ["app", "checks", "findings", "waived", "errors", "warnings", "runs"] {
        assert!(v.get(k).is_some(), "{k}");
    }
    let run = &v["runs"][0];
    for k in [
        "check",
        "ran",
        "completed",
        "precondition",
        "probes",
        "scope",
        "os",
        "control",
        "status",
    ] {
        assert!(run.get(k).is_some(), "{k}");
    }
    assert_eq!(run["scope"], "root");
    assert_eq!(run["os"], std::env::consts::OS);
    assert!(run["probes"].as_u64().unwrap() >= 10);
}

fn dev(args: &[&str]) -> (i32, String, String) {
    let o = crate::dev_bin::command().args(args).output().unwrap();
    (
        o.status.code().unwrap(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn the_command_exits_5_on_findings_and_prints_one_json_object() {
    let tree = materialize();
    let root = tree.path().display().to_string();
    let (code, out, _) = dev(&["--json", "check", "run", "--root", &root, "--only", "c53", "--app", "fixture"]);
    assert_eq!(code, 5, "findings exit with 5");
    let v: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["checks"], json!(["C53"]));
    let clean = tempfile::tempdir().unwrap();
    std::fs::write(clean.path().join("ok.rs"), "fn a() {}\n").unwrap();
    let (code, out, _) = dev(&[
        "check",
        "run",
        "--root",
        &clean.path().display().to_string(),
        "--files",
        "ok.rs",
        "--only",
        "C39",
    ]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("run C39: clean"), "{out}");
    let (code, _, err) = dev(&["check", "run", "--root", &root, "--only", "C1"]);
    assert_eq!(code, 2);
    assert!(err.contains("unknown check: C1"), "{err}");
}

#[test]
fn the_command_writes_the_report_to_out() {
    let tree = materialize();
    let out = tree.path().join("report.json");
    let (_, _, _) = dev(&[
        "check",
        "run",
        "--root",
        &tree.path().display().to_string(),
        "--out",
        &out.display().to_string(),
    ]);
    let v = read_json(&out);
    assert!(v["findings"].as_array().unwrap().len() > 40);
}

// ---- ER-33: every way a run can fail to look adds an error no waiver covers -------------------------------------------------

use paddock_dev::check::finding::{Finding, Severity};
use paddock_dev::check::record::Precondition;
use paddock_dev::check::{Check, CheckOutput, Control, Ctx};

#[derive(Clone, Copy, Debug)]
enum Way {
    Fine,
    Panics,
    Incomplete,
    ControlFails,
    PreconditionUnmet,
    ZeroProbes,
}

/// A check that always has one waivable finding at `a.rs:1`, and misbehaves in one way on the real tree (never on its control tree).
struct Stub {
    id: &'static str,
    way: Way,
}

impl Check for Stub {
    fn id(&self) -> &'static str {
        self.id
    }
    fn rule(&self) -> u32 {
        1
    }
    fn title(&self) -> &'static str {
        "stub"
    }
    fn control(&self) -> Control {
        Control {
            files: vec![("control/x.rs", "x")],
            expect: match self.way {
                Way::ControlFails => vec![],
                _ => vec![("a.rs", 1)],
            },
        }
    }
    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let in_control = ctx.files().iter().any(|f| f == "control/x.rs");
        let way = if in_control { Way::Fine } else { self.way };
        if matches!(way, Way::Panics) {
            panic!("boom");
        }
        CheckOutput {
            findings: vec![Finding::error(self.id, 1, "a.rs", 1, "a finding", "fix it")],
            probes: if matches!(way, Way::ZeroProbes) {
                0
            } else {
                ctx.files().iter().filter(|f| f.ends_with(".rs")).count()
            },
            completed: !matches!(way, Way::Incomplete),
            precondition: Precondition {
                met: !matches!(way, Way::PreconditionUnmet),
                detail: "the stub's input".into(),
            },
        }
    }
}

fn stub_tree(ids: &[&str]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("a.rs"), "x").unwrap();
    let waivers: String = ids
        .iter()
        .map(|id| format!("[[waiver]]\ncheck = \"{id}\"\npath = \"*\"\nreason = \"waive all\"\n"))
        .collect();
    std::fs::write(d.path().join("paddock.waivers.toml"), waivers).unwrap();
    d
}

fn stub_run(way: Way, only_fine_is_clean: bool) -> paddock_dev::check::RunResult {
    let tree = stub_tree(&["S1"]);
    let reg: Vec<Box<dyn Check>> = vec![Box::new(Stub { id: "S1", way })];
    let mut o = options(tree.path());
    o.only = None;
    let r = run_checks(&o, &reg).unwrap();
    assert_eq!(
        r.waived.len(),
        usize::from(!matches!(way, Way::Panics)),
        "{way:?}: the stub's own finding is waived by the `*` waiver; a crash has none and its error is not waived"
    );
    if only_fine_is_clean {
        assert_eq!(r.errors(), 0, "{:?}", r.findings);
    }
    r
}

/// Every scope times every way of not looking, through the host: the record's status and the unwaivable error agree.
#[test]
fn status_and_error_agree_for_every_scope_and_way_through_the_host() {
    let scopes: [(&str, Option<Vec<&str>>); 5] = [
        ("root", None),
        ("files a.rs", Some(vec!["a.rs"])),
        ("files notes.md", Some(vec!["notes.md"])),
        ("files unknown", Some(vec!["typo.rs"])),
        ("files known and unknown", Some(vec!["a.rs", "typo.rs"])),
    ];
    for way in [
        Way::Fine,
        Way::Panics,
        Way::Incomplete,
        Way::ControlFails,
        Way::PreconditionUnmet,
        Way::ZeroProbes,
    ] {
        for (sname, files) in &scopes {
            let tree = stub_tree(&["S1"]);
            std::fs::write(tree.path().join("notes.md"), "x").unwrap();
            let reg: Vec<Box<dyn Check>> = vec![Box::new(Stub { id: "S1", way })];
            let mut o = options(tree.path());
            o.only = None;
            o.files = files.as_ref().map(|f| f.iter().map(|s| s.to_string()).collect());
            let r = run_checks(&o, &reg).unwrap();
            let e = &r.runs[0];
            let status = e.record.status(e.kept > 0).name();
            let unwaivable = r.findings.iter().filter(|f| f.unwaivable).count();
            let all_unknown = files.as_ref().is_some_and(|f| f.iter().all(|x| *x == "typo.rs"));
            let expect = match (way, all_unknown, *sname) {
                (Way::ControlFails, _, _) => "check broken",
                (Way::Panics | Way::Incomplete | Way::PreconditionUnmet, _, _) => "not measured",
                (_, true, _) => "not measured",
                (Way::ZeroProbes, _, s) if s != "root" => "not applicable",
                (Way::ZeroProbes, _, _) => "not measured",
                (Way::Fine, _, "files notes.md") => "not applicable",
                (Way::Fine, _, _) => "clean",
            };
            assert_eq!(status, expect, "{way:?} / {sname}");
            let fails = matches!(status, "not measured" | "check broken");
            assert_eq!(unwaivable, usize::from(fails), "{way:?} / {sname}: {status}: {:?}", r.findings);
            assert_eq!(r.errors() > 0, fails, "{way:?} / {sname}: the exit follows the status");
        }
    }
}

#[test]
fn a_run_that_looks_fine_and_whose_findings_are_all_waived_passes() {
    let r = stub_run(Way::Fine, true);
    assert!(r.findings.is_empty());
    assert_eq!((r.runs[0].raw, r.runs[0].kept), (1, 0));
    assert_eq!(r.runs[0].record.status(r.runs[0].kept > 0).name(), "clean");
}

#[test]
fn every_way_of_not_looking_is_an_unwaivable_error_next_to_waived_findings() {
    for (way, word) in [
        (Way::Incomplete, "did not complete"),
        (Way::Panics, "crashed: boom"),
        (Way::ControlFails, "positive control"),
        (Way::PreconditionUnmet, "precondition failed"),
        (Way::ZeroProbes, "no file"),
    ] {
        let r = stub_run(way, false);
        let broken: Vec<&Finding> = r.findings.iter().filter(|f| f.unwaivable).collect();
        assert_eq!(broken.len(), 1, "{way:?}: {:?}", r.findings);
        assert!(broken[0].message.contains(word), "{way:?}: {}", broken[0].message);
        assert!(r.errors() >= 1, "{way:?}: the run fails");
        assert_ne!(r.runs[0].record.status(r.runs[0].kept > 0).name(), "clean", "{way:?}");
    }
}

#[test]
fn a_panicking_check_is_not_waivable_even_by_a_star_waiver() {
    let r = stub_run(Way::Panics, false);
    let broken: Vec<&Finding> = r.findings.iter().filter(|f| f.unwaivable).collect();
    assert_eq!(broken.len(), 1, "exactly one unwaivable finding: {:?}", r.findings);
    assert_eq!(broken[0].check, "S1");
    assert_eq!(broken[0].severity, Severity::Error);
    assert_eq!(
        broken[0].message, "not measured: S1 it crashed: boom",
        "the crash is named in the one unwaivable error"
    );
    assert!(
        r.waived.iter().all(|w| w.finding.line == 1 && !w.finding.unwaivable),
        "the crash finding is never in `waived`"
    );
}

#[cfg(unix)]
#[test]
fn an_unreadable_file_next_to_a_waived_finding_fails_the_run() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("a.rs"), "fn a() { Command::new(\"taskkill\"); }\n").unwrap();
    std::fs::write(d.path().join("b.rs"), "fn b() {}\n").unwrap();
    std::fs::write(
        d.path().join("paddock.waivers.toml"),
        "[[waiver]]\ncheck = \"C53\"\npath = \"a.rs\"\nreason = \"x\"\n",
    )
    .unwrap();
    std::fs::set_permissions(d.path().join("b.rs"), std::fs::Permissions::from_mode(0o000)).unwrap();
    let readable_anyway = std::fs::read(d.path().join("b.rs")).is_ok(); // root ignores the mode (CI containers)
    let mut o = options(d.path());
    o.only = Some(vec!["C53".into()]);
    let r = run_checks(&o, &legacy_registry()).unwrap();
    std::fs::set_permissions(d.path().join("b.rs"), std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(r.waived.len(), 1);
    if readable_anyway {
        eprintln!("skipped the failing half: this user can read a mode 000 file");
        assert_eq!(r.errors(), 0);
    } else {
        assert!(
            r.findings.iter().any(|f| f.unwaivable && f.message.contains("did not complete")),
            "{:?}",
            r.findings
        );
        assert!(r.errors() >= 1);
    }
}

#[test]
fn zero_probes_with_a_rust_file_present_and_no_rust_file_at_all_are_both_not_measured() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("empty.rs"), "").unwrap();
    let r = run_checks(&options(d.path()), &legacy_registry()).unwrap();
    assert!(r.runs.iter().all(|e| e.record.precondition.met && e.record.probes == 0));
    assert!(
        r.findings.iter().filter(|f| f.unwaivable).all(|f| f.message.contains("no file")),
        "{:?}",
        r.findings
    );
    assert_eq!(r.errors(), 2);
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("readme.md"), "x").unwrap();
    let r = run_checks(&options(d.path()), &legacy_registry()).unwrap();
    assert!(r.runs.iter().all(|e| !e.record.precondition.met), "no .rs file in the tree");
}

#[test]
fn the_real_checks_pass_their_controls_through_the_host() {
    let tree = materialize();
    let r = run_checks(&options(tree.path()), &legacy_registry()).unwrap();
    assert!(
        r.runs.iter().all(|e| e.record.control),
        "C39 and C53 must see their control sites through the prefilter and the file loop"
    );
}

// ---- --files and the record ------------------------------------------------------------------------------------------------

#[test]
fn files_accepts_backslashes_and_reports_entries_the_tree_does_not_have() {
    let tree = materialize();
    let mut o = options(tree.path());
    o.files = Some(vec![
        r"crates\a\src\c53_bad.rs".into(),
        "crates/a/src/typo.rs".into(),
        "./crates/a/src/c53_good.rs".into(),
    ]);
    let r = run_checks(&o, &legacy_registry()).unwrap();
    assert_eq!(r.unknown_files, ["crates/a/src/typo.rs"]);
    assert!(r.findings.iter().any(|f| f.file == "crates/a/src/c53_bad.rs"));
    assert!(r.text().contains("::warning::--files names 1 file(s)"));
    assert_eq!(r.json()["unknownFiles"], json!(["crates/a/src/typo.rs"]));
    match &r.runs[0].record.scope {
        paddock_dev::check::record::Scope::Files(f) => assert_eq!(f, &["crates/a/src/c53_bad.rs", "crates/a/src/c53_good.rs"]),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_record_carries_raw_and_kept_counts_and_the_matched_keys() {
    let tree = materialize();
    let v = run_checks(&options(tree.path()), &legacy_registry()).unwrap().json();
    let c39 = &v["runs"][0];
    assert!(c39["found"]["raw"].as_u64().unwrap() > c39["found"]["kept"].as_u64().unwrap() - 1);
    assert!(
        c39["matched"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k == "crates/a/tests/c39_bad.rs:7"),
        "{}",
        c39["matched"]
    );
}

// ---- a seeded token-soup differential against the JS host ------------------------------------------------------------------

const TOKENS: &[&str] = &[
    "TcpListener::bind(",
    "TcpSocket::bind(",
    "Socket::new(",
    ")",
    "(",
    "{",
    "}",
    ";",
    ".unwrap()",
    "?",
    ".await",
    ".expect(\"e\")",
    ".local_addr()",
    ".port()",
    "let l = ",
    "let mut s = ",
    "let p = ",
    "l",
    "s",
    "p",
    "drop(l);",
    "drop(s);",
    "s.bind(&a);",
    "s.set_reuse(true);",
    "\n",
    "\n",
    " ",
    "\"",
    "'",
    "'a'",
    "'\\n'",
    "'\\u{1F600}'",
    "r#\"",
    "\"#",
    "r\"",
    "br\"",
    "xr\"",
    "cr\"",
    "//",
    "/*",
    "*/",
    "\\",
    "é",
    "\u{1F600}",
    "\r\n",
    " ",
    " ",
    "TerminateProcess(",
    "TerminateJobObject (",
    "\"taskkill\"",
    "\"taskkill.exe\"",
    "\"Stop-Process -Id\"",
    "\"/bin/kill\"",
    "Command::new(\"kill\")",
    "command(\"pkill\")",
    "#![allow(clippy::disallowed_methods)]",
    "// ADR 0033 W\u{50}-3",
    "// ADR 0033 WP-\u{661}",
    "// conformance: pid-kill — ok reason",
    "// conformance: pid-kill",
    "// conformance: freed-port — fine here",
    "// conformance: freed-port — \u{1F600}a",
    "// conformance: freed-port -- a",
    "// conformance: freed-port",
    "use std::net::TcpListener as L;",
    "L::bind(",
    "fn f() ",
    "x",
    "=",
    ":",
    "kill",
    "#",
];

fn soup(seed: u64, files: usize, root: &Path) {
    let mut s = seed;
    let mut rnd = |n: usize| {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((s >> 33) as usize) % n
    };
    for i in 0..files {
        let mut t = String::new();
        for _ in 0..(5 + rnd(80)) {
            t.push_str(TOKENS[rnd(TOKENS.len())]);
        }
        let p = root.join(format!("crates/f/src/f{i}.rs"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, t).unwrap();
    }
}

#[test]
fn live_token_soup_findings_equal_the_recorded_js_answers() {
    for seed in [1u64, 2, 3] {
        let d = tempfile::tempdir().unwrap();
        soup(seed, 250, d.path());
        let mut o = options(d.path());
        o.config = paddock_dev::check::config::Config::bare("soup");
        let r = run_checks(&o, &legacy_registry()).unwrap();
        let js = crate::recorded::expect(&format!("c39-c53-soup-{seed}"), &shared_part(&r.json()));
        assert_eq!(shared_part(&r.json())["findings"], js["findings"], "seed {seed}");
        assert!(
            js["findings"].as_array().unwrap().len() > 20,
            "seed {seed}: the soup must hit the checks"
        );
    }
}

const BASELINE: &str = "conformance/baselines/C53.json";

fn git(root: &Path, args: &[&str]) {
    #[expect(clippy::disallowed_methods, reason = "git on a repository of the test; the test waits for it")]
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// The fixture tree as a git repository whose merge base holds a baseline with one entry fewer than the working tree's (the baseline
/// GREW by one entry): `origin/main` is the first commit, `topic` the second.
fn grown_baseline_repo() -> tempfile::TempDir {
    baseline_repo(|sites| sites.truncate(1))
}

/// Like [`grown_baseline_repo`], with the merge base's baseline entries edited by `edit` first.
fn baseline_repo(edit: impl FnOnce(&mut Vec<Value>)) -> tempfile::TempDir {
    let tree = materialize();
    let root = tree.path();
    let full = std::fs::read_to_string(root.join(BASELINE)).unwrap();
    let mut doc: Value = serde_json::from_str(&full).unwrap();
    let mut kept = doc["sites"].as_array().unwrap().clone();
    edit(&mut kept);
    doc["sites"] = Value::Array(kept);
    std::fs::write(root.join(BASELINE), serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    // `topic` from the start and `origin/main` at its first commit: the same two refs a `checkout -b` after the base gave, one start less.
    git(root, &["init", "-q", "-b", "topic"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "base"]);
    git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    std::fs::write(root.join(BASELINE), full).unwrap();
    git(root, &["commit", "-q", "-a", "-m", "grow"]);
    tree
}

fn baseline_findings(r: &paddock_dev::check::RunResult) -> Vec<&Finding> {
    r.findings.iter().filter(|f| f.file == BASELINE).collect()
}

/// The findings of `found` that say the baseline grew, told by their type, never their text (ER-42).
fn growth_of<'a>(found: &[&'a Finding]) -> Vec<&'a Finding> {
    found
        .iter()
        .copied()
        .filter(|f| f.base == Some(paddock_dev::check::finding::BaseFinding::Growth))
        .collect()
}

#[test]
fn live_baseline_growth_equals_the_js_host_in_a_git_repository() {
    let tree = grown_baseline_repo();
    let r = run_checks(&options(tree.path()), &legacy_registry()).unwrap();
    let got = crate::recorded::scrub(shared_part(&r.json()));
    let want = crate::recorded::expect("c39-c53-baseline-grown", &got);
    assert_eq!(got, want);
    let grew = baseline_findings(&r);
    assert_eq!(grew.len(), 1, "{grew:?}");
    assert_eq!(growth_of(&grew).len(), 1, "{grew:?}");
    assert!(grew[0].message.contains("the baseline grew: 1 entry is"), "{grew:?}");
}

/// The merge base lists the first site under another file (the code moved since): same hash, so not growth, on both hosts.
#[test]
fn a_moved_site_is_not_growth_on_either_host_but_a_new_one_beside_it_is() {
    let move_first = |sites: &mut Vec<Value>| sites[0]["file"] = json!("crates/a/src/old_home.rs");
    for (name, tree, grew) in [
        ("moved only", baseline_repo(move_first), 0),
        (
            "moved and one new",
            baseline_repo(|sites| {
                move_first(sites);
                sites.truncate(1);
            }),
            1,
        ),
    ] {
        let r = run_checks(&options(tree.path()), &legacy_registry()).unwrap();
        let got = crate::recorded::scrub(shared_part(&r.json()));
        let want = crate::recorded::expect(&format!("c39-c53-baseline-{}", name.replace(' ', "-")), &got);
        assert_eq!(got, want, "{name}: the hosts agree");
        let msgs = baseline_findings(&r);
        let grown = growth_of(&msgs);
        assert_eq!(grown.len(), grew, "{name}: {msgs:?}");
        if grew == 1 {
            assert!(grown[0].message.contains("the baseline grew: 1 entry is"), "{name}: {msgs:?}");
        }
        assert!(
            msgs.iter().any(|m| m.message.starts_with("moved: ")),
            "{name}: the move is reported as a warning: {msgs:?}"
        );
    }
}

/// The site check is exact: a baseline entry whose file still exists does not cover the same line in another file (a deleted line in
/// one file, added in a new one, is an error); an entry whose file is gone does, as a warning that names both files. Both hosts agree.
#[test]
fn a_site_moved_from_a_live_file_is_an_error_and_from_a_gone_file_a_warning_on_both_hosts() {
    for (name, from, errors) in [
        ("old file still exists", "crates/a/src/c53_good.rs", true),
        ("old file is gone", "crates/a/src/renamed_away.rs", false),
    ] {
        let tree = materialize();
        let mut doc: Value = read_json(&tree.path().join(BASELINE));
        doc["sites"][0]["file"] = json!(from);
        std::fs::write(tree.path().join(BASELINE), serde_json::to_string_pretty(&doc).unwrap()).unwrap();
        let r = run_checks(&options(tree.path()), &legacy_registry()).unwrap();
        let got = crate::recorded::scrub(shared_part(&r.json()));
        let want = crate::recorded::expect(&format!("c39-c53-moved-{}", if errors { "live-file" } else { "gone-file" }), &got);
        assert_eq!(got, want, "{name}: the hosts agree");
        let site = r
            .findings
            .iter()
            .filter(|f| f.file == "crates/a/src/c53_liveness_bad.rs" && f.line == 5);
        let (errs, warns): (Vec<_>, Vec<_>) = site.partition(|f| f.json()["severity"] == "error");
        assert_eq!(!errs.is_empty(), errors, "{name}: {errs:?}");
        assert_eq!(
            warns.iter().any(|f| f
                .message
                .contains(&format!("moved from {from} to crates/a/src/c53_liveness_bad.rs"))),
            !errors,
            "{name}: {warns:?}"
        );
    }
}

#[test]
fn a_scoped_run_over_the_baseline_catches_growth_and_reports_stale_as_not_measured() {
    let tree = grown_baseline_repo();
    let mut o = options(tree.path());
    o.files = Some(vec![BASELINE.into()]);
    let r = run_checks(&o, &legacy_registry()).unwrap();
    let c53 = r.runs.iter().find(|e| e.record.check == "C53").unwrap();
    assert!(
        growth_of(&baseline_findings(&r))
            .iter()
            .any(|m| m.message.contains("the baseline grew: 1 entry is")),
        "growth is caught: {:?}",
        r.findings
    );
    assert_eq!(
        c53.record.status(true).name(),
        "not measured",
        "the stale-entry half cannot be judged from a scoped run"
    );
    let not_measured: Vec<_> = r
        .findings
        .iter()
        .filter(|f| f.check == "C53" && f.outcome == Some(paddock_dev::check::outcome::Outcome::NotMeasured))
        .collect();
    // The wording the user reads: it is the stale-entry half that was not measured.
    assert!(not_measured.iter().any(|f| f.message.contains("stale")), "{:?}", r.findings);
    // Not in scope: the baseline is left alone (as before): a scoped run on one Rust file says nothing about it.
    let mut other = options(tree.path());
    other.files = Some(vec!["crates/a/src/c53_good.rs".into()]);
    let r = run_checks(&other, &legacy_registry()).unwrap();
    assert!(baseline_findings(&r).is_empty());
}

/// The annotation of a run that could not read a file points at that file, not at nothing.
#[test]
fn a_file_that_cannot_be_read_is_where_the_finding_points() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("bad.rs"), [b'a', 0xff]).unwrap();
    let mut o = options(d.path());
    o.only = Some(vec!["C39".into()]);
    let r = run_checks_in(&Tree::open(d.path()), &o, &registry()).unwrap();
    let files: Vec<&str> = r.findings.iter().map(|f| f.file.as_str()).collect();
    assert_eq!(files, ["bad.rs"], "{:?}", r.findings);
    assert!(r.text().contains("::error file=bad.rs,line=1::"), "{}", r.text());
}

#[test]
fn an_invalid_baseline_fails_closed_with_one_error_on_both_hosts() {
    let tree = materialize();
    for (i, bad) in ["{ not json", "{\"sites\": 3}", "[]"].into_iter().enumerate() {
        std::fs::write(tree.path().join(BASELINE), bad).unwrap();
        let r = run_checks(&options(tree.path()), &legacy_registry()).unwrap();
        let msgs = baseline_findings(&r);
        assert_eq!(msgs.len(), 1, "{bad}: {msgs:?}");
        assert!(msgs[0].message.contains("is not JSON with a `sites` list"), "{msgs:?}");
        {
            let got = crate::recorded::scrub(shared_part(&r.json()));
            let want = crate::recorded::expect(&format!("c39-c53-invalid-baseline-{i}"), &got);
            assert_eq!(got, want, "{bad}");
        }
    }
}

/// Reports each file of `ctx.files()` as `tracked` and each file only on disk as `untracked`, so a test sees which list a run hands a check.
struct Lister;

impl Check for Lister {
    fn id(&self) -> &'static str {
        "C998"
    }
    fn rule(&self) -> u32 {
        1
    }
    fn title(&self) -> &'static str {
        "lister"
    }
    fn control(&self) -> Control {
        Control {
            files: vec![("c/a.rs", "x")],
            expect: vec![("c/a.rs", 1)],
        }
    }
    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let files = ctx.files();
        let mut findings: Vec<Finding> = files.iter().map(|f| Finding::error("C998", 1, f, 1, "tracked", "none")).collect();
        findings.extend(
            ctx.files_on_disk()
                .iter()
                .filter(|f| !files.contains(f))
                .map(|f| Finding::error("C998", 1, f, 1, "untracked", "none")),
        );
        CheckOutput {
            findings,
            probes: files.len(),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: "the lister's input".into(),
            },
        }
    }
}

fn lister_run(files: Option<Vec<String>>, root: &Path) -> Vec<(String, String)> {
    let opts = RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::bare("fixture"),
        scope: None,
        only: None,
        files,
        today: "2026-12-01".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
        main_run: false,
    };
    let registry: Vec<Box<dyn Check>> = vec![Box::new(Lister)];
    let r = run_checks_in(&Tree::open(root), &opts, &registry).unwrap();
    r.findings.iter().map(|f| (f.file.clone(), f.message.clone())).collect()
}

/// Decision 196: the list a check reads is what git tracks. An ignored and an untracked file are not in it (the walk still sees them, by the
/// second function's name); a `--files` run reads the files it names, so a new file not yet added is judged when its author names it.
#[test]
fn the_shared_file_list_is_what_git_tracks_and_untracked_files_come_by_a_second_name() {
    let d = tempfile::tempdir().unwrap();
    for (rel, text) in [
        (".gitignore", "/ignored/\n"),
        ("t/a.rs", "x"),
        ("ignored/b.rs", "x"),
        ("u/c.rs", "x"),
    ] {
        let to = d.path().join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    git(d.path(), &["init", "-q", "-b", "main"]);
    git(d.path(), &["add", ".gitignore", "t/a.rs"]);
    let pair = |f: &str, m: &str| (f.to_string(), m.to_string());
    let got = lister_run(None, d.path());
    assert!(got.contains(&pair("t/a.rs", "tracked")), "{got:?}");
    assert!(
        !got.contains(&pair("ignored/b.rs", "tracked")),
        "an ignored file is not tracked: {got:?}"
    );
    assert!(
        !got.contains(&pair("u/c.rs", "tracked")),
        "an untracked file is not tracked: {got:?}"
    );
    assert!(
        got.contains(&pair("ignored/b.rs", "untracked")) && got.contains(&pair("u/c.rs", "untracked")),
        "{got:?}"
    );
    let named = lister_run(Some(vec!["u/c.rs".into()]), d.path());
    assert_eq!(named, vec![pair("u/c.rs", "tracked")], "a --files run reads the file it names");

    // The run says which new file it left out (roadmap 1892), never the ignored one, and nothing once git knows the file.
    let left_out = |files: Option<Vec<String>>| {
        let mut o = options(d.path());
        o.only = None;
        o.files = files;
        let registry: Vec<Box<dyn Check>> = vec![Box::new(Lister)];
        run_checks_in(&Tree::open(d.path()), &o, &registry).unwrap()
    };
    let r = left_out(None);
    let line = r.left_out().unwrap();
    assert!(
        line.starts_with("::warning::1 new file(s) not checked, because git doesn't track them yet: u/c.rs. Next: `git -C "),
        "{line}"
    );
    assert!(r.text().ends_with(&line) && r.json()["newFiles"] == serde_json::json!(["u/c.rs"]));
    assert_eq!(
        left_out(Some(vec!["t/a.rs".into()])).left_out(),
        None,
        "a --files run was asked for no other file"
    );
    let conformance = || {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let argv = ["--root", d.path().to_str().unwrap(), "--app", "x", "--only", "C57"].map(String::from);
        paddock_dev::check::conformance::run(&argv, &mut out, &mut err, &|_| None, false);
        String::from_utf8(err).unwrap()
    };
    assert!(conformance().contains(&line), "{}", conformance());
    git(d.path(), &["add", "-N", "u/c.rs"]);
    assert_eq!(left_out(None).left_out(), None);
    assert!(!conformance().contains("new file(s)"));
    assert!(lister_run(None, d.path()).contains(&pair("u/c.rs", "tracked")));

    // Odd names: one that looks like a switch, one with a comma, and a link, which no check's tree holds. The named step takes them all.
    for name in ["-n.rs", "it's, too.rs"] {
        std::fs::write(d.path().join(name), "x").unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink("t/a.rs", d.path().join("link.rs")).unwrap();
    let want: &[&str] = if cfg!(unix) {
        &["-n.rs", "\"it's, too.rs\"", "link.rs"]
    } else {
        &["-n.rs", "\"it's, too.rs\""]
    };
    let r = left_out(None);
    let line = r.left_out().unwrap();
    assert!(line.contains(&format!(": {}. Next: `git -C ", want.join(", "))), "{line}");
    assert!(line.contains(" add -N -- <file>`"), "a name that begins with a dash: {line}");
    let mut add = vec!["-C", d.path().to_str().unwrap(), "add", "-N", "--"];
    add.extend(r.new_files.iter().map(String::as_str));
    git(d.path(), &add);
    assert_eq!(left_out(None).left_out(), None);
}

/// Every check, as its id and rule number: the ones of this tool, and the ones that are still JavaScript.
fn rule_numbers() -> Vec<(String, u32)> {
    let mut all: Vec<(String, u32)> = registry().iter().map(|c| (c.id().to_string(), c.rule())).collect();
    let rule = regex::Regex::new(r"\b(?:rule: |RULE = )(\d+)").unwrap();
    for file in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/src/checks")).unwrap() {
        let file = file.unwrap();
        let name = file.file_name().into_string().unwrap();
        let Some((id, _)) = name.split_once('-').filter(|(id, _)| id.starts_with('C')) else {
            continue;
        };
        let text = std::fs::read_to_string(file.path()).unwrap();
        let before = all.len();
        all.extend(rule.captures_iter(&text).map(|c| (id.to_string(), c[1].parse().unwrap())));
        assert!(
            all.len() > before,
            "{name} names its rule number in a way that this test does not read"
        );
    }
    all
}

/// Checks whose rule number stands for no rule of `rules` (0: the check belongs to none), and the rules that say "no check yet" and don't name a
/// check that carries their number.
fn wrong_rule_numbers(checks: &[(String, u32)], rules: &str) -> Vec<String> {
    let rules = paddock_dev::rules_number::numbered(rules);
    let named = |text: &str, id: &str| text.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == id);
    let wrong = checks.iter().filter(|(_, n)| *n != 0).filter_map(|(id, n)| match rules.get(n) {
        None => Some(format!("{id}: docs/rules.md has no rule {n}")),
        Some(text) if text.contains("no check yet") && !named(text, id) => Some(format!(
            "rule {n} says \"no check yet\" and does not name {id}, which has its number"
        )),
        Some(_) => None,
    });
    wrong.collect()
}

/// C201 printed "rule 852" (the number of a decision) and C186 "rule 62" (a rule of the playbook), and rule 49 said nothing of its two checks.
#[test]
fn every_rule_number_that_a_check_prints_is_a_rule_and_that_rule_knows_the_check() {
    let sample = "1. **One.** text\n2. **Two.** Check: no check yet; C5 sees a part.\n";
    let of = |all: &[(&str, u32)]| wrong_rule_numbers(&all.iter().map(|(id, n)| (id.to_string(), *n)).collect::<Vec<_>>(), sample);
    assert_eq!(of(&[("C1", 1), ("C2", 0), ("C5", 2)]), Vec::<String>::new());
    assert_eq!(of(&[("C201", 852), ("C6", 2)]).len(), 2, "the control");

    let checks = rule_numbers();
    assert!(checks.len() > 80, "only {} checks were read", checks.len());
    let rules = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/rules.md")).unwrap();
    assert!(paddock_dev::rules_number::numbered(&rules).len() > 80);
    let wrong = wrong_rule_numbers(&checks, &rules);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A check of no rule of docs/rules.md has the number 0: `list` printed "(rule 0)" for each.
#[test]
fn the_list_of_checks_names_no_rule_0() {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = paddock_dev::check::conformance::run(&["list".to_string()], &mut out, &mut err, &|_| None, false);
    let out = String::from_utf8(out).unwrap();
    assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
    assert!(
        registry().iter().any(|c| c.rule() == 0) && out.contains(" (rule "),
        "the test looks at nothing"
    );
    assert!(!out.contains("(rule 0)"), "{out}");
}

/// A check whose title names its rule has that number in its rule field: C187 kept 0 after its rule got the number 105, and
/// `./dev conformance --json` and every finding said "rule 0".
#[test]
fn a_check_whose_title_names_a_rule_has_that_number_in_its_rule_field() {
    let mut named = 0;
    let wrong: Vec<String> = registry()
        .iter()
        .filter_map(|c| {
            let digits: String = c.title().split_once("(rule ")?.1.chars().take_while(char::is_ascii_digit).collect();
            let rule: u32 = digits.parse().ok()?;
            named += 1;
            (c.rule() != rule).then(|| format!("{}: the title says rule {rule}, the field says {}", c.id(), c.rule()))
        })
        .collect();
    assert!(named > 0, "no title names a rule: the test looked at nothing");
    assert!(wrong.is_empty(), "{wrong:#?}");
}

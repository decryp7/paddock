//! The checks of a run go at once over one tree and one lex of each Rust file (ER-20): the report is the sequential one, a crash stays
//! its check's own record, and a Rust file is lexed once however many checks read it. Rust only: the JavaScript host stays sequential.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::check::{LIVE_STALL, repo_root};
use paddock_dev::check::config::Config;
use paddock_dev::check::finding::Finding;
use paddock_dev::check::lex::rust;
use paddock_dev::check::record::Precondition;
use paddock_dev::check::tree::Tree;
use paddock_dev::check::{Check, CheckOutput, Control, Ctx, RunOptions, registry, run_checks_with_threads};
use std::path::Path;

fn options(root: &Path, only: &[&str]) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: Config::bare("paddock"),
        scope: None,
        only: Some(only.iter().map(|s| s.to_string()).collect()),
        files: None,
        today: "2026-12-11".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
    }
}

fn run_result(tree: &Tree, opts: &RunOptions, reg: &[Box<dyn Check>], threads: usize) -> paddock_dev::check::RunResult {
    run_checks_with_threads(tree, opts, reg, paddock_approvals::Stage::Landing, Some(threads)).unwrap()
}

fn run(tree: &Tree, opts: &RunOptions, reg: &[Box<dyn Check>], threads: usize) -> serde_json::Value {
    run_result(tree, opts, reg, threads).json()
}

/// A check with one finding, and crashes when `crash` is set (never on its control tree).
struct Slow {
    id: &'static str,
    crash: bool,
}

impl Check for Slow {
    fn id(&self) -> &'static str {
        self.id
    }
    fn rule(&self) -> u32 {
        1
    }
    fn title(&self) -> &'static str {
        "slow stub"
    }
    fn control(&self) -> Control {
        Control {
            files: vec![("control/x.rs", "x")],
            expect: vec![("a.rs", 1)],
        }
    }
    fn run(&self, ctx: &Ctx) -> CheckOutput {
        if self.crash && !ctx.files().iter().any(|f| f == "control/x.rs") {
            panic!("boom {}", self.id);
        }
        CheckOutput {
            findings: vec![Finding::error(self.id, 1, "a.rs", 1, "a finding", "fix it")],
            probes: 1,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: "stub".into(),
            },
        }
    }
}

fn stubs() -> Vec<Box<dyn Check>> {
    [
        ("S1", false),
        ("S2", true),
        ("S3", false),
        ("S4", false),
        ("S5", true),
        ("S6", false),
    ]
    .into_iter()
    .map(|(id, crash)| Box::new(Slow { id, crash }) as Box<dyn Check>)
    .collect()
}

fn stub_tree() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("a.rs"), "x").unwrap();
    d
}

/// The report of 4 threads is the one of 1 thread, checks in registry order, and the two crashes are records of their own checks.
#[test]
fn a_parallel_run_reports_what_a_sequential_run_reports_and_a_crash_stays_its_own() {
    let d = stub_tree();
    let tree = Tree::open(d.path());
    let ids = ["S1", "S2", "S3", "S4", "S5", "S6"];
    let opts = options(d.path(), &ids);
    let one = run(&tree, &opts, &stubs(), 1);
    let four = run_result(&Tree::open(d.path()), &opts, &stubs(), 4);
    assert_eq!(one, four.json(), "the report does not depend on the thread count");
    assert_eq!(four.checks, ids, "registry order, not the order the checks finished in");
    let crashed: Vec<&str> = four
        .runs
        .iter()
        .filter(|r| r.record.crash.is_some())
        .map(|r| r.record.check.as_str())
        .collect();
    assert_eq!(crashed, ["S2", "S5"], "a crash is the record of its own check");
}

/// Positive control for the counter below: lexing a text twice by hand counts twice.
#[test]
fn the_lex_counter_sees_a_lex() {
    let before = rust::lex_count();
    rust::tokens("fn a() {}");
    rust::tokens("fn a() {}");
    assert_eq!(rust::lex_count() - before, 2);
}

/// The four checks that mask Rust and cut its test items (C174, C175, C176, C188) share one lex of each file, on any thread.
#[test]
fn a_run_lexes_each_rust_file_once_however_many_checks_read_it() {
    let d = tempfile::tempdir().unwrap();
    for n in 0..6 {
        let to = d.path().join(format!("crates/c{n}/src/lib.rs"));
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(
            to,
            format!("pub fn f{n}() {{ let _ = \"s{n}\"; }}\n#[cfg(test)]\nmod tests {{ #[test] fn t() {{}} }}\n"),
        )
        .unwrap();
    }
    let reg: Vec<Box<dyn Check>> = registry()
        .into_iter()
        .filter(|c| matches!(c.id(), "C174" | "C175" | "C176" | "C188"))
        .collect();
    assert_eq!(reg.len(), 4);
    let before = rust::lex_count();
    run(
        &Tree::open(d.path()),
        &options(d.path(), &["C174", "C175", "C176", "C188"]),
        &reg,
        4,
    );
    let lexes = rust::lex_count() - before;
    // The checks' own control trees are small files too: six trees made of memory, one lex of each text.
    let controls: usize = reg
        .iter()
        .map(|c| c.control().files.iter().filter(|(p, _)| p.ends_with(".rs")).count())
        .sum();
    assert!(lexes <= 6 + controls, "{lexes} lexes for 6 files and {controls} control files");
    assert!(lexes >= 6, "the counter saw the files: {lexes}");
}

/// This working tree: the lexing checks give one report on 1 and on 4 threads.
#[test]
fn live_the_report_of_the_real_tree_is_the_same_on_one_thread_and_on_four() {
    let root = repo_root();
    let (a, b) = paddock_testkit::guarded("the checks on 1 and on 4 threads", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let ids = ["C120", "C173", "C174", "C175", "C176", "C183", "C188"];
            let reg: Vec<Box<dyn Check>> = registry().into_iter().filter(|c| ids.contains(&c.id())).collect();
            let opts = options(&root, &ids);
            let t1 = Tree::open(&root).with_progress({
                let p = progress.clone();
                move || p.tick()
            });
            let a = run(&t1, &opts, &reg, 1);
            let t4 = Tree::open(&root).with_progress(move || progress.tick());
            (a, run(&t4, &opts, &reg, 4))
        }
    });
    assert_eq!(a, b);
}

//! A report-only check's warnings may not grow on a branch (user decision 302, ER-46, ER-41). The host compares the kept warnings of every
//! report-only check it ran with `conformance/baselines/report-only-warnings.json` at the merge base (`baseline::growth`, the one shrink-only
//! comparison): a warning the merge base's list lacks is an error that names it; the ones it has keep warning. A merge base that cannot be
//! read is not measured, never a pass (ER-33). A fixture repository holds the list; a stand-in report-only check turns each line of
//! `warnings.txt` into one warning.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::check::config::Config;
use paddock_dev::check::finding::{BaseFinding, Finding, Severity};
use paddock_dev::check::record::Precondition;
use paddock_dev::check::{Check, CheckOutput, Control, Ctx, Mode, RunOptions, run_checks};
use paddock_testkit::TestCommand;
use paddock_testkit::git_fixture::{copy_tree, template};
use std::path::Path;

const LIST: &str = "conformance/baselines/report-only-warnings.json";

/// A report-only check: one warning per line of `warnings.txt`, at that line.
struct Probe;

impl Check for Probe {
    fn id(&self) -> &'static str {
        "CX1"
    }
    fn rule(&self) -> u32 {
        83
    }
    fn title(&self) -> &'static str {
        "a stand-in report-only check"
    }
    fn mode(&self) -> Mode {
        Mode::ReportOnly
    }
    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let text = ctx.read("warnings.txt").map(|t| t.to_string()).unwrap_or_default();
        CheckOutput {
            findings: text
                .lines()
                .enumerate()
                .map(|(i, l)| Finding::warn("CX1", 83, "warnings.txt", i + 1, l, "Fix it."))
                .collect(),
            probes: 1,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: "warnings.txt is read".into(),
            },
        }
    }
    fn control(&self) -> Control {
        Control {
            files: vec![("warnings.txt", "one\n")],
            expect: vec![("warnings.txt", 1)],
        }
    }
}

#[allow(clippy::disallowed_methods)]
fn git(dir: &Path, args: &[&str]) {
    let empty = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let out = TestCommand::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", empty)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .arg("-c")
        .arg("commit.gpgsign=false")
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn list_of(warnings: &[&str]) -> String {
    let rows: Vec<String> = warnings
        .iter()
        .map(|w| format!("{{\"check\": \"CX1\", \"file\": \"warnings.txt\", \"message\": \"{w}\"}}"))
        .collect();
    format!("{{\"warnings\": [{}]}}\n", rows.join(", "))
}

/// A repository on `main` whose list (when `with_list`) and `warnings.txt` hold `base`; the test branches from it.
fn repo(base: &[&str], with_list: bool) -> tempfile::TempDir {
    let key = format!("report-only-growth-{with_list}-{}", base.join("+"));
    let t = template(&key, include_str!("check_report_only_growth.rs"), |b, _| {
        git(b, &["init", "-q", "-b", "main"]);
        paddock_testkit::git_fixture::lf_only(b);
        std::fs::write(b.join("warnings.txt"), base.iter().map(|w| format!("{w}\n")).collect::<String>()).unwrap();
        if with_list {
            std::fs::create_dir_all(b.join("conformance/baselines")).unwrap();
            std::fs::write(b.join(LIST), list_of(base)).unwrap();
        }
        git(b, &["add", "--all"]);
        git(b, &["commit", "-q", "-m", "base"]);
    });
    let d = tempfile::tempdir().unwrap();
    copy_tree(&t, d.path());
    git(d.path(), &["checkout", "-q", "-b", "topic"]);
    d
}

/// The branch's `warnings.txt`, committed.
fn branch_warns(d: &Path, now: &[&str]) {
    std::fs::write(d.join("warnings.txt"), now.iter().map(|w| format!("{w}\n")).collect::<String>()).unwrap();
    git(d, &["add", "--all"]);
    git(d, &["commit", "-q", "-m", "topic"]);
}

fn run(root: &Path, base_ref: &str, ci: bool) -> Vec<Finding> {
    let o = RunOptions {
        root: root.to_path_buf(),
        config: Config::bare("fixture"),
        scope: None,
        only: None,
        files: None,
        today: "2026-12-07".into(),
        base_ref: Some(base_ref.into()),
        ci: Some(ci),
    };
    run_checks(&o, &[Box::new(Probe)]).unwrap().findings
}

/// The errors, as `severity message`.
fn errors(f: &[Finding]) -> Vec<String> {
    f.iter()
        .filter(|f| f.severity == Severity::Error)
        .map(|f| f.message.clone())
        .collect()
}

#[test]
fn a_branch_that_adds_one_warning_to_a_report_only_check_blocks_and_names_it() {
    let d = repo(&["old one"], true);
    branch_warns(d.path(), &["old one", "brand new"]);
    let f = run(d.path(), "main", false);
    let e = errors(&f);
    assert!(
        e.len() == 1 && e[0].contains("brand new") && e[0].contains("CX1") && e[0].contains("warnings.txt:2"),
        "{e:?}"
    );
    let grown: Vec<_> = f.iter().filter(|f| f.base == Some(BaseFinding::Growth)).collect();
    assert!(
        grown.len() == 1 && grown[0].unwaivable,
        "typed as growth, no waiver covers it: {f:?}"
    );
    assert!(grown[0].fix.contains("waive"), "the way out is named: {}", grown[0].fix);
    // The existing warning keeps warning.
    assert!(f.iter().any(|f| f.severity == Severity::Warn && f.message == "old one"), "{f:?}");
}

#[test]
fn an_unchanged_count_passes_and_its_warnings_keep_warning() {
    let d = repo(&["a", "b"], true);
    branch_warns(d.path(), &["a", "b"]);
    let f = run(d.path(), "main", false);
    assert_eq!(errors(&f), Vec::<String>::new());
    assert_eq!(f.iter().filter(|f| f.severity == Severity::Warn).count(), 2, "{f:?}");
}

#[test]
fn a_shrinking_count_passes() {
    let d = repo(&["a", "b"], true);
    branch_warns(d.path(), &["a"]);
    assert_eq!(errors(&run(d.path(), "main", false)), Vec::<String>::new());
}

#[test]
fn a_warning_that_moved_to_another_line_is_not_new() {
    let d = repo(&["a", "b"], true);
    branch_warns(d.path(), &["b", "a"]);
    assert_eq!(errors(&run(d.path(), "main", false)), Vec::<String>::new());
}

#[test]
fn a_missing_base_is_not_measured_never_a_pass() {
    let d = repo(&["a"], true);
    branch_warns(d.path(), &["a", "brand new"]);
    // Locally: a warning that says the rule is not enforced here, typed as a note about the checkout.
    let f = run(d.path(), "origin/gone", false);
    let note: Vec<_> = f.iter().filter(|f| f.base == Some(BaseFinding::Note)).collect();
    assert!(
        note.len() == 1 && note[0].severity == Severity::Warn && note[0].message.contains("not enforced here"),
        "{f:?}"
    );
    assert_eq!(errors(&f), Vec::<String>::new());
    // In CI: a not-measured error no waiver covers.
    let f = run(d.path(), "origin/gone", true);
    let e: Vec<_> = f.iter().filter(|f| f.severity == Severity::Error).collect();
    assert!(e.len() == 1 && e[0].unwaivable && e[0].message.contains("not measured"), "{f:?}");
}

#[test]
fn a_list_that_is_not_on_the_target_branch_yet_is_said_so_and_never_silent() {
    let d = repo(&["a"], false);
    branch_warns(d.path(), &["a", "brand new"]);
    let f = run(d.path(), "main", false);
    let note: Vec<_> = f.iter().filter(|f| f.base == Some(BaseFinding::Note)).collect();
    assert!(note.len() == 1 && note[0].message.contains("not on the target branch"), "{f:?}");
    assert_eq!(errors(&f), Vec::<String>::new());
}

#[test]
fn a_run_without_warnings_reads_no_base() {
    let d = repo(&[], true);
    branch_warns(d.path(), &[]);
    let f = run(d.path(), "origin/gone", true);
    assert_eq!(f, Vec::<Finding>::new());
}

#[test]
fn a_run_rooted_in_a_sub_folder_compares_nothing() {
    let d = repo(&["a"], true);
    branch_warns(d.path(), &["a", "brand new"]);
    // The same branch, judged from a folder inside it: the list holds repository-root paths.
    let inner = d.path().join("inner");
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::write(inner.join("warnings.txt"), "a\nbrand new\n").unwrap();
    assert_eq!(errors(&run(&inner, "main", true)), Vec::<String>::new());
}

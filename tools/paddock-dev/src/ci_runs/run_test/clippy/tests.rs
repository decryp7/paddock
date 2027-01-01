//! The tests of `ci run-test --clippy`, over the fake Gitea.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::super::tests::{Looks, ON_LINUX, args, client, page_waits, served, tree};
use super::super::{Os, RunTestArgs, check_tree, parse, watch};
use super::*;
use crate::ci_runs::testutil::{Fake, zip_of_all};
use paddock_cli::Exit;
use std::time::Duration;

/// What cargo printed for a small crate (Rust 1.100), its folder replaced: a finding that the library and its tests both name, and a clean look.
const RED: &str = include_str!("../../../../tests/clippy/red.json");
const GREEN: &str = include_str!("../../../../tests/clippy/green.json");

fn asked(ws: &str, packages: &[&str]) -> RunTestArgs {
    let mut a = args(Os::Linux, ws, "", 1, "fix/x", "1h");
    (a.os, a.filter, a.stress, a.clippy) = (None, None, None, true);
    a.package = packages.iter().map(|p| p.to_string()).collect();
    a
}

/// A run whose job ended as `conclusion` and kept these files.
fn ran(files: &[(&str, &str)], conclusion: &str) -> Fake {
    let mut f = served(
        "::notice::run-test: ./dev is main's tool ab12\n##[error]Process completed\n",
        conclusion,
        true,
    );
    let files: Vec<(&str, &[u8])> = files.iter().map(|(n, t)| (*n, t.as_bytes())).collect();
    f.zip(
        "https://gitea.invalid/api/v1/repos/example/paddock/actions/artifacts/5/zip",
        zip_of_all(&files, true),
    );
    f
}

fn report(f: &mut Fake) -> ClippyReport {
    let mut c = client(f);
    let info = c.run(7).unwrap().unwrap();
    reading(&mut c, &info, "kit").unwrap().known()
}

/// A file of the run's results: its name and its text.
type File<'a> = (&'a str, &'a str);

const TWO: (&str, &str) = (LOOKS, "clippy clippy --workspace\nclippy-default clippy --workspace\n");

#[test]
fn a_finding_comes_back_once_with_its_file_and_line() {
    let r = report(&mut ran(&[TWO, ("clippy.json", RED), ("clippy-default.json", RED)], "failure"));
    assert_eq!((&r.verdict, r.verdict.exit()), (&Verdict::Red, Exit::Findings));
    let text = r.text(&Packages::All);
    for want in [
        "\nkit/a/src/lib.rs:1:13\nerror: writing `&Vec` instead of `&[_]`",
        "clippy: 1 errors, 0 warnings; 1 packages",
        "clippy-default: 1 errors, 0 warnings; 1 packages",
        "not looked at: the code as Windows builds it",
        "tool: main's tool ab12",
        "verdict: red",
    ] {
        assert!(text.contains(want), "{want:?} is not in:\n{text}");
    }
    assert_eq!(
        text.matches("kit/a/src/lib.rs:1:13").count(),
        1,
        "the library, its tests and both looks name it: {text}"
    );
}

#[test]
fn clippy_is_green_only_when_every_look_has_ended_well() {
    let broken = GREEN.replace("\"success\":true", "\"success\":false");
    let cut = GREEN.lines().next().unwrap();
    let other = (LOOKS, "clippy clippy\n");
    let cases: [(&[File], &str, &str); 8] = [
        (
            &[TWO, ("clippy.json", GREEN), ("clippy-default.json", GREEN)],
            "success",
            "verdict: green",
        ),
        (&[TWO, ("clippy.json", GREEN)], "success", "not measured: clippy-default: "),
        (&[TWO, ("clippy.json", RED)], "failure", "verdict: red"),
        (&[other, ("clippy.json", cut)], "success", "its answer stops before the end"),
        (&[other, ("clippy.json", "error: no space\n")], "failure", "is no message of cargo"),
        (
            &[other, ("clippy.json", "{\"reason\":\"build-finished\",\"success\":true}")],
            "success",
            "looked at no package",
        ),
        (&[(LOOKS, "")], "success", "names no look"),
        (&[("clippy.json", GREEN)], "success", "which looks were asked for is not known"),
    ];
    for (files, conclusion, want) in cases {
        let r = report(&mut ran(files, conclusion));
        let text = r.text(&Packages::All);
        assert!(text.contains(want), "{want:?} is not in:\n{text}");
        assert_eq!(r.verdict == Verdict::Green, want.contains("green"), "{text}");
    }
    let r = report(&mut ran(&[other, ("clippy.json", &broken)], "failure"));
    assert!(
        matches!(&r.verdict, Verdict::NotMeasured(w) if w.contains("named no finding")),
        "{:?}",
        r.verdict
    );
    let r = report(&mut ran(&[other, ("clippy.json", GREEN)], "failure"));
    assert!(
        matches!(&r.verdict, Verdict::NotMeasured(w) if w.contains("didn't end well")),
        "{:?}",
        r.verdict
    );
}

#[test]
fn the_command_answers_when_the_job_is_over() {
    let req = parse(&asked("kit", &[])).unwrap();
    let at = crate::ci_runs::dispatch::Target {
        server: "https://gitea.invalid",
        repo: "example/paddock",
        token: "t",
    };
    let other = (LOOKS, "clippy clippy\n");
    let mut f = page_waits(
        ran(&[other, ("clippy.json", RED)], "failure"),
        Some((ON_LINUX, "completed", "failure")),
    );
    let (mut clock, mut said) = (Looks(Duration::ZERO), Vec::new());
    let r = watch::clippy_of(&mut f, &mut clock, Duration::from_secs(3600), &at, 7, &req, &mut said).unwrap();
    assert_eq!((r.verdict, clock.0), (Verdict::Red, Duration::ZERO));
}

#[test]
fn clippy_runs_on_linux_over_the_workspace_or_named_packages() {
    let r = parse(&asked("kit", &[])).unwrap();
    assert_eq!((r.os, r.clippy, r.filter.as_str()), (Os::Linux, Some(Packages::All), ""));
    let sent = |packages: &[&str]| {
        let r = parse(&asked("crates", packages)).unwrap();
        let may_run = super::super::tests::may_run_of(&r);
        let inputs = r.inputs(&Tool::Mains("ab12".into()), &may_run).unwrap();
        inputs
            .into_iter()
            .filter(|(k, _)| k == "clippy" || k == "filter")
            .map(|(_, v)| v)
            .collect::<Vec<_>>()
    };
    assert_eq!(sent(&[]), ["", "*"]);
    assert_eq!(sent(&["a", "b"]), ["", "a b"]);
    for os in [Os::Macos, Os::Windows] {
        let mut a = asked("crates", &[]);
        a.os = Some(os);
        assert!(parse(&a).unwrap_err().contains("--clippy runs on the Linux machine"));
    }
    assert!(parse(&asked("crates", &[""])).unwrap_err().contains("no package is named"));
    assert!(parse(&asked("crates", &["a;b"])).unwrap_err().contains("is no name of a package"));
    // A measurement branch runs with main's tool alone, as with tests.
    let mut a = asked("crates", &[]);
    (a.git_ref, a.own_tool) = ("measure/x".into(), true);
    assert!(parse(&a).unwrap_err().contains("is a measurement branch"));
}

#[test]
fn a_tree_without_the_workspace_or_with_an_older_workflow_is_refused() {
    let req = parse(&asked("crates", &[])).unwrap();
    let old = (
        ".gitea/workflows/run-test.yml",
        "on:\n  workflow_dispatch:\n    inputs:\n      tool_hash:\n",
    );
    let new = (old.0, "on:\n  workflow_dispatch:\n    inputs:\n      tool_hash:\n      clippy:\n");
    let manifest = ("crates/Cargo.toml", "[workspace]\n");
    assert_eq!(
        check_tree(&tree(&[new, manifest]), &req),
        Ok(true),
        "Clippy needs no configuration of nextest"
    );
    let e = check_tree(&tree(&[old, manifest]), &req).unwrap_err();
    assert!(e.contains("has no input `clippy`: merge origin/main"), "{e}");
    let e = check_tree(&tree(&[new]), &req).unwrap_err();
    assert!(e.contains("names no Cargo workspace. Next step: name one of crates, kit"), "{e}");
}

#[test]
fn a_package_that_the_workspace_lacks_is_named_before_a_machine_starts() {
    let d = super::super::new::tests::repo();
    let git = crate::git::Git::new(d.path());
    let look = |names: &[&str]| {
        let req = parse(&asked("ws", names)).unwrap();
        check_packages(&git, "fix/x", &req, req.clippy.as_ref().unwrap())
    };
    assert_eq!(look(&[]), Ok(()));
    assert_eq!(look(&["a", "b"]), Ok(()));
    let e = look(&["a", "nope"]).unwrap_err();
    assert!(
        e.contains("ws has no package nope on fix/x. Its 2 packages are: a, b. Next step:"),
        "{e}"
    );
}

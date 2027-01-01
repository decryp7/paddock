//! The tests of `ci run-test --clippy`, over the fake Gitea.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::super::tests::{Looks, ON_LINUX, args, client, page_waits, served, tree};
use super::super::{Os, RunTestArgs, check_tree, parse, watch};
use super::*;
use crate::ci_runs::replay;
use crate::ci_runs::testutil::{Fake, zip_of_all};
use paddock_cli::Exit;
use std::time::Duration;

/// What cargo printed for a small workspace of four packages (Rust 1.100, `--keep-going`), its folder replaced. In the first look `a` and `b` have a
/// finding, which the library and its tests both name, `c` needs `a`, and `d` has a build script. In the second all is well.
const RED: &str = include_str!("../../../../tests/clippy/red.json");
const GREEN: &str = include_str!("../../../../tests/clippy/green.json");
const OF_FOUR: File = (MEMBERS, include_str!("../../../../tests/clippy/members.json"));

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
    let mut files: Vec<(&str, &[u8])> = files.iter().map(|(n, t)| (*n, t.as_bytes())).collect();
    // The job always says whether it left out Windows.
    if files.iter().all(|(n, _)| *n != LOOKS_LEFT_OUT) {
        files.push((LOOKS_LEFT_OUT, b""));
    }
    f.zip(
        "https://gitea.invalid/api/v1/repos/example/paddock/actions/artifacts/5/zip",
        zip_of_all(&files, true),
    );
    f
}

/// The report of `f`, when Clippy was asked for these packages of the kit (none: for all).
fn report_of(f: &mut Fake, packages: &[&str]) -> ClippyReport {
    let mut c = client(f);
    let info = c.run(7).unwrap().unwrap();
    reading(&mut c, &info, &parse(&asked("kit", packages)).unwrap()).unwrap().known()
}

fn report(f: &mut Fake) -> ClippyReport {
    report_of(f, &[])
}

/// A file of the run's results: its name and its text.
type File<'a> = (&'a str, &'a str);

const TWO: (&str, &str) = (LOOKS, "clippy clippy --workspace\nclippy-default clippy --workspace\n");

#[test]
fn a_finding_comes_back_once_with_its_file_and_line() {
    let r = report(&mut ran(
        &[OF_FOUR, TWO, ("clippy.json", RED), ("clippy-default.json", RED)],
        "failure",
    ));
    assert_eq!((&r.verdict, r.verdict.exit()), (&Verdict::Red, Exit::Findings));
    let text = r.text();
    for want in [
        "\nkit/a/src/lib.rs:1:13\nerror: writing `&Vec` instead of `&[_]`",
        "\nkit/b/src/lib.rs:1:13\n",
        "tool: main's tool ab12",
        "\njob failed: ",
        "verdict: red, 2 errors and 0 warnings. There can be more",
    ] {
        assert!(text.contains(want), "{want:?} is not in:\n{text}");
    }
    assert_eq!(
        text.matches("kit/a/src/lib.rs:1:13").count(),
        1,
        "the library, its tests and both looks name it: {text}"
    );
}

/// The first live run of `--clippy` after its push: run 15592, the whole kit, green with one warning. In its results file the name of the owner is replaced.
#[test]
fn a_recorded_run_over_the_kit_is_green_and_names_what_nobody_looked_at() {
    let read = |packages: &[&str]| {
        let mut f = Fake::from_dir(&replay::dir_of(replay::RUN_TEST_CLIPPY_SHAPE), "example/paddock");
        let mut c = client(&mut f);
        let info = c.run(15592).unwrap().unwrap();
        reading(&mut c, &info, &parse(&asked("kit", packages)).unwrap()).unwrap().known()
    };
    let r = read(&[]);
    assert_eq!(
        (&r.verdict, r.errors.len(), r.warnings.len()),
        (&Verdict::Green, 0, 1),
        "{}",
        r.text()
    );
    let answers: Vec<(&str, Option<&str>, bool)> = r
        .asked
        .iter()
        .map(|a| (a.system, a.form.as_deref(), a.answer == Answer::LookedAt))
        .collect();
    assert_eq!(
        answers,
        [
            ("Linux", Some("clippy"), true),
            ("Linux", Some("clippy-default"), true),
            ("Windows", Some("clippy-windows"), false),
            ("Windows", Some("clippy-windows-default"), false),
            ("macOS", None, false),
        ]
    );
    assert!(
        r.text()
            .contains("\ncrates/paddock-download/src/http.rs:150:76\nwarning: use of deprecated function"),
        "{}",
        r.text()
    );
    // A package that this run didn't build is no green look.
    let r = read(&["not-there"]);
    assert!(matches!(r.verdict, Verdict::NotMeasured(_)), "{:?}", r.verdict);
}

/// Every system, look and package that was asked for has its answer in the head of the report.
#[test]
fn the_report_names_what_it_looked_at_and_what_it_left_out() {
    let head = |r: &ClippyReport| r.asked.iter().map(Asked::line).collect::<Vec<_>>();
    let r = report(&mut ran(
        &[OF_FOUR, TWO, ("clippy.json", RED), ("clippy-default.json", GREEN)],
        "failure",
    ));
    let lines = head(&r);
    assert_eq!(
        lines[..3],
        [
            "looked at      Linux, clippy: a, b, d (perhaps without its tests)",
            "not reached    Linux, clippy: c (it needs something that has an error)",
            "looked at      Linux, clippy-default: every package of kit",
        ]
    );
    assert!(
        lines[3].starts_with("not looked at  Windows: every package of kit (kit has no paddock.ci.json contract: CI's own job"),
        "{lines:?}"
    );
    assert!(
        lines[4].starts_with("not looked at  macOS: every package of kit (only a Mac"),
        "{lines:?}"
    );
    assert!(lines.iter().all(|l| r.text().contains(l.as_str())), "{}", r.text());
    // A package that was named and not built is no green look, whatever else cargo built. A build script alone is no look either.
    let one = (LOOKS, "clippy clippy\n");
    let of_d = |keep: &dyn Fn(&str) -> bool| GREEN.lines().filter(|l| keep(l)).collect::<Vec<_>>().join("\n");
    let script_alone = of_d(&|l| !l.contains("/d#0.1.0") || l.contains("custom-build"));
    assert!(script_alone.contains("/d#0.1.0"));
    let r = report_of(&mut ran(&[OF_FOUR, one, ("clippy.json", &script_alone)], "success"), &["d"]);
    assert_eq!(
        head(&r)[0],
        "not reached    Linux, clippy: d (cargo ended well and built nothing of it)"
    );
    assert!(matches!(r.verdict, Verdict::NotMeasured(_)), "{:?}", r.verdict);
    let r = report_of(&mut ran(&[OF_FOUR, one, ("clippy.json", GREEN)], "success"), &["d"]);
    assert_eq!(
        (head(&r)[0].as_str(), r.verdict),
        ("looked at      Linux, clippy: d", Verdict::Green)
    );
}

/// The code for Windows: looked at, left out because the image can't, or without an answer, which is never green.
#[test]
fn the_look_for_windows_has_an_answer_of_its_own() {
    let both = (
        LOOKS,
        "clippy clippy --workspace\nclippy-windows xwin clippy --target x86_64-pc-windows-msvc --workspace\n",
    );
    let why = (LOOKS_LEFT_OUT, "cargo-xwin isn't there yet\n");
    let windows = |r: &ClippyReport| r.asked.iter().find(|a| a.system == WINDOWS).map(Asked::line).unwrap();
    let r = report(&mut ran(
        &[OF_FOUR, both, ("clippy.json", GREEN), ("clippy-windows.json", GREEN)],
        "success",
    ));
    assert_eq!(
        (windows(&r).as_str(), &r.verdict),
        ("looked at      Windows, clippy-windows: every package of kit", &Verdict::Green)
    );
    let r = report(&mut ran(&[OF_FOUR, both, ("clippy.json", GREEN), why], "success"));
    assert_eq!(
        (windows(&r).as_str(), &r.verdict),
        (
            "not looked at  Windows, clippy-windows: every package of kit (cargo-xwin isn't there yet)",
            &Verdict::Green
        )
    );
    let r = report(&mut ran(&[OF_FOUR, both, ("clippy.json", GREEN)], "failure"));
    assert!(
        windows(&r).starts_with("not reached    Windows, clippy-windows: "),
        "{}",
        windows(&r)
    );
    assert!(matches!(r.verdict, Verdict::NotMeasured(_)), "{:?}", r.verdict);
    // A finding that only the code for Windows has says so, or nobody could repeat it on the Mac. What both have names no system.
    let r = report(&mut ran(
        &[OF_FOUR, both, ("clippy.json", GREEN), ("clippy-windows.json", RED)],
        "failure",
    ));
    assert!(
        r.text().contains("\nkit/a/src/lib.rs:1:13  (only in: Windows, clippy-windows)\n"),
        "{}",
        r.text()
    );
    let r = report(&mut ran(
        &[OF_FOUR, both, ("clippy.json", RED), ("clippy-windows.json", RED)],
        "failure",
    ));
    assert!(!r.text().contains("only in") && !r.text().contains("(from: "), "{}", r.text());
    // The look at the Linux code stopped at another finding: nobody knows whether this one is there too.
    let other = RED.replace("a/src/lib.rs", "a/src/other.rs");
    let r = report(&mut ran(
        &[OF_FOUR, both, ("clippy.json", &other), ("clippy-windows.json", RED)],
        "failure",
    ));
    let text = r.text();
    let want = "\nkit/a/src/lib.rs:1:13  (from: Windows, clippy-windows. Not known for Linux, clippy: it didn't finish)\n";
    assert!(text.contains(want) && !text.contains("only in"), "{text}");
    // The reason speaks for Windows only: a look at the Linux code without an answer stays without one.
    let r = report(&mut ran(&[OF_FOUR, both, ("clippy-windows.json", GREEN), why], "success"));
    assert!(matches!(r.verdict, Verdict::NotMeasured(_)), "{:?}", r.verdict);
}

#[test]
fn clippy_is_green_only_when_every_look_has_ended_well() {
    let broken = GREEN.replace("\"success\":true", "\"success\":false");
    let cut = GREEN.lines().next().unwrap();
    let one = (LOOKS, "clippy clippy\n");
    let cases: [(&[File], &str, &str); 9] = [
        (
            &[OF_FOUR, TWO, ("clippy.json", GREEN), ("clippy-default.json", GREEN)],
            "success",
            "verdict: nothing found in what was looked at",
        ),
        (
            &[OF_FOUR, TWO, ("clippy.json", GREEN)],
            "success",
            "not measured: Linux, clippy-default: every package of kit: ",
        ),
        (&[OF_FOUR, TWO, ("clippy.json", RED)], "failure", "verdict: red"),
        (&[OF_FOUR, one, ("clippy.json", cut)], "success", "its answer stops before the end"),
        (
            &[OF_FOUR, one, ("clippy.json", "error: no space\n")],
            "failure",
            "is no message of cargo",
        ),
        (&[OF_FOUR, one, ("clippy.json", &broken)], "failure", "named no finding"),
        (&[OF_FOUR, one, ("clippy.json", GREEN)], "failure", "didn't end well"),
        (&[OF_FOUR, (LOOKS, "")], "success", "names no look"),
        (
            &[one, ("clippy.json", GREEN)],
            "success",
            "which packages and looks were asked for is not known",
        ),
    ];
    for (files, conclusion, want) in cases {
        let r = report(&mut ran(files, conclusion));
        let text = r.text();
        assert!(text.contains(want), "{want:?} is not in:\n{text}");
        assert_eq!(r.verdict == Verdict::Green, want.contains("nothing found"), "{text}");
    }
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
        ran(&[OF_FOUR, other, ("clippy.json", RED)], "failure"),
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

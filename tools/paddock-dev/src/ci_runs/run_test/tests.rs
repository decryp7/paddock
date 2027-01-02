// ci-runs-reader: the tests of `ci run-test`'s reader, over the fake Gitea
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use crate::ci_runs::testutil::{Fake, zip_of, zip_of_all};
use serde_json::json;

pub(super) fn args(os: Os, ws: &str, filter: &str, stress: u32, git_ref: &str, max: &str) -> RunTestArgs {
    RunTestArgs {
        os: Some(os),
        new: false,
        mac: false,
        base: None,
        workspace: Some(ws.into()),
        filter: Some(filter.into()),
        stress: Some(stress),
        clippy: false,
        package: Vec::new(),
        rehearsal: false,
        own_tool: false,
        git_ref: git_ref.into(),
        max: max.into(),
        repo: "example/paddock".into(),
        server: "https://gitea.invalid".into(),
        root: None,
    }
}

fn ok_args() -> RunTestArgs {
    args(Os::Windows, "tools/paddock-dev/", "test(=a::b)", 3, "refs/heads/fix/x", "2h")
}

/// What the Mac may run of the request's workspace, in the repository of `new`'s tests.
pub(super) fn may_run_of(r: &Request) -> MayRun {
    let d = super::new::tests::repo();
    MayRun::of(r.os, &crate::git::Git::new(d.path()), "fix/x", &r.workspace).unwrap()
}

#[test]
fn a_request_is_checked_and_its_inputs_are_the_declared_ones_in_order() {
    let r = parse(&ok_args()).unwrap();
    assert_eq!(r.git_ref, "fix/x");
    assert_eq!(r.workspace, "tools/paddock-dev");
    assert_eq!(r.max, Duration::from_secs(7200));
    let inputs = r.inputs(&Tool::Mains("ab12".into()), &may_run_of(&r)).unwrap();
    assert_eq!(inputs.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), INPUTS);
    assert_eq!(
        inputs,
        [
            ("os", "windows"),
            ("workspace", "tools/paddock-dev"),
            ("filter", "test(=a::b)"),
            ("stress", "3"),
            ("rehearsal", "false"),
            ("tool_hash", "ab12"),
            ("own_tool", ""),
            ("may_run", ""),
            ("may_run_at", ""),
            ("clippy", ""),
            ("package", "")
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()))
    );
}

/// Roadmap 2167: one test of Debrief wrote 12.7 GB on the Linux machine, because the whole workspace was built for it.
#[test]
fn a_named_package_is_sent_and_the_answer_says_that_only_it_was_built() {
    let mut a = ok_args();
    a.package = vec!["paddock-proc".into(), "paddock-env".into()];
    let r = parse(&a).unwrap();
    let inputs = r.inputs(&Tool::Mains("ab12".into()), &may_run_of(&r)).unwrap();
    let value = |name: &str| inputs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()).unwrap();
    assert_eq!((value("package"), value("clippy")), ("paddock-proc paddock-env", ""));
    let said = r.only_built().unwrap();
    for part in [
        "paddock-proc paddock-env",
        "tools/paddock-dev",
        "Features can differ",
        "counts for no landing",
    ] {
        assert!(said.contains(part), "{said}");
    }
    assert!(r.what().contains("paddock-proc paddock-env"), "{}", r.what());
    assert_eq!(parse(&ok_args()).unwrap().only_built(), None);
    a.package = vec!["--release".into()];
    assert!(parse(&a).unwrap_err().starts_with("--package: "));
}

/// A branch whose workflow doesn't know the input would build everything and say nothing of it.
#[test]
fn a_named_package_needs_a_branch_whose_workflow_knows_it() {
    let mut a = ok_args();
    let asked = |a: &RunTestArgs, inputs: &str| {
        let workflow = format!("on:\n  workflow_dispatch:\n    inputs:\n      tool_hash: {{}}\n{inputs}");
        let read = |path: &str| {
            Ok(Some(match path {
                p if p.ends_with(WORKFLOW) => workflow.clone(),
                p if p.ends_with("Cargo.toml") => "[workspace]\n".into(),
                _ => "[profile.ci]\n".into(),
            }))
        };
        check_tree(&read, &parse(a).unwrap())
    };
    assert_eq!(asked(&a, ""), Ok(true), "nobody named one");
    a.package = vec!["paddock-proc".into()];
    assert_eq!(asked(&a, "      package: {}\n"), Ok(true));
    let why = asked(&a, "").unwrap_err();
    assert!(why.contains("no input `package`") && why.contains("merge origin/main"), "{why}");
}

/// `--package` stands beside a filter and beside `--clippy`, and not beside `--new`, which looks for its tests in every package itself.
#[test]
fn the_command_line_takes_a_package_for_tests_too() {
    use clap::Parser;
    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        args: RunTestArgs,
    }
    let taken = |rest: &str| {
        let words = format!("x --ref fix/x --max 1h {rest}");
        Cli::try_parse_from(words.split(' ')).map(|c| c.args.package).map_err(|e| e.kind())
    };
    let one = Ok(vec!["a".to_string()]);
    assert_eq!(taken("--os linux --workspace crates --filter test(b) --stress 1 -p a"), one);
    assert_eq!(taken("--clippy --workspace crates --package a"), one);
    assert_eq!(taken("--new --package a"), Err(clap::error::ErrorKind::ArgumentConflict));
}

/// The Mac's run takes the list and the commit that it was read at.
#[test]
fn a_run_on_the_mac_is_sent_the_list_with_its_commit() {
    let mac = parse(&args(Os::Macos, "ws", "test(=a)", 1, "fix/x", "1h")).unwrap();
    let list = may_run_of(&mac);
    let inputs = mac.inputs(&Tool::Mains("ab12".into()), &list).unwrap();
    let value = |name: &str| inputs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()).unwrap();
    assert_eq!((value("may_run"), value("may_run_at")), (list.input(), list.at()));
    assert!(!list.input().is_empty() && list.at().len() >= 40, "{}", list.at());
}

/// Main after one landing: `new` is its tool now, and `old` the one before.
struct Main<'a> {
    head: Result<&'a str, &'a str>,
    before: Result<&'a [&'a str], &'a str>,
    store: Result<&'a [&'a str], &'a str>,
}

impl Mains for Main<'_> {
    fn head(&mut self) -> Result<String, String> {
        self.head.map(String::from).map_err(String::from)
    }
    fn before(&mut self, _: &str) -> Result<Vec<String>, String> {
        self.before
            .map(|all| all.iter().map(|c| c.to_string()).collect())
            .map_err(String::from)
    }
    fn hash(&mut self, commit: &str, _: &str) -> Result<String, String> {
        Ok(format!("tool-{commit}"))
    }
    fn published(&mut self, hash: &str) -> Result<bool, String> {
        self.store.map(|has| has.contains(&hash)).map_err(String::from)
    }
}

/// Whose tool each kind of run gets, and what a measurement branch is told: it never runs with its own. While main's newest is built, only a
/// measurement branch takes the one before: every other branch has its own, which may hold a guard that the one before lacks.
#[test]
fn a_run_uses_mains_tool_and_a_measurement_branch_never_another_one() {
    let choose = |git_ref: &str, knows: bool, (head, before, store)| {
        let mut a = ok_args();
        a.git_ref = git_ref.into();
        choose_tool(&parse(&a).unwrap(), knows, &mut Main { head, before, store })
    };
    let old: &[&str] = &["old", "older", "oldest"];
    let has: &[&str] = &["tool-new", "tool-old"];
    let not_yet = "main's tool tool-new isn't published for windows yet";
    // What an ordinary branch and a measurement branch are told; none: both get main's newest.
    let cases = [
        (true, (Ok("new"), Ok(old), Ok(has)), None),
        (true, (Ok("new"), Err("not asked"), Ok(has)), None),
        (
            true,
            (Ok("new"), Ok(old), Ok(&["tool-oldest"][..])),
            Some((not_yet, "neither is one of the two before it: start it again")),
        ),
        (
            true,
            (Ok("new"), Err("401"), Ok(&[][..])),
            Some((not_yet, "the one before it is not known (401)")),
        ),
        (
            true,
            (Ok("new"), Ok(old), Err("no answer")),
            Some(("is not known: no answer", "is not known: no answer")),
        ),
        (
            true,
            (Err("no main here"), Ok(old), Ok(has)),
            Some(("no main here", "no main here")),
        ),
        (
            false,
            (Ok("new"), Ok(old), Ok(has)),
            Some(("merge origin/main into the branch", "merge origin/main into the branch")),
        ),
    ];
    for (knows, main, why) in cases {
        let (fix, measure) = (choose("fix/x", knows, main), choose("measure/x", knows, main));
        assert_eq!(choose("trial/measure/x", knows, main).is_ok(), measure.is_ok());
        match why {
            None => {
                assert_eq!(fix, Ok(Tool::Mains("tool-new".into())));
                assert_eq!(measure, fix);
            }
            Some((of_fix, of_measure)) => {
                assert!(matches!(&fix, Ok(Tool::Own(w)) if w.contains(of_fix)), "{of_fix}: {fix:?}");
                let why = measure.unwrap_err();
                assert!(why.contains(of_measure) && why.contains("runs only with main's tool"), "{why}");
            }
        }
    }
    let being_built = (Ok("new"), Ok(old), Ok(&["tool-old", "tool-older"][..]));
    let fix = choose("fix/x", true, being_built);
    assert!(matches!(&fix, Ok(Tool::Own(w)) if w.contains(not_yet)), "{fix:?}");
    let measure = choose("measure/x", true, being_built).unwrap();
    let said = measure.to_string();
    for part in [
        "main's tool tool-old, from 1 landing ago",
        "main's newest, tool-new, isn't published yet",
    ] {
        assert!(said.contains(part), "{said}");
    }
    // The job is sent its hash, and the answer names what it may lack, also a green one.
    let linux = parse(&args(Os::Linux, "ws", "test(=a)", 1, "measure/x", "1h")).unwrap();
    let inputs = linux.inputs(&measure, &may_run_of(&linux)).unwrap();
    assert!(inputs.contains(&("tool_hash".into(), "tool-old".into())) && inputs.contains(&("own_tool".into(), String::new())));
    assert!(measure.note().unwrap().contains("is missing in this answer"));
    assert!(Tool::Mains("tool-new".into()).note().is_none());
}

/// A branch may ask for its own tool, and nobody then asks for main's; a measurement branch may not, in either of the two ways.
#[test]
fn a_branch_may_ask_for_its_own_tool_and_a_measurement_branch_may_not() {
    let not_asked = Err("main's tool was asked for");
    for flag in ["--own-tool", "--rehearsal"] {
        let mut a = ok_args();
        a.own_tool = flag == "--own-tool";
        a.rehearsal = flag == "--rehearsal";
        let got = choose_tool(
            &parse(&a).unwrap(),
            true,
            &mut Main {
                head: not_asked,
                before: Err(""),
                store: Err(""),
            },
        );
        assert!(matches!(&got, Ok(Tool::Own(why)) if !why.contains("was asked for")), "{got:?}");
        for git_ref in ["measure/x", "refs/heads/trial/measure/x"] {
            a.git_ref = git_ref.into();
            let e = parse(&a).unwrap_err();
            assert!(e.contains(flag) && e.contains("write the proof as a test of the function"), "{e}");
        }
    }
}

/// The macOS runner is the user's own Mac: a branch with its guards taken out runs on no request there, and everything else does.
#[test]
fn a_measurement_branch_does_not_run_on_the_mac() {
    for (os, git_ref, runs) in [
        (Os::Macos, "measure/x", false),
        (Os::Macos, "refs/heads/trial/measure/x", false),
        (Os::Linux, "measure/x", true),
        (Os::Windows, "measure/x", true),
        (Os::Macos, "fix/x", true),
        (Os::Macos, "fix/measure/x", true),
    ] {
        let got = parse(&args(os, "crates", "test(=a)", 1, git_ref, "2h"));
        assert_eq!(got.is_ok(), runs, "{os:?} {git_ref}: {got:?}");
        if let Err(why) = got {
            for part in ["macOS", "user's own Mac", "without the change", "the item's own branch"] {
                assert!(why.contains(part), "{part}: {why}");
            }
        }
    }
}

#[test]
fn only_an_answer_of_the_store_says_whether_the_tool_is_there() {
    for os in [Os::Linux, Os::Macos, Os::Windows] {
        for (answer, want) in [
            (Ok("sum  file".to_string()), Ok(true)),
            (Err("curl: (22) The requested URL returned error: 404 ".to_string()), Ok(false)),
            (Err("curl: (22) The requested URL returned error: 401 ".to_string()), Err(())),
        ] {
            let mut store = Store {
                answer,
                asked: String::new(),
            };
            let got = is_published(&mut store, "https://gitea.invalid/", "t", os, "ab12");
            assert_eq!(got.map_err(|_| ()), want);
            let file = os.tool_file();
            assert_eq!(
                store.asked,
                format!("https://gitea.invalid/api/packages/paddock-build-inputs/generic/paddock-dev/ab12/{file}.sha256")
            );
        }
    }
}

/// A branch whose actions need the branch's own tool sees a red run in which nothing started: it is told what may be the way.
#[test]
fn a_run_in_which_no_test_started_names_the_own_tool_as_a_way() {
    let mut f = served(GREEN, "success", false);
    let mut report = read(&mut client(&mut f), 7, 2).unwrap();
    let mains = Tool::Mains("ab12".into());
    report.verdict = Verdict::Red;
    assert_eq!(own_tool_hint(&mains, "fix/x", &report), None, "its tests ran");
    report.stress = StressLog::default();
    let hint = own_tool_hint(&mains, "fix/x", &report).unwrap();
    assert!(hint.contains("run it again with --own-tool"), "{hint}");
    let hint = own_tool_hint(&mains, "measure/x", &report).unwrap();
    assert!(hint.contains("a measurement branch cannot use its own"), "{hint}");
    assert_eq!(own_tool_hint(&Tool::Own("why".into()), "fix/x", &report), None);
    let before = Tool::Earlier(Earlier {
        hash: "a".into(),
        newest: "b".into(),
        landings: 1,
    });
    let hint = own_tool_hint(&before, "measure/x", &report).unwrap();
    assert!(hint.contains("start it again when that is published"), "{hint}");
}

/// A store with one answer.
struct Store {
    answer: Result<String, String>,
    asked: String,
}

impl crate::http::Http for Store {
    fn get_json(&mut self, _: &str, _: &str) -> Result<serde_json::Value, String> {
        unreachable!()
    }
    fn get_text(&mut self, url: &str, _: &str) -> Result<String, String> {
        self.asked = url.to_string();
        self.answer.clone()
    }
}

/// The step's own text and a test's output are no answer.
#[test]
fn whose_tool_ran_is_read_from_the_line_that_the_job_printed() {
    let log = "2026-12-27T10:00:00.1Z   echo \"::notice::run-test: ./dev is $whose\"\n\
               2026-12-27T10:00:01.1Z ::notice::run-test: ./dev is main's tool ab12\n";
    assert_eq!(tool_line(log).as_deref(), Some("main's tool ab12"));
    assert_eq!(tool_line("    ::notice::run-test: ./dev is x\n"), None);
}

#[test]
fn a_rehearsal_is_sent_and_a_branch_whose_workflow_does_not_know_it_is_refused() {
    let mut a = ok_args();
    a.rehearsal = true;
    let req = parse(&a).unwrap();
    assert!(
        req.inputs(&Tool::Own("why".into()), &may_run_of(&req))
            .unwrap()
            .contains(&("rehearsal".to_string(), "true".to_string()))
    );
    let read = |wf: &'static str| {
        move |p: &str| {
            let text = match p {
                ".gitea/workflows/run-test.yml" => wf,
                "tools/paddock-dev/Cargo.toml" => "[workspace]\n",
                _ => "[profile.ci]\n",
            };
            Ok(Some(text.to_string()))
        }
    };
    let new = "on:\n  workflow_dispatch:\n    inputs:\n      rehearsal:\n        type: boolean\n";
    assert_eq!(check_tree(&read(new), &req), Ok(false));
    let both = "on:\n  workflow_dispatch:\n    inputs:\n      tool_hash:\n        type: string\n      rehearsal:\n        type: boolean\n";
    assert_eq!(check_tree(&read(both), &req), Ok(true), "it can be told to use main's tool");
    // An input the workflow does not declare is not seen by it: the run would be an ordinary one and read as a rehearsal (ER-33).
    for old in [
        "on:\n  workflow_dispatch:\n    inputs:\n      os:\n",
        "# rehearsal\non: {}\n",
        "a: [\n",
    ] {
        let e = check_tree(&read(old), &req).unwrap_err();
        assert!(e.contains("--rehearsal"), "{e}");
    }
    // The user's own Mac: a workflow that doesn't know what may run there would run every test of the filter.
    let mut mac = args(Os::Macos, "tools/paddock-dev", "test(=a)", 1, "fix/x", "1h");
    let e = check_tree(&read(both), &parse(&mac).unwrap()).unwrap_err();
    assert!(e.contains("`may_run`"), "{e}");
    let told = "on:\n  workflow_dispatch:\n    inputs:\n      may_run:\n        type: string\n";
    let e = check_tree(&read(told), &parse(&mac).unwrap()).unwrap_err();
    assert!(e.contains("`may_run_at`") && e.contains("merge origin/main"), "{e}");
    let told = "on:\n  workflow_dispatch:\n    inputs:\n      may_run:\n        type: string\n      may_run_at:\n        type: string\n";
    assert_eq!(check_tree(&read(told), &parse(&mac).unwrap()), Ok(false));
    mac.os = Some(Os::Linux);
    assert_eq!(check_tree(&read(new), &parse(&mac).unwrap()), Ok(false));
    // Without the flag such a branch still runs.
    assert_eq!(check_tree(&read("on: {}\n"), &parse(&ok_args()).unwrap()), Ok(false));
}

#[test]
fn main_is_refused_and_so_is_a_ref_that_is_no_branch() {
    for r in ["main", "refs/heads/main", " main "] {
        let e = parse(&args(Os::Linux, "crates", "test(=a)", 1, r, "1h")).unwrap_err();
        assert!(e.contains("refused"), "{r}: {e}");
    }
    for r in ["", "-x", "a..b", "a b", "x/"] {
        let e = parse(&args(Os::Linux, "crates", "test(=a)", 1, r, "1h")).unwrap_err();
        assert!(e.contains("not a branch name"), "{r:?}: {e}");
    }
    // Positive control: a branch whose name only contains the word is fine.
    assert!(parse(&args(Os::Linux, "crates", "test(=a)", 1, "fix/main-line", "1h")).is_ok());
}

#[test]
fn a_workspace_outside_the_repository_or_with_odd_names_is_refused() {
    for w in [
        "",
        "/crates",
        "../crates",
        "crates/../apps",
        "apps/./dyno",
        "apps/dy no",
        "apps\\dyno",
        "c$(x)",
    ] {
        let e = parse(&args(Os::Macos, w, "test(=a)", 1, "fix/x", "1h")).unwrap_err();
        assert!(e.contains("--workspace"), "{w:?}: {e}");
    }
    assert_eq!(
        parse(&args(Os::Macos, "apps/dyno", "test(=a)", 1, "fix/x", "1h"))
            .unwrap()
            .workspace,
        "apps/dyno"
    );
}

#[test]
fn the_filter_the_count_and_max_are_bounded() {
    for (f, word) in [("", "empty"), ("  ", "empty"), ("test(=a)\nx", "line break"), ("t\u{7}", "control")] {
        let e = parse(&args(Os::Linux, "crates", f, 1, "fix/x", "1h")).unwrap_err();
        assert!(e.contains(word), "{f:?}: {e}");
    }
    let long = "x".repeat(MAX_FILTER + 1);
    assert!(
        parse(&args(Os::Linux, "crates", &long, 1, "fix/x", "1h"))
            .unwrap_err()
            .contains("bytes")
    );
    for n in [0, MAX_STRESS + 1] {
        assert!(
            parse(&args(Os::Linux, "crates", "test(=a)", n, "fix/x", "1h"))
                .unwrap_err()
                .contains("--stress")
        );
    }
    assert!(parse(&args(Os::Linux, "crates", "test(=a)", MAX_STRESS, "fix/x", "1h")).is_ok());
    for m in ["0s", "25h", "soon"] {
        assert!(parse(&args(Os::Linux, "crates", "test(=a)", 1, "fix/x", m)).is_err(), "{m}");
    }
}

#[test]
fn the_command_line_names_the_flags_the_brief_gives() {
    use clap::Parser;
    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        a: RunTestArgs,
    }
    let c = Cli::try_parse_from([
        "x",
        "--os",
        "windows",
        "--workspace",
        "crates",
        "--filter",
        "test(=a)",
        "--stress",
        "3",
        "--ref",
        "fix/x",
        "--max",
        "2h",
    ])
    .unwrap();
    assert_eq!(c.a.os, Some(Os::Windows));
    assert_eq!(
        c.a.repo,
        crate::ci_server::REPO,
        "the repository is the ci commands' default, no new literal"
    );
    assert_eq!(c.a.server, crate::ci_server::REAL);
    assert!(
        Cli::try_parse_from([
            "x",
            "--os",
            "beos",
            "--workspace",
            "c",
            "--filter",
            "f",
            "--stress",
            "1",
            "--ref",
            "b",
            "--max",
            "1h"
        ])
        .is_err()
    );
    // Every flag is required: no default OS, count or wait.
    assert!(
        Cli::try_parse_from([
            "x",
            "--os",
            "linux",
            "--workspace",
            "c",
            "--filter",
            "f",
            "--ref",
            "b",
            "--max",
            "1h"
        ])
        .is_err()
    );
}

pub(super) fn tree<'a>(files: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Result<Option<String>, String> + 'a {
    move |p: &str| Ok(files.iter().find(|(n, _)| *n == p).map(|(_, t)| t.to_string()))
}

#[test]
fn the_tree_must_have_the_workflow_a_cargo_workspace_and_a_ci_profile() {
    let req = parse(&args(Os::Linux, "crates", "test(=a)", 1, "fix/x", "1h")).unwrap();
    let wf = (".gitea/workflows/run-test.yml", "on: workflow_dispatch");
    let manifest = ("crates/Cargo.toml", "[workspace]\nmembers = []\n");
    let ci = ("crates/.config/nextest.toml", "[profile.ci]\nretries = 1\n");
    assert_eq!(check_tree(&tree(&[wf, manifest, ci]), &req), Ok(false));
    let cases: [(&[(&str, &str)], &str); 5] = [
        (&[manifest, ci], "run-test.yml is not on fix/x"),
        (&[wf, ci], "crates/Cargo.toml is not on fix/x"),
        (&[wf, ("crates/Cargo.toml", "[package]\nname = \"x\"\n"), ci], "has no [workspace]"),
        (&[wf, manifest], "has no [profile.ci]"),
        (
            &[wf, manifest, ("crates/.config/nextest.toml", "[profile.default]\n")],
            "no hang guard",
        ),
    ];
    for (files, want) in cases {
        let e = check_tree(&tree(files), &req).unwrap_err();
        assert!(e.contains(want), "{want}: {e}");
    }
}

/// A stress run as nextest 0.9.154 prints it (`failure-output = "immediate-final"`: each failure's output again after the summary),
/// captured from a scratch crate whose `flips` test fails on an odd hash, with the CI log's time prefix added.
const RED: &str = "\
2026-12-18T08:00:00.0000000Z     Starting 2 tests across 1 binary
2026-12-18T08:00:00.0000000Z  Stress test iteration 1/3 (00:00:00 elapsed so far, 3 iterations remaining)
2026-12-18T08:00:00.0000000Z         PASS [   0.013s] [1/3] (1/2) stressdemo tests::ok_one
2026-12-18T08:00:00.0000000Z         PASS [   0.014s] [1/3] (2/2) stressdemo tests::flips
2026-12-18T08:00:00.0000000Z  Stress test [   0.014s] iteration 1/3: 2 tests run: 2 passed, 0 skipped
2026-12-18T08:00:00.0000000Z  Stress test iteration 2/3 (00:00:00 elapsed so far, 2 iterations remaining)
2026-12-18T08:00:00.0000000Z         PASS [   0.012s] [2/3] (1/2) stressdemo tests::ok_one
2026-12-18T08:00:00.0000000Z         FAIL [   0.014s] [2/3] (2/2) stressdemo tests::flips
2026-12-18T08:00:00.0000000Z   stdout ───
2026-12-18T08:00:00.0000000Z     test tests::flips ... FAILED
2026-12-18T08:00:00.0000000Z   stderr ───
2026-12-18T08:00:00.0000000Z
2026-12-18T08:00:00.0000000Z     thread 'tests::flips' (261775596) panicked at src/lib.rs:5:106:
2026-12-18T08:00:00.0000000Z     odd hash 1120775708194554735
2026-12-18T08:00:00.0000000Z     note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
2026-12-18T08:00:00.0000000Z  Stress test [   0.015s] iteration 2/3: 2 tests run: 1 passed, 1 failed, 0 skipped
2026-12-18T08:00:00.0000000Z  Stress test iteration 3/3 (00:00:00 elapsed so far, 1 iteration remaining)
2026-12-18T08:00:00.0000000Z         PASS [   0.010s] [3/3] (1/2) stressdemo tests::ok_one
2026-12-18T08:00:00.0000000Z      TIMEOUT [  60.012s] [3/3] (2/2) stressdemo tests::flips
2026-12-18T08:00:00.0000000Z  Stress test [  60.015s] iteration 3/3: 2 tests run: 1 passed, 1 timed out, 0 skipped
2026-12-18T08:00:00.0000000Z      Summary [  60.083s] 3/3 stress run iterations: 1 passed, 2 failed
2026-12-18T08:00:00.0000000Z         FAIL [   0.014s] [2/3] (2/2) stressdemo tests::flips
2026-12-18T08:00:00.0000000Z     thread 'tests::flips' (261775596) panicked at src/lib.rs:5:106:
2026-12-18T08:00:00.0000000Z     odd hash 1120775708194554735
2026-12-18T08:00:00.0000000Z      TIMEOUT [  60.012s] [3/3] (2/2) stressdemo tests::flips
2026-12-18T08:00:00.0000000Z error: test run failed
";

const GREEN: &str = "\
    Starting 1 test across 1 binary (1 test skipped)
 Stress test iteration 1/2 (00:00:00 elapsed so far, 2 iterations remaining)
        PASS [   0.008s] [1/2] (1/1) stressdemo tests::flips
 Stress test [   0.008s] iteration 1/2: 1 test run: 1 passed, 1 skipped
 Stress test iteration 2/2 (00:00:00 elapsed so far, 1 iteration remaining)
        PASS [   0.008s] [2/2] (1/1) stressdemo tests::flips
 Stress test [   0.008s] iteration 2/2: 1 test run: 1 passed, 1 skipped
     Summary [   0.034s] 2/2 stress run iterations: 2 passed
";

fn id(t: &str) -> TestId {
    ("stressdemo".to_string(), t.to_string())
}

#[test]
fn a_red_stress_log_counts_each_iteration_once_and_keeps_each_failures_first_error() {
    let s = read_stress(RED);
    assert_eq!(
        s.summary,
        Some(Summary {
            done: 3,
            total: 3,
            passed: 1,
            failed: 2
        })
    );
    assert_eq!(
        s.tests[&id("tests::ok_one")],
        TestRuns {
            passed: 3,
            failures: vec![],
            unlisted_failures: 0
        }
    );
    let flips = &s.tests[&id("tests::flips")];
    assert_eq!(flips.passed, 1);
    assert_eq!(
        flips.failures,
        vec![
            Failure {
                iteration: 2,
                status: "FAIL".into(),
                error: Some("panicked at src/lib.rs:5:106: odd hash 1120775708194554735".into())
            },
            Failure {
                iteration: 3,
                status: "TIMEOUT".into(),
                error: None
            },
        ],
        "the final repeat of each failure counts no second time"
    );
    assert_eq!(judge(&s, 3, true, None), Verdict::Red);
}

#[test]
fn a_green_stress_log_is_green_only_when_every_asked_iteration_ran() {
    let s = read_stress(GREEN);
    assert_eq!(
        s.tests[&id("tests::flips")],
        TestRuns {
            passed: 2,
            failures: vec![],
            unlisted_failures: 0
        }
    );
    assert_eq!(judge(&s, 2, false, None), Verdict::Green);
    // Fewer iterations than asked, no summary, no test, a job that failed after the tests: never a pass (ER-33).
    assert!(matches!(judge(&s, 3, false, None), Verdict::NotMeasured(w) if w.contains("2 of 3 iterations")));
    let cut: String = GREEN.lines().filter(|l| !l.contains("Summary")).map(|l| format!("{l}\n")).collect();
    assert!(matches!(judge(&read_stress(&cut), 2, false, None), Verdict::NotMeasured(w) if w.contains("no stress run summary")));
    let none = read_stress("     Summary [   0.000s] 2/2 stress run iterations: 2 passed\n");
    assert!(matches!(judge(&none, 2, false, None), Verdict::NotMeasured(w) if w.contains("selected no test")));
    assert!(matches!(judge(&s, 2, true, Some("upload failed")), Verdict::NotMeasured(w) if w.contains("upload failed")));
    // A plain (not stress) nextest run is no stress run.
    let plain_run = "        PASS [   0.008s] (1/1) stressdemo tests::flips\n     Summary [   0.034s] 1 test run: 1 passed\n";
    assert!(matches!(judge(&read_stress(plain_run), 1, false, None), Verdict::NotMeasured(_)));
}

#[test]
fn the_recorders_trim_keeps_what_the_stress_reader_needs() {
    // A recording (`ci record-fixture`) is read the way the whole log is: the same answer from the trimmed log.
    let trimmed = crate::ci_runs::record::trim_log(RED, "gitea.invalid", "example");
    assert_eq!(read_stress(&trimmed), read_stress(RED), "trimmed:\n{trimmed}");
    let trimmed = crate::ci_runs::record::trim_log(GREEN, "gitea.invalid", "example");
    assert_eq!(read_stress(&trimmed), read_stress(GREEN));
    // Positive control (ER-33): a plain run's PASS lines (no iteration) stay out, so a recording does not grow by its passes.
    assert_eq!(
        crate::ci_runs::record::trim_log("        PASS [   0.008s] (1/9) x tests::a\n", "gitea.invalid", "example"),
        ""
    );
}

pub(super) fn served(log: &str, conclusion: &str, artifact: bool) -> Fake {
    let api = "https://gitea.invalid/api/v1/repos/example/paddock/actions";
    let mut f = Fake::default();
    f.json(
        &format!("{api}/runs/7"),
        json!({"id": 7, "status": "completed", "conclusion": conclusion, "path": "run-test.yml@refs/heads/fix/x"}),
    );
    f.json(
        &format!("{api}/runs/7/jobs?limit=50&page=1"),
        json!({"total_count": 1, "jobs": [{"id": 70, "name": "run-test (windows-latest)", "conclusion": conclusion, "runner_id": 3,
            "html_url": "https://gitea.invalid/example/paddock/actions/runs/1/jobs/0",
            "steps": [{"name": "Tests", "number": 9, "conclusion": conclusion,
                "started_at": "2026-12-18T08:00:00Z", "completed_at": "2026-12-18T08:01:00Z"}]}]}),
    );
    let arts = if artifact {
        json!([{"id": 5, "name": ARTIFACT, "expired": false}])
    } else {
        json!([])
    };
    f.json(
        &format!("{api}/runs/7/artifacts?name={ARTIFACT}&limit=50&page=1"),
        json!({"total_count": arts.as_array().unwrap().len(), "artifacts": arts}),
    );
    f.log(70, log);
    f
}

pub(super) fn client(f: &mut Fake) -> Client<'_> {
    Client::new(f, "https://gitea.invalid", "example/paddock", "t")
}

#[test]
fn a_finished_run_is_reported_with_counts_errors_the_log_and_the_artifact() {
    let mut f = served(RED, "failure", true);
    let r = read(&mut client(&mut f), 7, 3).unwrap();
    assert_eq!(r.verdict, Verdict::Red);
    assert_eq!(r.verdict.exit(), Exit::Findings);
    let text = r.text();
    for want in [
        "run 7: job \"run-test (windows-latest)\", log https://gitea.invalid/example/paddock/actions/runs/1/jobs/0",
        "stressdemo tests::flips: 1 passed, 2 failed, 0 not run of 3",
        "  FAIL in iteration 2/3: panicked at src/lib.rs:5:106: odd hash 1120775708194554735",
        "  TIMEOUT in iteration 3/3: first error not in the log",
        "stressdemo tests::ok_one: 3 passed, 0 failed, 0 not run of 3",
        "iterations: 3/3 ran, 1 passed, 2 failed",
        "results: artifact run-test-results of run 7",
        "verdict: red",
    ] {
        assert!(text.contains(want), "{want:?} missing from:\n{text}");
    }
    assert_eq!(r.data()["tests"][0]["failed"], 2);

    let mut f = served(GREEN, "success", false);
    let r = read(&mut client(&mut f), 7, 2).unwrap();
    assert_eq!(r.verdict, Verdict::Green);
    assert!(r.text().contains("artifact run-test-results is missing"), "{}", r.text());
}

/// A rehearsal is green only with its proof in the log. The log also holds the step's own text, and a test may print the words (ER-33).
#[test]
fn a_rehearsal_without_the_notice_of_its_proof_is_not_measured() {
    let text = "2026-12-24T13:39:39.62Z echo \"::notice::release path taken on $RUNNER_OS: ./dev is $tool\"\n";
    let notice = "2026-12-24T13:39:39.63Z ::notice::release path taken on macOS: ./dev is /t/bin-release/ab/paddock-dev\n";
    let printed_by_a_test = format!("    {}", &notice[25..]);
    let rehearsed = |log: &str| {
        let mut f = served(log, "success", false);
        read_rehearsal(&mut client(&mut f), 7, 2).unwrap()
    };
    let proven = rehearsed(&format!("{text}{notice}{GREEN}"));
    assert_eq!(proven.verdict, Verdict::Green);
    assert!(
        proven.text().contains("release path taken on macOS: ./dev is /t/bin-release"),
        "{}",
        proven.text()
    );
    for log in [GREEN.to_string(), format!("{text}{GREEN}"), format!("{GREEN}{printed_by_a_test}")] {
        let r = rehearsed(&log);
        assert!(
            matches!(&r.verdict, Verdict::NotMeasured(w) if w.contains("release path")),
            "{:?}\n{log}",
            r.verdict
        );
    }
    // A failed test stays red, and an ordinary run needs no proof.
    let mut f = served(RED, "failure", false);
    assert_eq!(read_rehearsal(&mut client(&mut f), 7, 3).unwrap().verdict, Verdict::Red);
    let mut f = served(GREEN, "success", false);
    assert_eq!(read(&mut client(&mut f), 7, 2).unwrap().verdict, Verdict::Green);
}

/// A test that prints a lot fills the job log, which the server cuts off before nextest's summary (runs 11869 and 11870). The results
/// file still has every case of every iteration.
#[test]
fn a_cut_log_is_green_when_the_job_passed_and_the_results_file_has_every_iteration() {
    let cut: String = GREEN.lines().filter(|l| !l.contains("Summary")).map(|l| format!("{l}\n")).collect();
    let case = r#"<testcase classname="stressdemo" name="tests::flips" time="0.008"/>"#;
    let verdict = |conclusion: &str, cases: usize, artifact: bool| {
        let mut f = served(&cut, conclusion, artifact);
        let xml = format!(
            r#"<testsuites><testsuite name="stressdemo">{}</testsuite></testsuites>"#,
            case.repeat(cases)
        );
        f.zip(
            "https://gitea.invalid/api/v1/repos/example/paddock/actions/artifacts/5/zip",
            zip_of("junit.xml", xml.as_bytes(), true),
        );
        read(&mut client(&mut f), 7, 2).unwrap().verdict
    };
    assert_eq!(verdict("success", 2, true), Verdict::Green);
    // Never on less (ER-33): a failed job, an iteration without a result, or no results file at all.
    assert!(matches!(verdict("failure", 2, true), Verdict::NotMeasured(_)));
    assert!(matches!(verdict("success", 1, true), Verdict::NotMeasured(_)));
    assert!(matches!(verdict("success", 2, false), Verdict::NotMeasured(_)));
}

/// Roadmap 1784: nextest counts a test that could not look as passed. The answer names it, takes it off the passed ones and is not green,
/// whatever the job ended with; a failed test stays red.
#[test]
fn a_test_that_could_not_look_is_named_and_the_run_is_not_green() {
    let record =
        |test: &str| format!("{{\"test\":\"{test}\",\"package\":\"stressdemo\",\"reason\":\"no browser\",\"next\":\"\",\"group\":\"\"}}\n");
    let of = |log: &str, conclusion: &str, asked: u32, file: Option<&str>| {
        let mut f = served(log, conclusion, true);
        let cases: String = ["tests::flips", "tests::ok_one"]
            .map(|t| format!(r#"<testcase classname="stressdemo" name="{t}" time="0.008"/>"#).repeat(asked as usize))
            .concat();
        let xml = format!(r#"<testsuites><testsuite name="stressdemo">{cases}</testsuite></testsuites>"#);
        let mut entries = vec![("junit.xml", xml.as_bytes())];
        entries.extend(file.map(|t| (NOT_MEASURED, t.as_bytes())));
        f.zip(
            "https://gitea.invalid/api/v1/repos/example/paddock/actions/artifacts/5/zip",
            zip_of_all(&entries, true),
        );
        read(&mut client(&mut f), 7, asked).unwrap()
    };
    // A run before 1784 left no file: its green says what it is worth, in the text and in the data.
    let r = of(GREEN, "success", 2, None);
    let want = "this run did not ask which tests could not look; a test that could not look counts as passed here. Next: merge main into the \
                branch and run it again";
    assert_eq!(r.verdict, Verdict::Green);
    assert!(r.text().contains(&format!("{want}\n")), "{}", r.text());
    assert_eq!(r.data()["not_measured"]["unknown"], want);
    assert!(!of(GREEN, "success", 2, Some("")).text().contains("counts as passed here"));
    assert_eq!(of(GREEN, "success", 2, Some("")).verdict, Verdict::Green, "nothing recorded");
    for conclusion in ["success", "failure"] {
        // Said in both iterations, named once.
        let r = of(GREEN, conclusion, 2, Some(&record("tests::flips").repeat(2)));
        let want = "1 passed, not measured: 1 tests (stressdemo tests::flips)";
        assert_eq!(r.verdict, Verdict::NotMeasured(want.into()), "{conclusion}");
        assert!(r.text().contains(want), "{}", r.text());
        assert!(
            r.text()
                .contains("stressdemo tests::flips: 2 passed, 0 failed, 0 not run of 2\n  could not look: no browser\n"),
            "{}",
            r.text()
        );
        assert_eq!(r.text().matches("could not look: ").count(), 1);
        assert_eq!(
            r.data()["not_measured"],
            json!({"tests": ["stressdemo tests::flips"], "reasons": ["no browser"], "unreadable_lines": 0})
        );
    }
    assert!(matches!(
        of(GREEN, "success", 2, Some("half a li")).verdict,
        Verdict::NotMeasured(_)
    ));
    let r = of(RED, "failure", 3, Some(&record("tests::ok_one")));
    assert_eq!(r.verdict, Verdict::Red, "a failed test stays red");
    assert!(
        r.text()
            .contains("stressdemo tests::ok_one: 3 passed, 0 failed, 0 not run of 3\n  could not look: no browser\n"),
        "{}",
        r.text()
    );
    // A cancelled job and a log that was cut keep their own reason beside it; a record of no known test is named too.
    let cut: String = GREEN.lines().filter(|l| !l.contains("Summary")).map(|l| format!("{l}\n")).collect();
    for (log, conclusion, own) in [
        (GREEN, "cancelled", "was cancelled; 1 passed, not measured: 1 tests"),
        (cut.as_str(), "failure", "no stress run summary"),
    ] {
        let r = of(log, conclusion, 2, Some(&record("tests::flips")));
        let Verdict::NotMeasured(why) = &r.verdict else {
            panic!("{:?}", r.verdict)
        };
        assert!(
            why.contains(own) && why.ends_with("1 passed, not measured: 1 tests (stressdemo tests::flips)"),
            "{why}"
        );
    }
    let r = of(GREEN, "failure", 2, Some(&record("unnamed test")));
    assert!(
        r.text().contains("stressdemo unnamed test\n  could not look: no browser\n"),
        "{}",
        r.text()
    );
}

/// What `--new` reads beside the verdict: the list of what the system built, and whether blind tests are all that is wrong. A job is red
/// for a blind test in the collecting step alone; with another red step something else is wrong too.
#[test]
fn a_run_gives_the_list_it_built_and_says_when_only_blind_tests_keep_it_from_green() {
    const LIST: &str = r#"{"test-count": 1, "rust-suites": {"stressdemo": {"status": "listed", "testcases":
        {"tests::flips": {"ignored": false, "filter-match": {"status": "matches"}}}}}}"#;
    let record = "{\"test\":\"tests::flips\",\"package\":\"stressdemo\",\"reason\":\"no browser\",\"next\":\"\",\"group\":\"\"}\n";
    let of = |conclusion: &str, red_steps: &[&str], blind: &str, listed: Option<&str>| {
        let mut f = served(GREEN, conclusion, true);
        let steps: Vec<_> = red_steps
            .iter()
            .map(|s| json!({"name": s, "number": 9, "conclusion": "failure"}))
            .collect();
        f.json(
            "https://gitea.invalid/api/v1/repos/example/paddock/actions/runs/7/jobs?limit=50&page=1",
            json!({"total_count": 1, "jobs": [{"id": 70, "name": "run-test (windows-latest)", "conclusion": conclusion, "runner_id": 3,
                "html_url": "https://gitea.invalid/example/paddock/actions/runs/1/jobs/0", "steps": steps}]}),
        );
        let cases: String = ["tests::flips", "tests::ok_one"]
            .map(|t| format!(r#"<testcase classname="stressdemo" name="{t}" time="0.008"/>"#).repeat(2))
            .concat();
        let xml = format!(r#"<testsuites><testsuite name="stressdemo">{cases}</testsuite></testsuites>"#);
        let mut entries = vec![("junit.xml", xml.as_bytes()), (NOT_MEASURED, blind.as_bytes())];
        entries.extend(listed.map(|t| (LISTED, t.as_bytes())));
        f.zip(
            "https://gitea.invalid/api/v1/repos/example/paddock/actions/artifacts/5/zip",
            zip_of_all(&entries, true),
        );
        read(&mut client(&mut f), 7, 2).unwrap()
    };
    let r = of("success", &[], "", Some(LIST));
    assert_eq!(r.built, Ok(Listing::parse(LIST).unwrap()));
    assert!(r.built.is_ok() && !r.only_blind, "a green run is not blind");
    assert!(
        of("success", &[], "", None)
            .built
            .unwrap_err()
            .to_string()
            .contains("merge main into the branch")
    );
    assert!(matches!(of("success", &[], "", Some(&LIST[..40])).built, Err(Unlisted::Broken(_))));
    for (conclusion, red_steps, blind, only) in [
        ("failure", &[COLLECT_STEP][..], record, true),
        ("success", &[], record, true),
        ("failure", &[TESTS_STEP, COLLECT_STEP], record, false),
        ("failure", &[], record, false),
        ("cancelled", &[COLLECT_STEP], record, false),
        // A line that can't be read may be of any test.
        ("failure", &[COLLECT_STEP], "half a li", false),
    ] {
        let r = of(conclusion, red_steps, blind, Some(LIST));
        assert!(matches!(r.verdict, Verdict::NotMeasured(_)), "{conclusion} {red_steps:?}");
        assert_eq!(r.only_blind, only, "{conclusion} {red_steps:?} {blind}");
    }
}

/// A conclusion that says neither passed nor failed is no pass, however good the log looks (ER-33).
#[test]
fn a_job_whose_conclusion_is_neither_passed_nor_failed_is_not_measured() {
    for conclusion in ["neutral", "skipped", ""] {
        let mut f = served(GREEN, conclusion, false);
        let verdict = read(&mut client(&mut f), 7, 2).unwrap().verdict;
        assert!(matches!(verdict, Verdict::NotMeasured(_)), "{conclusion:?}: {verdict:?}");
    }
    let mut f = served(GREEN, "success", false);
    assert_eq!(
        read(&mut client(&mut f), 7, 2).unwrap().verdict,
        Verdict::Green,
        "the control: that log is green"
    );
}

#[test]
fn a_run_with_no_job_a_cancelled_job_or_an_unfinished_run_is_not_measured() {
    let api = "https://gitea.invalid/api/v1/repos/example/paddock/actions";
    let mut f = served(GREEN, "cancelled", true);
    let r = read(&mut client(&mut f), 7, 2).unwrap();
    assert!(
        matches!(&r.verdict, Verdict::NotMeasured(w) if w.contains("cancelled")),
        "{:?}",
        r.verdict
    );
    f.json(&format!("{api}/runs/7/jobs?limit=50&page=1"), json!({"total_count": 0, "jobs": []}));
    let r = read(&mut client(&mut f), 7, 2).unwrap();
    assert!(
        matches!(&r.verdict, Verdict::NotMeasured(w) if w.contains("no job that ran")),
        "{:?}",
        r.verdict
    );
    f.json(
        &format!("{api}/runs/7"),
        json!({"id": 7, "status": "in_progress", "conclusion": ""}),
    );
    let r = read(&mut client(&mut f), 7, 2).unwrap();
    assert!(
        matches!(&r.verdict, Verdict::NotMeasured(w) if w.contains("has not finished")),
        "{:?}",
        r.verdict
    );
}

/// Run 7 while its page isn't made: the page job stands first in the list, and the run goes on. `test_job` is how the test job stands there:
/// its name, its status and its conclusion; `None`: the server lists no such job.
pub(super) fn page_waits(mut f: Fake, test_job: Option<(&str, &str, &str)>) -> Fake {
    let api = "https://gitea.invalid/api/v1/repos/example/paddock/actions";
    let page = json!({"id": 71, "name": "run page", "status": "queued", "conclusion": null, "runner_id": 0});
    let mut jobs = vec![page];
    jobs.extend(test_job.map(|(name, status, conclusion)| {
        json!({"id": 70, "name": name, "status": status, "conclusion": conclusion, "runner_id": 3,
            "html_url": "https://gitea.invalid/example/paddock/actions/runs/1/jobs/0",
            "steps": [{"name": TESTS_STEP, "number": 9, "conclusion": conclusion,
                "started_at": "2026-12-18T08:00:00Z", "completed_at": "2026-12-18T08:01:00Z"}]})
    }));
    f.json(
        &format!("{api}/runs/7/jobs?limit=50&page=1"),
        json!({"total_count": jobs.len(), "jobs": jobs}),
    );
    f.json(
        &format!("{api}/runs/7"),
        json!({"id": 7, "status": "in_progress", "conclusion": null, "path": format!("{WORKFLOW}@refs/heads/fix/x"), "head_branch": "fix/x",
            "head_sha": "c1"}),
    );
    f
}

/// The results file of [`GREEN`], or of a run in which the second iteration failed.
fn with_results(mut f: Fake, second_fails: bool) -> Fake {
    let case = |inner: &str| format!(r#"<testcase classname="stressdemo" name="tests::flips" time="0.008">{inner}</testcase>"#);
    let second = if second_fails {
        r#"<failure type="test failure">x</failure>"#
    } else {
        ""
    };
    let xml = format!(
        r#"<testsuites><testsuite name="stressdemo">{}{}</testsuite></testsuites>"#,
        case(""),
        case(second)
    );
    f.zip(
        "https://gitea.invalid/api/v1/repos/example/paddock/actions/artifacts/5/zip",
        zip_of("junit.xml", xml.as_bytes(), true),
    );
    f
}

pub(super) const ON_LINUX: &str = "run-test (ubuntu-latest)";

/// Roadmap 2002: the verdict is the test job's. The page job, which comes after it, is never taken for it and is never waited for.
#[test]
fn the_tests_are_judged_while_the_page_of_the_run_is_still_made() {
    let of = |log: &str, fails: bool, job: Option<(&str, &str, &str)>| {
        let conclusion = job.map_or("success", |(_, _, c)| c);
        let mut f = page_waits(with_results(served(log, conclusion, true), fails), job);
        read(&mut client(&mut f), 7, 2)
    };
    let green = of(GREEN, false, Some((ON_LINUX, "completed", "success"))).unwrap();
    assert_eq!((green.verdict.clone(), green.job.as_deref()), (Verdict::Green, Some(ON_LINUX)));
    let page = "https://gitea.invalid/example/paddock/actions/runs/1";
    assert!(
        green.text().contains(&format!("page: still being made; it will stand at {page}\n")),
        "{}",
        green.text()
    );
    assert_eq!(
        (&green.data()["page_to_come"], &green.data()["page_at"]),
        (&json!(true), &json!(page))
    );
    let red_log = GREEN.replace("PASS [   0.008s] [2/2]", "FAIL [   0.008s] [2/2]");
    let red = of(&red_log, true, Some((ON_LINUX, "completed", "failure"))).unwrap();
    assert_eq!(red.verdict, Verdict::Red, "{}", red.text());
    for (job, why) in [
        (Some((ON_LINUX, "completed", "cancelled")), "was cancelled"),
        (Some((ON_LINUX, "queued", "")), "has not finished"),
        (Some((ON_LINUX, "in_progress", "")), "has not finished"),
        (Some((ON_LINUX, "completed", "neutral")), "has not finished"),
        (None, "has not finished"),
    ] {
        let r = of(GREEN, false, job).unwrap();
        assert!(
            matches!(&r.verdict, Verdict::NotMeasured(w) if w.contains(why)),
            "{job:?}: {:?}",
            r.verdict
        );
        assert_eq!(r.verdict.exit(), Exit::NotMeasured);
    }
    // A run that is over needs no such line.
    let whole = read(&mut client(&mut with_results(served(GREEN, "success", true), false)), 7, 2).unwrap();
    assert_eq!(
        (whole.verdict.clone(), &whole.data()["page_to_come"]),
        (Verdict::Green, &json!(false))
    );
    assert!(!whole.text().contains("page: "), "{}", whole.text());
}

/// The job has only just ended: until the server has its log and its results, nothing is said about the tests, also when the log is there alone.
#[test]
fn a_test_job_whose_results_are_not_there_yet_is_no_answer() {
    let ended = Some((ON_LINUX, "completed", "success"));
    let whole = || page_waits(with_results(served(GREEN, "success", true), false), ended);
    let mut no_log = whole();
    no_log.forget_log(70);
    let mut no_results = page_waits(served(GREEN, "success", false), ended);
    for (f, why) in [(&mut no_log, "its log is not there"), (&mut no_results, ARTIFACT)] {
        let e = read(&mut client(f), 7, 2).unwrap_err();
        assert!(e.contains("can't be read yet") && e.contains(why), "{e}");
    }
    assert_eq!(
        read(&mut client(&mut whole()), 7, 2).unwrap().verdict,
        Verdict::Green,
        "the control"
    );
}

/// A clock whose time goes on only while somebody waits on it.
pub(super) struct Looks(pub(super) Duration);
impl crate::wait::Clock for Looks {
    fn elapsed(&self) -> Duration {
        self.0
    }
    fn sleep(&mut self, d: Duration) {
        self.0 += d;
    }
}

/// Waits for run 7 on `f`, at most an hour: the answer, how long it took and what was said.
fn waited(f: &mut Fake, rehearsal: bool) -> (Result<RunReport, paddock_cli::CliError>, Duration, String) {
    let mut clock = Looks(Duration::ZERO);
    let mut said = Vec::new();
    let mut req = parse(&ok_args()).unwrap();
    (req.stress, req.rehearsal) = (2, rehearsal);
    let at = crate::ci_runs::dispatch::Target {
        server: "https://gitea.invalid",
        repo: "example/paddock",
        token: "t",
    };
    let hour = Duration::from_secs(3600);
    let got = super::watch::tests_of(f, &mut clock, hour, &at, 7, &req, &mut said);
    (got, clock.0, String::from_utf8(said).unwrap())
}

/// Roadmap 2002: the answer comes with the end of the tests and not with the page, in one of ten runs almost two minutes later.
#[test]
fn run_test_answers_when_its_tests_are_over_and_not_when_the_page_is_made() {
    let going = |job| page_waits(with_results(served(GREEN, "success", true), false), Some(job));
    let (got, took, said) = waited(&mut going((ON_LINUX, "completed", "success")), false);
    assert_eq!(got.unwrap().verdict, Verdict::Green);
    assert_eq!(took, Duration::ZERO, "{said}");
    assert!(said.contains("the tests of run 7 are over"), "{said}");
    // The tests go on, or nothing can be read of them yet: the wait goes on, and says the second once.
    let hour = Duration::from_secs(3600);
    let (got, took, _) = waited(&mut going((ON_LINUX, "in_progress", "")), false);
    assert!(got.is_err() && took >= hour, "{took:?}");
    let mut unread = going((ON_LINUX, "completed", "success"));
    unread.forget_log(70);
    let (got, took, said) = waited(&mut unread, false);
    let error = got.unwrap_err().to_string();
    assert!(took >= hour && error.contains("its log is not there"), "{took:?}: {error}");
    assert_eq!(said.matches("can't be read yet").count(), 1, "{said}");
    // A rehearsal is for the whole run.
    let (got, took, _) = waited(&mut going((ON_LINUX, "completed", "success")), true);
    assert!(got.is_err() && took >= hour, "{took:?}");
    // The run has ended: read as ever, whatever became of the tests.
    let (got, took, _) = waited(&mut served(GREEN, "cancelled", false), false);
    assert!(matches!(got.unwrap().verdict, Verdict::NotMeasured(_)));
    assert_eq!(took, Duration::ZERO);
}

/// Roadmap 2002, second part: a test that has failed both tries is named while its job still runs, once, and the wait goes on.
#[test]
fn a_test_that_failed_both_tries_is_named_while_its_job_still_runs() {
    let tries = |n: usize| -> String {
        (1..=n)
            .map(|t| format!("2026-12-18T08:00:00.0000000Z   TRY {t} FAIL [   0.010s] (1/2) stressdemo tests::flips\n"))
            .collect()
    };
    let hour = Duration::from_secs(3600);
    for (n, times) in [(1, 0), (2, 1)] {
        let log = format!("2026-12-18T08:00:00.0000000Z     Starting 2 tests across 1 binary\n{}", tries(n));
        let mut f = page_waits(served(&log, "success", false), Some((ON_LINUX, "in_progress", "")));
        let (got, took, said) = waited(&mut f, false);
        assert!(got.is_err() && took >= hour, "the ended job decides: {took:?}");
        assert_eq!(
            said.matches("have failed for good: stressdemo tests::flips").count(),
            times,
            "{said}"
        );
    }
}

/// Each reason is said once, and the last one stands: a failed question to the server hides no later answer.
#[test]
fn another_reason_why_the_tests_cannot_be_read_is_said_too() {
    use crate::wait::{OnServer, RunLook};
    let mut f = page_waits(served(GREEN, "success", false), Some((ON_LINUX, "completed", "success")));
    let run = json!({"id": 7, "status": "in_progress"});
    let ask = |c: &mut Client<'_>, info: &RunInfo| reading(c, info, 2);
    let mut over = super::watch::JobOver::new("the tests", &ask);
    let mut look = |f: &mut Fake| {
        let on = OnServer {
            http: f,
            server: "https://gitea.invalid",
            repo: "example/paddock",
            token: "t",
        };
        over.look(on, &run).notes
    };
    assert!(look(&mut f)[0].contains(ARTIFACT));
    assert!(look(&mut f).is_empty(), "the same reason");
    f.forget_log(70);
    assert!(look(&mut f)[0].contains("its log is not there"));
}

/// A passing test prints an `::error::` line of its own control (the run prints passing output too): the job's first error is the
/// failure the stress log holds, and where nothing failed the passing test's line is no error at all (the shape of run 9969).
#[test]
fn a_passing_tests_own_error_line_is_never_the_jobs_first_error() {
    const CONTROL: &str = "\
2026-12-18T08:00:00.0000000Z         PASS [   0.010s] [3/3] (2/2) stressdemo tests::prints_a_control
2026-12-18T08:00:00.0000000Z   stderr ───
2026-12-18T08:00:00.0000000Z     ::error::a negative control: this line is expected
2026-12-18T08:00:00.0000000Z
";
    let exit = "2026-12-18T08:00:01.0000000Z ##[error]Process completed with exit code 100.\n";
    let error_of = |log: &str| {
        let mut f = served(log, "failure", true);
        read(&mut client(&mut f), 7, 3).unwrap().job_error.unwrap()
    };
    let red = error_of(&format!("{RED}{CONTROL}{exit}"));
    assert_eq!(
        red,
        "stressdemo tests::flips FAIL in iteration 2/3: panicked at src/lib.rs:5:106: odd hash 1120775708194554735"
    );
    let said = "2026-12-18T08:00:01.0000000Z error: the run was ended\n";
    let cut = error_of(&format!("{CONTROL}{said}{exit}"));
    assert_eq!(cut, "error: the run was ended (step \"Tests\" exited with code 100)");
    // Positive control (ER-33): an annotation the step itself printed is the error, after a passing test's output too.
    let own = "2026-12-18T08:00:01.0000000Z ::error::the folder is gone\n";
    assert_eq!(error_of(&format!("{CONTROL}{own}{exit}")), "the folder is gone");
}

#[test]
fn a_counter_padded_to_the_width_of_the_total_loses_no_test() {
    // Run 11189 (job 81191): 16 tests ran and passed, the report listed the 7 numbered 10 to 16.
    let mut log = String::new();
    for i in 1..=16 {
        log.push_str(&format!("        PASS [   0.006s] [1/1] ({i:>2}/16) paddock-dev m::t{i}\n"));
    }
    log.push_str("        PASS [   0.006s] [ 2/10] ( 1/ 1) paddock-dev m::padded_iteration\n");
    assert_eq!(read_stress(&log).tests.len(), 17);
}

#[test]
fn stress_is_optional_with_new_and_required_without_it() {
    use clap::Parser;
    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        a: RunTestArgs,
    }
    let tail = ["--ref", "b", "--max", "1h"];
    let with = |extra: &[&str]| Cli::try_parse_from(["x"].iter().chain(extra).chain(tail.iter()));
    // `--new` alone: no count given
    let new = with(&["--new"]).unwrap();
    assert_eq!((new.a.new, new.a.stress), (true, None));
    // what the command repeats each test is `new_stress` (the one function `run_test::new` reads): once, an override, the range
    assert_eq!(super::new_stress(&new.a), Ok(1));
    let n = |extra: &[&str]| super::new_stress(&with(extra).unwrap().a);
    assert_eq!(n(&["--new", "--stress", "5"]), Ok(5));
    assert_eq!(n(&["--new", "--repeat", "7"]), Ok(7));
    assert_eq!(n(&["--new", "--stress", "1"]), Ok(1));
    assert_eq!(n(&["--new", "--stress", "1000"]), Ok(1000));
    assert!(n(&["--new", "--stress", "0"]).unwrap_err().contains("out of range: use 1 to 1000"));
    assert!(
        n(&["--new", "--stress", "1001"])
            .unwrap_err()
            .contains("out of range: use 1 to 1000")
    );
    // the ordinary run `--new` starts per workspace and system carries that count
    let sub = |extra: &[&str]| {
        let a = with(extra).unwrap().a;
        let run = super::work::Run {
            tests: Vec::new(),
            filter: "test(=t)".into(),
            stress: super::new_stress(&a).unwrap(),
        };
        super::new::sub_args(&a, Os::Linux, &run, std::time::Duration::from_secs(60)).stress
    };
    assert_eq!(sub(&["--new"]), Some(1));
    assert_eq!(sub(&["--new", "--stress", "5"]), Some(5));
    // without `--new` the count stays required
    assert!(with(&["--os", "linux", "--workspace", "crates", "--filter", "test(=a)"]).is_err());
    // `--new` still refuses the options of one named test
    assert!(with(&["--new", "--os", "linux"]).is_err());
    // `--mac` belongs to `--new`; a hand-named run has `--os macos`
    assert!(with(&["--new", "--mac"]).unwrap().a.mac && !new.a.mac);
    assert!(
        with(&[
            "--mac",
            "--os",
            "linux",
            "--workspace",
            "crates",
            "--filter",
            "test(=a)",
            "--stress",
            "1"
        ])
        .is_err()
    );
}

/// What a finished run did on a system, from its jobs and its results. "It ran nothing there" needs a proof; without one it is not known.
#[test]
fn what_a_run_did_on_a_system_is_read_or_not_known_and_never_guessed() {
    let xml = r#"<testsuites><testsuite name="a"><testcase classname="a" name="t::ok" time="0.1"/><testcase classname="a" name="t::red" time="0.1"><failure type="test failure">x</failure></testcase></testsuite></testsuites>"#;
    let of = |job: &str, step: (&str, &str), conclusion: &str, entries: Option<&[(&str, &str)]>| {
        let mut f = served("", conclusion, entries.is_some());
        f.json(
            "https://gitea.invalid/api/v1/repos/example/paddock/actions/runs/7/jobs?limit=50&page=1",
            json!({"total_count": 1, "jobs": [{"id": 70, "name": job, "conclusion": conclusion, "runner_id": 3, "html_url": "",
                "steps": [{"name": step.0, "number": 9, "conclusion": step.1,
                    "started_at": "2026-12-18T08:00:00Z", "completed_at": "2026-12-18T08:01:00Z"}]}]}),
        );
        let entries: Vec<(&str, &[u8])> = entries.unwrap_or_default().iter().map(|(n, t)| (*n, t.as_bytes())).collect();
        f.zip(
            "https://gitea.invalid/api/v1/repos/example/paddock/actions/artifacts/5/zip",
            zip_of_all(&entries, true),
        );
        let mut c = client(&mut f);
        let run = c.run(7).unwrap().unwrap();
        super::work::before(&mut c, &run, Os::Macos)
    };
    let mac = "run-test (macos-latest)";
    let failed = (TESTS_STEP, "failure");
    let got = of(mac, failed, "failure", Some(&[("junit.xml", xml)])).unwrap().unwrap();
    let id = |t: &str| ("a".to_string(), t.to_string());
    assert_eq!((got.run, got.did.ran), (7, [id("t::ok"), id("t::red")].into()));
    assert_eq!(got.red, [id("t::red")].into());
    assert_eq!(got.passed.get(&id("t::ok")), Some(&1));
    // It ran nothing there: another system, ended before the tests, or the tests didn't compile, so the list has no content.
    for (job, step, conclusion, entries) in [
        ("run-test (windows-latest)", (TESTS_STEP, "success"), "success", None),
        (mac, (TESTS_STEP, "skipped"), "failure", None),
        // A run from before January 2027.
        (mac, ("Tests (stress)", "skipped"), "failure", None),
        (mac, failed, "failure", Some(&[(LISTED, "")][..])),
    ] {
        assert_eq!(of(job, step, conclusion, entries), Ok(None), "{job} {step:?}");
    }
    // Nobody knows: no results at all, a run that was stopped, a list without the results, a test of the list without a result.
    let lost = r#"{"test-count": 1, "rust-suites": {"a": {"status": "listed", "testcases": {
        "t::lost": {"ignored": false, "filter-match": {"status": "matches"}}}}}}"#;
    for (step, conclusion, entries) in [
        (failed, "failure", None),
        ((TESTS_STEP, "cancelled"), "cancelled", Some(&[(LISTED, "")][..])),
        (failed, "failure", Some(&[(LISTED, r#"{"test-count": 0, "rust-suites": {}}"#)])),
        (failed, "failure", Some(&[("junit.xml", xml), (LISTED, lost)])),
    ] {
        let why = of(mac, step, conclusion, entries).unwrap_err();
        assert!(why.starts_with("which tests run 7 ran on macos is not known: "), "{why}");
    }
}

/// The branch's runs of this workflow, newest first, as far as their tests are over: a page that is still made keeps nobody waiting. A list that
/// has no end, and tests that still go on the Mac, are not known.
#[test]
fn the_runs_of_a_branch_are_read_to_the_end_and_one_still_on_the_mac_stops_the_question() {
    let run = |id: u64, workflow: &str, branch: &str, status: &str| json!({"id": id, "path": format!("{workflow}@refs/heads/{branch}"), "head_branch": branch, "status": status, "head_sha": "c"});
    let of = |pages: Vec<Vec<serde_json::Value>>, jobs: &[(&str, &str)]| {
        let api = "https://gitea.invalid/api/v1/repos/example/paddock/actions";
        let mut f = Fake::default();
        let branch = crate::ci_runs::client::encode_path("feat/x");
        for (i, runs) in pages.into_iter().enumerate() {
            f.json(
                &format!("{api}/runs?event=workflow_dispatch&branch={branch}&limit=50&page={}", i + 1),
                json!({"total_count": 60, "workflow_runs": runs}),
            );
        }
        f.json(
            &format!("{api}/runs/3/jobs?limit=50&page=1"),
            json!({"total_count": jobs.len(), "jobs": (30..).zip(jobs).map(|(id, (n, c))| json!({"id": id, "name": n, "conclusion": c})).collect::<Vec<_>>()}),
        );
        let runs = super::work::runs_of(&mut client(&mut f), "feat/x");
        runs.map(|r| r.iter().map(|r| r.id).collect::<Vec<_>>())
    };
    let full = || -> Vec<serde_json::Value> { (100..150).map(|i| run(i, "ci.yml", "feat/x", "completed")).collect() };
    let mut first = full();
    first[7] = run(9, WORKFLOW, "feat/x", "completed");
    let second = vec![
        run(12, WORKFLOW, "feat/x", "completed"),
        run(13, WORKFLOW, "feat/other", "completed"),
        run(3, WORKFLOW, "feat/x", "in_progress"),
    ];
    let third = |jobs: &[(&str, &str)]| of(vec![first.clone(), second.clone()], jobs);
    let (mac, page) = ("run-test (macos-latest)", ("run page", ""));
    assert_eq!(
        third(&[page, (ON_LINUX, "")]),
        Ok(vec![12, 9]),
        "its tests go on, and not on the Mac"
    );
    assert_eq!(third(&[page, (ON_LINUX, "success")]), Ok(vec![12, 9, 3]));
    assert_eq!(third(&[page, (mac, "failure")]), Ok(vec![12, 9, 3]), "only its page is still made");
    for unknown in [&[page, (mac, "")][..], &[page], &[]] {
        assert!(third(unknown).unwrap_err().contains("run 3 is still going"), "{unknown:?}");
    }
    let endless = (0..21).map(|_| full()).collect();
    assert!(of(endless, &[]).unwrap_err().contains("more than 1000 runs"));
}

/// The branch's runs, its commits and the user's rule together: what is done, what starts, and nothing known without the commit that ran.
#[test]
fn what_the_earlier_runs_did_comes_from_the_server_and_the_branchs_own_commits() {
    let d = super::new::tests::repo();
    let git = crate::git::Git::new(d.path());
    let commit = |r: &str| git.text(&["rev-parse", r]).unwrap().trim().to_string();
    let (head, old) = (commit("fix/x"), commit("fix/x~1"));
    // `tests::extra` came with the head; `tests::same_name` stands in both commits; the third deletes things.
    let named = |path: &str, file: &str| {
        let mut t = super::new::tests::new_test("a", path, &["linux", "windows", "macos"]);
        t.file = file.into();
        t.off_mac = file.contains("disk").then_some("deletes");
        t
    };
    let tests = [
        named("tests::extra", "ws/a/src/lib.rs"),
        named("tests::same_name", "ws/a/src/lib.rs"),
        named("tests::del", "ws/a/src/disk.rs"),
    ];
    let with = |label: &str, sha: &str, mac: bool, stress: u32| {
        let mut a = args(Os::Linux, "", "", 1, "fix/x", "1h");
        a.mac = mac;
        let api = "https://gitea.invalid/api/v1/repos/example/paddock/actions";
        let mut f = served("", "success", true);
        let run = json!({"id": 7, "status": "completed", "conclusion": "success", "path": format!("{WORKFLOW}@refs/heads/fix/x"),
            "head_branch": "fix/x", "head_sha": sha});
        let branch = crate::ci_runs::client::encode_path("fix/x");
        f.json(
            &format!("{api}/runs?event=workflow_dispatch&branch={branch}&limit=50&page=1"),
            json!({"total_count": 1, "workflow_runs": [run.clone()]}),
        );
        f.json(&format!("{api}/runs/7"), run);
        f.json(
            &format!("{api}/runs/7/jobs?limit=50&page=1"),
            json!({"total_count": 1, "jobs": [{"id": 70, "name": format!("run-test ({label})"), "conclusion": "success", "runner_id": 3,
                "html_url": "", "steps": [{"name": TESTS_STEP, "number": 9, "conclusion": "success",
                    "started_at": "2026-12-18T08:00:00Z", "completed_at": "2026-12-18T08:01:00Z"}]}]}),
        );
        let case =
            r#"<testcase classname="a" name="tests::extra" time="0.1"/><testcase classname="a" name="tests::same_name" time="0.1"/>"#;
        let xml = format!(r#"<testsuites><testsuite name="a">{case}</testsuite></testsuites>"#);
        let list = r#"{"test-count": 2, "rust-suites": {"a": {"status": "listed", "testcases": {
            "tests::extra": {"ignored": false, "filter-match": {"status": "matches"}},
            "tests::same_name": {"ignored": false, "filter-match": {"status": "matches"}}}}}}"#;
        let entries: [(&str, &[u8]); 3] = [
            ("junit.xml", xml.as_bytes()),
            (LISTED, list.as_bytes()),
            ("not-measured.jsonl", b""),
        ];
        f.zip(&format!("{api}/artifacts/5/zip"), zip_of_all(&entries, true));
        super::work::past(&mut client(&mut f), &a, &git, "fix/x", &head, &tests, stress)
    };
    let of = |label: &str, sha: &str, mac: bool| with(label, sha, mac, 1);
    let paths = |t: Vec<&super::new::NewTest>| t.iter().map(|t| t.path.clone()).collect::<Vec<_>>();
    let start = |p: &super::work::Plan| paths(p.start.iter().map(|(t, _)| t).collect());
    let done = |p: &super::work::Plan| paths(p.done.iter().map(|(t, _)| t).collect());
    // On this very commit: nothing is left for the Mac, and the one that deletes is no question there.
    let mac = of("macos-latest", &head, true).mac.unwrap();
    assert_eq!((start(&mac), done(&mac).len()), (vec![], 2));
    // On the commit before: only what the branch changed since.
    let mac = of("macos-latest", &old, true).mac.unwrap();
    assert_eq!(
        (start(&mac), done(&mac)),
        (vec!["tests::extra".into()], vec!["tests::same_name".into()])
    );
    // A commit that this checkout doesn't have.
    let gone = of("macos-latest", &"0".repeat(40), true).mac.unwrap_err();
    assert!(gone.contains("git fetch origin"), "{gone}");
    // Linux: with `--mac` its results on this commit count, those of another commit never, and without `--mac` nobody asks.
    let linux = of("ubuntu-latest", &head, true);
    assert_eq!(
        done(&linux.ci["linux"]).len(),
        3,
        "two ran, and its list says that the third isn't built"
    );
    let more = with("ubuntu-latest", &head, true, 2);
    assert!(
        !done(&more.ci["linux"]).contains(&"tests::extra".into()),
        "it passed once and twice is asked"
    );
    assert_eq!(done(&linux.ci["windows"]).len(), 0);
    assert_eq!(start(linux.mac.as_ref().unwrap()).len(), 2, "that was no run on the Mac");
    assert_eq!(done(&of("ubuntu-latest", &old, true).ci["linux"]).len(), 0);
    assert!(of("ubuntu-latest", &head, false).ci.is_empty());
}

/// Before the Linux run of the same command starts: the Mac is the user's own, and a proof has a guard taken out.
#[test]
fn a_measurement_branch_with_mac_starts_no_run_at_all() {
    let mut a = args(Os::Linux, "", "", 1, "measure/x", "1h");
    (a.os, a.workspace, a.filter, a.new, a.mac) = (None, None, None, true, true);
    a.root = Some("/nowhere".into());
    let said = |a: &RunTestArgs| super::new::command(a).unwrap_err().text();
    assert!(said(&a).contains("the user's own Mac"), "{}", said(&a));
    a.mac = false;
    assert!(!said(&a).contains("the user's own Mac"), "the control: {}", said(&a));
}

// ---- the results file wins over the log (`reconcile`) ----

fn file(rows: &[(&str, crate::ci_runs::results::Outcome)]) -> Vec<(String, crate::ci_runs::results::Outcome)> {
    rows.iter().map(|(n, o)| (n.to_string(), *o)).collect()
}

fn log_of(lines: &[&str]) -> StressLog {
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    read_stress(&text)
}

const PASS_A: &str = "        PASS [   0.1s] [ 1/2] ( 1/1) bin t::a";
const PASS_A2: &str = "        PASS [   0.1s] [ 2/2] ( 1/1) bin t::a";

#[test]
fn a_failure_only_the_results_file_has_is_counted_and_has_no_error_text() {
    use crate::ci_runs::results::Outcome::{Failed, Passed};
    let mut s = log_of(&[PASS_A, PASS_A2]);
    let found = reconcile(&mut s, &file(&[("bin t::a", Passed), ("bin t::a", Failed)]));
    let t = &s.tests[&bid("t::a")];
    let t = (t.passed, t.failed(), t.failures.len(), t.unlisted_failures);
    assert_eq!(t, (1, 1, 0, 1));
    assert_eq!(found.differences.len(), 1, "{:?}", found.differences);
    assert!(found.missing_from_file.is_empty());
}

#[test]
fn a_failure_only_the_log_has_stays_a_failure_and_the_difference_is_named() {
    use crate::ci_runs::results::Outcome::Passed;
    let mut s = log_of(&["        FAIL [   0.1s] [ 1/2] ( 1/1) bin t::a", PASS_A2]);
    let found = reconcile(&mut s, &file(&[("bin t::a", Passed), ("bin t::a", Passed)]));
    let t = &s.tests[&bid("t::a")];
    assert_eq!((t.passed, t.failures.len()), (2, 1), "the log's failure is never dropped");
    assert_eq!(found.differences.len(), 1, "{:?}", found.differences);
    assert_eq!(judge(&s, 2, true, None), Verdict::Red);
}

#[test]
fn a_test_the_log_shows_and_the_file_lacks_is_named_and_a_green_read_is_not_measured() {
    use crate::ci_runs::results::Outcome::Passed;
    let mut s = log_of(&[PASS_A, "        PASS [   0.1s] [ 1/2] ( 1/1) bin t::only_in_log"]);
    let found = reconcile(&mut s, &file(&[("bin t::a", Passed)]));
    assert_eq!(found.missing_from_file, vec![bid("t::only_in_log")]);
    assert_eq!(s.tests[&bid("t::only_in_log")].passed, 1, "the log's count stays");
    let why = counts_gap(&s, 1, &found.missing_from_file, "the results file").expect("a gap");
    assert!(why.contains("t::only_in_log"), "{why}");
}

/// The runner writes `***` for its secrets, also inside a test's name (run 12108 was not measured for it). The results file has the name.
#[test]
fn a_test_whose_name_the_log_masks_is_the_one_test_of_the_file_that_fits() {
    use crate::ci_runs::results::Outcome::{Failed, Passed};
    let masked = "        PASS [   0.1s] [ 1/1] ( 1/1) bin t::only_the_***_registry_and_***_passes";
    let real = "bin t::only_the_acme_registry_and_acme_passes";
    let read = |rows: &[(&str, crate::ci_runs::results::Outcome)]| {
        let mut s = log_of(&[PASS_A, masked]);
        let found = reconcile(&mut s, &file(rows));
        let gap = counts_gap(&s, 1, &found.missing_from_file, "the results file");
        (s, found, gap)
    };
    let (s, found, gap) = read(&[("bin t::a", Passed), (real, Passed)]);
    assert_eq!((gap, s.tests.len()), (None, 2), "{:?}", found.differences);
    assert!(found.differences[0].contains("the log masks"), "{:?}", found.differences);
    let (s, ..) = read(&[("bin t::a", Passed), (real, Failed)]);
    assert_eq!(judge(&s, 1, true, None), Verdict::Red, "the file's failure counts");
    // It cannot be told: two tests fit, or none does.
    let other = "bin t::only_the_acme_registry_and_other_passes";
    for rows in [
        vec![("bin t::a", Passed), (real, Passed), (other, Passed)],
        vec![("bin t::a", Passed), ("bin t::only_the__registry_and__passes", Passed)],
        vec![("bin t::a", Passed), ("two t::only_the_acme_registry_and_acme_passes", Passed)],
    ] {
        let (_, _, gap) = read(&rows);
        assert!(gap.is_some_and(|why| why.contains("***")), "{rows:?}");
    }
}

#[test]
fn fewer_results_than_asked_in_the_file_is_a_gap_never_green() {
    use crate::ci_runs::results::Outcome::Passed;
    let mut s = StressLog::default();
    let found = reconcile(&mut s, &file(&[("bin t::a", Passed), ("bin t::a", Passed)]));
    assert_eq!(s.tests[&bid("t::a")].passed, 2);
    assert_eq!(counts_gap(&s, 2, &found.missing_from_file, "the results file"), None);
    let why = counts_gap(&s, 3, &found.missing_from_file, "the results file").expect("a gap");
    assert!(why.contains("2 of 3 results") && why.contains("the results file"), "{why}");
}

#[test]
fn the_same_test_name_in_two_binaries_is_counted_apart() {
    use crate::ci_runs::results::Outcome::{Failed, Passed};
    let mut s = StressLog::default();
    reconcile(
        &mut s,
        &file(&[
            ("one t::a", Passed),
            ("one t::a", Passed),
            ("two t::a", Failed),
            ("two t::a", Passed),
        ]),
    );
    let one = &s.tests[&("one".to_string(), "t::a".to_string())];
    let two = &s.tests[&("two".to_string(), "t::a".to_string())];
    assert_eq!((one.passed, one.failed()), (2, 0));
    assert_eq!((two.passed, two.failed()), (1, 1));
}

fn bid(t: &str) -> TestId {
    ("bin".to_string(), t.to_string())
}

/// The final-looking status lines of a log and those among them no reader takes. Any capitalised label before the time in brackets looks
/// like a status line; only the words nextest prints for a test still running are not final ones, so a word nobody knows is red, never skipped.
fn unread_status_lines(text: &str) -> (usize, Vec<String>) {
    let looks = regex::Regex::new(r"^\s*(?:TRY \d+ )?([A-Z][A-Z0-9+\- ]*?)(?: \d+/\d+)?\s+\[\s*[0-9.>]+s\]").unwrap();
    let (mut seen, mut unread) = (0, Vec::new());
    for raw in text.lines() {
        let line = plain(raw);
        // The runner's timestamp, when the log has one.
        let line = line
            .split_once("Z ")
            .filter(|(t, _)| t.len() < 40 && t.contains('T'))
            .map_or(line.as_str(), |(_, r)| r);
        let Some(label) = looks.captures(line).map(|c| c[1].to_string()) else {
            continue;
        };
        if crate::nextest_log::NON_FINAL_WORDS.iter().any(|w| label.starts_with(w)) {
            continue;
        }
        seen += 1;
        if !STATUS.is_match(line) && !crate::nextest_log::is_status_line(line) {
            unread.push(line.trim().to_string());
        }
    }
    (seen, unread)
}

/// The control of the class test: a word no reader knows is found, the words of a test still running are not, and every final word of
/// nextest 0.9.154 is read by the plain reader (`LEAK`, `FAIL + LEAK`, `FL+LK`, `LKFAIL`, `XFAIL`, `TMPASS`, `TIMEOUT-PASS` too).
#[test]
fn an_unknown_status_word_is_found_by_the_class_test_and_every_known_word_is_read() {
    let log = "  NEWWORD [   0.100s] bin t::a\n  SLOW [> 60.000s] bin t::b\n  TRMNTG [  1.000s] bin t::c\n    PASS [   0.1s] bin t::d\n";
    let (seen, unread) = unread_status_lines(log);
    assert_eq!((seen, unread.len()), (2, 1), "{unread:?}");
    assert!(unread[0].starts_with("NEWWORD"), "{unread:?}");
    for w in [
        "PASS",
        "LEAK",
        "TMPASS",
        "TIMEOUT-PASS",
        "FAIL",
        "FAIL + LEAK",
        "FL+LK",
        "LKFAIL",
        "LEAK-FAIL",
        "XFAIL",
        "TMT",
        "TIMEOUT",
        "ABORT",
        "SIGSEGV",
    ] {
        let line = format!("        {w} [   0.063s] (463/3814) bin t::x");
        assert!(crate::nextest_log::is_status_line(&line), "{line}");
        let (_, unread) = unread_status_lines(&line);
        assert!(unread.is_empty(), "{line}");
    }
    let stress = "        LEAK [   0.063s] [ 1/20] ( 1/13) bin t::x";
    assert!(STATUS.is_match(stress));
}

/// The class behind runs 11234, 11249 and 11224 and the `(───)` lines of a retry: a status line lost to a pattern that was too narrow.
/// Every line of every recorded log in the repository that looks like a nextest status line (a status word, then the time in brackets) is
/// read by one of the two readers: the plain run's (`nextest_log`) or the stress run's (`STATUS`).
#[test]
fn every_status_line_of_every_recorded_log_is_read_by_a_reader() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for dir in ["tests/ci-runs", "tests/fixtures/runs"] {
        let mut stack = vec![root.join(dir)];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if paddock_testkit::path::is_dir(&p) {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "log" || x == "txt") {
                    files.push(p);
                }
            }
        }
    }
    assert!(files.len() > 10, "the recorded logs are found ({} files)", files.len());
    let mut seen = 0;
    let mut unread = Vec::new();
    for f in &files {
        let Ok(text) = std::fs::read_to_string(f) else { continue };
        let (n, lines) = unread_status_lines(&text);
        seen += n;
        unread.extend(
            lines
                .into_iter()
                .map(|l| format!("{}: {l}", f.file_name().unwrap().to_string_lossy())),
        );
    }
    assert!(seen > 100, "the control: the logs hold status lines ({seen})");
    assert!(
        unread.is_empty(),
        "{} status line(s) no reader takes, for example:\n{}",
        unread.len(),
        unread.iter().take(8).cloned().collect::<Vec<_>>().join("\n")
    );
}

/// The server of one single run on Linux: it lists the run with its token once the dispatch was posted, and looks at the queue's folder then.
struct LinuxServer {
    tickets: std::path::PathBuf,
    /// How many tickets were there when the run was sent.
    at_the_dispatch: Option<usize>,
    token: String,
}

impl crate::http::Http for LinuxServer {
    fn get_json(&mut self, url: &str, _token: &str) -> Result<Value, String> {
        assert!(url.contains("/actions/runs?"), "{url}");
        let title = format!("run-test.yml linux [dispatch {}]", self.token);
        let run = json!({"id": 77, "path": "run-test.yml@refs/heads/fix/x", "status": "queued", "event": "workflow_dispatch", "display_title": title});
        let runs = if self.at_the_dispatch.is_some() { vec![run] } else { vec![] };
        Ok(json!({"total_count": runs.len(), "workflow_runs": runs}))
    }
    fn send_json(&mut self, _method: &str, url: &str, _token: &str, body: Option<&Value>) -> Result<Value, String> {
        assert!(url.ends_with("/actions/workflows/run-test.yml/dispatches"), "{url}");
        self.token = body.unwrap()["inputs"]["dispatch_id"].as_str().unwrap().to_string();
        self.at_the_dispatch = Some(tickets(&self.tickets));
        Ok(Value::Null)
    }
}

fn tickets(folder: &std::path::Path) -> usize {
    std::fs::read_dir(folder).unwrap().count()
}

/// Roadmap 2163: the run holds its place until the server lists it, and not longer: both together would count it twice.
#[test]
fn a_run_on_linux_gives_its_place_back_when_it_is_found() {
    struct Still;
    impl crate::wait::Clock for Still {
        fn elapsed(&self) -> Duration {
            Duration::ZERO
        }
        fn sleep(&mut self, d: Duration) {
            panic!("nothing holds it, so it waits for nothing: {d:?}");
        }
    }
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join(".gitea/workflows")).unwrap();
    std::fs::write(
        root.path().join(".gitea/workflows").join(WORKFLOW),
        "on:\n  workflow_dispatch:\n    inputs:\n      dispatch_id:\n        default: \"\"\njobs:\n  t:\n    runs-on: ubuntu-latest\n",
    )
    .unwrap();
    let below = root.path().join("queue");
    let folder = below.join("single-runs");
    let mut server = LinuxServer {
        tickets: folder.clone(),
        at_the_dispatch: None,
        token: String::new(),
    };
    let d = HeldDispatch {
        target: crate::ci_runs::dispatch::Target {
            server: "https://gitea.invalid",
            repo: "decryp7/paddock",
            token: "t",
        },
        root: root.path(),
        git_ref: "fix/x",
        until: crate::wait::Until::test(Duration::from_secs(60)),
    };
    for (os, held) in [(Os::Linux, 1), (Os::Windows, 0)] {
        server.at_the_dispatch = None;
        let mut log = Vec::new();
        let sent = send(&mut server, &d, (os, &|| Ok(below.clone())), &[], &mut Still, None, &mut log);
        let log = String::from_utf8(log).unwrap();
        assert!(matches!(sent, Ok(Ok(Sent::Yes { run: 77 }))), "{os:?}: {log}");
        assert_eq!(server.at_the_dispatch, Some(held), "{os:?}: {log}");
        assert_eq!(tickets(&folder), 0, "the server's list counts the run now");
    }
}

/// Gitea puts the file where the workflow's name is asked for: run 15957 was `run-test.yml linux [dispatch ...]`.
#[test]
fn a_title_says_the_system_of_its_run() {
    for (title, os) in [
        ("run-test.yml linux [dispatch ab.part]", Some(Os::Linux)),
        ("run-test.yml macos [dispatch ab.part]", Some(Os::Macos)),
        ("run-test.yml windows [dispatch ab.part]", Some(Os::Windows)),
        ("run-test.yml [dispatch ab.part]", None),
        ("run-test.yml windowsish [dispatch ab.part]", None),
        ("fix: run-test windows", None),
    ] {
        assert_eq!(os_of_title(title), os, "{title}");
    }
}

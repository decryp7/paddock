// ci-runs-reader: the review of ./dev ci rule54 (user decisions 305, 306, 307) reads recorded run shapes of its own dispatches
//! The tests of the review of `ci rule54` (user decision 305, 2026-12-07): each one fails on the code before the review and holds after it.
//! Findings are numbered as the review numbered them; decision 307 (what a pass must show) and 306 (a member's trial with the apps on)
//! are named where they apply.

use super::tests::{MAX, TIP, checkout, git_in, no_history, read_shape, real_target, register, repo_root, required, row, template};
use super::*;
use crate::ci_runs::testutil::Fake;
use crate::queue::real::GitTrain;
use std::path::Path;

const TODAY: &str = "2026-12-07";

// ---- 1. an accepted red is the nextest step's alone ----

/// The act-gate test failing alone, in a job whose one failed step is its nextest step: accepted (decision 226).
#[test]
fn the_act_gate_test_alone_in_its_nextest_step_is_still_accepted() {
    let (read, _) = read_shape("accepted-red", 7007);
    assert!(read.failed[0].sole_nextest, "{:?}", read.failed);
    assert!(!read.failed[0].flaky);
    assert!(matches!(
        judge(&read, &real_target("pitcrew"), true, &register(), TODAY),
        Verdict::Accepted(_)
    ));
}

/// Review P1: the act-gate test plus a C13 failure in the same job. The nextest log names one failing test, so the old reader accepted
/// the whole job; the job has two failed steps and a second `::error::failed` annotation, so it is red.
#[test]
fn the_act_gate_test_beside_a_c13_failure_is_red_never_accepted() {
    let (read, _) = read_shape("accepted-red-and-c13", 7012);
    assert_eq!(
        read.failed[0].tests.as_ref().map(Vec::len),
        Some(1),
        "the nextest log alone names one test: {:?}",
        read.failed
    );
    assert!(
        register().accepts("pitcrew", read.failed[0].tests.as_deref()).is_some(),
        "the register entry alone (all the old reader asked) accepted this job"
    );
    assert!(!read.failed[0].sole_nextest, "{:?}", read.failed);
    assert!(
        matches!(judge(&read, &real_target("pitcrew"), true, &register(), TODAY), Verdict::Red { .. }),
        "{:?}",
        read.failed
    );
}

/// Review P1: the act-gate test plus a flaky test (`FLKY-FL`, flaky-result = "fail") in the same job.
#[test]
fn the_act_gate_test_beside_a_flaky_test_is_red_never_accepted() {
    let (read, _) = read_shape("accepted-red-and-flaky", 7013);
    assert_eq!(read.failed[0].tests.as_ref().map(Vec::len), Some(1), "{:?}", read.failed);
    assert!(read.failed[0].sole_nextest, "its steps and annotations are the nextest step alone");
    assert!(
        register().accepts("pitcrew", read.failed[0].tests.as_deref()).is_some(),
        "the register entry alone (all the old reader asked) accepted this job"
    );
    assert!(read.failed[0].flaky, "{:?}", read.failed);
    assert!(matches!(
        judge(&read, &real_target("pitcrew"), true, &register(), TODAY),
        Verdict::Red { .. }
    ));
}

#[test]
fn sole_nextest_needs_one_failed_step_and_exactly_one_nextest_annotation() {
    let log = "::error::failed (exit 100): cargo nextest run --locked\n##[error]Process completed with exit code 100.\n##[error]Process completed with exit code 1.\n";
    let one = vec!["Run app-gates".to_string()];
    assert!(sole_nextest(&one, Some(log)));
    assert!(!sole_nextest(&one, None), "no log");
    assert!(!sole_nextest(&["a".to_string(), "b".to_string()], Some(log)), "two failed steps");
    assert!(!sole_nextest(&[], Some(log)), "no failed step");
    let lint = "::error::failed (exit 1): cargo clippy\n##[error]Process completed with exit code 1.\n##[error]Process completed with exit code 1.\n";
    assert!(!sole_nextest(&one, Some(lint)), "another command");
    let two = format!("::error::failed (exit 1): node x.mjs\n{log}##[error]Process completed with exit code 1.\n");
    assert!(!sole_nextest(&one, Some(&two)), "a second annotation");
}

// ---- 2. gates: stored per app, never skipped for a member or an inactive app ----

fn target_named(app: &str) -> Target {
    real_target(app)
}

#[test]
fn no_gates_is_refused_for_every_app_the_tips_active_set_does_not_name() {
    let targets = vec![target_named("dyno"), target_named("pitcrew")];
    assert_eq!(no_gates_refused(&targets, &required(&["dyno"]), &required(&[])), ["pitcrew"]);
    assert_eq!(
        no_gates_refused(&targets, &required(&["dyno", "pitcrew"]), &required(&[])),
        Vec::<String>::new()
    );
    assert_eq!(
        no_gates_refused(&targets, &required(&[]), &required(&[])),
        ["dyno", "pitcrew"],
        "the repository's set is empty"
    );
}

/// A repository of its own with one release app (`dyno`) and `active` as its registry, committed; the command reads it at its tip.
fn registry_repo(active: &[&str]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    git_in(p, &["init", "-q", "-b", "main"]);
    let put = |path: &str, text: &str| {
        std::fs::create_dir_all(p.join(path).parent().unwrap()).unwrap();
        std::fs::write(p.join(path), text).unwrap();
    };
    for f in [
        "apps/dyno/paddock.ci.json",
        ".gitea/workflows/dyno-release.yml",
        "docs/ci-rule54.toml",
    ] {
        put(f, &std::fs::read_to_string(repo_root().join(f)).unwrap());
    }
    let names: Vec<String> = active.iter().map(|a| a.to_string()).collect();
    put(
        "docs/ci-active-apps.toml",
        &real::active_text(crate::active_apps::TEST_FIXTURE, &names).unwrap(),
    );
    git_in(p, &["add", "-A"]);
    git_in(p, &["commit", "-q", "-m", "registry"]);
    d
}

fn cli_in(root: &Path, args: &[&str]) -> (i32, String, String) {
    let mut full: Vec<String> = ["ci", "rule54", "--root"].iter().map(|s| s.to_string()).collect();
    full.push(root.to_str().unwrap().to_string());
    full.extend(args.iter().map(|s| s.to_string()));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = crate::run(&full, &mut out, &mut err);
    (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

/// The answer depends on the registry of the tip and on nothing else: with any active set (the live one is never read) an inactive app is
/// refused `--no-gates` and an active one is not, and a member flag no longer exists.
#[test]
fn the_command_refuses_no_gates_for_an_inactive_app_whatever_the_live_registry_says() {
    for (active, refused) in [
        (vec![], true),
        (vec!["pitwall"], true),
        (vec!["dyno"], false),
        (vec!["dyno", "pitwall", "debrief"], false),
    ] {
        let repo = registry_repo(&active);
        let (code, _, err) = cli_in(repo.path(), &["--train", "HEAD", "--apps", "dyno", "--no-gates", "--dry-run"]);
        if refused {
            assert_eq!(code, Exit::Usage.code(), "{active:?}: {err}");
            assert!(
                err.contains("--no-gates is refused for dyno") && err.contains("not active"),
                "{err}"
            );
        } else {
            assert_eq!(code, 0, "{active:?}: {err}");
        }
    }
    // A member runs the trial with its apps on (decision 306), never this command: `--member` is gone.
    let (code, _, err) = super::tests::cli(&["--member", "HEAD", "--dry-run"]);
    assert_ne!(code, 0, "{err}");
}

/// Review P1: a green run with its gates off is not held by a landing, and the record stores the gates per app.
#[test]
fn a_record_of_a_run_with_its_gates_off_is_not_held_and_gates_are_stored_per_app() {
    use record::Rule54State as S;
    let dir = tempfile::tempdir().unwrap();
    let need = required(&["dyno", "pitcrew"]);
    let mut off = row("dyno", Verdict::Green);
    off.gates = false;
    record::finish(dir.path(), TIP, &[off, row("pitcrew", Verdict::Green)]).unwrap();
    let all = record::entries(dir.path(), TIP).unwrap().unwrap();
    assert_eq!((all["dyno"].gates, all["pitcrew"].gates), (false, true));
    assert!(matches!(record::read(dir.path(), TIP, &need), S::NotHeld(w) if w.contains("dyno") && w.contains("gates off")));
    // Run again with the gates on: the app's entry is replaced, the other one kept.
    record::finish(dir.path(), TIP, &[row("dyno", Verdict::Green)]).unwrap();
    assert_eq!(record::read(dir.path(), TIP, &need), S::Green);
}

#[test]
fn a_row_knows_whether_its_gates_were_on_and_a_workflow_without_a_gates_input_always_has_them() {
    let mut s = Script::default();
    s.sent.push_back(Sent::Yes { run: 1 });
    s.sent.push_back(Sent::Yes { run: 2 });
    s.reads.push_back(green_read(1));
    s.reads.push_back(green_read(2));
    let t = |takes_gates| Target {
        app: if takes_gates { "dyno" } else { "debrief" }.into(),
        workflow: "w.yml".into(),
        takes_gates,
        takes_bundles: false,
        proof: Proof {
            bundle_legs: vec!["bundle (".into()],
            gates_jobs: vec![],
            gates_legs: vec![],
            expected_minutes: None,
        },
        own_workflow: false,
    };
    let rows = execute(
        &[t(true), t(false)],
        "throwaway/x",
        false,
        MAX,
        &mut s,
        &register(),
        TODAY,
        &mut Vec::new(),
    );
    assert_eq!(
        rows.iter().map(|r| r.gates).collect::<Vec<_>>(),
        [false, true],
        "--no-gates: the app that takes the input ran without, the one that has none always runs them"
    );
}

// ---- 3. the quiet window, in UTC, at the POST ----

#[test]
fn the_window_is_in_utc_and_refuses_a_run_that_would_still_be_running_when_it_opens() {
    use window::{in_quiet_window, refusal};
    let at = |h: u32, m: u32| h * 60 + m;
    // 04:30 to 06:30 at UTC+8 is 20:30 to 22:30 UTC.
    for (h, m, inside) in [
        (20, 29, false),
        (20, 30, true),
        (21, 3, true),
        (22, 29, true),
        (22, 30, false),
        (0, 0, false),
        (4, 30, false),
    ] {
        assert_eq!(in_quiet_window(at(h, m)), inside, "{h:02}:{m:02} UTC");
        assert_eq!(refusal(at(h, m), 1).is_some(), inside, "{h:02}:{m:02} UTC");
    }
    assert!(refusal(at(21, 3), 60).unwrap().contains("inside the nightly's quiet window"));
    // 19:45 with a 60 minute run: the window opens at 20:30, 45 minutes in.
    let why = refusal(at(19, 45), 60).expect("it would run into the window");
    assert!(why.contains("expected to take 60 min") && why.contains("22:30 UTC"), "{why}");
    assert_eq!(refusal(at(19, 45), 45), None, "a run that ends as the window opens may start");
    assert_eq!(refusal(at(19, 45), 44), None);
    // The window wraps midnight for a long run started in the evening, and a run started after the window is free.
    assert!(refusal(at(23, 0), 24 * 60).is_some(), "a whole day always meets the window");
    assert_eq!(refusal(at(22, 30), 60), None);
    // A tool that moved to another machine gives the same answer: nothing here reads the local time zone.
    assert_eq!(window::QUIET_WINDOW_UTC, ((20, 30), (22, 30)));
}

/// ER-62: the window is one declared constant, and the nightly's own cron (read through the job model's YAML reader) lies inside it, so
/// moving the schedule fails here.
#[test]
fn the_nightlys_cron_is_inside_the_window() {
    let text = std::fs::read_to_string(repo_root().join(".gitea/workflows/nightly.yml")).unwrap();
    let doc = paddock_ci_config::yaml::parse(&text).unwrap();
    let cron = doc
        .get("on")
        .and_then(|o| o.get("schedule"))
        .and_then(|s| s.items().first())
        .and_then(|i| i.get_text("cron"))
        .expect("the nightly has one schedule");
    let mut f = cron.split_whitespace();
    let (minute, hour): (u32, u32) = (f.next().unwrap().parse().unwrap(), f.next().unwrap().parse().unwrap());
    assert!(
        window::in_quiet_window(hour * 60 + minute),
        "cron {cron:?} is outside {:?}",
        window::QUIET_WINDOW_UTC
    );
}

/// Review P1: a rerun of failed jobs is a POST too, and asks the window right before it.
#[test]
fn a_rerun_is_refused_in_the_window_and_posts_nothing() {
    use crate::ci_runs::rule54::real::HttpPorts;
    let mut fake = Fake::default();
    let mut ports = HttpPorts {
        http: &mut fake,
        server: "https://gitea.invalid",
        repo: "example/paddock",
        token: "t",
        root: Path::new("."),
        max: std::time::Duration::from_secs(5),
        expected: 24 * 60, // a day-long run always meets the window: the refusal does not depend on the clock
        now: || 12 * 60,
        started: std::time::Instant::now(),
    };
    let e = ports.rerun_failed(77, 1, None).unwrap_err();
    assert!(e.contains("not rerun") && e.contains("quiet window"), "{e}");
    assert!(fake.posted().is_empty(), "nothing was posted: {:?}", fake.posted());
}

/// The day a register's review date is compared with comes from the clock port, so a test sets it (user decision 358).
#[test]
fn today_is_the_utc_day_of_the_clock_it_is_given() {
    use paddock_env::clock::ManualClock;
    assert_eq!(
        crate::ci_runs::rule54::real::today(&ManualClock::at_unix(1_765_324_800)),
        "2025-12-10"
    );
    // 23:59:59 UTC is still the same day, one second later is the next.
    assert_eq!(
        crate::ci_runs::rule54::real::today(&ManualClock::at_unix(1_765_324_800 + 86_399)),
        "2025-12-10"
    );
    assert_eq!(
        crate::ci_runs::rule54::real::today(&ManualClock::at_unix(1_765_324_800 + 86_400)),
        "2025-12-11"
    );
}

/// Nightly 10023 started the rerun test at 21:08 UTC and the window refused it: the clock is a port, so the same call at 21:08 is
/// refused and posts nothing, and at 22:30 (the end is excluded) with a short run it posts.
#[test]
fn a_rerun_asks_the_injected_clock_not_the_real_one() {
    use crate::ci_runs::rule54::real::HttpPorts;
    let mut fake = Fake::default();
    let mut ports = HttpPorts {
        http: &mut fake,
        server: "https://gitea.invalid",
        repo: "example/paddock",
        token: "t",
        root: Path::new("."),
        max: std::time::Duration::from_secs(5),
        expected: 1,
        now: || 21 * 60 + 8,
        started: std::time::Instant::now(),
    };
    let e = ports.rerun_failed(77, 1, None).unwrap_err();
    assert!(e.contains("not rerun") && e.contains("21:08 UTC"), "{e}");
    assert!(ports.window(1).unwrap().is_some_and(|w| w.contains("21:08 UTC")));
    ports.now = || 22 * 60 + 30;
    assert_eq!(ports.window(1).unwrap(), None);
    assert!(fake.posted().is_empty(), "{:?}", fake.posted());
}

// ---- 4. what a pass must show (decision 307) ----

fn passed(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| s.to_string()).collect()
}

fn read_with(conclusion: &str, names: &[&str]) -> RunRead {
    RunRead {
        run: 5,
        attempt: 1,
        conclusion: conclusion.into(),
        failed: Vec::new(),
        unread: 0,
        unsettled: Vec::new(),
        passed: passed(names),
    }
}

#[test]
fn a_green_run_is_green_only_when_the_gates_and_an_installer_show_in_its_passed_jobs() {
    let t = real_target("dyno");
    let full = ["plan", "gates", "app dyno (ubuntu-latest)", "bundle (macos-latest)", "installers"];
    assert_eq!(judge(&read_with("success", &full), &t, true, &register(), TODAY), Verdict::Green);
    // Each part missing is not measured, naming it (ER-33).
    for (without, word) in [
        ("gates", "`gates` job"),
        ("app dyno (ubuntu-latest)", "app dyno ("),
        ("bundle (macos-latest)", "no installer"),
    ] {
        let names: Vec<&str> = full.iter().copied().filter(|n| *n != without).collect();
        match judge(&read_with("success", &names), &t, true, &register(), TODAY) {
            Verdict::NotMeasured(why) => assert!(why.contains(word), "{without}: {why}"),
            other => panic!("{without}: {other:?}"),
        }
    }
    // With the gates off (an active app's run, rule 54 (a3)) only the installers are asked.
    assert_eq!(
        judge(&read_with("success", &["bundle (macos-latest)"]), &t, false, &register(), TODAY),
        Verdict::Green
    );
    // Since decision 509 the demos take `gates`: gates off asks only the installers.
    assert_eq!(
        judge(
            &read_with("success", &["bundle (macos-latest)"]),
            &real_target("shell-demo"),
            false,
            &register(),
            TODAY
        ),
        Verdict::Green
    );
    // An app with no `gates` input always runs them, so they are always asked (the demo's proof on a workflow without the input).
    let mut demo = real_target("shell-demo");
    demo.takes_gates = false;
    assert!(matches!(
        judge(&read_with("success", &["bundle (macos-latest)"]), &demo, false, &register(), TODAY),
        Verdict::NotMeasured(_)
    ));
    assert_eq!(
        judge(
            &read_with("success", &["gates (version, icons, ui, app)", "bundle (windows-latest)"]),
            &demo,
            false,
            &register(),
            TODAY
        ),
        Verdict::Green
    );
}

/// Review P1: an accepted red needs the proof too (but its stage caller failed by design, so only the legs).
#[test]
fn an_accepted_red_needs_the_gates_legs_and_the_installers_too() {
    let (mut read, _) = read_shape("accepted-red", 7007);
    let t = real_target("pitcrew");
    assert!(
        matches!(judge(&read, &t, true, &register(), TODAY), Verdict::Accepted(_)),
        "{:?}",
        read.passed
    );
    // No installer was built: not measured, not accepted.
    read.passed.retain(|n| !n.starts_with("bundle ("));
    assert!(matches!(judge(&read, &t, true, &register(), TODAY), Verdict::NotMeasured(w) if w.contains("no installer")));
    // No leg of the app's own gates passed.
    let (mut read, _) = read_shape("accepted-red", 7007);
    read.passed.retain(|n| !n.starts_with("app pitcrew ("));
    assert!(matches!(judge(&read, &t, true, &register(), TODAY), Verdict::NotMeasured(w) if w.contains("app pitcrew (")));
    // A job that did not settle.
    let (mut read, _) = read_shape("accepted-red", 7007);
    read.unsettled.push("app pitcrew (ubuntu-latest) (cancelled)".into());
    assert!(matches!(judge(&read, &t, true, &register(), TODAY), Verdict::NotMeasured(w) if w.contains("did not settle")));
}

#[test]
fn a_recorded_green_run_with_the_declared_jobs_is_green_and_one_that_skipped_its_gates_is_not() {
    let (read, _) = read_shape("green", 7001);
    assert!(read.passed.iter().any(|n| n == "gates") && read.passed.iter().any(|n| n.starts_with("app pitcrew (")));
    assert_eq!(judge(&read, &real_target("pitcrew"), true, &register(), TODAY), Verdict::Green);
    // The same run asked for gates it never ran (7005 is a green plan with a skipped bundle).
    let (read, _) = read_shape("green-without-bundle", 7005);
    assert!(matches!(
        judge(&read, &real_target("pitcrew"), true, &register(), TODAY),
        Verdict::NotMeasured(_)
    ));
}

#[test]
fn the_declaration_is_parsed_strictly() {
    let ok = json!({"releaseProof": {"gates": {"jobs": ["gates"], "legs": ["app a ("]}, "bundles": {"legs": ["bundle ("]}, "expectedMinutes": 90}});
    let p = Proof::parse(&ok, "a").unwrap();
    assert_eq!(
        (p.gates_jobs.len(), p.gates_legs.len(), p.bundle_legs.len(), p.expected()),
        (1, 1, 1, 90)
    );
    assert_eq!(
        Proof::parse(
            &json!({"releaseProof": {"gates": {"jobs": ["g"]}, "bundles": {"legs": ["b ("]}}}),
            "a"
        )
        .unwrap()
        .expected(),
        60
    );
    for (bad, why) in [
        (json!({}), "no `releaseProof`"),
        (json!({"releaseProof": {"bundles": {"legs": ["b"]}}}), "no `gates`"),
        (json!({"releaseProof": {"gates": {"jobs": ["g"]}}}), "no `bundles`"),
        (json!({"releaseProof": {"gates": {}, "bundles": {"legs": ["b"]}}}), "names no job"),
        (
            json!({"releaseProof": {"gates": {"jobs": ["g"]}, "bundles": {"legs": []}}}),
            "names no leg",
        ),
        (
            json!({"releaseProof": {"gates": {"jobs": ["g"]}, "bundles": {"legs": ["b"]}, "extra": 1}}),
            "unknown key",
        ),
        (
            json!({"releaseProof": {"gates": {"jobs": [""]}, "bundles": {"legs": ["b"]}}}),
            "not a job name",
        ),
        (
            json!({"releaseProof": {"gates": {"jobs": ["g"]}, "bundles": {"legs": ["b"]}, "expectedMinutes": 0}}),
            "expectedMinutes",
        ),
    ] {
        let e = Proof::parse(&bad, "a").unwrap_err();
        assert!(e.contains(why), "{bad}: {e}");
    }
}

/// Every release app declares its proof, and each job it names exists in the workflows that make the run (ER-22: one declaration, the judge
/// reads it; a renamed job must change it, here).
#[test]
fn every_release_apps_declared_jobs_exist_in_its_workflows() {
    let release = release_workflows(&checkout()).unwrap();
    assert!(!release.is_empty());
    let read = |p: &str| std::fs::read_to_string(repo_root().join(".gitea/workflows").join(p)).unwrap();
    for (app, t) in &release {
        let mut names: Vec<String> = Vec::new();
        for wf in [t.workflow.as_str(), "ci.yml", "app-release.yml"] {
            for j in paddock_ci_config::jobs::runner_jobs(&read(wf)).unwrap() {
                names.push(j.name.replace("${{ matrix.app }}", app));
            }
        }
        for job in &t.proof.gates_jobs {
            assert!(
                names.iter().any(|n| n == job),
                "{app}: no job named {job:?} in {}: {names:?}",
                t.workflow
            );
        }
        for leg in t.proof.gates_legs.iter().chain(&t.proof.bundle_legs) {
            assert!(
                names.iter().any(|n| n.starts_with(leg.as_str())),
                "{app}: no job starting {leg:?}: {names:?}"
            );
        }
    }
}

// ---- 5. everything is read at the tip ----

#[test]
fn the_workflows_the_register_and_the_active_set_are_read_at_the_tip_not_from_the_working_checkout() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    git_in(p, &["init", "-q", "-b", "main"]);
    let put = |path: &str, text: &str| {
        std::fs::create_dir_all(p.join(path).parent().unwrap()).unwrap();
        std::fs::write(p.join(path), text).unwrap();
    };
    let contract = r#"{"releaseProof": {"gates": {"jobs": ["gates"]}, "bundles": {"legs": ["bundle ("]}}}"#;
    put("apps/zed/paddock.ci.json", contract);
    put(
        ".gitea/workflows/zed-release.yml",
        "name: zed\non:\n  workflow_dispatch:\n    inputs:\n      gates:\n        type: boolean\njobs:\n  gates:\n    runs-on: ubuntu-latest\n    steps:\n      - run: true\n",
    );
    put("docs/ci-rule54.toml", "policy = \"p\"\nlast = [\"zed\"]\n");
    put(
        "docs/ci-active-apps.toml",
        &crate::active_apps::TEST_FIXTURE
            .replace("active = []", "active = [\"zed\"]")
            .replace("next = [\"dyno\", \"pitwall\", \"debrief\", \"pitcrew\"]", "next = []"),
    );
    git_in(p, &["add", "-A"]);
    git_in(p, &["commit", "-q", "-m", "tip"]);
    let tip = git_in(p, &["rev-parse", "HEAD"]);
    // The working checkout moves on after the tip: another workflow input set, an app removed, a register that accepts everything.
    put(
        ".gitea/workflows/zed-release.yml",
        "name: zed\non:\n  workflow_dispatch:\njobs:\n  x:\n    runs-on: ubuntu-latest\n    steps:\n      - run: true\n",
    );
    put("docs/ci-rule54.toml", "this is not a register\n");
    put("docs/ci-active-apps.toml", "active = []\n");
    std::fs::remove_file(p.join("apps/zed/paddock.ci.json")).unwrap();
    let git = crate::git::Git::new(p);
    let at = AtRev { git: &git, rev: tip };
    let release = release_workflows(&at).unwrap();
    assert!(release["zed"].takes_gates, "the tip's workflow declared the gates input");
    assert_eq!(Register::read(&at).unwrap().last, ["zed"]);
    assert_eq!(active_apps(&at).unwrap(), required(&["zed"]));
    // Positive control: the working checkout, read the old way, sees none of it.
    assert!(Register::read(&super::tests::Checkout(p.to_path_buf())).is_err());
    assert!(release_workflows(&super::tests::Checkout(p.to_path_buf())).unwrap().is_empty());
}

// ---- 6. the record, the lock and the throwaway ----

#[test]
fn a_later_run_of_other_apps_adds_to_the_record_and_a_start_never_overwrites_a_finished_one() {
    use record::Rule54State as S;
    let dir = tempfile::tempdir().unwrap();
    let both = required(&["dyno", "pitcrew"]);
    record::finish(dir.path(), TIP, &[row("dyno", Verdict::Green)]).unwrap();
    // A second run, of Pitcrew only, starts: the finished record still says what it said, and the landing reads "still going".
    record::start(dir.path(), TIP, &["pitcrew".to_string()]).unwrap();
    assert_eq!(
        record::entries(dir.path(), TIP).unwrap().unwrap().len(),
        1,
        "the finished record is untouched by a start"
    );
    assert!(
        matches!(record::read(dir.path(), TIP, &both), S::NotHeld(w) if w.contains("pitcrew") && w.contains("still going")),
        "running"
    );
    assert_eq!(
        record::read(dir.path(), TIP, &required(&["dyno"])),
        S::Green,
        "what was finished still holds"
    );
    record::finish(dir.path(), TIP, &[row("pitcrew", Verdict::Accepted("226".into()))]).unwrap();
    assert!(!record::running_path(dir.path(), TIP).exists(), "the running file is gone");
    let all = record::entries(dir.path(), TIP).unwrap().unwrap();
    assert_eq!(all.keys().collect::<Vec<_>>(), ["dyno", "pitcrew"], "merged per app, not replaced");
    assert_eq!(record::read(dir.path(), TIP, &both), S::Green);
}

#[test]
fn a_record_that_cannot_be_read_is_never_overwritten_blind() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("rule54")).unwrap();
    std::fs::write(record::path(dir.path(), TIP), "not json").unwrap();
    let e = record::finish(dir.path(), TIP, &[row("dyno", Verdict::Green)]).unwrap_err();
    assert!(e.contains("cannot be read"), "{e}");
    assert_eq!(std::fs::read_to_string(record::path(dir.path(), TIP)).unwrap(), "not json");
}

#[test]
fn one_lock_per_tip_is_held_for_the_whole_run() {
    let dir = tempfile::tempdir().unwrap();
    let first = record::lock(dir.path(), TIP).unwrap();
    let e = record::lock(dir.path(), TIP).unwrap_err();
    assert!(e.contains("another `ci rule54` run holds the lock"), "{e}");
    // Another tip is free, and the lock is released when its holder ends.
    let other = "f123456789abcdef0123456789abcdef01234567";
    let _free = record::lock(dir.path(), other).unwrap();
    drop(first);
    record::lock(dir.path(), TIP).expect("released with its holder");
}

fn clone_of_template() -> (tempfile::TempDir, PathBuf, PathBuf, String) {
    let t = template();
    let dir = tempfile::tempdir().unwrap();
    let (origin, work) = (dir.path().join("origin.git"), dir.path().join("work"));
    paddock_testkit::git_fixture::copy_tree(&t.join("origin.git"), &origin);
    paddock_testkit::git_fixture::copy_tree(&t.join("work"), &work);
    let cfg = work.join(".git").join("config");
    let text = std::fs::read_to_string(&cfg).unwrap();
    std::fs::write(
        &cfg,
        text.replace(&super::tests::escaped(&t.join("origin.git")), &super::tests::escaped(&origin)),
    )
    .unwrap();
    let tip = git_in(&work, &["rev-parse", "HEAD"]);
    (dir, origin, work, tip)
}

use std::path::PathBuf;

#[test]
fn the_same_throwaway_pushed_twice_is_the_same_commit_and_a_ref_at_another_commit_is_never_moved() {
    let (_d, origin, work, tip) = clone_of_template();
    let g = GitTrain::for_clone(work.clone(), origin.to_str().unwrap());
    let apps = vec!["dyno".to_string()];
    let git_ref = throwaway_ref("train/x", &tip, &apps);
    let first = real::make_throwaway(&g, "train/x", &tip, &git_ref, &apps).unwrap();
    // A rerun of the same tip and apps makes the same commit (the tip's date, the clone's identity), so the push is a no-op.
    let again = real::make_throwaway(&g, "train/x", &tip, &git_ref, &apps).unwrap();
    assert_eq!(first, again, "deterministic");
    // The ref, put at another commit by someone else, is refused: it is not forced back.
    let other = git_in(
        &origin,
        &["commit-tree", &format!("{tip}^{{tree}}"), "-p", &tip, "-m", "someone else's"],
    );
    git_in(&origin, &["update-ref", &format!("refs/heads/{git_ref}"), &other]);
    let e = real::make_throwaway(&g, "train/x", &tip, &git_ref, &apps).unwrap_err();
    assert!(e.contains("never moved") && e.contains(&git_ref), "{e}");
    assert_eq!(
        git_in(&origin, &["rev-parse", &format!("refs/heads/{git_ref}")]),
        other,
        "the ref stayed"
    );
}

// ---- 7. the JSON of a real run says each app's verdict ----

#[test]
fn the_result_data_names_each_apps_verdict() {
    let rows = vec![row("dyno", Verdict::Green), row("pitcrew", Verdict::NotMeasured("busy".into()))];
    let d = result_data("train/x", TIP, "throwaway/y", Some("abc"), true, false, &rows, "policy");
    assert_eq!(d["apps"][0]["verdict"], "green");
    assert_eq!(d["apps"][1]["verdict"], "not measured");
    assert_eq!(d["throwaway"]["sha"], "abc");
    assert_eq!((d["gates"].clone(), d["dryRun"].clone()), (json!(true), json!(false)));
}

// ---- 10. a follow-on of an infra fault (run 9859) ----

fn recorded_9859() -> RunRead {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rule54/upload-timeout-installers");
    let mut fake = Fake::from_dir(&dir, "example/paddock");
    read_run(&mut Client::new(&mut fake, "https://gitea.invalid", "example/paddock", "t"), 9859).expect("a readable recording")
}

/// Run 9859: the bundle job's artifact upload timed out, so `installers` (its caller) and `installers verdict` (which only reports it)
/// failed too. The verdict job is a follow-on of the infra fault, so the one rerun applies.
#[test]
fn the_release_verdict_after_an_infra_failed_bundle_job_follows_the_infra_fault_and_is_rerun_once() {
    let read = recorded_9859();
    let by = |name: &str| {
        read.failed
            .iter()
            .find(|j| j.name == name)
            .unwrap_or_else(|| panic!("{name}: {:?}", read.failed))
    };
    assert!(matches!(by("bundle (ubuntu-latest)").fault, Fault::Infra(_)), "{:?}", read.failed);
    assert_eq!(by("installers verdict").fault, Fault::Infra(crate::ci_runs::infra::FOLLOW_ON_WHAT));
    assert!(infra_only(&read, "dyno", &register()), "{:?}", read.failed);
    // The script drives one rerun and the second attempt decides.
    let mut s = Script::default();
    s.sent.push_back(Sent::Yes { run: 9859 });
    s.reads.push_back(read);
    s.reads.push_back(green_read(9859));
    let rows = execute(
        &[real_target("dyno")],
        "throwaway/x",
        true,
        MAX,
        &mut s,
        &register(),
        TODAY,
        &mut Vec::new(),
    );
    assert_eq!(s.reruns, [(9859, 1, None)]);
    assert!(rows[0].reran.is_some(), "{}", rows[0].line());
}

/// Positive control (ER-33): the same verdict job beside a bundle job that failed for real is real, and so is a verdict job whose log
/// holds any other error.
#[test]
fn a_verdict_job_beside_a_real_failure_or_with_another_error_stays_real() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rule54/upload-timeout-installers");
    let tmp = tempfile::tempdir().unwrap();
    paddock_testkit::git_fixture::copy_tree(&src, tmp.path());
    // The bundle job's log no longer shows the upload timeout: its failure is not recognised.
    let log = tmp.path().join("log-62035.txt");
    let text = std::fs::read_to_string(&log).unwrap().replace("Request timeout", "Something else");
    std::fs::write(&log, text).unwrap();
    let mut fake = Fake::from_dir(tmp.path(), "example/paddock");
    let read = read_run(&mut Client::new(&mut fake, "https://gitea.invalid", "example/paddock", "t"), 9859).unwrap();
    assert!(read.failed.iter().all(|j| j.fault == Fault::Real), "{:?}", read.failed);
    assert!(!infra_only(&read, "dyno", &register()));
    // follows(): another error line in the verdict job's log is not a follow-on.
    let jobs = recorded_jobs();
    let verdict = jobs.iter().find(|j| j.name == "installers verdict").unwrap();
    let ok = "::error::installers: build FAILED (dyno); see the bundle jobs\n##[error]Process completed with exit code 1.\n";
    assert!(crate::ci_runs::infra::follows(verdict, Some(ok)));
    assert!(!crate::ci_runs::infra::follows(
        verdict,
        Some(&format!("::error::cannot read the job list\n{ok}"))
    ));
    assert!(!crate::ci_runs::infra::follows(
        verdict,
        Some("##[error]Process completed with exit code 1.\n")
    ));
    assert!(!crate::ci_runs::infra::follows(verdict, None));
}

fn recorded_jobs() -> Vec<crate::ci_runs::client::TimedJob> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rule54/upload-timeout-installers");
    let mut fake = Fake::from_dir(&dir, "example/paddock");
    Client::new(&mut fake, "https://gitea.invalid", "example/paddock", "t")
        .timed_jobs(9859)
        .unwrap()
        .unwrap()
}

fn green_read(run: u64) -> RunRead {
    RunRead {
        run,
        attempt: 2,
        conclusion: "success".into(),
        failed: Vec::new(),
        unread: 0,
        unsettled: Vec::new(),
        passed: vec!["gates".into(), "app dyno (ubuntu-latest)".into(), "bundle (macos-latest)".into()],
    }
}

use super::tests::Script;

// ---- 11. a landing reuses an earlier tip's pass only when nothing since reaches the app ----

#[test]
fn an_earlier_tips_pass_is_kept_for_an_app_the_change_since_does_not_reach_and_for_no_other() {
    use record::Rule54State as S;
    let dir = tempfile::tempdir().unwrap();
    let (early, tip) = ("e".repeat(40), TIP.to_string());
    let release: BTreeMap<String, Target> = ["dyno", "pitcrew"].iter().map(|a| (a.to_string(), real_target(a))).collect();
    let plan = Ok(json!({"all": false, "apps": ["dyno", "pitcrew"]}));
    // The earlier tip proved both apps; the tip's own run covered only Pitcrew.
    record::finish(dir.path(), &early, &[row("dyno", Verdict::Green), row("pitcrew", Verdict::Green)]).unwrap();
    record::finish(dir.path(), &tip, &[row("pitcrew", Verdict::Green)]).unwrap();
    let hist = |between: &'static (dyn Fn(&str, &str) -> Result<serde_json::Value, String> + 'static)| History {
        earlier: vec![early.clone()],
        tested: BTreeSet::new(),
        between,
    };
    let none_reached: &'static dyn Fn(&str, &str) -> Result<serde_json::Value, String> =
        &|_, _| Ok(json!({"all": false, "crates": false, "apps": ["pitcrew"]}));
    assert_eq!(
        landing_state_with(dir.path(), &tip, &release, plan.clone(), &hist(none_reached)),
        S::Green,
        "Dyno was proved earlier and nothing since reaches Dyno"
    );
    for (why, answer) in [
        (
            "the change reaches Dyno",
            Ok(json!({"all": false, "crates": false, "apps": ["dyno"]})),
        ),
        ("a shared crate changed", Ok(json!({"all": false, "crates": true, "apps": []}))),
        ("the plan runs everything", Ok(json!({"all": true, "crates": false, "apps": []}))),
        ("the planner could not run", Err("down".to_string())),
    ] {
        let between: &'static (dyn Fn(&str, &str) -> Result<serde_json::Value, String> + 'static) =
            Box::leak(Box::new(move |_: &str, _: &str| answer.clone()));
        assert!(
            matches!(landing_state_with(dir.path(), &tip, &release, plan.clone(), &hist(between)), S::NotHeld(w) if w.contains("dyno")),
            "{why}"
        );
    }
    // No earlier tip, or an earlier pass with its gates off, is no help.
    assert!(matches!(
        landing_state_with(dir.path(), &tip, &release, plan.clone(), &no_history()),
        S::NotHeld(_)
    ));
    let mut off = row("dyno", Verdict::Green);
    off.gates = false;
    record::finish(dir.path(), &early, &[off]).unwrap();
    assert!(matches!(
        landing_state_with(dir.path(), &tip, &release, plan.clone(), &hist(none_reached)),
        S::NotHeld(_)
    ));
    // A red of the tip itself is never overridden by an earlier pass.
    record::finish(dir.path(), &early, &[row("dyno", Verdict::Green)]).unwrap();
    record::finish(
        dir.path(),
        &tip,
        &[row(
            "dyno",
            Verdict::Red {
                job: "j".into(),
                error: "e".into(),
            },
        )],
    )
    .unwrap();
    assert!(matches!(landing_state_with(dir.path(), &tip, &release, plan, &hist(none_reached)), S::Failed(a) if a == ["dyno"]));
}

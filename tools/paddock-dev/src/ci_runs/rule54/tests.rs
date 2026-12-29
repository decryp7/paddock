// ci-runs-reader: the tests of ./dev ci rule54 read recorded run shapes of its own dispatches
use super::real::{active_text, make_throwaway};
use super::*;
use crate::ci_runs::testutil::Fake;
use crate::git::Git;
use crate::queue::ports::Sent;
use crate::queue::real::GitTrain;
use crate::wait::Until;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

pub(super) fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The demos' release workflows, contracts and the phase register as they were before the demos left CI (the move to GPUI,
/// 23 December 2026). The recorded runs these tests replay are the demos', and rule 54's handling of an app with a release
/// workflow and of a phase is tested on them; every other file is the repository's own.
const DEMO_FILES: [&str; 5] = [
    ".gitea/workflows/shell-demo-release.yml",
    ".gitea/workflows/workbench-demo-release.yml",
    "apps/shell-demo/paddock.ci.json",
    "apps/workbench-demo/paddock.ci.json",
    REGISTER,
];

/// Where a test reads `path`: the recorded demo file, or the repository's.
pub(crate) fn source_path(path: &str) -> PathBuf {
    if DEMO_FILES.contains(&path) {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rule54-demos").join(path)
    } else {
        repo_root().join(path)
    }
}

/// The repository's working tree with [`DEMO_FILES`] laid over it, as a [`Source`] (the command itself reads a commit, [`AtRev`]).
pub(super) struct WithDemos;

impl Source for WithDemos {
    fn read(&self, path: &str) -> Result<Option<String>, String> {
        if DEMO_FILES.contains(&path) {
            std::fs::read_to_string(source_path(path))
                .map(Some)
                .map_err(|e| format!("{path}: {e}"))
        } else {
            Checkout(repo_root()).read(path)
        }
    }

    fn apps(&self) -> Result<Vec<String>, String> {
        Checkout(repo_root()).apps()
    }

    fn describe(&self) -> String {
        "the checkout with the recorded demo files".into()
    }
}

pub(super) fn checkout() -> WithDemos {
    WithDemos
}

pub(super) fn register() -> Register {
    Register::read(&checkout()).expect("the repository's own register")
}

/// The real target of `app`: its workflow and declared proof, read from the repository's own contract.
pub(super) fn real_target(app: &str) -> Target {
    release_workflows(&checkout()).expect("the repository's release workflows")[app].clone()
}

/// Reads a recorded shape (`tests/rule54/<shape>`) as the command would: returns the read and the URLs the reader asked for.
pub(super) fn read_shape(shape: &str, run: u64) -> (RunRead, Vec<String>) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rule54").join(shape);
    let mut fake = Fake::from_dir(&dir, "example/paddock");
    let read = read_run(&mut Client::new(&mut fake, "https://gitea.invalid", "example/paddock", "t"), run).expect("a readable shape");
    (read, fake.requested().to_vec())
}

fn app_register() -> Register {
    Register::parse(
        r#"policy = "x"
last = ["pitcrew"]
[[accepted]]
app = "pitcrew"
binary = "endings"
test_prefix = "the_act_gate_sees_"
decision = 226
decided = "2026-12-03"
ends = "ends when the fix lands"
reason = "accepted for the test"
"#,
    )
    .unwrap()
}

// ---- the register ----

#[test]
fn the_repositorys_register_parses_and_starts_with_decision_226() {
    let r = Register::read(&Checkout(repo_root())).expect("the repository's own register");
    assert_eq!(r.last, ["pitcrew"]);
    assert_eq!(r.accepted.len(), 1);
    assert_eq!((r.accepted[0].app.as_str(), r.accepted[0].decision), ("pitcrew", 226));
    assert_eq!(
        (r.accepted[0].binary.as_str(), r.accepted[0].test_prefix.as_str()),
        ("endings", "the_act_gate_sees_")
    );
    assert!(r.accepted[0].ends.contains("Pitcrew pipe train"), "{}", r.accepted[0].ends);
    assert!(r.policy.contains("shrink-only"), "{}", r.policy);
}

#[test]
fn a_register_with_a_missing_field_a_bad_day_or_an_unknown_key_is_refused_never_empty() {
    let ok = r#"policy = "p"
last = ["pitcrew"]
"#;
    assert!(Register::parse(ok).is_ok());
    for (bad, why) in [
        ("last = [\"a\"]\n", "policy"),
        ("policy = \"p\"\n", "last"),
        ("policy = \"p\"\nlast = [\"a\"]\nextra = 1\n", "unknown key"),
        (
            "policy = \"p\"\nlast = [\"a\"]\n[[accepted]]\napp = \"a\"\nbinary = \"b\"\ntest_prefix = \"t\"\ndecision = 1\ndecided = \"soon\"\nends = \"e\"\nreason = \"r\"\n",
            "not a day",
        ),
        (
            "policy = \"p\"\nlast = [\"a\"]\n[[accepted]]\napp = \"a\"\nbinary = \"b\"\ntest_prefix = \"t\"\ndecided = \"2026-12-01\"\nends = \"e\"\nreason = \"r\"\n",
            "decision",
        ),
        (
            "policy = \"p\"\nlast = [\"a\"]\n[[accepted]]\napp = \"a\"\njob = []\ndecision = 1\ndecided = \"2026-12-01\"\nreason = \"r\"\n",
            "unknown key",
        ),
    ] {
        let e = Register::parse(bad).unwrap_err();
        assert!(e.contains(why), "{bad:?} gave {e}");
    }
}

#[test]
fn an_entry_accepts_only_its_app_and_exactly_one_failing_test_of_its_binary_and_prefix() {
    let r = app_register();
    let t = |b: &str, n: &str| (b.to_string(), n.to_string());
    let one = [t("pitcrew-service::endings", "the_act_gate_sees_a_wedged_child")];
    assert!(r.accepts("pitcrew", Some(&one)).is_some());
    assert!(r.accepts("dyno", Some(&one)).is_none(), "another app");
    assert!(
        r.accepts("pitcrew", Some(&[t("pitcrew-service::supervision", "the_act_gate_sees_x")]))
            .is_none(),
        "another binary"
    );
    assert!(
        r.accepts("pitcrew", Some(&[t("pitcrew-service::endings", "supervision_restarts")]))
            .is_none(),
        "another test"
    );
    let two = [one[0].clone(), t("pitcrew-service::endings", "the_act_gate_sees_b")];
    assert!(r.accepts("pitcrew", Some(&two)).is_none(), "it must be the job's only failing test");
    assert!(r.accepts("pitcrew", Some(&[])).is_none(), "no failing test");
    assert!(
        r.accepts("pitcrew", None).is_none(),
        "no whole nextest run in the log: nothing is accepted"
    );
}

// ---- reading a run: the recorded shapes ----

#[test]
fn a_green_run_with_a_passed_bundle_job_is_green_and_costs_two_calls() {
    let (read, urls) = read_shape("green", 7001);
    assert_eq!(judge(&read, &real_target("pitcrew"), true, &register()), Verdict::Green);
    // Budget (rule 85): the run and its jobs, no log of a green run.
    assert_eq!(urls.len(), 2, "{urls:?}");
}

#[test]
fn a_real_red_names_the_job_and_its_first_error_and_costs_one_log() {
    let (read, urls) = read_shape("real-red", 7002);
    match judge(&read, &real_target("pitcrew"), true, &register()) {
        Verdict::Red { job, error } => {
            assert_eq!(job, "bundle (windows-latest)");
            assert_eq!(error, "cannot find module 'paddock-ui'");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(urls.len(), 3, "run, jobs and the one failed job's log: {urls:?}");
    assert!(!infra_only(&read, "pitcrew", &register()), "a real red is never rerun");
}

/// Run 9846: the log's script source showed `echo "::error::rustup is not installed ..."` before the real compile error, and the first
/// error read was that script line. Only an annotation that starts a line, or a rustc `error[E....]` line, is an error of the job.
#[test]
fn a_script_line_that_mentions_an_error_annotation_is_not_the_first_error() {
    let step = span("Run app-gates", "2026-12-06T12:00:00Z", "2026-12-06T12:00:03Z");
    let log = "Job: app\n\
               2026-12-06T12:00:00.0Z command -v rustup >/dev/null || { echo \"::error::rustup is not installed on this runner\"; exit 1; }\n\
               2026-12-06T12:00:01.0Z error[E0433]: failed to resolve: use of undeclared type `CacheReason`\n\
               2026-12-06T12:00:02.0Z ::error::failed (exit 101): cargo nextest run\n";
    assert_eq!(
        first_error(Some(log), Some(&step)).to_string(),
        "error[E0433]: failed to resolve: use of undeclared type `CacheReason`"
    );
    // An annotation that starts its line still counts, and a log with only the script line finds nothing (ER-33).
    let own = "2026-12-06T12:00:01.0Z ::error::cannot find module\n";
    assert_eq!(first_error(Some(own), Some(&step)).to_string(), "cannot find module");
    let only_script = "2026-12-06T12:00:01.0Z x \"::error::rustup is not installed\"; exit 1; }\n";
    assert_eq!(
        first_error(Some(only_script), Some(&step)).to_string(),
        "first error not found (step \"Run app-gates\")"
    );
}

fn span(name: &str, from: &str, to: &str) -> crate::ci_runs::step_log::StepSpan {
    crate::ci_runs::step_log::StepSpan {
        name: name.to_string(),
        started: Some(from.to_string()),
        completed: Some(to.to_string()),
    }
}

/// Run 9846 (recorded): a Windows compile error. Its first error is the compiler's, not a script line.
#[test]
fn a_recorded_windows_compile_error_is_the_first_error_of_the_red() {
    let (read, _) = read_shape("compile-error-after-script-line", 9846);
    match judge(&read, &real_target("pitcrew"), true, &register()) {
        Verdict::Red { job, error } => {
            assert_eq!(job, "app pitcrew (windows-latest)");
            assert!(error.starts_with("error[E0433]") && !error.contains("rustup"), "{error}");
        }
        other => panic!("{other:?}"),
    }
}

/// Run 9840 (recorded): Debrief's tests and e2e were green and every bundle job skipped, because it was dispatched without `bundles`.
/// That shape is not measured, never green.
#[test]
fn a_recorded_debrief_run_whose_bundle_jobs_skipped_is_not_measured() {
    let (read, _) = read_shape("debrief-bundles-skipped", 9840);
    match judge(&read, &real_target("debrief"), true, &register()) {
        Verdict::NotMeasured(why) => assert!(why.contains("no installer was built"), "{why}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_upload_timeout_in_an_upload_step_is_an_infra_fault_that_is_rerunnable() {
    let (read, _) = read_shape("infra-upload-timeout", 7003);
    assert!(matches!(read.failed[0].fault, Fault::Infra(_)), "{:?}", read.failed);
    assert!(
        matches!(judge(&read, &real_target("pitcrew"), true, &register()), Verdict::Red { .. }),
        "until it is rerun it is red"
    );
    assert!(infra_only(&read, "pitcrew", &register()));
}

/// Positive control (ER-33): an upload step that failed WITHOUT the timeout in its log is not classified as infra, so it is never
/// rerun and never green.
#[test]
fn an_unclassified_red_is_never_infra_never_rerun_and_never_green() {
    let (read, _) = read_shape("upload-step-without-timeout", 7004);
    assert_eq!(read.failed[0].fault, Fault::Real);
    assert!(!infra_only(&read, "pitcrew", &register()));
    match judge(&read, &real_target("pitcrew"), true, &register()) {
        Verdict::Red { error, .. } => assert!(error.contains("the bundle is empty"), "{error}"),
        other => panic!("{other:?}"),
    }
    // The signature in the log without an upload step failing is a real red too.
    let steps = vec!["Build the bundle".to_string()];
    let log = "Failed to CreateArtifact\nRequest timeout\n";
    assert!(!crate::ci_runs::infra::upload_timeout(&steps, Some(log)));
    assert!(!crate::ci_runs::infra::upload_timeout(&[], Some(log)));
    assert!(
        !crate::ci_runs::infra::upload_timeout(&["Upload".to_string()], None),
        "no log, no classification"
    );
}

/// Reads a recorded run of the replay suite (`tests/fixtures/runs/<shape>`) as the command reads its own runs.
pub(super) fn read_recorded(shape: &str, run: u64) -> RunRead {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs").join(shape);
    let mut fake = Fake::from_dir(&dir, "example/paddock");
    read_run(&mut Client::new(&mut fake, "https://gitea.invalid", "example/paddock", "t"), run).expect("a readable recording")
}

/// User decision 289: d-gtr9's act_runner stalls in a job's teardown (every step passed, the log ends at the container clean-up, the
/// server closes the job as failed minutes later). Run 9837, as the server answered: its one failed job is an infra fault, so the red
/// is worth its one rerun, as an upload timeout is. Run 9795 had the same stall beside a real failure (a Windows test): the stall is
/// infra, the other job is not, so that red is never rerun.
#[test]
fn a_teardown_stall_of_the_runner_is_an_infra_fault_that_is_rerunnable() {
    let stall = Fault::Infra(crate::ci_runs::infra::TEARDOWN_STALL_WHAT);
    let read = read_recorded("teardown-stall", 9837);
    assert_eq!(read.failed.len(), 1, "{:?}", read.failed);
    assert!(read.failed[0].name.starts_with("ui ("), "{:?}", read.failed);
    assert_eq!(read.failed[0].fault, stall);
    assert!(infra_only(&read, "pitcrew", &register()));

    let read = read_recorded("teardown-stall", 9795);
    let fault = |name: &str| read.failed.iter().find(|j| j.name == name).map(|j| j.fault.clone());
    assert_eq!(fault("paddock-dev (ubuntu-latest, 2/3)"), Some(stall), "{:?}", read.failed);
    assert_eq!(fault("paddock-dev (windows-latest)"), Some(Fault::Real), "{:?}", read.failed);
    assert!(
        !infra_only(&read, "pitcrew", &register()),
        "a real failure beside the stall is never rerun"
    );
}

/// User decision 393: run 10237's `app spotter (windows-latest)` lost its runner (no end line in its log, no result record, the server lists
/// the runner offline). Read through the fake runners API of the recording, the failed job is `infra: runner runner-3 lost`, so the red
/// is worth its one rerun; the same job with the runner online is an unknown red and never rerun.
#[test]
fn a_job_that_lost_its_runner_is_an_infra_fault_that_is_rerunnable() {
    let read = read_recorded("runner-lost", 10237);
    assert_eq!(read.failed.len(), 1, "{:?}", read.failed);
    assert_eq!(read.failed[0].name, "app spotter (windows-latest)");
    assert_eq!(read.failed[0].fault, Fault::RunnerLost("runner-3".into()));
    assert_eq!(read.failed[0].fault.to_string(), "infra: runner runner-3 lost");
    assert!(infra_only(&read, "spotter", &register()));
}

/// Positive control (ER-33): without the runners list (or with the runner online) the same recording is an unknown red: never rerun.
#[test]
fn a_job_cut_short_with_its_runner_unknown_is_never_rerun() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs/runner-lost");
    let mut fake = Fake::from_dir(&dir, "example/paddock");
    fake.remove_json("https://gitea.invalid/api/v1/admin/actions/runners?limit=50&page=1");
    let read = read_run(&mut Client::new(&mut fake, "https://gitea.invalid", "example/paddock", "t"), 10237).unwrap();
    let fault = &read.failed[0].fault;
    assert!(
        !fault.is_infra() && !fault.reruns_alone() && fault.next_step().is_none(),
        "{fault:?}"
    );
    assert!(!infra_only(&read, "spotter", &register()));
}

/// A list of runners that cannot be read leaves the red as it is, and the line of the red says what is not known and why.
#[test]
fn a_job_cut_short_says_when_the_runners_could_not_be_read() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs/runner-lost");
    let runners = "https://gitea.invalid/api/v1/admin/actions/runners?limit=50&page=1";
    let said = |answer: &dyn Fn(&mut Fake)| {
        let mut fake = Fake::from_dir(&dir, "example/paddock");
        answer(&mut fake);
        let read = read_run(&mut Client::new(&mut fake, "https://gitea.invalid", "example/paddock", "t"), 10237).unwrap();
        assert!(
            !read.failed[0].fault.is_infra() && !infra_only(&read, "spotter", &register()),
            "{:?}",
            read.failed
        );
        read.failed[0].error.clone()
    };
    let refused = said(&|f| f.error(runners, "HTTP 403: no right to read the runners"));
    assert!(refused.contains("whether its runner was lost is not known"), "{refused}");
    assert!(refused.contains("HTTP 403: no right to read the runners"), "{refused}");
    let gone = said(&|f| f.remove_json(runners));
    assert!(gone.contains("whether its runner was lost is not known"), "{gone}");
    // An answer without a list is no list without runners.
    let odd = said(&|f| f.json(runners, serde_json::json!({"total_count": 2})));
    assert!(odd.contains("whether its runner was lost is not known"), "{odd}");
}

#[test]
fn a_lost_runner_is_rerun_once_and_the_second_attempt_decides() {
    let lost = Fault::RunnerLost("win-1".into());
    let mut s = Script {
        sent: VecDeque::from([Sent::Yes { run: 61 }]),
        reads: VecDeque::from([
            read_of(61, 1, "failure", vec![failed("app (windows-latest)", lost.clone())], false),
            read_of(61, 2, "failure", vec![failed("app (windows-latest)", lost)], false),
        ]),
        ..Script::default()
    };
    let rows = go(&mut s, &["pitwall"]);
    // One failed job lost its runner: that job alone is rerun, once (the one rerun path of decisions 388 and 393).
    assert!(matches!(s.reruns.as_slice(), [(61, 1, Some(_))]), "{:?}", s.reruns);
    assert!(
        matches!(rows[0].verdict, Verdict::Red { .. }),
        "never a pass without the rerun passing: {:?}",
        rows[0]
    );
    assert!(
        rows[0].reran.as_deref().is_some_and(|w| w.contains("infra: runner win-1 lost")),
        "{:?}",
        rows[0].reran
    );
}

/// User decision 388, as the server answered: run 10149's `crate (ubuntu-latest, 1/3)` (its log ends `Job succeeded`, no failed step)
/// and run 10144's `app dyno (ubuntu-latest, e2e-1)` (no log, every step "failed" in the same second) are Gitea's state disagreeing with
/// the log: infra, so rule 54's one rerun applies to that job alone. Control: run 9795's Windows job, a failed step with a failure line
/// in its log, stays a real failure.
#[test]
fn a_recorded_gitea_state_mismatch_is_infra_and_a_real_failure_is_not() {
    let mismatch = Fault::Infra(crate::ci_runs::infra::STATE_MISMATCH_WHAT);
    for (shape, run, job) in [
        ("gitea-state-log-succeeded", 10149, "crate (ubuntu-latest, 1/3)"),
        ("gitea-state-no-log", 10144, "app dyno (ubuntu-latest, e2e-1)"),
    ] {
        let read = read_recorded(shape, run);
        assert_eq!(read.failed.len(), 1, "{run}: {:?}", read.failed);
        assert_eq!(read.failed[0].name, job, "{run}");
        assert_eq!(read.failed[0].fault, mismatch, "{run}: {:?}", read.failed);
        assert!(infra_only(&read, "pitcrew", &register()), "{run}");
    }
    let read = read_recorded("teardown-stall", 9795);
    let real = read
        .failed
        .iter()
        .find(|j| j.name == "paddock-dev (windows-latest)")
        .expect("the Windows job");
    assert_eq!(real.fault, Fault::Real, "a failed step with a failure line in its log is real");
}

/// Positive control: a green run in which no bundle job passed built nothing (an inactive app's plan job ends green); it is not green.
#[test]
fn a_green_run_that_built_no_bundle_is_not_measured_never_green() {
    let (read, _) = read_shape("green-without-bundle", 7005);
    match judge(&read, &real_target("pitcrew"), true, &register()) {
        Verdict::NotMeasured(why) => assert!(why.contains("no installer was built"), "{why}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_cancelled_run_is_not_measured() {
    let (read, _) = read_shape("cancelled", 7006);
    assert!(matches!(
        judge(&read, &real_target("pitcrew"), true, &register()),
        Verdict::NotMeasured(_)
    ));
}

#[test]
fn a_red_on_the_one_act_gate_test_reads_accepted_with_its_decision_and_when_it_ends() {
    let (read, _) = read_shape("accepted-red", 7007);
    assert_eq!(read.failed[0].tests.as_ref().map(Vec::len), Some(1), "{:?}", read.failed);
    match judge(&read, &real_target("pitcrew"), true, &register()) {
        Verdict::Accepted(why) => assert!(why.contains("decision 226") && why.contains("Pitcrew pipe train"), "{why}"),
        other => panic!("{other:?}"),
    }
    let empty = Register::parse("policy = \"p\"\nlast = [\"pitcrew\"]\n").unwrap();
    assert!(matches!(judge(&read, &real_target("pitcrew"), true, &empty), Verdict::Red { .. }));
    assert!(
        matches!(judge(&read, &real_target("dyno"), true, &register()), Verdict::Red { .. }),
        "another app"
    );
    // user decision 526: an accepted red has no review date, so it never reads OVERDUE however old it is
    match judge(&read, &real_target("pitcrew"), true, &register()) {
        Verdict::Accepted(why) => assert!(!why.contains("OVERDUE") && !why.contains("review"), "{why}"),
        other => panic!("{other:?}"),
    }
}

/// Positive control: the act-gate test beside another failing test, another test alone, or the name only in an error line of a log with
/// no nextest run are all red, never accepted.
#[test]
fn a_red_that_is_not_only_the_act_gate_test_stays_red() {
    for (shape, run) in [
        ("act-gate-and-another", 7009),
        ("other-test-red", 7010),
        ("act-gate-no-nextest", 7011),
    ] {
        let (read, _) = read_shape(shape, run);
        assert!(
            matches!(judge(&read, &real_target("pitcrew"), true, &register()), Verdict::Red { .. }),
            "{shape}: {:?}",
            read.failed
        );
    }
}

// ---- which apps, in which order ----

pub(super) fn target(app: &str, takes_gates: bool) -> (String, Target) {
    (
        app.to_string(),
        Target {
            app: app.to_string(),
            workflow: format!("{app}-release.yml"),
            takes_gates,
            takes_bundles: false,
            proof: bundle_only(),
            own_workflow: false,
        },
    )
}

/// A proof that asks only for a bundle job (the scripted runs below have no gates).
fn bundle_only() -> Proof {
    Proof {
        gates_jobs: Vec::new(),
        gates_legs: Vec::new(),
        bundle_legs: vec!["bundle (".to_string()],
    }
}

#[test]
fn the_reached_apps_are_dispatched_in_order_with_pitcrew_last_and_an_app_without_a_workflow_is_shown_skipped() {
    let release: BTreeMap<String, Target> = ["dyno", "pitcrew", "pitwall", "spotter"].iter().map(|a| target(a, true)).collect();
    let reached: BTreeSet<String> = ["pitcrew", "spotter", "debrief", "dyno"].iter().map(|s| s.to_string()).collect();
    let (targets, skipped) = select(&reached, &release, &register());
    assert_eq!(
        targets.iter().map(|t| t.app.as_str()).collect::<Vec<_>>(),
        ["dyno", "spotter", "pitcrew"]
    );
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].0, "debrief");
    assert!(skipped[0].1.contains("debrief-release.yml"), "{}", skipped[0].1);
    // Not reached: not dispatched.
    let (none, _) = select(&BTreeSet::new(), &release, &register());
    assert!(none.is_empty());
}

#[test]
fn the_planner_names_the_apps_and_a_whole_tree_plan_names_every_release_app() {
    let release: BTreeMap<String, Target> = ["dyno", "pitcrew"].iter().map(|a| target(a, true)).collect();
    let apps = json!({"all": false, "apps": ["dyno", "shell-demo"]});
    assert_eq!(
        reached_apps(&apps, &release),
        ["dyno", "shell-demo"].iter().map(|s| s.to_string()).collect()
    );
    let all = json!({"all": true, "apps": []});
    assert_eq!(
        reached_apps(&all, &release),
        ["dyno", "pitcrew"].iter().map(|s| s.to_string()).collect()
    );
    assert!(reached_apps(&json!({}), &release).is_empty());
}

#[test]
fn the_release_workflows_come_from_each_apps_declared_contract_and_the_five_are_found() {
    let release = release_workflows(&Checkout(repo_root())).unwrap();
    for app in ["dyno", "pitcrew", "pitwall", "spotter"] {
        assert!(release[app].takes_gates, "{app} takes gates");
        assert_eq!(release[app].workflow, format!("{app}-release.yml"));
    }
    assert_eq!(
        release["debrief"].workflow, "debrief.yml",
        "Debrief's contract declares its own workflow"
    );
    assert!(
        release["debrief"].takes_bundles && !release["debrief"].takes_gates,
        "debrief.yml takes bundles, not gates"
    );
    assert_eq!(
        release.keys().map(String::as_str).collect::<Vec<_>>(),
        ["debrief", "dyno", "pitcrew", "pitwall", "spotter"]
    );
    assert!(!release.contains_key("app"), "app-release.yml is the shared workflow, not an app");
    assert!(
        !release.contains_key("pacenotes") && !release.contains_key("sighter"),
        "no contract names a release workflow for them"
    );
}

#[test]
fn the_throwaway_is_named_by_the_train_its_tip_and_its_app_set() {
    let tip = "0123456789abcdef0123456789abcdef01234567";
    let set = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        throwaway_ref("train/2026-12-04-az", tip, &set(&["pitcrew", "dyno"])),
        "throwaway/rule54-2026-12-04-az-012345678-dyno_pitcrew",
        "the apps are sorted into the name"
    );
    assert_eq!(
        throwaway_ref("origin/train/x y", tip, &set(&["dyno"])),
        "throwaway/rule54-x-y-012345678-dyno"
    );
    assert_ne!(
        throwaway_ref("train/a", tip, &set(&["dyno"])),
        throwaway_ref("train/a", "f123456789abcdef0123456789abcdef01234567", &set(&["dyno"]))
    );
    // A run of other apps on the same tip never names (so never moves) the ref of an earlier run.
    assert_ne!(
        throwaway_ref("train/a", tip, &set(&["dyno"])),
        throwaway_ref("train/a", tip, &set(&["dyno", "pitcrew"]))
    );
    assert!(crate::ci_runs::trial::valid_branch(&throwaway_ref(
        "train/we!rd..name",
        tip,
        &set(&["dyno", "shell-demo"])
    )));
}

// ---- the active-apps file of the throwaway ----

#[test]
fn the_throwaway_file_makes_exactly_the_asked_apps_active_and_keeps_the_user_decision() {
    let original = crate::active_apps::TEST_FIXTURE.to_string();
    let apps: Vec<String> = ["dyno", "pitcrew"].iter().map(|s| s.to_string()).collect();
    let text = active_text(&original, &apps).unwrap();
    let set = crate::active_apps::ActiveApps::parse(&text).unwrap();
    assert_eq!(set.active, apps.iter().cloned().collect());
    assert_eq!(set.by, "user", "the approval stays as the user wrote it; nothing is approved here");
    assert!(
        active_text("active = []", &apps).is_err(),
        "a file the accessor refuses is refused, not rewritten"
    );
}

// ---- the throwaway commit, in a real repository ----

pub(super) fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = paddock_testkit::TestCommand::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "protocol.file.allow=always",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

pub(super) fn escaped(p: &Path) -> String {
    p.to_str().unwrap().replace('\\', "\\\\")
}

/// An origin and a working copy with the train's files: docs/ci-active-apps.toml (inactive), another docs file and a root file.
pub(super) fn template() -> PathBuf {
    paddock_testkit::git_fixture::template_with(
        "rule54",
        include_str!("tests.rs"),
        &[crate::active_apps::TEST_FIXTURE],
        |build, ready, inputs| {
            let [registry] = inputs else { unreachable!() };
            let origin = build.join("origin.git");
            let work = build.join("work");
            std::fs::create_dir_all(work.join("docs")).unwrap();
            git_in(build, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
            git_in(&work, &["init", "-q", "-b", "main"]);
            paddock_testkit::git_fixture::lf_only(&origin);
            paddock_testkit::git_fixture::lf_only(&work);
            git_in(&work, &["remote", "add", "origin", origin.to_str().unwrap()]);
            std::fs::write(work.join("docs/ci-active-apps.toml"), registry).unwrap();
            std::fs::write(work.join("docs/other.md"), "other\n").unwrap();
            std::fs::write(work.join("root.txt"), "root\n").unwrap();
            git_in(&work, &["add", "-A"]);
            git_in(&work, &["commit", "-q", "-m", "train tip"]);
            git_in(&work, &["push", "-q", "origin", "main"]);
            let cfg = work.join(".git").join("config");
            let text = std::fs::read_to_string(&cfg).unwrap();
            std::fs::write(&cfg, text.replace(&escaped(&origin), &escaped(&ready.join("origin.git")))).unwrap();
        },
    )
}

#[test]
fn the_throwaway_commit_is_the_tip_plus_one_change_to_the_active_file_and_is_pushed() {
    let t = template();
    let dir = tempfile::tempdir().unwrap();
    let (origin, work) = (dir.path().join("origin.git"), dir.path().join("work"));
    paddock_testkit::git_fixture::copy_tree(&t.join("origin.git"), &origin);
    paddock_testkit::git_fixture::copy_tree(&t.join("work"), &work);
    let cfg = work.join(".git").join("config");
    let text = std::fs::read_to_string(&cfg).unwrap();
    std::fs::write(&cfg, text.replace(&escaped(&t.join("origin.git")), &escaped(&origin))).unwrap();
    let tip = git_in(&work, &["rev-parse", "HEAD"]);
    let g = GitTrain::for_clone(work.clone(), origin.to_str().unwrap());
    let apps = vec!["dyno".to_string(), "pitcrew".to_string()];
    let git_ref = throwaway_ref("train/x", &tip, &apps);
    let head = make_throwaway(&g, "train/x", &tip, &git_ref, &apps).unwrap();
    assert_eq!(
        git_in(&origin, &["rev-parse", &format!("refs/heads/{git_ref}")]),
        head,
        "pushed to origin"
    );
    assert_eq!(git_in(&origin, &["rev-parse", &format!("{head}^")]), tip, "one commit on the tip");
    assert_eq!(
        git_in(&origin, &["diff", "--name-only", &tip, &head]),
        crate::active_apps::FILE,
        "only the active file changed"
    );
    let body = git_in(&origin, &["show", &format!("{head}:{}", crate::active_apps::FILE)]);
    assert_eq!(
        crate::active_apps::ActiveApps::parse(&body).unwrap().active,
        apps.iter().cloned().collect()
    );
    let message = git_in(&origin, &["log", "-1", "--format=%B", &head]);
    assert!(message.contains("Paddock-Rule54-Tip: ") && message.contains(&tip), "{message}");
}

/// 2026-12-18: `ci rule54 --train origin/<b> --dry-run` printed the old head c33636d35 for a branch already at b1ff00c316, because it read
/// the checkout's remote-tracking ref without fetching. The tip of `origin/<b>` is fetched from origin first.
#[test]
fn the_tip_of_an_origin_train_is_fetched_never_read_from_a_stale_tracking_ref() {
    let t = template();
    let dir = tempfile::tempdir().unwrap();
    let (origin, work) = (dir.path().join("origin.git"), dir.path().join("work"));
    paddock_testkit::git_fixture::copy_tree(&t.join("origin.git"), &origin);
    paddock_testkit::git_fixture::copy_tree(&t.join("work"), &work);
    let cfg = work.join(".git").join("config");
    let text = std::fs::read_to_string(&cfg).unwrap();
    std::fs::write(&cfg, text.replace(&escaped(&t.join("origin.git")), &escaped(&origin))).unwrap();
    let old = git_in(&work, &["rev-parse", "refs/remotes/origin/main"]);
    // origin moves on without this checkout seeing it: one commit on top, made in the bare repository itself.
    let tree = git_in(&origin, &["rev-parse", "main^{tree}"]);
    let new = git_in(&origin, &["commit-tree", &tree, "-p", "main", "-m", "a newer tip"]);
    git_in(&origin, &["update-ref", "refs/heads/main", &new]);
    assert_eq!(
        git_in(&work, &["rev-parse", "refs/remotes/origin/main"]),
        old,
        "control: the tracking ref is stale"
    );
    assert_eq!(train_tip(&work, "origin/main").unwrap(), new, "the tip origin has now");
    // A local ref is read as the checkout has it (nothing to fetch).
    assert_eq!(train_tip(&work, "main").unwrap(), old);
    assert!(train_tip(&work, "origin/no-such-branch").is_err());
}

// ---- the run of the whole command, with scripted ports ----

#[derive(Default)]
pub(super) struct Script {
    pub(super) dispatched: Vec<(String, bool)>,
    pub(super) sent: VecDeque<Sent>,
    pub(super) reads: VecDeque<RunRead>,
    pub(super) waits: VecDeque<Waited>,
    pub(super) reruns: Vec<(u64, u64, Option<u64>)>,
    pub(super) rerun_fails: bool,
    pub(super) calls: usize,
    /// Every dispatch and wait in the order made: `dispatch <app>`, `wait <run>`.
    pub(super) order: Vec<String>,
    /// The scripted monotonic clock: a wait that ends unfinished uses all the time it was given.
    pub(super) clock: std::time::Duration,
    /// The time each wait was given.
    pub(super) given: Vec<std::time::Duration>,
    /// The tokens of the dispatches whose run is not listed yet, with the search that finds it (`None`: none does).
    pub(super) late: Vec<(String, Option<usize>)>,
    /// The searches so far.
    pub(super) searches: usize,
}

/// The `--max` the scripted runs are given.
pub(super) const MAX: std::time::Duration = std::time::Duration::from_secs(3 * 3600);

impl Ports for Script {
    fn dispatch(&mut self, t: &Target, _git_ref: &str, gates: bool) -> Posted {
        self.calls += 1;
        self.dispatched.push((t.app.clone(), gates));
        self.order.push(format!("dispatch {}", t.app));
        let token = |id: String, doubt: Option<String>| {
            Posted::Sent(Token {
                workflow: t.workflow.clone(),
                id,
                doubt,
            })
        };
        match self.sent.pop_front().expect("a scripted dispatch") {
            Sent::Yes { run } => token(run.to_string(), None),
            // "never": it is never listed. Else its answer got lost, and there may be no run.
            Sent::Lost(why) => token(t.app.clone(), (why != "never").then_some(why)),
            Sent::Busy(why) => Posted::Busy(why),
            Sent::Refused { why, measured } => Posted::Refused { why, measured },
        }
    }
    fn find(&mut self, wanted: &[Token], enough: Enough) -> Result<FoundRuns, String> {
        self.calls += 1;
        self.searches += 1;
        self.order.push(format!("find {}", wanted.len()));
        let mut found = FoundRuns::new();
        for t in wanted {
            let late = self.late.iter().find(|(id, _)| *id == t.id).map_or(Some(0), |(_, search)| *search);
            if let Ok(run) = t.id.parse::<u64>()
                && late.is_some_and(|search| search < self.searches)
            {
                found.insert(t.id.clone(), Ok(run));
            }
        }
        let over = match enough {
            Enough::All if found.len() == wanted.len() => self.clock,
            Enough::All => self.clock + crate::wait::UNUSUAL_AFTER,
            Enough::One if !found.is_empty() => self.clock,
            Enough::One => MAX,
        };
        self.clock = over.min(MAX);
        Ok(found)
    }
    fn wait(&mut self, run: u64, within: std::time::Duration) -> Waited {
        self.calls += 1;
        self.order.push(format!("wait {run}"));
        self.given.push(within);
        let w = self.waits.pop_front().unwrap_or(Waited::Finished);
        if matches!(w, Waited::Unfinished(_)) {
            self.clock += within;
        }
        w
    }
    fn elapsed(&mut self) -> std::time::Duration {
        self.clock
    }
    fn read(&mut self, _run: u64) -> Result<RunRead, String> {
        self.calls += 1;
        Ok(self.reads.pop_front().expect("a scripted read"))
    }
    fn rerun_failed(&mut self, run: u64, after: u64, job: Option<u64>) -> Result<(), String> {
        self.calls += 1;
        self.reruns.push((run, after, job));
        if self.rerun_fails {
            Err("the server refused".into())
        } else {
            Ok(())
        }
    }
}

fn read_of(run: u64, attempt: u64, conclusion: &str, failed: Vec<FailedJob>, bundle: bool) -> RunRead {
    RunRead {
        run,
        attempt,
        conclusion: conclusion.into(),
        failed,
        unread: 0,
        unsettled: Vec::new(),
        passed: if bundle {
            vec!["bundle (macos-latest)".to_string()]
        } else {
            Vec::new()
        },
    }
}

fn failed(name: &str, fault: Fault) -> FailedJob {
    FailedJob {
        id: 7,
        name: name.into(),
        steps: vec!["Run actions/upload-artifact@v4".into()],
        fault,
        error: "boom".into(),
        tests: None,
        sole_nextest: false,
        flaky: false,
    }
}

const INFRA: Fault = Fault::Infra("upload timed out");

fn targets(apps: &[&str]) -> Vec<Target> {
    apps.iter().map(|a| target(a, true).1).collect()
}

fn go(script: &mut Script, apps: &[&str]) -> Vec<Row> {
    let mut log = Vec::new();
    execute(&targets(apps), "throwaway/rule54-x-abc", true, MAX, script, &register(), &mut log)
}

#[test]
fn every_app_is_dispatched_waited_and_read_in_order_one_at_a_time_and_a_green_run_costs_no_extra_call() {
    let mut s = Script {
        sent: VecDeque::from([Sent::Yes { run: 11 }, Sent::Yes { run: 12 }]),
        reads: VecDeque::from([read_of(11, 1, "success", vec![], true), read_of(12, 1, "success", vec![], true)]),
        ..Script::default()
    };
    let rows = go(&mut s, &["dyno", "pitcrew"]);
    assert_eq!(s.dispatched, [("dyno".to_string(), true), ("pitcrew".to_string(), true)]);
    assert_eq!(
        rows.iter().map(|r| r.run).collect::<Vec<_>>(),
        [Some(11), Some(12)],
        "the run ids are held"
    );
    assert!(rows.iter().all(|r| r.verdict == Verdict::Green && r.reran.is_none()));
    // Budget (rule 85): one search for all, and per app one dispatch, one wait, one read; no rerun, no extra look.
    assert_eq!(s.calls, 7);
    assert_eq!(exit_of(&rows), Exit::Ok);
    assert_eq!(rows[0].line(), "dyno: green [run 11]");
}

#[test]
fn every_reached_app_is_dispatched_before_the_first_wait_and_each_held_run_is_then_waited_on() {
    // User decision 381 (WP-A): the release runs of one train run at once (one integration branch, ER-24), so the slowest app, not
    // the sum, sets the time. Each run id is held from its dispatch and waited on through it (ER-51).
    let mut s = Script {
        sent: VecDeque::from([Sent::Yes { run: 31 }, Sent::Yes { run: 32 }, Sent::Yes { run: 33 }]),
        reads: VecDeque::from([
            read_of(31, 1, "success", vec![], true),
            read_of(32, 1, "success", vec![], true),
            read_of(33, 1, "success", vec![], true),
        ]),
        ..Script::default()
    };
    let rows = go(&mut s, &["dyno", "spotter", "pitcrew"]);
    assert_eq!(
        s.order,
        [
            "dispatch dyno",
            "dispatch spotter",
            "dispatch pitcrew",
            "find 3",
            "wait 31",
            "wait 32",
            "wait 33"
        ],
        "all dispatched (in the declared order, Pitcrew last) before any wait"
    );
    assert_eq!(rows.iter().map(|r| r.run).collect::<Vec<_>>(), [Some(31), Some(32), Some(33)]);
    assert!(rows.iter().all(|r| r.verdict == Verdict::Green));
    assert_eq!(s.calls, 10, "one search, and per app one dispatch, one wait, one read (rule 85)");
}

/// A run that the server doesn't list holds up no other: the others are waited for and judged first, then it is looked for again until the one
/// end of the command.
#[test]
fn a_run_that_nobody_finds_blocks_no_other_app() {
    let green = |runs: &[u64]| {
        runs.iter()
            .map(|r| read_of(*r, 1, "success", vec![], true))
            .collect::<VecDeque<_>>()
    };
    let mut s = Script {
        sent: VecDeque::from([Sent::Lost("never".into()), Sent::Yes { run: 3 }]),
        reads: green(&[3]),
        ..Script::default()
    };
    let rows = go(&mut s, &["dyno", "pitcrew"]);
    assert_eq!(s.order, ["dispatch dyno", "dispatch pitcrew", "find 2", "wait 3", "find 1"]);
    assert_eq!(rows[1].verdict, Verdict::Green);
    let line = rows[0].line();
    assert!(
        line.contains("dispatch id dyno was not found") && line.contains("do not dispatch it again"),
        "{line}"
    );
    assert_eq!(s.given, [MAX - crate::wait::UNUSUAL_AFTER], "what is left of the one --max");
    assert_eq!(s.clock, MAX);
    // One that is listed late still counts, and another late one is looked for after it.
    let mut s = Script {
        sent: VecDeque::from([Sent::Yes { run: 1 }, Sent::Yes { run: 2 }, Sent::Yes { run: 3 }]),
        reads: green(&[3, 1, 2]),
        late: vec![("1".into(), Some(1)), ("2".into(), Some(2))],
        ..Script::default()
    };
    let rows = go(&mut s, &["dyno", "spotter", "pitcrew"]);
    assert_eq!(s.order[3..], ["find 3", "wait 3", "find 2", "wait 1", "find 1", "wait 2"]);
    assert!(rows.iter().all(|r| r.verdict == Verdict::Green), "{rows:?}");
    // Where only an answer got lost there may be no run at all: some minutes are enough, and nothing is sent again.
    let mut s = Script {
        sent: VecDeque::from([Sent::Lost("HTTP 502".into()), Sent::Yes { run: 3 }]),
        reads: green(&[3]),
        ..Script::default()
    };
    let rows = go(&mut s, &["dyno", "pitcrew"]);
    assert_eq!(s.clock, crate::wait::UNUSUAL_AFTER * 2, "{:?}", s.order);
    assert_eq!(s.dispatched.len(), 2);
    let line = rows[0].line();
    assert!(line.contains("whether it was sent is not known (HTTP 502)"), "{line}");
}

#[test]
fn three_stalled_runs_end_at_one_max_not_three() {
    // Coordinator on WP-A: `--max` is one deadline for the whole parallel wait. The first stalled run uses it all; the others are not
    // waited on again (they are not measured at once), so the command ends at max, never at apps x max.
    let mut s = Script {
        sent: VecDeque::from([Sent::Yes { run: 41 }, Sent::Yes { run: 42 }, Sent::Yes { run: 43 }]),
        waits: VecDeque::from([
            Waited::Unfinished("in_progress".into()),
            Waited::Unfinished("in_progress".into()),
            Waited::Unfinished("in_progress".into()),
        ]),
        ..Script::default()
    };
    let rows = go(&mut s, &["dyno", "spotter", "pitcrew"]);
    assert_eq!(s.clock, MAX, "the whole wait took one --max");
    assert_eq!(s.given, [MAX], "only the first wait had time left");
    assert!(rows.iter().all(|r| matches!(r.verdict, Verdict::NotMeasured(_))), "{rows:?}");
    assert!(rows[1].line().contains("did not finish within --max"), "{}", rows[1].line());
    // Positive control: a run that finishes leaves the rest of the time to the next one.
    let mut s = Script {
        sent: VecDeque::from([Sent::Yes { run: 51 }, Sent::Yes { run: 52 }]),
        reads: VecDeque::from([read_of(51, 1, "success", vec![], true)]),
        waits: VecDeque::from([Waited::Finished, Waited::Unfinished("in_progress".into())]),
        ..Script::default()
    };
    let rows = go(&mut s, &["dyno", "pitcrew"]);
    assert_eq!(s.given, [MAX, MAX]);
    assert_eq!(rows[0].verdict, Verdict::Green);
}

#[test]
fn an_app_without_a_gates_input_is_dispatched_without_gates() {
    let mut s = Script {
        sent: VecDeque::from([Sent::Yes { run: 1 }]),
        reads: VecDeque::from([read_of(1, 1, "success", vec![], true)]),
        ..Script::default()
    };
    let t = vec![Target {
        app: "shell-demo".into(),
        workflow: "shell-demo-release.yml".into(),
        takes_gates: false,
        takes_bundles: false,
        proof: bundle_only(),
        own_workflow: false,
    }];
    execute(&t, "throwaway/x", true, MAX, &mut s, &register(), &mut Vec::new());
    assert_eq!(s.dispatched, [("shell-demo".to_string(), false)]);
}

#[test]
fn an_infra_fault_is_rerun_once_and_the_second_attempt_decides() {
    let mut s = Script {
        sent: VecDeque::from([Sent::Yes { run: 21 }]),
        reads: VecDeque::from([
            read_of(21, 1, "failure", vec![failed("bundle", INFRA)], false),
            read_of(21, 2, "success", vec![], true),
        ]),
        ..Script::default()
    };
    let rows = go(&mut s, &["pitwall"]);
    assert_eq!(s.reruns, [(21, 1, None)], "the failed jobs of that run, after attempt 1");
    assert_eq!(rows[0].verdict, Verdict::Green);
    assert!(rows[0].reran.is_some(), "the line says it was rerun: {}", rows[0].line());
}

/// User decision 388: one job whose Gitea state disagrees with its log is rerun alone (Gitea's per-job endpoint), not every failed job.
#[test]
fn a_state_mismatch_reruns_that_job_alone_once() {
    let mismatch = Fault::Infra(crate::ci_runs::infra::STATE_MISMATCH_WHAT);
    let mut s = Script {
        sent: VecDeque::from([Sent::Yes { run: 21 }]),
        reads: VecDeque::from([
            read_of(
                21,
                1,
                "failure",
                vec![failed("app dyno (ubuntu-latest, e2e-1)", mismatch.clone())],
                false,
            ),
            read_of(21, 2, "success", vec![], true),
        ]),
        ..Script::default()
    };
    let rows = go(&mut s, &["pitwall"]);
    assert_eq!(s.reruns, [(21, 1, Some(7))], "job 7 alone, after attempt 1");
    assert_eq!(rows[0].verdict, Verdict::Green);
    // Control: the mismatch beside another infra fault reruns the run's failed jobs, as before.
    let mut s = Script {
        sent: VecDeque::from([Sent::Yes { run: 22 }]),
        reads: VecDeque::from([
            read_of(22, 1, "failure", vec![failed("a", mismatch), failed("bundle", INFRA)], false),
            read_of(22, 2, "success", vec![], true),
        ]),
        ..Script::default()
    };
    go(&mut s, &["pitwall"]);
    assert_eq!(s.reruns, [(22, 1, None)]);
}

#[test]
fn an_infra_fault_that_fails_again_is_red_after_one_rerun_never_two() {
    let mut s = Script {
        sent: VecDeque::from([Sent::Yes { run: 31 }]),
        reads: VecDeque::from([
            read_of(31, 1, "failure", vec![failed("bundle", INFRA)], false),
            read_of(31, 2, "failure", vec![failed("bundle", INFRA)], false),
        ]),
        ..Script::default()
    };
    let rows = go(&mut s, &["pitwall"]);
    assert_eq!(s.reruns.len(), 1);
    assert!(matches!(rows[0].verdict, Verdict::Red { .. }), "{:?}", rows[0]);
    assert_eq!(exit_of(&rows), Exit::Findings);
}

/// Positive control (ER-33): a red the classifier does not recognise is never rerun and never reported green.
#[test]
fn an_unclassified_red_is_never_rerun_and_never_green() {
    let mut s = Script {
        sent: VecDeque::from([Sent::Yes { run: 41 }]),
        reads: VecDeque::from([read_of(
            41,
            1,
            "failure",
            vec![failed("bundle (windows-latest)", Fault::Real)],
            false,
        )]),
        ..Script::default()
    };
    let rows = go(&mut s, &["spotter"]);
    assert!(s.reruns.is_empty());
    assert!(matches!(rows[0].verdict, Verdict::Red { .. }));
    assert_ne!(exit_of(&rows), Exit::Ok);
    // One infra job beside a real one: still real.
    let mut s = Script {
        sent: VecDeque::from([Sent::Yes { run: 42 }]),
        reads: VecDeque::from([read_of(42, 1, "failure", vec![failed("a", INFRA), failed("b", Fault::Real)], false)]),
        ..Script::default()
    };
    let rows = go(&mut s, &["spotter"]);
    assert!(s.reruns.is_empty(), "a mixed failure is not an infra fault");
    assert!(matches!(rows[0].verdict, Verdict::Red { .. }));
}

#[test]
fn a_rerun_that_cannot_start_is_not_measured_and_an_unfinished_wait_is_not_measured() {
    let mut s = Script {
        sent: VecDeque::from([Sent::Yes { run: 51 }]),
        reads: VecDeque::from([read_of(51, 1, "failure", vec![failed("bundle", INFRA)], false)]),
        rerun_fails: true,
        ..Script::default()
    };
    let rows = go(&mut s, &["dyno"]);
    assert!(
        matches!(&rows[0].verdict, Verdict::NotMeasured(w) if w.contains("rerun could not be started")),
        "{:?}",
        rows[0]
    );
    let mut s = Script {
        sent: VecDeque::from([Sent::Yes { run: 52 }]),
        waits: VecDeque::from([Waited::Unfinished("run 52 is in_progress after 3h (--max)".into())]),
        ..Script::default()
    };
    let rows = go(&mut s, &["dyno"]);
    assert!(
        matches!(&rows[0].verdict, Verdict::NotMeasured(w) if w.contains("did not finish")),
        "{:?}",
        rows[0]
    );
    assert_eq!(exit_of(&rows), Exit::NotMeasured);
}

#[test]
fn a_dispatch_that_did_not_start_a_known_run_is_not_measured_and_the_next_app_still_runs() {
    let mut s = Script {
        sent: VecDeque::from([
            Sent::Busy("run 9 holds the Mac runner".into()),
            Sent::Lost("never".into()),
            Sent::Refused {
                why: "guard".into(),
                measured: false,
            },
            Sent::Yes { run: 3 },
        ]),
        reads: VecDeque::from([read_of(3, 1, "success", vec![], true)]),
        ..Script::default()
    };
    let rows = go(&mut s, &["a", "b", "c", "d"]);
    let words: Vec<&str> = rows.iter().map(Row::word).collect();
    assert_eq!(words, ["not measured", "not measured", "not measured", "green"]);
    assert!(rows[1].line().contains("do not dispatch it again"), "{}", rows[1].line());
    assert_eq!(exit_of(&rows), Exit::PerhapsDone, "the landing must not send that app again");
}

#[test]
fn the_exit_is_red_before_not_measured_before_ok_and_skipped_and_accepted_pass() {
    let row = |v: Verdict| Row::new("a", None, v);
    let red = row(Verdict::Red {
        job: "j".into(),
        error: "e".into(),
    });
    let nm = row(Verdict::NotMeasured("w".into()));
    let ok = [
        row(Verdict::Green),
        row(Verdict::Accepted("a".into())),
        row(Verdict::Skipped("s".into())),
    ];
    assert_eq!(exit_of(&ok), Exit::Ok);
    assert_eq!(exit_of(&[ok[0].clone(), nm.clone()]), Exit::NotMeasured);
    let lost = row(Verdict::PerhapsSent("l".into()));
    assert_eq!(exit_of(&[nm.clone(), lost.clone()]), Exit::PerhapsDone);
    assert_eq!(exit_of(&[lost, red.clone()]), Exit::Findings);
    assert_eq!(exit_of(&[nm, red]), Exit::Findings);
    assert_eq!(exit_of(&[]), Exit::Ok);
}

// ---- the rerun call and the dry run ----

#[derive(Default)]
struct FakeClock(std::time::Duration);
impl crate::wait::Clock for FakeClock {
    fn elapsed(&self) -> std::time::Duration {
        self.0
    }
    fn sleep(&mut self, d: std::time::Duration) {
        self.0 += d;
    }
}

/// The real searches and waits of the command: the first search is over after some minutes, everything else with the command, and nothing
/// begins its `--max` anew.
#[test]
fn the_real_search_and_wait_end_with_the_command() {
    use crate::ci_runs::rule54::real::HttpPorts;
    let at = |step: &dyn Fn(&mut HttpPorts<'_>)| {
        let mut fake = Fake::default();
        fake.json(
            "https://gitea.invalid/api/v1/repos/example/paddock/actions/runs?event=workflow_dispatch&limit=50&page=1",
            json!({"total_count": 0, "workflow_runs": []}),
        );
        fake.json(
            "https://gitea.invalid/api/v1/repos/example/paddock/actions/runs/77",
            json!({"id": 77, "status": "in_progress", "conclusion": "", "run_attempt": 1, "path": "dyno-release.yml@refs/heads/x"}),
        );
        let mut clock = FakeClock(MAX / 3);
        step(&mut HttpPorts {
            http: &mut fake,
            server: "https://gitea.invalid",
            repo: "example/paddock",
            token: "t",
            root: Path::new("."),
            clock: &mut clock,
            until: Until::test(MAX),
            record: None,
        });
        clock.0
    };
    let wanted = [Token {
        workflow: "dyno-release.yml".into(),
        id: "0123456789abcdef.full".into(),
        doubt: None,
    }];
    let find = |enough| at(&|p| assert!(p.find(&wanted, enough).unwrap().is_empty()));
    assert_eq!(find(Enough::All), MAX / 3 + crate::wait::UNUSUAL_AFTER);
    assert_eq!(find(Enough::One), MAX);
    let wait = |within| at(&|p| assert!(matches!(p.wait(77, within), Waited::Unfinished(_))));
    assert_eq!(wait(MAX / 3), MAX / 3 * 2);
    assert_eq!(wait(MAX * 9), MAX);
}

/// A server that shows the next attempt from the look `shows` on, and gives `answer` to the question for the rerun.
struct Reruns {
    answer: Result<(), &'static str>,
    shows: Option<usize>,
    asked: usize,
    looks: usize,
}

impl crate::http::Http for Reruns {
    fn get_json(&mut self, _url: &str, _token: &str) -> Result<serde_json::Value, String> {
        self.looks += 1;
        let attempt = if self.shows.is_some_and(|at| self.looks >= at) { 2 } else { 1 };
        Ok(json!({"id": 77, "status": "queued", "conclusion": "", "run_attempt": attempt, "path": "ci.yml@refs/heads/x"}))
    }
    fn post_json(&mut self, _url: &str, _token: &str, _body: &serde_json::Value) -> Result<serde_json::Value, String> {
        self.asked += 1;
        self.answer.map(|()| json!(null)).map_err(str::to_string)
    }
}

/// The new attempt is looked for until the command's one last moment, however much of it was used before; a rerun is asked for once.
#[test]
fn a_rerun_is_seen_whenever_it_starts_until_the_commands_last_moment() {
    const LOST: &str = "curl exited with exit status: 52: Empty reply from server";
    const END: std::time::Duration = std::time::Duration::from_secs(60);
    let go = |answer, shows, begun: u64, until| {
        let mut http = Reruns {
            answer,
            shows,
            asked: 0,
            looks: 0,
        };
        let mut clock = FakeClock(std::time::Duration::from_secs(begun));
        let r = rerun_failed_jobs(&mut http, "s", "o/r", "t", 77, 1, None, &mut clock, Until::test(until));
        assert_eq!(http.asked, 1, "asked for once");
        (r, clock.0.as_secs(), http.looks)
    };
    assert_eq!(go(Ok(()), Some(1), 0, END), (Ok(()), 0, 1), "at once");
    // In a minute there are 44 looks, the last one at its end.
    let (r, at, _) = go(Ok(()), Some(43), 0, END);
    assert!(r.is_ok() && (57..60).contains(&at), "just before the end: {at}");
    assert_eq!(go(Ok(()), Some(44), 0, END), (Ok(()), 60, 44), "at the end");
    let (r, at, _) = go(Ok(()), Some(45), 0, END);
    assert!(
        r.unwrap_err().contains("did not show it within 1m") && at == 60,
        "just after the end"
    );
    assert_eq!(go(Ok(()), Some(45), 0, END * 10).0, Ok(()), "with ten times the time");
    let (r, at, _) = go(Ok(()), None, 20, END);
    assert!(
        r.unwrap_err().contains("within 40s") && at == 60,
        "never, and 20 s were used before"
    );
    // The answer got lost: it may have started, and some minutes are enough to see it.
    assert_eq!(go(Err(LOST), Some(3), 0, MAX).0, Ok(()));
    let (r, at, _) = go(Err(LOST), None, 0, MAX);
    let e = r.unwrap_err();
    assert!(e.contains("is not known") && e.contains("Empty reply"), "{e}");
    assert_eq!(at, crate::wait::UNUSUAL_AFTER.as_secs());
    // A clear no is one.
    let (r, _, looks) = go(
        Err("curl exited with exit status: 22: The requested URL returned error: 409"),
        Some(1),
        0,
        END,
    );
    assert!(r.is_err() && looks == 0);
}

#[test]
fn the_rerun_posts_to_that_runs_own_rerun_failed_jobs_url_only() {
    use crate::ci_runs::rule54::real::HttpPorts;
    // The posted URL is the one rule 3 (i) names; the attempt probe then reads the run.
    let mut fake = Fake::default();
    fake.json(
        "https://gitea.invalid/api/v1/repos/example/paddock/actions/runs/77",
        json!({"id": 77, "status": "queued", "conclusion": "", "run_attempt": 2, "path": "dyno-release.yml@refs/heads/x"}),
    );
    let mut ports = HttpPorts {
        http: &mut fake,
        server: "https://gitea.invalid",
        repo: "example/paddock",
        token: "t",
        root: Path::new("."),
        clock: &mut FakeClock::default(),
        until: Until::test(MAX),
        record: None,
    };
    ports.rerun_failed(77, 1, None).unwrap();
    // One job alone: Gitea's per-job rerun of that run (user decision 388).
    ports.rerun_failed(77, 1, Some(4242)).unwrap();
    assert_eq!(
        fake.posted(),
        [
            "POST https://gitea.invalid/api/v1/repos/example/paddock/actions/runs/77/rerun-failed-jobs",
            "POST https://gitea.invalid/api/v1/repos/example/paddock/actions/runs/77/jobs/4242/rerun"
        ]
    );
}

pub(super) fn cli(args: &[&str]) -> (i32, String, String) {
    let mut full: Vec<String> = ["ci", "rule54", "--root"].iter().map(|s| s.to_string()).collect();
    full.push(repo_root().to_str().unwrap().to_string());
    full.extend(args.iter().map(|s| s.to_string()));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = crate::run(&full, &mut out, &mut err);
    (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

#[test]
fn the_dry_run_prints_the_plan_in_order_pushes_and_dispatches_nothing_and_needs_no_token() {
    let (code, out, err) = cli(&["--train", "HEAD", "--apps", "pitcrew,dyno,debrief", "--dry-run"]);
    assert_eq!(code, 0, "{err}{out}");
    let (dyno, pitcrew) = (out.find("1. debrief").expect(&out), out.find("3. pitcrew").expect(&out));
    assert!(out.contains("2. dyno"), "{out}");
    assert!(dyno < pitcrew, "Pitcrew is last: {out}");
    assert!(out.contains("throwaway/rule54-HEAD-") || out.contains("throwaway/rule54-"), "{out}");
    assert!(
        out.contains("debrief.yml"),
        "Debrief is a target through its declared workflow: {out}"
    );
    let (code, out2, _) = cli(&["--train", "HEAD", "--apps", "pacenotes", "--dry-run"]);
    assert_eq!(code, 0);
    assert!(
        out2.contains("pacenotes: skipped"),
        "an app without a release workflow is shown: {out2}"
    );
    assert!(out.contains("gates=true"), "{out}");
    assert!(out.contains("dry run: nothing was pushed or dispatched"), "{out}");
}

/// At a real commit whose active-apps file names dyno: the active product is planned with its gates on (no counting run exists for
/// this commit).
#[test]
fn at_a_tip_with_an_active_product_the_command_keeps_its_gates_on() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    paddock_testkit::git_fixture::copy_tree(&template().join("work"), &work);
    for file in [
        "apps/dyno/paddock.ci.json",
        ".gitea/workflows/dyno-release.yml",
        "docs/ci-rule54.toml",
    ] {
        std::fs::create_dir_all(work.join(file).parent().unwrap()).unwrap();
        std::fs::copy(source_path(file), work.join(file)).unwrap();
    }
    let active = active_text(crate::active_apps::TEST_FIXTURE, &["dyno".to_string()]).unwrap();
    std::fs::write(work.join(crate::active_apps::FILE), active).unwrap();
    git_in(&work, &["add", "-A"]);
    git_in(&work, &["commit", "-q", "-m", "dyno is active"]);
    let plan = |app: &str| {
        let args = [
            "ci",
            "rule54",
            "--root",
            work.to_str().unwrap(),
            "--train",
            "HEAD",
            "--apps",
            app,
            "--dry-run",
        ];
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = crate::run(&args.map(String::from), &mut out, &mut err);
        assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
        String::from_utf8(out).unwrap()
    };
    let product = plan("dyno");
    assert!(product.contains("dyno-release.yml gates=true"), "{product}");
}

/// Run 9840: Debrief was dispatched with no inputs, its plan never set `full`, and every bundle job skipped. A declared `bundles` input
/// is always sent as true (the installers are what rule 54 measures); `gates` only where declared.
#[test]
fn a_declared_bundles_input_is_sent_true_and_a_gates_input_only_where_declared() {
    let t = |takes_gates, takes_bundles| Target {
        app: "x".into(),
        workflow: "x.yml".into(),
        takes_gates,
        takes_bundles,
        proof: Proof::default(),
        own_workflow: false,
    };
    let pair = |k: &str, v: &str| (k.to_string(), v.to_string());
    assert_eq!(dispatch_inputs(&t(false, true), true), [pair("bundles", "true")]);
    assert_eq!(dispatch_inputs(&t(false, true), false), [pair("bundles", "true")]);
    assert_eq!(dispatch_inputs(&t(true, false), false), [pair("gates", "false")]);
    assert_eq!(
        dispatch_inputs(&t(true, true), true),
        [pair("gates", "true"), pair("bundles", "true")]
    );
    assert!(dispatch_inputs(&t(false, false), true).is_empty());
}

#[test]
fn the_dry_run_shows_debrief_with_bundles_true() {
    let (code, out, err) = cli(&["--train", "HEAD", "--apps", "debrief", "--dry-run"]);
    assert_eq!(code, 0, "{err}{out}");
    assert!(out.contains("bundles=true"), "{out}");
    assert!(!out.contains("debrief.yml (no"), "{out}");
}

#[test]
fn bad_arguments_are_refused_before_anything_runs() {
    let (code, _, err) = cli(&["--train", "HEAD", "--apps", "not-an-app", "--dry-run"]);
    assert_eq!(code, Exit::Usage.code(), "{err}");
    assert!(err.contains("not an app"), "{err}");
    let (code, _, err) = cli(&["--train", "no-such-ref-anywhere", "--apps", "dyno", "--dry-run"]);
    assert_eq!(code, Exit::Failure.code(), "{err}");
    assert!(err.contains("cannot be read"), "{err}");
    let (code, _, _) = cli(&["--train", "HEAD", "--apps", "dyno", "--all"]);
    assert_eq!(code, Exit::Usage.code());
    let (code, _, err) = cli(&["--train", "HEAD", "--apps", "dyno", "--max", "0s", "--dry-run"]);
    assert_eq!(code, Exit::Usage.code(), "{err}");
}

// ---- the record for landing-held ----

pub(super) fn row(app: &str, v: Verdict) -> Row {
    let mut r = Row::new(app, None, v);
    r.gates = true;
    r
}

pub(super) fn required(apps: &[&str]) -> BTreeSet<String> {
    apps.iter().map(|a| a.to_string()).collect()
}

/// A history with no earlier tip: the tip's own record is all there is.
pub(super) fn no_history() -> History<'static> {
    History {
        earlier: Vec::new(),
        tested: BTreeSet::new(),
        between: &|_, _| Err("no earlier tip".into()),
        presence: &|_| paddock_proc::Presence::Running,
        finished: &|_, run, gates| record::Entry {
            verdict: "not measured".into(),
            run: Some(run),
            gates,
        },
    }
}

/// User decision 738: a stopped `ci rule54` left `<sha>.running.json` (and its `.lock`), so `landing-held` read the tip as not held for
/// ever. The running record names its owner (pid and start time, rule 53): while the owner runs it is a run still going; once the owner
/// is proven gone, the runs it dispatched are read from the server. The file is never deleted by the reader.
#[test]
fn a_running_record_whose_owner_is_gone_is_read_from_the_dispatched_runs_and_a_live_one_is_still_going() {
    use paddock_proc::{Presence, ProcessId, StartTime};
    use record::Rule54State as S;
    let dir = tempfile::tempdir().unwrap();
    let release: BTreeMap<String, Target> = ["dyno", "pitcrew"].iter().map(|a| (a.to_string(), real_target(a))).collect();
    let plan = || Ok(json!({"all": false, "apps": ["dyno", "pitcrew"]}));
    let owner = ProcessId::new(4242, StartTime::from_micros(7));
    record::start_owned(dir.path(), TIP, &["dyno".to_string(), "pitcrew".to_string()], owner).unwrap();
    record::dispatched(dir.path(), TIP, "dyno", 501, true).unwrap();
    record::dispatched(dir.path(), TIP, "pitcrew", 502, true).unwrap();
    let asked_cell = std::cell::RefCell::new(Vec::new());
    let asked = &asked_cell;
    let server = |verdict: &'static str| {
        move |t: &Target, run: u64, gates: bool| {
            asked.borrow_mut().push((t.app.clone(), run));
            record::Entry {
                verdict: verdict.into(),
                run: Some(run),
                gates,
            }
        }
    };
    let with = |presence: &dyn Fn(ProcessId) -> Presence, finished: &dyn Fn(&Target, u64, bool) -> record::Entry| {
        let h = History {
            presence,
            finished,
            ..no_history()
        };
        landing_state_with(dir.path(), TIP, &release, plan(), &h)
    };
    let green = server("green");
    let alive = with(&|id| if id == owner { Presence::Running } else { Presence::Gone }, &green);
    assert!(matches!(&alive, S::NotHeld(w) if w.contains("still going")), "{alive:?}");
    assert!(asked.borrow().is_empty(), "a live run's runs are its own to read");
    let unknown = with(&|_| Presence::Unknown, &green);
    assert!(
        matches!(&unknown, S::NotHeld(w) if w.contains("still going")),
        "an owner that cannot be looked at runs: {unknown:?}"
    );
    assert_eq!(
        with(&|_| Presence::Gone, &green),
        S::Green,
        "the stopped run's runs, read from the server"
    );
    assert_eq!(*asked.borrow(), vec![("dyno".to_string(), 501), ("pitcrew".to_string(), 502)]);
    let red = server("red");
    assert!(matches!(with(&|_| Presence::Gone, &red), S::Failed(a) if a.len() == 2));
    let unfinished = server("not measured");
    assert!(matches!(with(&|_| Presence::Gone, &unfinished), S::NotHeld(w) if w.contains("did not measure")));
    assert!(
        paddock_testkit::path::is_file(record::running_path(dir.path(), TIP)),
        "the reader never deletes the running record"
    );
    // A finished record of an app wins over the stopped run's.
    record::finish(dir.path(), TIP, &[row("pitcrew", Verdict::Green)]).unwrap();
    record::start_owned(dir.path(), TIP, &["dyno".to_string()], owner).unwrap();
    asked.borrow_mut().clear();
    assert!(
        matches!(with(&|_| Presence::Gone, &green), S::NotHeld(w) if w.contains("dyno")),
        "no run of dyno dispatched"
    );
    assert!(asked.borrow().is_empty());
    // The real reader: the owner written by `start` is this process, which runs.
    record::start(dir.path(), TIP, &["dyno".to_string()]).unwrap();
    let r = record::running(dir.path(), TIP).unwrap();
    assert_eq!(r.owner.map(|o| o.pid()), Some(std::process::id()));
    assert!(r.going(&ProcessId::presence));
}

/// A running file that can't be read may belong to a run that goes on.
#[test]
fn a_running_file_that_cannot_be_read_counts_as_running() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(record::running(dir.path(), TIP), None);
    std::fs::create_dir_all(record::running_path(dir.path(), TIP)).unwrap();
    let r = record::running(dir.path(), TIP).expect("not known is no `none`");
    assert!(r.runs.is_empty() && r.going(&|_| paddock_proc::Presence::Gone));
}

pub(super) const TIP: &str = "0123456789abcdef0123456789abcdef01234567";

#[test]
fn the_record_says_not_held_until_the_run_finished_and_holds_each_verdict_by_the_tip() {
    use record::Rule54State as S;
    let dir = tempfile::tempdir().unwrap();
    let need = required(&["dyno", "pitcrew"]);
    assert!(
        matches!(record::read(dir.path(), TIP, &need), S::NotHeld(w) if w.contains("no run of it is recorded")),
        "missing"
    );
    record::start(dir.path(), TIP, &["dyno".to_string()]).unwrap();
    assert!(
        matches!(record::read(dir.path(), TIP, &need), S::NotHeld(w) if w.contains("not finished")),
        "unfinished"
    );
    let green = [
        row("dyno", Verdict::Green),
        row("pitcrew", Verdict::Accepted("226".into())),
        row("pacenotes", Verdict::Skipped("s".into())),
    ];
    record::finish(dir.path(), TIP, &green).unwrap();
    assert_eq!(record::read(dir.path(), TIP, &need), S::Green);
    assert!(
        matches!(
            record::read(dir.path(), "f123456789abcdef0123456789abcdef01234567", &need),
            S::NotHeld(_)
        ),
        "another tip has no record"
    );
    // An app the train reaches but the run did not cover.
    assert!(matches!(record::read(dir.path(), TIP, &required(&["dyno", "pitcrew", "spotter"])), S::NotHeld(w) if w.contains("spotter")));
    record::finish(
        dir.path(),
        TIP,
        &[
            row("dyno", Verdict::Green),
            row(
                "pitcrew",
                Verdict::Red {
                    job: "j".into(),
                    error: "e".into(),
                },
            ),
        ],
    )
    .unwrap();
    assert_eq!(record::read(dir.path(), TIP, &need), S::Failed(vec!["pitcrew".into()]));
    record::finish(
        dir.path(),
        TIP,
        &[row("dyno", Verdict::Green), row("pitcrew", Verdict::NotMeasured("busy".into()))],
    )
    .unwrap();
    assert!(matches!(record::read(dir.path(), TIP, &need), S::NotHeld(w) if w.contains("pitcrew")));
    // A record of another commit in this commit's file.
    std::fs::write(record::path(dir.path(), TIP), r#"{"sha":"other","finished":true,"apps":[]}"#).unwrap();
    assert!(matches!(record::read(dir.path(), TIP, &need), S::NotHeld(w) if w.contains("another commit")));
}

#[test]
fn a_landing_asks_rule_54_only_when_the_train_reaches_an_app_with_a_release_workflow() {
    use record::Rule54State as S;
    let dir = tempfile::tempdir().unwrap();
    let release: BTreeMap<String, Target> = ["dyno", "pitcrew"].iter().map(|a| target(a, true)).collect();
    let plan = |apps: &[&str]| Ok(json!({"all": false, "apps": apps}));
    assert_eq!(
        landing_state_with(dir.path(), TIP, &release, plan(&[]), &no_history()),
        S::NotApplicable,
        "nothing reached"
    );
    assert_eq!(
        landing_state_with(dir.path(), TIP, &release, plan(&["pacenotes"]), &no_history()),
        S::NotApplicable,
        "an app with no release workflow"
    );
    assert!(
        matches!(
            landing_state_with(dir.path(), TIP, &release, plan(&["dyno"]), &no_history()),
            S::NotHeld(_)
        ),
        "applies, nothing recorded"
    );
    assert!(
        matches!(landing_state_with(dir.path(), TIP, &release, Err("planner down".into()), &no_history()), S::NotHeld(w) if w.contains("planner down"))
    );
    record::finish(dir.path(), TIP, &[row("dyno", Verdict::Green)]).unwrap();
    assert_eq!(
        landing_state_with(dir.path(), TIP, &release, plan(&["dyno"]), &no_history()),
        S::Green
    );
    record::finish(
        dir.path(),
        TIP,
        &[row(
            "dyno",
            Verdict::Red {
                job: "j".into(),
                error: "e".into(),
            },
        )],
    )
    .unwrap();
    assert!(matches!(
        landing_state_with(dir.path(), TIP, &release, plan(&["dyno"]), &no_history()),
        S::Failed(_)
    ));
}

#[test]
fn a_gates_off_pass_holds_for_an_app_the_counting_run_tested_and_for_no_other() {
    use record::Rule54State as S;
    // User decision 382: the train's counting ci.yml run tests the apps the train reaches, so an installer-only run (gates off) of such an
    // app is held; an app whose tests did not run in it keeps needing its own gates-on run (ER-33).
    let dir = tempfile::tempdir().unwrap();
    let release: BTreeMap<String, Target> = ["dyno", "pitcrew"].iter().map(|a| target(a, true)).collect();
    let plan = Ok(json!({"all": false, "apps": ["dyno", "pitcrew"]}));
    let off = |app: &str| {
        let mut r = row(app, Verdict::Green);
        r.gates = false;
        r
    };
    record::finish(dir.path(), TIP, &[off("dyno"), off("pitcrew")]).unwrap();
    let with = |tested: &[&str]| History {
        tested: required(tested),
        ..no_history()
    };
    assert!(
        matches!(landing_state_with(dir.path(), TIP, &release, plan.clone(), &with(&[])), S::NotHeld(w) if w.contains("gates off")),
        "no tested app: gates off is not held"
    );
    assert!(
        matches!(landing_state_with(dir.path(), TIP, &release, plan.clone(), &with(&["dyno"])), S::NotHeld(w) if w.contains("pitcrew") && !w.contains("dyno")),
        "Pitcrew's tests did not run in the counting run"
    );
    assert_eq!(
        landing_state_with(dir.path(), TIP, &release, plan.clone(), &with(&["dyno", "pitcrew"])),
        S::Green
    );
    // A red or not-measured entry is never turned into a pass by the tested set.
    record::finish(
        dir.path(),
        TIP,
        &[off("dyno"), {
            let mut r = row("pitcrew", Verdict::NotMeasured("x".into()));
            r.gates = false;
            r
        }],
    )
    .unwrap();
    assert!(
        matches!(landing_state_with(dir.path(), TIP, &release, plan, &with(&["dyno", "pitcrew"])), S::NotHeld(w) if w.contains("did not measure"))
    );
}

#[test]
fn no_gates_and_the_default_plan_agree_on_the_apps_the_counting_run_tested() {
    // The six apps of the real case: inactive at the tip, tested by its counting ci.yml run.
    let six = ["dyno", "pitwall", "shell-demo", "spotter", "workbench-demo", "pitcrew"];
    let targets: Vec<Target> = six.iter().map(|a| target(a, true).1).collect();
    let (active, tested) = (required(&[]), required(&six));
    assert!(!gates_on(&targets, &tested, false, false), "the default plan sets gates off");
    assert!(
        no_gates_refused(&targets, &active, &tested).is_empty(),
        "--no-gates must not refuse what the default plan allows"
    );
    // Positive control: an inactive app the counting run did not test is still refused.
    assert_eq!(
        no_gates_refused(&targets, &active, &required(&six[..5])),
        vec!["pitcrew".to_string()]
    );
    assert!(
        no_gates_refused(&targets, &required(&six), &required(&[])).is_empty(),
        "active apps stay allowed"
    );
}

#[test]
fn the_gates_default_off_only_when_the_counting_run_tested_every_target() {
    let targets: Vec<Target> = ["dyno", "pitcrew"].iter().map(|a| target(a, true).1).collect();
    let tested = |apps: &[&str]| required(apps);
    assert!(gates_on(&targets, &tested(&[]), false, false), "nothing tested: gates on");
    assert!(gates_on(&targets, &tested(&["dyno"]), false, false), "one of two tested: gates on");
    assert!(
        !gates_on(&targets, &tested(&["dyno", "pitcrew", "x"]), false, false),
        "every target tested: installers only"
    );
    assert!(
        gates_on(&targets, &tested(&["dyno", "pitcrew"]), true, false),
        "--gates forces them on"
    );
    assert!(!gates_on(&targets, &tested(&[]), false, true), "--no-gates forces them off");
    assert!(gates_on(&[], &tested(&["dyno"]), false, false), "no target: unchanged default");
}

/// User decision 509: only the demos (the phase's apps) default to gates off before the counting `ci.yml` run has finished; the landing
/// then needs that run green and its scope to show the app (ER-49). A product keeps its gates, an active one too: being active is not
/// enough, the counting run must have tested it (decision 382).
#[test]
fn the_demos_build_bundles_only_beside_the_counting_run_and_a_product_keeps_its_gates() {
    let reg = register();
    let demos: Vec<Target> = ["shell-demo", "workbench-demo"].iter().map(|a| target(a, true).1).collect();
    let nothing = required(&[]);
    let by_construction = landing_tested(&nothing, &reg);
    assert!(
        !gates_on(&demos, &by_construction, false, false),
        "no counting run yet: the demos still go bundles-only"
    );
    assert!(
        no_gates_refused(&demos, &nothing, &by_construction).is_empty(),
        "--no-gates allows the demos"
    );
    let dyno = vec![target("dyno", true).1];
    assert!(
        gates_on(&dyno, &by_construction, false, false),
        "a product keeps its gates until the counting run has tested it, active or not"
    );
    assert_eq!(no_gates_refused(&dyno, &nothing, &by_construction), vec!["dyno".to_string()]);
    let active = required(&["dyno"]);
    assert!(
        no_gates_refused(&dyno, &active, &by_construction).is_empty(),
        "an explicit --no-gates is still allowed for an active app"
    );
    assert!(
        !gates_on(&dyno, &landing_tested(&active, &reg), false, false),
        "an app the counting run tested (decision 382) stays gates-off"
    );
    // Without a phase nothing is a demo by construction.
    let mut no_phase = reg.clone();
    no_phase.phase = None;
    assert!(gates_on(&demos, &landing_tested(&nothing, &no_phase), false, false));
}

/// Decision 509 keeps ER-49: the bundles-only demo record lands only with the counting run green on the same commit and testing the
/// demo. Either side red refuses; either missing is not held.
#[test]
fn a_landing_needs_both_the_green_counting_run_and_the_green_bundles_only_record() {
    use crate::pre_push::train_split::{Ci, Landing, landing_with};
    use record::Rule54State as S;
    let reg = register();
    let release = reg.release_in_phase(["dyno", "shell-demo"].iter().map(|a| target(a, true)).collect());
    let plan = || Ok(json!({"all": false, "apps": ["shell-demo"]}));
    let off = |v: Verdict| {
        let mut r = row("shell-demo", v);
        r.gates = false;
        r
    };
    let state = |rows: &[Row], tested: &[&str]| {
        let dir = tempfile::tempdir().unwrap();
        if !rows.is_empty() {
            record::finish(dir.path(), TIP, rows).unwrap();
        }
        let h = History {
            tested: required(tested),
            ..no_history()
        };
        landing_state_with(dir.path(), TIP, &release, plan(), &h)
    };
    let green = state(&[off(Verdict::Green)], &["shell-demo"]);
    assert_eq!(green, S::Green);
    assert_eq!(landing_with(&Ci::Green, &green), Landing::Landable);
    // CI red, rule 54 green: refused.
    assert!(matches!(landing_with(&Ci::Red("x".into()), &green), Landing::Refused(_)));
    // CI still running (no tested set yet): not held, never a pass.
    let running = state(&[off(Verdict::Green)], &[]);
    assert!(matches!(
        landing_with(&Ci::NotMeasured("running".into()), &running),
        Landing::NotHeld(_)
    ));
    // CI green but its scope did not test the demo: the gates-off record is not held.
    assert!(matches!(landing_with(&Ci::Green, &running), Landing::NotHeld(w) if w.contains("gates off")));
    // Rule 54 red: refused even with CI green.
    let red = state(
        &[off(Verdict::Red {
            job: "bundle (macos-latest)".into(),
            error: "x".into(),
        })],
        &["shell-demo"],
    );
    assert!(matches!(landing_with(&Ci::Green, &red), Landing::Refused(w) if w.contains("rule 54")));
    // Rule 54 missing: not held.
    let missing = state(&[], &["shell-demo"]);
    assert!(matches!(landing_with(&Ci::Green, &missing), Landing::NotHeld(_)));
}

// ---- rule 54 for a member (decision 281) ----

use super::member::{MemberState, chain, required_apps};

pub(super) fn release_of(apps: &[&str]) -> BTreeMap<String, Target> {
    apps.iter().map(|a| target(a, true)).collect()
}

#[test]
fn the_planners_reach_names_the_required_apps_through_shared_crates_or_inactive_apps() {
    let release = release_of(&["debrief", "dyno", "pitcrew"]);
    let active = required(&["dyno"]);
    let plan = |crates: bool, apps: &[&str]| json!({"all": false, "crates": crates, "apps": apps});
    // Only an app's own files: the active one is covered by its own CI, the inactive ones are not.
    assert_eq!(
        required_apps(&plan(false, &["dyno", "pitcrew"]), &release, &active),
        required(&["pitcrew"])
    );
    // A shared crate reaches every app the plan names, active or not.
    assert_eq!(
        required_apps(&plan(true, &["dyno", "pitcrew"]), &release, &active),
        required(&["dyno", "pitcrew"])
    );
    // An app without a release workflow is never required; nothing reached asks nothing.
    assert!(required_apps(&plan(true, &["pacenotes"]), &release, &active).is_empty());
    assert!(required_apps(&plan(false, &[]), &release, &active).is_empty());
    // A plan that runs everything reaches every release app.
    assert_eq!(
        required_apps(&json!({"all": true, "crates": true, "apps": []}), &release, &active),
        required(&["debrief", "dyno", "pitcrew"])
    );
}

/// A repository with `main` and a member branch with one commit; returns (repo, member tip).
fn member_repo() -> (tempfile::TempDir, String) {
    let repo = tempfile::tempdir().unwrap();
    let p = repo.path();
    git_in(p, &["init", "-q", "-b", "main"]);
    std::fs::write(p.join("a.txt"), "a\n").unwrap();
    git_in(p, &["add", "-A"]);
    git_in(p, &["commit", "-q", "-m", "base"]);
    git_in(p, &["checkout", "-q", "-b", "member"]);
    std::fs::write(p.join("m.txt"), "m\n").unwrap();
    git_in(p, &["add", "-A"]);
    git_in(p, &["commit", "-q", "-m", "member work"]);
    let tip = git_in(p, &["rev-parse", "HEAD"]);
    (repo, tip)
}

#[test]
fn a_head_that_only_merged_main_walks_back_to_its_own_tip_and_one_with_a_new_commit_does_not() {
    let (repo, tip) = member_repo();
    let p = repo.path();
    let bases = ["main".to_string()];
    // Main moves on; the member merges it.
    git_in(p, &["checkout", "-q", "main"]);
    std::fs::write(p.join("main.txt"), "main\n").unwrap();
    git_in(p, &["add", "-A"]);
    git_in(p, &["commit", "-q", "-m", "main moves"]);
    git_in(p, &["checkout", "-q", "member"]);
    git_in(p, &["merge", "-q", "--no-ff", "-m", "Merge main into member", "main"]);
    let merged = git_in(p, &["rev-parse", "HEAD"]);
    let git = Git::new(p);
    let c = chain(&git, &merged, &bases).unwrap();
    assert_eq!(
        c,
        [merged.clone(), tip.clone()],
        "the walk passes the merge of main and ends at the member's own tip"
    );
    // A new commit of the member's own is another head.
    std::fs::write(p.join("m2.txt"), "m2\n").unwrap();
    git_in(p, &["add", "-A"]);
    git_in(p, &["commit", "-q", "-m", "more member work"]);
    let newer = git_in(p, &["rev-parse", "HEAD"]);
    let c = chain(&git, &newer, &bases).unwrap();
    assert_eq!(c, std::slice::from_ref(&newer));
    // A merge of another branch (not main, not the train) is not a merge of main either.
    git_in(p, &["checkout", "-q", "-b", "side", &tip]);
    std::fs::write(p.join("side.txt"), "s\n").unwrap();
    git_in(p, &["add", "-A"]);
    git_in(p, &["commit", "-q", "-m", "side work"]);
    git_in(p, &["checkout", "-q", "member"]);
    git_in(p, &["merge", "-q", "--no-ff", "-m", "Merge side", "side"]);
    let with_side = git_in(p, &["rev-parse", "HEAD"]);
    assert_eq!(
        chain(&git, &with_side, &bases).unwrap(),
        std::slice::from_ref(&with_side),
        "only merges of the named bases count"
    );
    // The train counts when it is named as a base (a sync tip merges the train).
    assert_eq!(chain(&git, &with_side, &["side".to_string()]).unwrap().len(), 2);
}

// ---- the merge check step ----

mod step_tests {
    use super::*;
    use crate::merge_check::member_rule54::{Look, step};

    struct Says(MemberState, std::cell::Cell<usize>);
    impl Look for Says {
        fn required(&self, _: &Path, _: &str, _: &[String]) -> Result<BTreeSet<String>, String> {
            Ok(BTreeSet::new())
        }
        fn state(&self, _: &Path, _: &str, _: Option<&str>, _: &[String]) -> MemberState {
            self.1.set(self.1.get() + 1);
            self.0.clone()
        }
    }
    fn run(state: MemberState, no_rule54: Option<&str>) -> (crate::merge_check::generator_step::Step, usize) {
        let look = Says(state, std::cell::Cell::new(0));
        let s = step(
            Path::new("."),
            "feat/x",
            TIP,
            Some("sync/x/abc"),
            &["origin/main".into()],
            no_rule54,
            &look,
        );
        (s, look.1.get())
    }

    #[test]
    fn a_member_with_no_trial_with_the_apps_on_is_refused_with_the_exact_command() {
        let (s, _) = run(MemberState::Missing(required(&["pitcrew", "pitwall"])), None);
        assert_eq!(s.exit, Exit::Findings);
        let text = s.text.join("\n");
        assert!(text.contains("./dev merge sync-member <train>"), "{text}");
        assert!(
            text.contains("pitcrew, pitwall") && text.contains("--no-rule54") && text.contains("decision 306"),
            "{text}"
        );
        assert!(
            !text.contains("ci rule54"),
            "a member no longer runs the train's installer run: {text}"
        );
    }

    #[test]
    fn a_held_member_and_one_that_reaches_nothing_pass_and_a_red_or_unread_one_does_not() {
        assert_eq!(run(MemberState::NotApplicable, None).0.exit, Exit::Ok);
        let held = MemberState::Held {
            run: Some(9901),
            required: required(&["pitcrew"]),
        };
        let (s, _) = run(held, None);
        assert_eq!(s.exit, Exit::Ok);
        assert!(
            s.text.join("\n").contains("green trial (run 9901) with pitcrew switched on"),
            "{:?}",
            s.text
        );
        assert_eq!(run(MemberState::Red(vec!["pitcrew".into()]), None).0.exit, Exit::Findings);
        assert_eq!(
            run(MemberState::NotHeld("planner down".into()), None).0.exit,
            Exit::NotMeasured,
            "never a pass (ER-33)"
        );
    }

    #[test]
    fn the_override_is_logged_and_the_trial_is_not_read() {
        let (s, reads) = run(
            MemberState::Missing(required(&["pitcrew"])),
            Some("docs-only, reaches no release app"),
        );
        assert_eq!(s.exit, Exit::Ok);
        let text = s.text.join("\n");
        assert!(
            text.contains("--no-rule54") && text.contains("docs-only, reaches no release app"),
            "{text}"
        );
        assert_eq!(reads, 0, "the override reads nothing");
    }
}

// ---- a member built on a train plans only its own change (decision 296) ----

mod on_a_train {
    use super::*;
    use crate::ci_runs::rule54::member::{plan_base, required_for};

    /// A planner over the fixture repository: what `git diff base..tip` touches. A path under `crates/` is a shared crate (reaches every release
    /// app), one under `apps/pitwall/` reaches Pitwall, anything else (tools/, docs/) reaches no app.
    fn planner(repo: &Path) -> impl Fn(&str, &str) -> Result<serde_json::Value, String> + '_ {
        move |base, tip| {
            let names = git_in(repo, &["diff", "--name-only", &format!("{base}..{tip}")]);
            let any = |p: &str| names.lines().any(|n| n.starts_with(p));
            Ok(
                json!({"all": false, "crates": any("crates/"), "apps": if any("crates/") || any("apps/pitwall/") { vec!["pitwall"] } else { vec![] }}),
            )
        }
    }

    fn commit_file(p: &Path, file: &str) -> String {
        let path = p.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("{file}\n")).unwrap();
        git_in(p, &["add", "-A"]);
        git_in(p, &["commit", "-q", "-m", &format!("add {file}")]);
        git_in(p, &["rev-parse", "HEAD"])
    }

    /// main with one commit; a train branched from it that holds a member touching a shared crate; the base of both is `origin/main` (a ref
    /// named so in the fixture).
    fn world() -> (tempfile::TempDir, String) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        git_in(p, &["init", "-q", "-b", "main"]);
        commit_file(p, "README.md");
        git_in(p, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git_in(p, &["checkout", "-q", "-b", "train"]);
        commit_file(p, "crates/paddock-proc/src/lib.rs");
        let train = git_in(p, &["rev-parse", "HEAD"]);
        (d, train)
    }

    fn required_of(p: &Path, member_tip: &str, train: &str) -> BTreeSet<String> {
        let git = Git::new(p);
        let bases = ["origin/main".to_string(), train.to_string()];
        let chain = chain(&git, member_tip, &bases).unwrap();
        let release = release_of(&["pitwall"]);
        required_for(&git, &chain, &bases, &release, &BTreeSet::new(), &planner(p)).unwrap()
    }

    #[test]
    fn a_member_built_on_the_train_that_touches_only_tools_is_not_required() {
        let (d, train) = world();
        let p = d.path();
        let member = commit_file(p, "tools/paddock-dev/src/x.rs");
        // The defect: planned from main, the train's shared crate is the member's too.
        let from_main = planner(p)("origin/main", &member).unwrap();
        assert_eq!(from_main["crates"], true, "planning from main inherits the train's reach");
        assert_eq!(
            plan_base(&Git::new(p), &member, &["origin/main".into(), train.clone()]).unwrap(),
            train,
            "the base is the train tip"
        );
        let unread = plan_base(&Git::new(p), &member, &["origin/main".into(), "f".repeat(40)]);
        assert!(unread.is_err(), "a base that git can't answer for is not left out: {unread:?}");
        assert!(required_of(p, &member, &train).is_empty(), "only the member's own change counts");
    }

    #[test]
    fn a_member_built_on_the_train_that_touches_a_shared_crate_is_required() {
        let (d, train) = world();
        let p = d.path();
        let member = commit_file(p, "crates/paddock-shell/src/lib.rs");
        assert_eq!(required_of(p, &member, &train), required(&["pitwall"]));
    }

    #[test]
    fn a_member_that_merged_the_train_or_main_still_plans_its_own_change() {
        let (d, train) = world();
        let p = d.path();
        // A member branched from main (tools only) that merges the train: the fork point is main, the train's crate is not its own.
        git_in(p, &["checkout", "-q", "-b", "member", "origin/main"]);
        commit_file(p, "tools/paddock-dev/src/y.rs");
        git_in(p, &["merge", "-q", "--no-ff", "-m", "Merge train into member", &train]);
        let synced = git_in(p, &["rev-parse", "HEAD"]);
        assert!(required_of(p, &synced, &train).is_empty());
        // The same member with a shared-crate change of its own is required.
        commit_file(p, "crates/paddock-slots/src/lib.rs");
        let with_crate = git_in(p, &["rev-parse", "HEAD"]);
        assert_eq!(required_of(p, &with_crate, &train), required(&["pitwall"]));
    }

    /// The real walk under `state_over_chain`: a sync commit that only merged main reaches the member's own head, a sync commit with a
    /// change of its own does not (so its older trial does not count).
    #[test]
    fn the_chain_reaches_the_members_own_head_past_a_merge_of_main_and_stops_at_its_own_change() {
        use crate::ci_runs::rule54::member::MemberState;
        use crate::merge_check::member_rule54::state_over_chain;
        let (d, train) = world();
        let p = d.path();
        git_in(p, &["checkout", "-q", "-b", "m3", "origin/main"]);
        let own = commit_file(p, "crates/paddock-proc/src/mine.rs");
        git_in(p, &["checkout", "-q", "main"]);
        commit_file(p, "docs/main-moves-again.md");
        git_in(p, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git_in(p, &["checkout", "-q", "m3"]);
        git_in(p, &["merge", "-q", "--no-ff", "-m", "Merge main into m3", "origin/main"]);
        let only_main = git_in(p, &["rev-parse", "HEAD"]);
        let with_change = commit_file(p, "crates/paddock-proc/src/more.rs");
        let git = Git::new(p);
        let bases = ["origin/main".to_string(), train];
        let req = required(&["pitwall"]);
        let read = |branch: &str, sha: &str| {
            if branch == "m3" && sha == own {
                crate::merge_check::member_rule54::trial_answer_for_test("green", 0, 10062)
            } else {
                crate::merge_check::member_rule54::trial_answer_for_test("no-run", 6, 0)
            }
        };
        let none = MemberState::Missing(req.clone());
        let synced = format!("sync/m3/{}", &only_main[..9]);
        let held = state_over_chain(&read, &synced, &chain(&git, &only_main, &bases).unwrap(), &req, none.clone());
        assert!(matches!(held, MemberState::Held { run: Some(10062), .. }), "{held:?}");
        let synced = format!("sync/m3/{}", &with_change[..9]);
        let missing = state_over_chain(&read, &synced, &chain(&git, &with_change, &bases).unwrap(), &req, none.clone());
        assert_eq!(missing, none);
    }

    #[test]
    fn the_rule_for_merges_of_main_is_unchanged() {
        let (d, train) = world();
        let p = d.path();
        git_in(p, &["checkout", "-q", "-b", "m2", "origin/main"]);
        let own = commit_file(p, "crates/paddock-proc/src/other.rs");
        // Main moves on; the member merges it.
        git_in(p, &["checkout", "-q", "main"]);
        commit_file(p, "docs/main-moves.md");
        git_in(p, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git_in(p, &["checkout", "-q", "m2"]);
        git_in(p, &["merge", "-q", "--no-ff", "-m", "Merge main into m2", "origin/main"]);
        let merged = git_in(p, &["rev-parse", "HEAD"]);
        let git = Git::new(p);
        let bases = ["origin/main".to_string(), train.clone()];
        let c = chain(&git, &merged, &bases).unwrap();
        assert_eq!(
            c,
            [merged.clone(), own.clone()],
            "the walk passes the merge of main and ends at the member's own tip"
        );
        assert_eq!(
            required_of(p, &merged, &train),
            required(&["pitwall"]),
            "its own shared-crate change is still required"
        );
    }
}

/// C169 / rule 55 (the ER-21 class "writers that share one temporary name lose data"): the record is written through
/// `paddock_env::write_atomic`, which gives each write a temporary name of its own. Threads of one process writing the record of one tip
/// all succeed and leave a whole record. Red before: every writer used `<file>.tmp<pid>`, so one thread renamed away the file another
/// was about to rename (`No such file`) or truncated it under it.
#[test]
fn threads_writing_one_record_all_succeed_and_leave_a_whole_one() {
    let dir = tempfile::tempdir().unwrap();
    let apps = vec!["dyno".to_string(), "pitwall".to_string()];
    let errors: Vec<String> = std::thread::scope(|s| {
        let writers: Vec<_> = (0..8)
            .map(|_| {
                s.spawn(|| {
                    // per-item: one write per iteration is the point of the test
                    (0..60)
                        .filter_map(|_| record::start(dir.path(), TIP, &apps).err())
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        writers.into_iter().flat_map(|w| w.join().unwrap()).collect()
    });
    assert!(errors.is_empty(), "{} of 480 writes failed, first: {}", errors.len(), errors[0]);
    let text = std::fs::read_to_string(record::running_path(dir.path(), TIP)).unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).expect("the record is whole");
    assert_eq!(v["sha"], TIP);
    let left: Vec<_> = std::fs::read_dir(record::running_path(dir.path(), TIP).parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left.len(), 1, "no temporary file is left: {left:?}");
}

/// User decision 421, run 10366 (Debrief's real-app smoke on the macOS runner): the runner lost its disk access, so the job's own files
/// under the runner's work root answered `Operation not permitted`. The one failed job is an infra fault that is rerun alone, once.
/// Control: the same recording with the EPERM lines taken out of the log is an unknown red, never rerun.
#[test]
fn a_runner_that_lost_its_disk_access_is_an_infra_fault_that_is_rerunnable_alone() {
    let read = read_recorded("runner-lost-disk-access", 10366);
    assert_eq!(read.failed.len(), 1, "{:?}", read.failed);
    assert_eq!(read.failed[0].name, "real-app smoke (macos-latest)");
    assert_eq!(read.failed[0].fault, Fault::Infra(crate::ci_runs::infra::DISK_ACCESS_WHAT));
    assert!(read.failed[0].fault.reruns_alone());
    assert!(infra_only(&read, "debrief", &register()));

    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs/runner-lost-disk-access");
    let mut fake = Fake::from_dir(&dir, "example/paddock");
    let log = std::fs::read_to_string(dir.join("log-72493.txt")).expect("the recorded log");
    let hidden: String = log
        .lines()
        .filter(|l| !l.to_ascii_lowercase().contains("not permitted"))
        .collect::<Vec<_>>()
        .join("\n");
    fake.log(72493, &hidden);
    let read = read_run(&mut Client::new(&mut fake, "https://gitea.invalid", "example/paddock", "t"), 10366).unwrap();
    assert_eq!(read.failed[0].fault, Fault::Real, "{:?}", read.failed);
    assert!(!infra_only(&read, "debrief", &register()));
}

#[test]
fn a_job_that_lost_its_disk_access_is_rerun_alone_once_and_the_second_attempt_decides() {
    let lost = Fault::Infra(crate::ci_runs::infra::DISK_ACCESS_WHAT);
    let mut s = Script {
        sent: VecDeque::from([Sent::Yes { run: 62 }]),
        reads: VecDeque::from([
            read_of(62, 1, "failure", vec![failed("real-app smoke (macos-latest)", lost.clone())], false),
            read_of(62, 2, "failure", vec![failed("real-app smoke (macos-latest)", lost)], false),
        ]),
        ..Script::default()
    };
    let rows = go(&mut s, &["debrief"]);
    assert!(
        matches!(s.reruns.as_slice(), [(62, 1, Some(_))]),
        "once, that job alone: {:?}",
        s.reruns
    );
    assert!(matches!(rows[0].verdict, Verdict::Red { .. }), "{:?}", rows[0]);
}

/// User decision 421 (ER-62): the work root comes from the job's own log, not from where this Mac mounts its disk. The same fault on a
/// runner whose work folder is elsewhere is the same infra fault; EPERM about a file outside act's job folder, or words in test output
/// that are no error annotation, are not.
#[test]
fn the_lost_disk_access_is_read_from_the_work_root_the_log_names_not_from_a_mount_point() {
    use crate::ci_runs::infra::{disk_access_lost, work_root_without_access};
    let other = "2026-12-14T23:46:24Z ##[error]open /srv/ci/runner-9/work/ab12cd/act/workflow/outputcmd.txt: operation not permitted";
    assert_eq!(
        work_root_without_access(Some(other)).as_deref(),
        Some("/srv/ci/runner-9/work/ab12cd")
    );
    assert!(disk_access_lost(Some(other)));
    let unix_style = "::error::open /home/ci/work/x/act/workflow/envs.txt: Operation not permitted (os error 1)";
    assert!(disk_access_lost(Some(unix_style)));
    // Controls: no act job folder, no error annotation, no EPERM, a relative path.
    assert!(!disk_access_lost(Some(
        "##[error]open /srv/ci/other/file.txt: operation not permitted"
    )));
    assert!(!disk_access_lost(Some(
        "test foo ... open /srv/ci/work/a/act/workflow/x: operation not permitted"
    )));
    assert!(!disk_access_lost(Some(
        "##[error]open /srv/ci/work/a/act/workflow/x: no such file or directory"
    )));
    assert!(!disk_access_lost(Some(
        "##[error]open work/a/act/workflow/x: operation not permitted"
    )));
    assert!(!disk_access_lost(None));
}

// ---- the foundation phase (user decision 431) ----

#[test]
fn the_repositorys_register_is_in_the_foundation_phase_and_asks_no_app() {
    let r = Register::read(&Checkout(repo_root())).expect("the repository's own register");
    let p = r.phase.clone().expect("decision 431 sets the phase");
    assert_eq!((p.name.as_str(), p.decision, p.decided.as_str()), ("foundation", 431, "2026-12-16"));
    assert!(
        p.apps.is_empty(),
        "the demos left CI and the products stay the nightly's: {:?}",
        p.apps
    );
    let reached: BTreeSet<String> = ["debrief", "dyno"].iter().map(|a| a.to_string()).collect();
    assert!(r.in_phase(&reached).0.is_empty());
}

#[test]
fn the_phase_keys_are_all_or_nothing_and_a_bad_one_is_an_error_never_the_full_rule() {
    let bad = |extra: &str| {
        let base = std::fs::read_to_string(source_path(REGISTER)).unwrap();
        let cut = base.find("phase = ").unwrap();
        Register::parse(&format!("{}{extra}", &base[..cut])).unwrap_err()
    };
    assert!(
        bad("phase = \"other\"\nphase_apps = [\"a\"]\nphase_decision = 1\nphase_decided = \"2026-12-16\"\n").contains("not \"foundation\"")
    );
    assert!(bad("phase = \"foundation\"\nphase_decision = 1\nphase_decided = \"2026-12-16\"\n").contains("phase_apps"));
    assert!(bad("phase = \"foundation\"\nphase_apps = [\"a\"]\nphase_decided = \"2026-12-16\"\n").contains("phase_decision"));
    assert!(bad("phase_apps = [\"a\"]\n").contains("without `phase`"));
    // No phase at all asks the full rule 54.
    let base = std::fs::read_to_string(source_path(REGISTER)).unwrap();
    let cut = base.find("# The foundation phase").unwrap();
    let end = base.find("\n[[accepted]]\n").unwrap();
    let full = Register::parse(&format!("{}{}", &base[..cut], &base[end..])).unwrap();
    assert_eq!(full.phase, None);
    let reached: BTreeSet<String> = ["debrief", "shell-demo"].iter().map(|a| a.to_string()).collect();
    assert_eq!(
        full.in_phase(&reached),
        (reached.clone(), Vec::new()),
        "no phase leaves nothing out"
    );
}

#[test]
fn a_trains_rule_54_plans_only_the_demos_while_the_phase_is_set_and_says_what_it_left_out() {
    let reg = register();
    let release = release_workflows(&checkout()).unwrap();
    // A train that reaches the shared crates reaches every release app: the plan names the two demos only.
    let reached = reached_apps(&json!({"all": true}), &release);
    assert!(
        reached.contains("dyno") && reached.contains("shell-demo"),
        "control: the unphased reach holds the products"
    );
    let (kept, left) = reg.in_phase(&reached);
    assert_eq!(
        kept.iter().map(String::as_str).collect::<Vec<_>>(),
        ["shell-demo", "workbench-demo"]
    );
    assert!(
        left.iter()
            .any(|(a, why)| a == "debrief" && why.contains("decision 431") && why.contains("nightly"))
    );
    let (targets, _) = select(&kept, &release, &reg);
    assert_eq!(
        targets.iter().map(|t| t.app.as_str()).collect::<Vec<_>>(),
        ["shell-demo", "workbench-demo"]
    );
}

#[test]
fn a_landing_needs_a_record_for_the_demos_only_and_a_demo_only_record_holds() {
    use record::Rule54State as S;
    let reg = register();
    let dir = tempfile::tempdir().unwrap();
    let release = reg.release_in_phase(["dyno", "debrief", "shell-demo"].iter().map(|a| target(a, true)).collect());
    let plan = |apps: &[&str]| Ok(json!({"all": false, "apps": apps}));
    assert_eq!(
        landing_state_with(dir.path(), TIP, &release, plan(&["dyno", "debrief"]), &no_history()),
        S::NotApplicable,
        "a train that reaches only product apps asks nothing of a train (the nightly builds them)"
    );
    assert!(
        matches!(
            landing_state_with(dir.path(), TIP, &release, plan(&["dyno", "shell-demo"]), &no_history()),
            S::NotHeld(_)
        ),
        "it reaches a demo: the demo's record is missing"
    );
    record::finish(dir.path(), TIP, &[row("shell-demo", Verdict::Green)]).unwrap();
    assert_eq!(
        landing_state_with(dir.path(), TIP, &release, plan(&["dyno", "shell-demo"]), &no_history()),
        S::Green,
        "the demo-only record holds"
    );
    // Control: without the phase the same train and record are not held (dyno is asked and missing).
    let full: BTreeMap<String, Target> = ["dyno", "debrief", "shell-demo"].iter().map(|a| target(a, true)).collect();
    assert!(matches!(
        landing_state_with(dir.path(), TIP, &full, plan(&["dyno", "shell-demo"]), &no_history()),
        S::NotHeld(w) if w.contains("dyno")
    ));
}

#[test]
fn a_members_gate_asks_the_demos_only_while_the_phase_is_set() {
    let reg = register();
    let release: BTreeMap<String, Target> = ["dyno", "shell-demo"].iter().map(|a| target(a, true)).collect();
    // Inactive apps are the ones a member's gate asks (an active app's legs run in ci.yml): both are inactive here.
    let active: BTreeSet<String> = BTreeSet::new();
    let plan = json!({"all": false, "apps": ["dyno", "shell-demo"]});
    let phased_out = reg.release_in_phase(release.clone());
    assert_eq!(
        member::required_apps(&plan, &phased_out, &active)
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["shell-demo"]
    );
    assert_eq!(
        member::required_apps(&plan, &release, &active).len(),
        2,
        "control: the unphased gate asks both"
    );
}

fn commit_register(dir: &Path, text: &str) -> String {
    let git = |args: &[&str]| {
        let out = paddock_testkit::TestCommand::new("git")
            .current_dir(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(dir.join("docs")).unwrap();
    std::fs::write(dir.join(REGISTER), text).unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "register"]);
    git(&["rev-parse", "HEAD"])
}

#[test]
fn no_member_trial_is_asked_only_while_the_phase_is_set_read_from_a_real_commit() {
    // User decision 432 (with the real git a sync-member and a member gate read the register through): the committed register decides.
    let real = std::fs::read_to_string(source_path(REGISTER)).unwrap();
    let on = tempfile::tempdir().unwrap();
    let tip = commit_register(on.path(), &real);
    let why = phase_trial_skip(on.path(), &tip).expect("the phase is set in the repository's register");
    assert!(why.contains("decision 432") && why.contains("no per-member CI trials"), "{why}");
    // Control: the same register without its phase keys asks for the trial as before.
    let cut = real.find("# The foundation phase").unwrap();
    let end = real.find("\n[[accepted]]\n").unwrap();
    let off = tempfile::tempdir().unwrap();
    let tip = commit_register(off.path(), &format!("{}{}", &real[..cut], &real[end..]));
    assert_eq!(phase_trial_skip(off.path(), &tip), None);
    // An unreadable register skips nothing (ER-33): the trial is asked.
    let bad = tempfile::tempdir().unwrap();
    let tip = commit_register(bad.path(), "this is not = [toml");
    assert_eq!(phase_trial_skip(bad.path(), &tip), None);
}

#[test]
fn mutation_testing_runs_once_a_night_after_the_nightly_window_and_not_after_each_landing() {
    // User decision 432: mutants.yml has a nightly schedule and no push trigger, and still yields to trains.
    let text = std::fs::read_to_string(repo_root().join(".gitea/workflows/mutants.yml")).unwrap();
    let doc = &yaml_rust2::YamlLoader::load_from_str(&text).unwrap()[0];
    let on = &doc["on"];
    assert!(on["push"].is_badvalue(), "no run per landing");
    assert!(!on["workflow_dispatch"].is_badvalue(), "a manual run stays");
    let crons: Vec<&str> = on["schedule"].as_vec().unwrap().iter().filter_map(|s| s["cron"].as_str()).collect();
    assert_eq!(crons.len(), 1);
    // 22:33 UTC is 06:33 UTC+8: after the nightly's start (21:30 UTC); 22:30 UTC is a plain bound so the mutation run starts later than the nightly's usual run.
    let mut parts = crons[0].split(' ');
    let (minute, hour): (u32, u32) = (parts.next().unwrap().parse().unwrap(), parts.next().unwrap().parse().unwrap());
    assert!(
        hour * 60 + minute > 22 * 60 + 30,
        "{} starts after 22:30 UTC, the nightly's start plus its usual run",
        crons[0]
    );
    assert!(
        text.contains("schedule-skip --any-event --workflow mutants.yml"),
        "the shards keep their own guard"
    );
    assert!(text.contains("uses: ./.gitea/actions/schedule-skip\n        with:\n          workflow: mutants.yml\n"));
}

/// Refused before anything is read or sent: the installers of a measurement branch would be built on the user's own Mac.
#[test]
fn a_measurement_branch_gets_no_release_run() {
    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        args: Rule54Args,
    }
    let said = |train: &str| {
        let cli = <Cli as clap::Parser>::try_parse_from(["x", "--root", "/nowhere", "--train", train]).unwrap();
        command(&cli.args).unwrap_err().text()
    };
    for train in ["measure/x", "origin/measure/x"] {
        assert!(said(train).contains("is a measurement branch"), "{}", said(train));
    }
    assert!(!said("fix/x").contains("measurement"), "{}", said("fix/x"));
}

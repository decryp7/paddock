// ci-runs-reader: tests of the breaking-commit walk of ci triage over recorded runs
use super::*;
use crate::ci_runs::client::Client;
use crate::ci_runs::testutil::Fake;
use crate::ci_runs::triage::{self, Row};
use std::cell::RefCell;
use std::path::Path;

const API: &str = "https://gitea.invalid/api/v1/repos/example/paddock/actions";
const BRANCH: &str = "train/2026-11-11-5";
const MAC: &str = "rust tests (macOS)";
const LINUX: &str = "rust tests";
/// Failing in run 7963 (macOS); run 7961 of the same branch failed its macOS job in another test.
const CHALLENGE: &str =
    "debrief-app browser::renderer::tests::a_challenge_page_comes_to_the_front_and_the_work_continues_when_it_is_solved";
/// Failing in run 7963 (Linux); run 7961's Linux job passed.
const TICKER: &str = "debrief-app jobs::service::tests::probes_and_reports_reach_the_snapshot_through_the_ticker";
/// Run 7961 (62dbd0e08) and run 7963 (607bb7928) of `train/2026-11-11-5`; main run 7965 (e2a318345).
const SHA_7961: &str = "62dbd0e08";
const SHA_7963: &str = "607bb7928";

/// The recorded runs 7941, 7961, 7963 and 7965 of debrief.yml (`tests/ci-triage`), with the run list also served for the branch
/// filter the walk asks with.
fn fake() -> Fake {
    let mut f = Fake::from_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ci-triage"), "example/paddock");
    let runs = f.take_runs();
    serve_branch(&mut f, BRANCH, 1, runs);
    f
}

fn serve_branch(f: &mut Fake, branch: &str, page: u32, runs: Vec<Value>) {
    let of: Vec<Value> = runs
        .into_iter()
        .filter(|r| r["path"].as_str().is_some_and(|p| p.ends_with(&format!("@refs/heads/{branch}"))))
        .collect();
    f.json(
        &format!("{API}/runs?branch={}&limit=50&page={page}", encode_path(branch)),
        json!({"total_count": of.len(), "workflow_runs": of}),
    );
}

fn report(f: &mut Fake, run: u64) -> Report {
    let mut c = Client::new(f, "https://gitea.invalid", "example/paddock", "t");
    let req = triage::Request {
        run,
        against: None,
        app: None,
        days: 14,
        history: false,
        repo: "example/paddock".into(),
        now_secs: 0,
    };
    triage::collect(&mut c, &req, &mut |_| {}).unwrap()
}

/// The search over `f` with a fixed range; the pairs it was asked for are returned beside the answers.
fn search(mut f: Fake, report: &Report) -> (Vec<Breaking>, Vec<(String, String)>, Vec<String>) {
    let asked = RefCell::new(Vec::new());
    let between = |g: &str, r: &str| {
        asked.borrow_mut().push((g.to_string(), r.to_string()));
        Ok(Range {
            commits: vec![("1".repeat(40), "fix: the change".into())],
            files: vec!["apps/debrief/x.rs".into()],
        })
    };
    let mut lines = Vec::new();
    let mut c = Client::new(&mut f, "https://gitea.invalid", "example/paddock", "t");
    let found = find(&mut c, report, &between, &mut |l| lines.push(l.to_string()));
    (found, asked.into_inner(), lines)
}

fn answer<'a>(found: &'a [Breaking], job: &str, test: &str) -> &'a Answer {
    &found
        .iter()
        .find(|b| b.job == job && b.test == Test::Named(test.into()))
        .unwrap_or_else(|| panic!("no answer for {job} {test}: {found:?}"))
        .answer
}

fn pair(a: &Answer) -> (u64, String, bool, u64, String) {
    match a {
        Answer::Found {
            green,
            green_from_main,
            red,
            ..
        } => (
            green.run,
            green.head[..9].to_string(),
            *green_from_main,
            red.run,
            red.head[..9].to_string(),
        ),
        Answer::NotMeasured(why) => panic!("not measured: {why}"),
    }
}

/// Recorded pass to fail: run 7961 of the branch passed `rust tests` and failed `rust tests (macOS)` only in another test; run 7963
/// failed both with the tests named. The last green is 7961, the first red 7963, and the range is read between their commits.
#[test]
fn a_new_failure_names_the_last_green_and_first_red_run_of_its_ref_and_what_changed_between_them() {
    let mut f = fake();
    let r = report(&mut f, 7963);
    assert_eq!(r.rows.iter().filter(|x| x.status == Status::New).count(), 3, "{:?}", r.rows);
    let (found, asked, lines) = search(f, &r);
    assert_eq!(found.len(), 3, "{found:?}");
    for (job, test) in [(LINUX, TICKER), (MAC, CHALLENGE)] {
        assert_eq!(
            pair(answer(&found, job, test)),
            (7961, SHA_7961.into(), false, 7963, SHA_7963.into()),
            "{job} {test}"
        );
    }
    assert!(
        asked.iter().all(|(g, r)| g.starts_with(SHA_7961) && r.starts_with(SHA_7963)),
        "{asked:?}"
    );
    assert!(all_measured(&found));
    // The walk logs its start, each run it read and the pair it chose.
    assert!(
        lines.iter().any(|l| l.starts_with("breaking-commit: start: job \"rust tests\"")),
        "{lines:?}"
    );
    assert!(lines.iter().any(|l| l.contains("run 7961") && l.contains("passed it")), "{lines:?}");
    assert!(
        lines.iter().any(|l| l.starts_with("breaking-commit: end: ok: last green run 7961")),
        "{lines:?}"
    );
    let text = text(&found);
    assert!(
        text.contains(&format!("last green run 7961 ({SHA_7961}), first red run 7963 ({SHA_7963})")),
        "{text}"
    );
    assert!(
        text.contains("1 commit(s) in") && text.contains("fix: the change") && text.contains("apps/debrief/x.rs"),
        "{text}"
    );
    let j = json(&found);
    let row = j.as_array().unwrap().iter().find(|x| x["test"] == TICKER).unwrap();
    assert_eq!(row["measured"], true);
    assert_eq!(row["last_green"]["run"], 7961);
    assert_eq!(row["first_red"]["run"], 7963);
    assert_eq!(row["commits"][0]["subject"], "fix: the change");
    assert_eq!(row["files_scope"], "all");
}

/// A branch whose own runs never passed the failure: the last green is the triage's comparison run on main (7965), which passed it.
#[test]
fn a_branch_with_no_green_run_of_its_own_falls_back_to_the_main_run_the_triage_compared_with() {
    let mut f = fake();
    let r = report(&mut f, 7963);
    let runs: Vec<Value> = f.take_runs().into_iter().filter(|x| x["id"] != 7961).collect();
    serve_branch(&mut f, BRANCH, 1, runs);
    let (found, _, _) = search(f, &r);
    assert_eq!(
        pair(answer(&found, LINUX, TICKER)),
        (7965, "e2a318345".into(), true, 7963, SHA_7963.into())
    );
    assert!(text(&found).contains("last green run 7965 (e2a318345) on main"));
}

/// A run that did not run the job is passed over and counted, never taken for a green or a red run.
#[test]
fn a_run_that_did_not_run_the_job_is_passed_over_and_counted() {
    let mut f = fake();
    let r = report(&mut f, 7963);
    let mut jobs: Value = serde_json::from_str(include_str!("../../../../tests/ci-triage/jobs-7961.json")).unwrap();
    jobs["jobs"].as_array_mut().unwrap().retain(|j| j["name"] != LINUX);
    f.json(&format!("{API}/runs/7961/jobs?limit=50&page=1"), jobs);
    let (found, _, lines) = search(f, &r);
    let Answer::Found {
        green,
        green_from_main,
        not_run,
        ..
    } = answer(&found, LINUX, TICKER)
    else {
        panic!("{found:?}")
    };
    assert_eq!((green.run, *green_from_main, *not_run), (7965, true, 1));
    assert!(
        lines
            .iter()
            .any(|l| l == "breaking-commit: run 7961 did not run it: run 7961 has no job of that name"),
        "{lines:?}"
    );
    // The macOS job of 7961 still answers for its own test.
    assert_eq!(pair(answer(&found, MAC, CHALLENGE)).0, 7961);
}

/// The run list is read page after page until a run passes it: the first page holds 50 runs of another workflow.
#[test]
fn the_walk_reads_every_page_of_the_run_list_until_a_run_passes_it() {
    let mut f = fake();
    let r = report(&mut f, 7963);
    let runs = f.take_runs();
    let other = runs.iter().find(|x| x["id"] == 7961).unwrap().clone();
    let page1: Vec<Value> = (0..50)
        .map(|i| {
            let mut x = other.clone();
            x["id"] = json!(7962 - 1 - i - 1000);
            x["path"] = json!(format!("other.yml@refs/heads/{BRANCH}"));
            x
        })
        .collect();
    serve_branch(&mut f, BRANCH, 1, page1);
    serve_branch(&mut f, BRANCH, 2, runs);
    let (found, _, lines) = search(f, &r);
    assert_eq!(pair(answer(&found, LINUX, TICKER)).0, 7961);
    assert!(lines.iter().any(|l| l.contains("read page 2 of the runs")), "{lines:?}");
}

/// A failure that passed on its retry in this run is FLAKY, not NEW: it gets no search, while a NEW one of the same run does.
#[test]
fn a_flaky_failure_is_not_new_and_gets_no_breaking_commit_search() {
    let mut f = fake();
    let mut r = report(&mut f, 7963);
    for row in &mut r.rows {
        if row.test == Test::Named(CHALLENGE.into()) {
            row.status = Status::FlakyThisRun { also_on_baseline: false };
        }
    }
    let (found, _, _) = search(f, &r);
    assert!(found.iter().all(|b| b.test != Test::Named(CHALLENGE.into())), "{found:?}");
    assert_eq!(found.len(), 2, "{found:?}");
    // A report with only FLAKY failures searches nothing and reads nothing.
    let only = Report {
        rows: vec![Row {
            job: MAC.into(),
            test: Test::Named(CHALLENGE.into()),
            status: Status::FlakyThisRun { also_on_baseline: false },
        }],
        ..r
    };
    let f = fake();
    let (found, asked, lines) = search(f, &only);
    assert!(found.is_empty() && asked.is_empty() && lines.is_empty(), "{found:?} {lines:?}");
}

/// The log of the older run cannot be read: that failure is not measured with the reason, and the other failures are still answered.
#[test]
fn an_unreadable_log_in_the_history_is_not_measured_with_its_reason_never_a_guessed_pair() {
    let mut f = fake();
    let r = report(&mut f, 7963);
    // Run 7961's macOS job.
    f.fail(36052, "curl exited with 22: 500");
    let (found, _, lines) = search(f, &r);
    let Answer::NotMeasured(why) = answer(&found, MAC, CHALLENGE) else {
        panic!("{found:?}")
    };
    assert!(why.contains("run 7961") && why.contains("could not be read"), "{why}");
    assert_eq!(pair(answer(&found, LINUX, TICKER)).0, 7961);
    assert!(!all_measured(&found));
    assert!(text(&found).contains("not measured: run 7961"), "{}", text(&found));
    assert!(
        lines.iter().any(|l| l.starts_with("breaking-commit: end: not measured")),
        "{lines:?}"
    );
    let j = json(&found);
    assert!(j.as_array().unwrap().iter().any(|x| x["measured"] == false && x["why"].is_string()));
}

/// Main's runs end without a pass: not measured, never a pair (main has no comparison to fall back to).
#[test]
fn a_main_history_with_no_pass_is_not_measured() {
    let mut f = fake();
    let mut r = report(&mut f, 7963);
    // Pretend the failing run is main's: its run list holds no older run of the workflow.
    let mut run: Value = serde_json::from_str(include_str!("../../../../tests/ci-triage/run-7963.json")).unwrap();
    run["path"] = json!("debrief.yml@refs/heads/main");
    f.json(&format!("{API}/runs/7963"), run);
    serve_branch(&mut f, "main", 1, Vec::new());
    r.older.clear();
    let (found, asked, _) = search(f, &r);
    assert!(asked.is_empty(), "{asked:?}");
    for b in &found {
        let Answer::NotMeasured(why) = &b.answer else { panic!("{b:?}") };
        assert!(
            why.contains("no finished run of debrief.yml on refs/heads/main older than run 7963 passed it"),
            "{why}"
        );
    }
}

/// The pair is found but what changed cannot be read (a commit the checkout lacks): not measured, naming the pair.
#[test]
fn a_range_that_cannot_be_read_is_not_measured_and_names_the_pair() {
    let mut f = fake();
    let r = report(&mut f, 7963);
    let between = |_: &str, _: &str| Err("commit 62dbd0e08 is not in this checkout; run `git fetch origin`".to_string());
    let mut c = Client::new(&mut f, "https://gitea.invalid", "example/paddock", "t");
    let found = find(&mut c, &r, &between, &mut |_| {});
    let Answer::NotMeasured(why) = answer(&found, LINUX, TICKER) else {
        panic!("{found:?}")
    };
    assert!(why.contains("last green run 7961") && why.contains("git fetch origin"), "{why}");
}

// The range, read from a scratch repository.

#[allow(clippy::disallowed_methods, reason = "a test starts git in its own scratch repository")]
fn git(dir: &Path, args: &[&str]) -> String {
    let out = crate::git_env::git()
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Three commits: `base` (a.txt), `feat: one` (crates/x.rs), `fix: two` (a.txt again). Built once per machine, copied per test.
fn history() -> (tempfile::TempDir, String, String) {
    let template = paddock_testkit::git_fixture::template("triage-breaking-range", include_str!("tests.rs"), |build, _ready| {
        let repo = build.join("repo");
        std::fs::create_dir_all(repo.join("crates")).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "base"]);
        std::fs::write(build.join("green"), git(&repo, &["rev-parse", "HEAD"])).unwrap();
        std::fs::write(repo.join("crates/x.rs"), "x\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "feat: one"]);
        std::fs::write(repo.join("a.txt"), "b\n").unwrap();
        git(&repo, &["commit", "-q", "-am", "fix: two"]);
        std::fs::write(build.join("red"), git(&repo, &["rev-parse", "HEAD"])).unwrap();
    });
    let dir = tempfile::tempdir().unwrap();
    paddock_testkit::git_fixture::copy_tree(&template, dir.path());
    let green = std::fs::read_to_string(dir.path().join("green")).unwrap();
    let red = std::fs::read_to_string(dir.path().join("red")).unwrap();
    (dir, green, red)
}

#[test]
fn the_range_is_the_commits_between_the_pair_newest_first_and_every_file_they_changed() {
    let (dir, green, red) = history();
    let repo = dir.path().join("repo");
    let g = Git::new(&repo);
    let r = range(&g, &green, &red).unwrap();
    assert_eq!(
        r.commits.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(),
        ["fix: two", "feat: one"]
    );
    assert_eq!(r.commits[0].0, red);
    assert_eq!(r.files, ["a.txt", "crates/x.rs"]);
}

#[test]
fn a_commit_the_checkout_lacks_is_an_error_that_says_to_fetch() {
    let (dir, green, _) = history();
    let repo = dir.path().join("repo");
    let e = range(&Git::new(&repo), &green, &"0".repeat(40)).unwrap_err();
    assert!(e.contains("is not in this checkout") && e.contains("git fetch origin"), "{e}");
}

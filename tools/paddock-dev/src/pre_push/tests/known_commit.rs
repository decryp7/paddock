use super::super::known::{self, Evidence, Lookups};
use super::super::train_split::{Landing, RowSet};
use super::super::{PrePushArgs, command_in, node_env_problem, of_what_is_sent};
use crate::git::git_text;
use paddock_cli::Exit;
use std::path::{Path, PathBuf};

struct Fake {
    ls: Option<String>,
    ci: Result<u64, String>,
    landing: Landing,
    mains_tool: Result<(), String>,
    asked: std::cell::RefCell<Vec<String>>,
}
impl Lookups for Fake {
    fn ls_remote(&self, remote: &str) -> Option<String> {
        self.asked.borrow_mut().push(format!("ls-remote {remote}"));
        self.ls.clone()
    }
    fn ci_green(&self, sha: &str) -> Result<u64, String> {
        self.asked.borrow_mut().push(format!("ci {sha}"));
        self.ci.clone()
    }
    fn landing(&self, sha: &str) -> Landing {
        self.asked.borrow_mut().push(format!("landing {sha}"));
        self.landing.clone()
    }
    fn mains_tool(&self) -> Result<(), String> {
        self.mains_tool.clone()
    }
}
fn fake(ls: Option<&str>, ci: Result<u64, &str>) -> Fake {
    Fake {
        ls: ls.map(String::from),
        ci: ci.map_err(String::from),
        landing: Landing::NotHeld("no landing given to the fake".into()),
        mains_tool: Ok(()),
        asked: Default::default(),
    }
}

fn args() -> PrePushArgs {
    PrePushArgs {
        priority: None,
        root: None,
        base: None,
        remote: Some("origin".into()),
        only: vec![],
        dry_run: false,
        files: vec![],
        refs_from_stdin: true,
        all_apps: false,
        accept_not_measured: vec![],
        no_reuse: false,
        tree_tool: None,
        set: Default::default(),
    }
}

/// A repository with two commits; main is at the first, origin/train at the second (the 2026-11-13 shape).
fn repo() -> (tempfile::TempDir, PathBuf, String, String) {
    let d = tempfile::tempdir().unwrap();
    let r = d.path().join("r");
    std::fs::create_dir(&r).unwrap();
    let git = |a: &[&str]| git_text(&r, a).unwrap_or_else(|| panic!("git {a:?}"));
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    std::fs::write(r.join("a.txt"), "1\n").unwrap();
    // The graph planner reads the inputs file (decision 178: one planner); the planner fixture's frozen one is the shared copy.
    std::fs::create_dir(r.join("docs")).unwrap();
    std::fs::write(
        r.join("docs/repo-graph.toml"),
        include_str!("../../../tests/golden/fixture/docs/repo-graph.toml"),
    )
    .unwrap();
    git(&["add", "a.txt", "docs/repo-graph.toml"]);
    git(&["commit", "-q", "-m", "one"]);
    let one = git(&["rev-parse", "HEAD"]).trim().to_string();
    git(&["update-ref", "refs/remotes/origin/main", &one]);
    std::fs::write(r.join("a.txt"), "2\n").unwrap();
    git(&["commit", "-q", "-am", "two"]);
    let two = git(&["rev-parse", "HEAD"]).trim().to_string();
    git(&["update-ref", "refs/remotes/origin/train", &two]);
    (d, r, one, two)
}

fn state(r: &Path) -> PathBuf {
    r.join(".git/paddock-pre-push")
}

/// A pass of the push gate for `sha`, made the only way a pass is made: through `measure`.
fn pass_for(r: &Path, sha: &str) -> paddock_cli::Outcome {
    let subject = crate::subject::subject_of(r, Some(sha));
    paddock_cli::measure(
        paddock_cli::CheckId::new("pre-push"),
        subject,
        crate::pre_push::exec::tool(),
        paddock_cli::outcome::UnixSeconds(1),
        || Ok(Vec::new()),
    )
}

fn push_line(sha: &str) -> String {
    format!("refs/heads/x {sha} refs/heads/feat/x {}\n", "0".repeat(40))
}

#[test]
fn a_commit_on_a_remote_branch_without_evidence_is_checked_not_passed() {
    let (_d, r, _one, two) = repo();
    let l = fake(None, Err("no run"));
    let (found, _) = known::find(&r, &state(&r), None, std::slice::from_ref(&two), &["origin/main"], &l);
    assert!(found.is_none(), "origin/train holds it, but that is no evidence");
}

#[test]
fn a_pass_record_of_the_exact_sha_and_tree_is_the_evidence() {
    let (_d, r, one, two) = repo();
    let l = fake(None, Err("no run"));
    known::write_record(
        &r,
        &state(&r),
        &two,
        "origin/main",
        &["fmt crates".into()],
        1_700_000_000,
        &pass_for(&r, &two),
    )
    .unwrap();
    let (found, trail) = known::find(&r, &state(&r), None, std::slice::from_ref(&two), &["origin/main"], &l);
    let found = found.unwrap();
    assert!(
        matches!(&found[..], [Evidence::Record { id, outcome: paddock_cli::Outcome::KnownCommit(_), .. }] if *id == format!("{}@1700000000", &two[..12])),
        "{found:?}"
    );
    assert!(trail[0].contains("pass record"), "{trail:?}");
    // The record of another sha is no evidence; a record whose tree changed is none either.
    let (found, _) = known::find(&r, &state(&r), None, std::slice::from_ref(&one), &["origin/main"], &l);
    assert!(found.is_none());
    std::fs::copy(
        state(&r).join("records").join(format!("{two}.json")),
        state(&r).join("records").join(format!("{one}.json")),
    )
    .unwrap();
    let (found, _) = known::find(&r, &state(&r), None, &[one], &["origin/main"], &l);
    assert!(found.is_none(), "a record is read only for its own sha");
    let rec = state(&r).join("records").join(format!("{two}.json"));
    let text = std::fs::read_to_string(&rec).unwrap();
    let tree = text.split("\"tree\":\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    std::fs::write(&rec, text.replace(&tree, &"0".repeat(40))).unwrap();
    let (found, _) = known::find(&r, &state(&r), None, &[two], &["origin/main"], &l);
    assert!(found.is_none(), "the tree id no longer matches");
}

/// A pass made by a tool with fewer rows is no evidence for one with more (review: a record from before `gates-register` existed
/// would have let a push skip it). The record carries the tool's fixed row set; a different one is refused with the reason.
#[test]
fn a_record_made_with_another_set_of_rows_is_no_evidence() {
    let (_d, r, _one, two) = repo();
    let l = fake(None, Err("no run"));
    known::write_record(&r, &state(&r), &two, "origin/main", &["fmt crates".into()], 1, &pass_for(&r, &two)).unwrap();
    let rec = state(&r).join("records").join(format!("{two}.json"));
    let text = std::fs::read_to_string(&rec).unwrap();
    assert!(text.contains("\"gate_rows\""), "the record names the rows: {text}");
    let (found, _) = known::find(&r, &state(&r), None, std::slice::from_ref(&two), &["origin/main"], &l);
    assert!(found.is_some(), "positive control: the same row set is evidence");
    let old = text.replace("gates-register,", "");
    assert_ne!(old, text, "the control changed the record");
    std::fs::write(&rec, old).unwrap();
    let (found, trail) = known::find(&r, &state(&r), None, &[two], &["origin/main"], &l);
    assert!(found.is_none(), "a record of an older row set is refused");
    assert!(trail.iter().any(|t| t.contains("rows")), "{trail:?}");
}

#[test]
fn a_complete_green_ci_run_counts_only_when_the_pushed_remote_has_the_sha_as_a_tip() {
    let (_d, r, _one, two) = repo();
    let tip = format!("{two}\trefs/heads/train/x\n");
    let green = fake(Some(&tip), Ok(8053));
    let (found, trail) = known::find(&r, &state(&r), Some("origin"), std::slice::from_ref(&two), &["origin/main"], &green);
    assert!(
        matches!(
            found.as_deref(),
            Some([Evidence::CiRun {
                run: 8053,
                outcome: paddock_cli::Outcome::KnownCommit(_)
            }])
        ),
        "{found:?}"
    );
    assert!(trail.iter().any(|t| t.contains("git ls-remote origin (live)")), "{trail:?}");
    for (ls, remote) in [
        (None, Some("origin")),
        (Some("1111\trefs/heads/other\n"), Some("origin")),
        (Some(tip.as_str()), None),
    ] {
        let l = fake(ls, Ok(8053));
        let (found, _) = known::find(&r, &state(&r), remote, std::slice::from_ref(&two), &["origin/main"], &l);
        assert!(found.is_none(), "{ls:?} {remote:?}");
        assert!(
            !l.asked.borrow().iter().any(|a| a.starts_with("ci ")),
            "no CI lookup without a confirmed tip"
        );
    }
    let red = fake(Some(&tip), Err("red or partial"));
    let (found, trail) = known::find(&r, &state(&r), Some("origin"), &[two], &["origin/main"], &red);
    assert!(
        found.is_none() && trail.last().unwrap().contains("no complete green CI run"),
        "{trail:?}"
    );
}

#[test]
fn evidence_applies_only_to_the_hooks_push_with_nothing_overridden() {
    let pushed = vec!["a".repeat(40)];
    assert!(known::applicable(&args(), &pushed));
    assert!(!known::applicable(&args(), &[]), "a delete-only push has no commit");
    for tweak in [
        (|a: &mut PrePushArgs| a.base = Some("origin/main".into())) as fn(&mut PrePushArgs),
        |a| a.files = vec!["x".into()],
        |a| a.only = vec!["fmt".into()],
        |a| a.dry_run = true,
        |a| a.refs_from_stdin = false,
    ] {
        let mut a = args();
        tweak(&mut a);
        assert!(!known::applicable(&a, &pushed));
        // Only the no-stdin tweak is a full run (a person's working-tree run may leave a record); every other tweak is partial.
        assert_eq!(
            known::recordable(&a, 0, 0, Exit::Ok),
            !a.refs_from_stdin,
            "no record from a partial run"
        );
    }
    assert!(known::recordable(&args(), 0, 0, Exit::Ok));
    assert!(!known::recordable(&args(), 1, 0, Exit::Ok) && !known::recordable(&args(), 0, 1, Exit::Ok));
    assert!(!known::recordable(&args(), 0, 0, Exit::NotMeasured) && !known::recordable(&args(), 0, 0, Exit::Findings));
}

#[test]
fn the_known_commit_report_is_its_own_verdict_and_says_not_re_checked() {
    let (_d, r, _one, two) = repo();
    known::write_record(&r, &state(&r), &two, "origin/main", &[], 5, &pass_for(&r, &two)).unwrap();
    let rep = command_in(
        &PrePushArgs {
            root: Some(r.clone()),
            ..args()
        },
        &r,
        &push_line(&two),
        &fake(None, Err("x")),
        crate::local_sccache::Lazy::off(),
        Some(&super::Fake::default()),
    )
    .unwrap();
    assert_eq!(rep.exit, Exit::Ok);
    assert_eq!(rep.data["verdict"], "known_commit");
    assert_eq!(rep.data["not_rechecked"], true);
    assert_eq!(rep.data["commits"][0]["sha"], two.as_str());
    assert_eq!(rep.data["commits"][0]["evidence"]["kind"], "record");
    assert_eq!(rep.data["remote"], "origin");
    assert!(rep.data.get("passed").is_none(), "it is not a measured pass: {}", rep.data);
    assert!(rep.text.starts_with("pre-push: not re-checked: known commit"), "{}", rep.text);
    let log = std::fs::read_to_string(state(&r).join("known-commits.log")).unwrap();
    assert!(
        log.contains(&two) && log.contains("remote=origin") && log.contains("pass record"),
        "{log}"
    );
}

/// The guard is wired before every gate and every known-commit shortcut: a push to main with a pass record is still refused
/// without a landing, and passes (as the known commit) with one; a push to another branch never asks for a landing.
#[test]
fn a_push_to_main_needs_a_landing_before_the_known_commit_shortcut_applies() {
    let (_d, r, one, two) = repo();
    known::write_record(&r, &state(&r), &two, "origin/main", &[], 5, &pass_for(&r, &two)).unwrap();
    let a = PrePushArgs {
        root: Some(r.clone()),
        ..args()
    };
    let to_main = format!("refs/heads/x {two} refs/heads/main {one}\n");
    let run =
        |l: &Fake, stdin: &str| command_in(&a, &r, stdin, l, crate::local_sccache::Lazy::off(), Some(&super::Fake::default())).unwrap();
    let mut l = fake(None, Err("x"));
    let rep = run(&l, &to_main);
    assert_eq!(rep.exit, Exit::NotMeasured, "{}", rep.text);
    assert!(
        rep.text.starts_with("::error::pre-push: refused:") && !rep.text.contains('\n'),
        "{}",
        rep.text
    );
    let other = run(&l, &push_line(&two));
    assert_eq!(other.exit, Exit::Ok, "{}", other.text);
    l.landing = Landing::Landable;
    let rep = run(&l, &to_main);
    // A landable main push is never the known commit: its due rows are planned (review of e5dcdd9237).
    assert_ne!(rep.data["verdict"], "known_commit", "{}", rep.text);
}

/// The known-commit shortcut skipped every row of a train tip that is on origin with a green CI run (the commit has a pass record, the
/// remote lists it, CI is green): `text-audits`, `goldens` and the rows CI never runs were never planned. A landable
/// main push plans them: commit-lint ran, and `goldens`, which this fixture cannot read, is named not measured, so the push is refused.
/// The control: the same commit pushed to a branch IS the known commit.
#[test]
fn a_landable_main_push_of_a_known_train_tip_still_runs_its_due_rows() {
    let (_d, r, one, two) = repo();
    known::write_record(&r, &state(&r), &two, "origin/main", &[], 5, &pass_for(&r, &two)).unwrap();
    let listing = format!("{two}\trefs/heads/train/t\n");
    let mut l = fake(Some(&listing), Ok(1));
    l.landing = Landing::Landable;
    let a = PrePushArgs {
        root: Some(r.clone()),
        ..args()
    };
    let gates = standin_dev();
    let main = command_in(
        &a,
        &r,
        &format!("refs/heads/x {two} refs/heads/main {one}\n"),
        &l,
        crate::local_sccache::Lazy::off(),
        Some(&gates),
    )
    .unwrap();
    assert_ne!(main.data["verdict"], "known_commit", "{}", main.text);
    let rows = main.data["gates"].as_array().expect("the rows of the run");
    let verdict = |id: &str| rows.iter().find(|g| g["id"] == id).map(|g| g["verdict"].clone());
    assert_eq!(verdict("commit-lint"), Some(serde_json::json!("passed")), "{}", main.text);
    assert_ne!(main.exit, Exit::Ok, "goldens is due and not measured here: {}", main.text);
    let branch = command_in(
        &a,
        &r,
        &push_line(&two),
        &l,
        crate::local_sccache::Lazy::off(),
        Some(&standin_dev()),
    )
    .unwrap();
    assert_eq!(branch.data["verdict"], "known_commit", "positive control: {}", branch.text);
}

/// ADR 0089 amendment (rows 3 and 7): the known commit is an outcome that names the commit and tree it stands on, exits 0 and
/// says `not_rechecked`; a consumer asking about another tree (merge check) refuses it, and a record without evidence is none.
#[test]
fn the_known_commit_outcome_names_its_tree_and_a_consumer_about_another_tree_refuses_it() {
    use paddock_cli::outcome::{Sha, TreeId};
    use paddock_cli::{Outcome, Subject};
    let (_d, r, _one, two) = repo();
    known::write_record(&r, &state(&r), &two, "origin/main", &[], 5, &pass_for(&r, &two)).unwrap();
    let rep = command_in(
        &PrePushArgs {
            root: Some(r.clone()),
            ..args()
        },
        &r,
        &push_line(&two),
        &fake(None, Err("x")),
        crate::local_sccache::Lazy::off(),
        Some(&super::Fake::default()),
    )
    .unwrap();
    let tree = git_text(&r, &["rev-parse", &format!("{two}^{{tree}}")]).unwrap().trim().to_string();
    let ask = Subject::Commit {
        sha: Sha::new(two.as_str()),
        tree: TreeId::new(tree.as_str()),
    };
    let wire = &rep.data["outcome"];
    assert_eq!(wire["status"], "known-commit");
    assert_eq!(wire["not_rechecked"], true);
    assert!(
        matches!(Outcome::from_wire(wire, &ask, true), Outcome::KnownCommit(_)),
        "the pre-push hook accepts it"
    );
    assert!(
        matches!(Outcome::from_wire(wire, &ask, false), Outcome::NotMeasured(_)),
        "merge check does not"
    );
    let other = Subject::Commit {
        sha: Sha::new("0".repeat(40)),
        tree: TreeId::new(tree),
    };
    assert!(
        matches!(Outcome::from_wire(wire, &other, true), Outcome::NotMeasured(_)),
        "another commit"
    );
    // A record written before evidence existed (no `evidence`) proves nothing.
    let rec = state(&r).join("records").join(format!("{two}.json"));
    let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&rec).unwrap()).unwrap();
    v.as_object_mut().unwrap().remove("evidence");
    std::fs::write(&rec, v.to_string()).unwrap();
    let (found, _) = known::find(
        &r,
        &state(&r),
        None,
        std::slice::from_ref(&two),
        &["origin/main"],
        &fake(None, Err("x")),
    );
    assert!(found.is_none());
}

/// Only a `Clean` outcome can leave a record: findings, not measured and an empty run cannot.
#[test]
fn only_a_pass_leaves_a_record() {
    let (_d, r, _one, two) = repo();
    for not_a_pass in [
        paddock_cli::Outcome::NotMeasured(paddock_cli::Reason::new("x")),
        paddock_cli::Outcome::NotApplicable(paddock_cli::Reason::new("x")),
    ] {
        assert!(known::write_record(&r, &state(&r), &two, "b", &[], 1, &not_a_pass).is_err());
    }
    assert!(!state(&r).join("records").join(format!("{two}.json")).try_exists().unwrap());
}

#[test]
fn graph_an_explicit_base_never_uses_evidence() {
    let (_d, r, _one, two) = repo();
    known::write_record(&r, &state(&r), &two, "origin/main", &[], 5, &pass_for(&r, &two)).unwrap();
    let l = fake(None, Err("x"));
    // The gates of the run are measured afresh, never read from the record: gates-register reaches the executor, started as
    // the stand-in dev program (a test process is never started as paddock-dev, 48fa2449a).
    let a = PrePushArgs {
        root: Some(r.clone()),
        base: Some("origin/main".into()),
        ..args()
    };
    let gates = standin_dev();
    let got = command_in(&a, &r, &push_line(&two), &l, crate::local_sccache::Lazy::off(), Some(&gates));
    assert!(got.as_ref().map_or(true, |rep| rep.data["verdict"] != "known_commit"), "{got:?}");
    assert_measured_afresh(&got, &gates);
}

/// `git push origin --delete <branch>` sends no commit: the gate does not run (it took about 5 minutes), one line says so, and
/// no gate row reaches the executor. Positive control: the same refs with a commit on one line still run the gates.
#[test]
fn a_delete_only_push_skips_the_gate_with_one_line() {
    let (_d, r, _one, two) = repo();
    let l = fake(None, Err("x"));
    let delete = format!("(delete) {} refs/heads/old {}\n", "0".repeat(40), two);
    let gates = standin_dev();
    let a = PrePushArgs {
        root: Some(r.clone()),
        ..args()
    };
    let rep = command_in(&a, &r, &delete, &l, crate::local_sccache::Lazy::off(), Some(&gates)).unwrap();
    assert_eq!(rep.exit, Exit::Ok, "{}", rep.text);
    assert_eq!(rep.text, "pre-push: deleting refs/heads/old, nothing to check.");
    assert_eq!(rep.data["outcome"]["status"], "not-applicable", "{}", rep.data);
    assert!(gates.ran.lock().unwrap().is_empty(), "no row ran: {:?}", gates.ran.lock().unwrap());
    assert!(l.asked.borrow().is_empty(), "no lookup of any kind: {:?}", l.asked.borrow());
    // Several deletes are one line naming all of them.
    let two_deletes = format!("{delete}(delete) {} refs/heads/older {}\n", "0".repeat(40), two);
    let rep = command_in(&a, &r, &two_deletes, &l, crate::local_sccache::Lazy::off(), Some(&gates)).unwrap();
    assert_eq!(rep.text, "pre-push: deleting refs/heads/old, refs/heads/older, nothing to check.");
    // A push that deletes one ref and sends a commit on another is gated like any push.
    let mixed = format!("{delete}{}", push_line(&two));
    let gates = standin_dev();
    let got = command_in(&a, &r, &mixed, &l, crate::local_sccache::Lazy::off(), Some(&gates));
    assert_measured_afresh(&got, &gates);
}

/// Deleting main is refused with its reason, in the hook's own path (not only in the guard's unit).
#[test]
fn deleting_main_is_refused_not_skipped() {
    let (_d, r, _one, two) = repo();
    let l = fake(None, Err("x"));
    let gates = standin_dev();
    let delete = format!("(delete) {} refs/heads/main {}\n", "0".repeat(40), two);
    let rep = command_in(
        &PrePushArgs {
            root: Some(r.clone()),
            ..args()
        },
        &r,
        &delete,
        &l,
        crate::local_sccache::Lazy::off(),
        Some(&gates),
    )
    .unwrap();
    assert_eq!(rep.exit, Exit::Findings, "{}", rep.text);
    assert!(
        rep.text
            .starts_with("::error::pre-push: refused: this push deletes refs/heads/main"),
        "{}",
        rep.text
    );
    assert!(gates.ran.lock().unwrap().is_empty());
}

/// The ids of the rows the executor started in a run of `stdin`, and the report.
fn rows_run(stdin: &str, r: &Path) -> (Vec<String>, paddock_cli::Report) {
    let gates = standin_dev();
    let rep = command_in(
        &PrePushArgs {
            root: Some(r.to_path_buf()),
            ..args()
        },
        r,
        stdin,
        &fake(None, Err("x")),
        crate::local_sccache::Lazy::off(),
        Some(&gates),
    )
    .unwrap();
    let ran = gates.ran.lock().unwrap().clone();
    (ran, rep)
}

/// Decision 356 with ER-14 and ER-45: the real executor makes nothing ready in a CI job or a test run (run 10047: the tree_ tests ran
/// `./dev deps install` from inside the push entry on the runner and every row became NOT MEASURED). Each variable is its own control.
#[test]
fn the_real_readiness_step_is_off_in_ci_and_in_a_test_run() {
    use crate::pre_push::exec::readiness_skipped;
    // A unit test is a `cfg(test)` build, so `under_test` holds here whatever the environment says.
    assert!(readiness_skipped(&|_: &str| None::<String>).is_some_and(|w| w.contains("test run")));
    for k in ["CI", "GITHUB_ACTIONS", "GITEA_ACTIONS"] {
        let on = |v: &str| (v == k).then(|| "true".to_string());
        assert!(readiness_skipped(&on).is_some_and(|w| w.contains("CI job")), "{k}");
        let off = |v: &str| (v == k).then(|| "false".to_string());
        assert!(
            !readiness_skipped(&off).is_some_and(|w| w.contains("CI job")),
            "{k}=false is not a CI job"
        );
    }
}

/// Decision 356: the push entry makes the tree ready before any row, and a tree that lacks a prerequisite runs no row: each is NOT
/// MEASURED, naming the prerequisite's id and `./dev worktree ready --needs <ids>`, never "the code does not compile". The control is
/// the same push with the tree ready: the rows run, after the readiness step. Removing the step from the entry fails both halves.
#[test]
fn the_push_entry_prepares_the_rows_needs_first_and_a_missing_one_is_named_by_its_id() {
    let (_d, r, _one, two) = repo();
    let zero = "0".repeat(40);
    let stdin = format!("refs/heads/x {two} refs/heads/x {zero}\n");
    let run = |not_ready: Vec<String>| {
        let gates = super::Fake {
            dev_program: Some("/x/dev".into()),
            not_ready: Some(not_ready),
            ..Default::default()
        };
        let rep = command_in(
            &PrePushArgs {
                root: Some(r.clone()),
                ..args()
            },
            &r,
            &stdin,
            &fake(None, Err("x")),
            crate::local_sccache::Lazy::off(),
            Some(&gates),
        )
        .unwrap();
        let (ran, readied) = (gates.ran.lock().unwrap().clone(), gates.readied.lock().unwrap().clone());
        (rep, ran, readied)
    };
    let (rep, ran, readied) = run(vec!["libduckdb".into()]);
    assert_eq!(readied, vec![0], "the entry asked once, before any row: {}", rep.text);
    assert!(ran.is_empty(), "no row runs on a tree that is not ready: {ran:?}");
    assert_ne!(rep.exit, Exit::Ok, "never a pass: {}", rep.text);
    let rows = rep.data["gates"].as_array().expect("the report lists the rows");
    // The rows that would have run are NOT MEASURED for the missing prerequisite (this fixture also has rows that are not measured or
    // broken for reasons of its own: no Cargo workspace, no active-apps file).
    let for_it: Vec<&serde_json::Value> = rows
        .iter()
        .filter(|g| g["verdict"] == "not measured" && g["reason"].as_str().is_some_and(|r| r.contains("libduckdb")))
        .collect();
    assert!(!for_it.is_empty(), "{}", rep.data);
    assert!(
        for_it
            .iter()
            .all(|g| g["next"].as_str().unwrap().contains("./dev worktree ready --needs libduckdb")),
        "{}",
        rep.data
    );
    assert!(
        rep.text.contains("libduckdb") && rep.text.contains("./dev worktree ready --needs libduckdb"),
        "{}",
        rep.text
    );
    assert!(!rep.text.contains("does not compile"), "{}", rep.text);
    // Control: a ready tree runs its rows, after the step.
    let (rep, ran, readied) = run(Vec::new());
    assert_eq!(readied, vec![0], "{}", rep.text);
    assert!(!ran.is_empty(), "a ready tree runs its rows: {}", rep.text);
}

/// Decision 550: a developer's push runs no slow row (the host tests CI runs) and starts no detached run; the control is the same commit
/// pushed as a tag (the full gate), which says nothing of a developer push. What the push left out is named by `untested_line`
/// (`push_shape.rs`), pinned there with its positive control.
#[test]
fn a_developer_push_runs_no_slow_row_and_starts_no_detached_run() {
    use super::super::push_shape::detached_row;
    let (_d, r, _one, two) = repo();
    let zero = "0".repeat(40);
    let gates = standin_dev();
    let push = |remote_ref: &str, g: &super::Fake| {
        command_in(
            &PrePushArgs {
                root: Some(r.clone()),
                ..args()
            },
            &r,
            &format!("refs/heads/x {two} {remote_ref} {zero}\n"),
            &fake(None, Err("x")),
            crate::local_sccache::Lazy::off(),
            Some(g),
        )
        .unwrap()
    };
    let dev = push("refs/heads/feat/x", &gates);
    assert!(
        gates.ran.lock().unwrap().iter().all(|id| !detached_row(id)),
        "no slow row runs in the push"
    );
    assert!(
        dev.data.get("slow_run").is_none() && !dev.text.contains("run detached"),
        "{}",
        dev.text
    );
    let tag_gates = standin_dev();
    let tag = push("refs/tags/x-v1.0.0", &tag_gates);
    assert!(!tag.text.contains("developer push:"), "{}", tag.text);
}

/// Decision 550 (review P1-3): a push to main is judged by the guard and runs only the rows CI does not run for their reach, measured from
/// main's old tip. A landing that is not held refuses with no row run; a due row that fails refuses a push whose CI is green (positive
/// control: the same row passing lets it through); no other row runs (the control: a tag's full gate runs them).
#[test]
fn a_main_push_runs_only_the_guard_and_the_rows_ci_does_not_run() {
    let (_d, r, one, two) = repo();
    let line = format!("refs/heads/x {two} refs/heads/main {one}\n");
    let run = |landing: Landing, fail: &[&str]| {
        let mut l = fake(None, Err("x"));
        l.landing = landing;
        let gates = super::Fake {
            dev_program: Some("/x/dev".into()),
            fail: fail.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        let rep = command_in(
            &PrePushArgs {
                root: Some(r.clone()),
                ..args()
            },
            &r,
            &line,
            &l,
            crate::local_sccache::Lazy::off(),
            Some(&gates),
        )
        .unwrap();
        let ran = gates.ran.lock().unwrap().clone();
        (rep, ran, l.asked.borrow().clone())
    };
    for (landing, exit) in [
        (Landing::Refused("CI is not green: red".into()), Exit::Findings),
        (Landing::NotHeld("CI: the run is cancelled".into()), Exit::NotMeasured),
        (Landing::NotHeld("CI: the run could not be read".into()), Exit::NotMeasured),
    ] {
        let (rep, ran, _) = run(landing, &[]);
        assert_eq!(rep.exit, exit, "{}", rep.text);
        assert!(ran.is_empty(), "a refused push runs no row: {ran:?}");
    }
    let (rep, ran, asked) = run(Landing::Landable, &[]);
    assert!(asked.iter().any(|q| q.starts_with("landing ")), "the guard asked: {asked:?}");
    assert!(
        ran.iter().all(|id| crate::gate_rows::runs_at_main_push(id)),
        "only the rows CI does not run: {ran:?}"
    );
    assert!(rep.text.contains("main's old tip"), "measured from main's old tip: {}", rep.text);
    // A due row that cannot be measured refuses a push whose CI is green (ER-33): here the generator registry of the fixture is unreadable.
    assert_eq!(rep.exit, Exit::NotMeasured, "{}", rep.text);
    assert!(
        rep.text.contains("goldens"),
        "the row that was due and not measured is named: {}",
        rep.text
    );
    let (branch_ran, _) = rows_run(&format!("refs/heads/x {two} refs/tags/x-v1.0.0 {}\n", "0".repeat(40)), &r);
    assert!(
        branch_ran
            .iter()
            .any(|id| !crate::gate_rows::is_slow(id) && !crate::gate_rows::runs_at_main_push(id)),
        "positive control: a tag runs the other rows: {branch_ran:?}"
    );
}

/// The executor of the gates with a stand-in for this program: in a test process the real one is the test harness, which the
/// rows `./dev` runs itself must never start (`tool_cache::self_exe`).
fn standin_dev() -> super::Fake {
    super::Fake {
        dev_program: Some("/x/dev".into()),
        ..Default::default()
    }
}

/// The gates of this run were measured afresh, none read from the record: commit-lint and gates-register
/// went to the executor (started as the stand-in) and passed.
fn assert_measured_afresh<E: std::fmt::Debug>(got: &Result<paddock_cli::Report, E>, gates: &super::Fake) {
    let rep = got.as_ref().unwrap_or_else(|e| panic!("no report: {e:?}"));
    let rows = rep.data["gates"].as_array().expect("the report lists the gates of the run");
    let verdict = |id: &str| rows.iter().find(|g| g["id"] == id).map(|g| g["verdict"].clone());
    assert_eq!(verdict("commit-lint"), Some(serde_json::json!("passed")), "{rep:?}");
    assert_eq!(verdict("gates-register"), Some(serde_json::json!("passed")), "{rep:?}");
    assert!(gates.ran.lock().unwrap().contains(&"gates-register".to_string()), "{rep:?}");
}

/// A record measured from a nearer base (a local train, a branch's old commit) checked less than a push from an older base
/// needs: it counts only for a push measured from its own base or a newer one, or through the records of the bases between.
#[test]
fn a_pass_record_counts_only_for_a_push_measured_from_its_base_or_an_older_one() {
    let (_d, r, one, two) = repo();
    std::fs::write(r.join("a.txt"), "3\n").unwrap();
    git_text(&r, &["commit", "-q", "-am", "three"]).unwrap();
    let three = git_text(&r, &["rev-parse", "HEAD"]).unwrap().trim().to_string();
    let l = fake(None, Err("no run"));
    known::write_record(&r, &state(&r), &three, &two, &[], 5, &pass_for(&r, &three)).unwrap();
    let (found, trail) = known::find(&r, &state(&r), None, std::slice::from_ref(&three), &[one.as_str()], &l);
    assert!(found.is_none(), "{trail:?}");
    assert!(
        trail[0].contains("measured from") && trail[0].contains(&two[..12]) && trail[0].contains("no valid pass record of its own"),
        "{trail:?}"
    );
    let (found, _) = known::find(&r, &state(&r), None, std::slice::from_ref(&three), &[two.as_str()], &l);
    assert!(found.is_some(), "its own base");
    // A base no remote-tracking ref holds (a local commit) takes no record, even a newer one.
    let (found, trail) = known::find(&r, &state(&r), None, std::slice::from_ref(&three), &[three.as_str()], &l);
    assert!(found.is_none() && trail[0].contains("on no remote-tracking ref"), "{trail:?}");
    // Through the record of the base in between: two was measured from one, so three's record covers a push from one.
    known::write_record(&r, &state(&r), &two, &one, &[], 5, &pass_for(&r, &two)).unwrap();
    let (found, trail) = known::find(&r, &state(&r), None, std::slice::from_ref(&three), &[one.as_str()], &l);
    assert!(found.is_some(), "{trail:?}");
    // A record that does not name its base commit proves nothing.
    let rec = state(&r).join("records").join(format!("{three}.json"));
    let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&rec).unwrap()).unwrap();
    v.as_object_mut().unwrap().remove("base_commit");
    std::fs::write(&rec, v.to_string()).unwrap();
    let (found, _) = known::find(&r, &state(&r), None, std::slice::from_ref(&three), &[two.as_str()], &l);
    assert!(found.is_none());
}

fn reads<'a>(files: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    move |p| files.iter().find(|(n, _)| *n == p).map(|(_, t)| t.to_string())
}
const MANIFEST: &str = r#"{"dependencies":{"yaml":"^2.9.1"}}"#;
const LOCK: &str = r#"{"packages":{"node_modules/yaml":{"version":"2.9.1"}}}"#;

#[test]
fn the_node_install_is_stale_when_a_version_differs_missing_or_unreadable_and_ready_when_equal() {
    let ok = [
        ("node_modules/.package-lock.json", LOCK),
        ("package-lock.json", LOCK),
        ("conformance/package.json", MANIFEST),
    ];
    assert_eq!(node_env_problem(false, &reads(&ok)), None);
    let old = r#"{"packages":{"node_modules/yaml":{"version":"2.8.0"}}}"#;
    let stale = [
        ("node_modules/.package-lock.json", old),
        ("package-lock.json", LOCK),
        ("conformance/package.json", MANIFEST),
    ];
    let why = node_env_problem(false, &reads(&stale)).unwrap();
    assert!(why.contains("2.8.0") && why.contains("2.9.1"), "{why}");
    let gone = [
        ("node_modules/.package-lock.json", r#"{"packages":{}}"#),
        ("package-lock.json", LOCK),
        ("conformance/package.json", MANIFEST),
    ];
    assert!(node_env_problem(false, &reads(&gone)).unwrap().contains("missing"));
    assert!(node_env_problem(false, &reads(&[])).unwrap().contains("nothing is installed"));
    assert!(
        node_env_problem(false, &reads(&ok[..2])).is_some(),
        "an unreadable manifest is a problem, not a pass"
    );
    assert!(
        node_env_problem(true, &reads(&ok))
            .unwrap()
            .contains("throw-away worktree has no node_modules")
    );
}

/// Whether npm's packages are installed is asked only while a check runs in the JavaScript host. Nothing is installed in this repository.
#[test]
fn the_conformance_row_asks_for_the_npm_install_only_while_a_check_needs_node() {
    let (_d, r, _, _) = repo();
    let l = fake(None, Err("no run"));
    let a = PrePushArgs {
        root: Some(r.clone()),
        only: vec!["conformance".into()],
        ..args()
    };
    std::fs::create_dir(r.join("conformance")).unwrap();
    for (only, verdict) in [("", "passed"), (r#""C23""#, "not measured")] {
        let text = format!(r#"{{"conformance": {{"app": "p", "root": ".", "only": [{only}], "strict": [], "rust": ["C39"]}}}}"#);
        std::fs::write(r.join("conformance/paddock.ci.json"), text).unwrap();
        git_text(&r, &["add", "conformance"]).unwrap();
        git_text(&r, &["commit", "-q", "-m", "contract"]).unwrap();
        let head = git_text(&r, &["rev-parse", "HEAD"]).unwrap().trim().to_string();
        let rep = command_in(
            &a,
            &r,
            &push_line(&head),
            &l,
            crate::local_sccache::Lazy::off(),
            Some(&standin_dev()),
        )
        .unwrap();
        let rows = rep.data["gates"].as_array().expect("the rows of the run");
        let row = rows.iter().find(|g| g["id"] == "conformance").expect("the row");
        assert_eq!(row["verdict"], verdict, "only=[{only}]: {}", rep.text);
        assert_eq!(rep.text.contains("nothing is installed here"), !only.is_empty(), "{}", rep.text);
    }
}

/// `./dev land`'s slim push check (`--set land`) leaves a pass record scoped to its row set. The developer-push hook of the same
/// commit reuses it (the rows are the same: both leave exactly the slow rows to CI), but it is no full-set pass for anything else
/// (ER-33), and a full-set record still stands for the developer push.
#[test]
fn a_land_record_stands_for_the_developer_push_hook_and_for_nothing_wider() {
    use known::Scope;
    let (_d, r, _one, two) = repo();
    let l = fake(None, Err("no run"));
    known::write_record_scoped(
        &r,
        &state(&r),
        &two,
        "origin/main",
        &["fmt crates".into()],
        7,
        &pass_for(&r, &two),
        Scope::Land,
    )
    .unwrap();
    let pushed = std::slice::from_ref(&two);
    let (found, trail) = known::find_for(&r, &state(&r), None, pushed, &["origin/main"], &l, Scope::Land);
    assert!(found.is_some(), "the developer push reuses it: {trail:?}");
    let (found, trail) = known::find_for(&r, &state(&r), None, pushed, &["origin/main"], &l, Scope::Full);
    assert!(found.is_none(), "a full-set push does not: {trail:?}");
    assert!(trail.iter().any(|t| t.contains("land")), "the trail says why: {trail:?}");
    let (found, _) = known::find(&r, &state(&r), None, pushed, &["origin/main"], &l);
    assert!(found.is_none(), "the default lookup needs a full-set record");
    assert!(
        !known::has_record(&r, &state(&r), &two),
        "a land record is no evidence to measure a later push from"
    );
    // A full record stands for both.
    known::write_record_scoped(&r, &state(&r), &two, "origin/main", &[], 8, &pass_for(&r, &two), Scope::Full).unwrap();
    for need in [Scope::Land, Scope::Full] {
        let (found, trail) = known::find_for(&r, &state(&r), None, pushed, &["origin/main"], &l, need);
        assert!(found.is_some(), "{need:?}: {trail:?}");
    }
    assert!(known::has_record(&r, &state(&r), &two));
}

#[test]
fn only_the_land_set_and_the_all_set_leave_a_record_each_with_its_own_scope() {
    use crate::pre_push::train_split::RowSet;
    use known::Scope;
    let with = |set: RowSet| {
        let mut a = args();
        a.refs_from_stdin = false;
        a.set = Some(set);
        a
    };
    assert_eq!(known::scope_of(&with(RowSet::All)), Some(Scope::Full));
    assert_eq!(known::scope_of(&with(RowSet::Land)), Some(Scope::Land));
    assert_eq!(known::scope_of(&with(RowSet::Slow)), None);
    assert!(known::recordable(&with(RowSet::Land), 0, 0, Exit::Ok));
    assert!(!known::recordable(&with(RowSet::Land), 0, 0, Exit::NotMeasured));
    assert!(!known::recordable(&with(RowSet::Slow), 0, 0, Exit::Ok));
    // The hook's own run with the land set is not a hook run: evidence is looked up only for the all set.
    let mut a = args();
    a.set = Some(RowSet::Land);
    assert!(!known::applicable(&a, &["a".repeat(40)]));
}

/// A push to main needs main's guard and the rows CI does not run; the rows the landing check already passed on that exact commit are
/// not run again, the ones it did not pass (the host tests of `tests tools/x`) still are.
#[test]
fn a_land_record_gives_a_push_to_main_the_rows_it_passed_and_only_those() {
    use known::Scope;
    let (_d, r, _one, two) = repo();
    let rows = ["goldens".to_string(), "member-audits".to_string()];
    assert!(
        known::reusable_rows(&r, &state(&r), &two, "origin/main", Scope::Land).is_none(),
        "no record"
    );
    known::write_record_scoped(&r, &state(&r), &two, "origin/main", &rows, 9, &pass_for(&r, &two), Scope::Land).unwrap();
    let got = known::reusable_rows(&r, &state(&r), &two, "origin/main", Scope::Land).unwrap();
    assert_eq!(
        (got.id.as_str(), got.rows.as_slice()),
        (format!("{}@9", &two[..12]).as_str(), &rows[..])
    );
    // `goldens` stands only for generators the record names (this one names none): the other rows are reused, it runs.
    assert_eq!(got.rows_for(&Ok(vec!["g1".into()])), ["member-audits"]);
    // Another commit has none.
    assert!(known::reusable_rows(&r, &state(&r), &"b".repeat(40), "origin/main", Scope::Land).is_none());
}

/// A registry of one generator (`g1`, marked by `docs/g1/**`), the active-apps register the run reads and the installed-packages file the
/// conformance rows look for, so that a landing check of this fixture can end clean and leave a record (a documentation-only change
/// reaches no Cargo workspace).
fn clean_fixture(r: &Path) -> String {
    // returns "<old tip of main> <head>"
    std::fs::write(
        r.join("docs/generators.toml"),
        "version = 1\n\n[[generator]]\nid = \"g1\"\nwhat = \"x\"\ncheck = [\"true\"]\nregenerate = \"none: x\"\npaths = [\"docs/g1/**\"]\ncost = \"fast\"\n",
    )
    .unwrap();
    std::fs::write(
        r.join("docs/ci-active-apps.toml"),
        "decided = \"2026-11-24\"\nby = \"user\"\nreason = \"fixture\"\nactive = []\nnext = []\n",
    )
    .unwrap();
    std::fs::write(r.join(".gitignore"), "node_modules\n").unwrap();
    std::fs::create_dir_all(r.join("node_modules")).unwrap();
    std::fs::write(r.join("node_modules/.package-lock.json"), "{}\n").unwrap();
    // What the conformance rows look for.
    std::fs::write(r.join("package-lock.json"), "{}\n").unwrap();
    std::fs::create_dir_all(r.join("conformance")).unwrap();
    std::fs::write(r.join("conformance/package.json"), "{}\n").unwrap();
    std::fs::write(
        r.join("conformance/paddock.ci.json"),
        include_str!("../../../../../conformance/paddock.ci.json"),
    )
    .unwrap();
    git_text(r, &["add", "-A"]).unwrap();
    git_text(r, &["commit", "-q", "-m", "chore: the registers the checks read"]).unwrap();
    let setup = git_text(r, &["rev-parse", "HEAD"]).unwrap().trim().to_string();
    // The old tip of main; the change under test is one documentation file that only the generator reads.
    git_text(r, &["update-ref", "refs/remotes/origin/main", &setup]).unwrap();
    std::fs::create_dir_all(r.join("docs/g1")).unwrap();
    std::fs::write(r.join("docs/g1/x.md"), "1\n").unwrap();
    git_text(r, &["add", "-A"]).unwrap();
    git_text(r, &["commit", "-q", "-m", "docs: the generator's input"]).unwrap();
    let head = git_text(r, &["rev-parse", "HEAD"]).unwrap().trim().to_string();
    format!("{setup} {head}")
}

fn row_verdict(rep: &paddock_cli::Report, id: &str) -> Option<serde_json::Value> {
    rep.data["gates"]
        .as_array()?
        .iter()
        .find(|g| g["id"] == id)
        .map(|g| g["verdict"].clone())
}

fn record_of(r: &Path, sha: &str) -> serde_json::Value {
    let text = std::fs::read_to_string(state(r).join("records").join(format!("{sha}.json"))).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// A landing check and the push to main of the same commit, through the real path and nothing written by hand (landing 39 itself, a push
/// check measured from an earlier head, is NOT covered: the push to main needs everything since main's old tip, and no base record names that): the landing's push check (`--set land`,
/// run by `command_in`) leaves the record, and the push of that commit to main, whose own measure from main's old tip finds `g1` due,
/// skips `goldens` because the record says it checked `g1`. The record is read back for the generator ids, so a `command_in` that no
/// longer writes them fails here at the push to main (the row would run), and the control says what a record without them does.
#[test]
fn the_landing_check_records_the_generators_goldens_checked_and_the_push_to_main_skips_the_row_for_them() {
    let (_d, r, _one, _two) = repo();
    let both = clean_fixture(&r);
    let (one, head) = both.split_once(' ').unwrap();
    let (one, head) = (one.to_string(), head.to_string());
    let gates = standin_dev();
    let l = fake(None, Err("no run"));
    let land = PrePushArgs {
        root: Some(r.clone()),
        refs_from_stdin: false,
        set: Some(crate::pre_push::train_split::RowSet::Land),
        ..args()
    };
    let first = command_in(&land, &r, "", &l, crate::local_sccache::Lazy::off(), Some(&gates)).unwrap();
    assert_eq!(row_verdict(&first, "goldens"), Some(serde_json::json!("passed")), "{}", first.text);
    assert_eq!(first.exit, Exit::Ok, "the landing check is clean here: {}", first.text);
    let rec = record_of(&r, &head);
    assert_eq!(rec["goldens_ids"], serde_json::json!(["g1"]), "the run wrote the ids: {rec}");
    assert!(rec["gates"].as_array().unwrap().iter().any(|g| g == "goldens"));
    assert_eq!(rec[known::STAGE], "landing", "a missing approval stopped this run: {rec}");
    // The push to main of the same commit.
    let mut landable = fake(None, Err("no run"));
    landable.landing = Landing::Landable;
    let to_main = format!("refs/heads/x {head} refs/heads/main {one}\n");
    let push = PrePushArgs {
        root: Some(r.clone()),
        ..args()
    };
    let started = standin_dev();
    let main = command_in(&push, &r, &to_main, &landable, crate::local_sccache::Lazy::off(), Some(&started)).unwrap();
    assert_eq!(row_verdict(&main, "goldens"), Some(serde_json::json!("skipped")), "{}", main.text);
    assert!(
        !started.ran.lock().unwrap().contains(&"goldens".to_string()),
        "the row was not started"
    );
    // The control: the same record without the ids (what a run that forgot to write them leaves) runs the row at the push to main.
    let mut stripped = rec.clone();
    stripped.as_object_mut().unwrap().remove("goldens_ids");
    std::fs::write(state(&r).join("records").join(format!("{head}.json")), stripped.to_string()).unwrap();
    let again_started = standin_dev();
    let again = command_in(
        &push,
        &r,
        &to_main,
        &landable,
        crate::local_sccache::Lazy::off(),
        Some(&again_started),
    )
    .unwrap();
    assert_ne!(row_verdict(&again, "goldens"), Some(serde_json::json!("skipped")), "{}", again.text);
    // The second control: the record names another generator than the one due here (`g1`), so the row runs.
    let mut other = rec.clone();
    other["goldens_ids"] = serde_json::json!(["other"]);
    std::fs::write(state(&r).join("records").join(format!("{head}.json")), other.to_string()).unwrap();
    let third_started = standin_dev();
    let third = command_in(
        &push,
        &r,
        &to_main,
        &landable,
        crate::local_sccache::Lazy::off(),
        Some(&third_started),
    )
    .unwrap();
    assert_ne!(
        row_verdict(&third, "goldens"),
        Some(serde_json::json!("skipped")),
        "a record that checked another generator does not stand for g1: {}",
        third.text
    );
    assert!(
        third_started.ran.lock().unwrap().contains(&"goldens".to_string()),
        "the row was started"
    );
}

/// CI leaves to the landing whether an entry ever stood on main, so a push to main runs `conformance`, unless a record of the landing's own
/// strictness holds it. There and in the landing's push check the row is told that it has the last word and that the base is origin/main,
/// whatever the caller's shell says.
#[test]
fn conformance_runs_at_a_push_to_main_as_the_last_word_unless_the_landing_check_passed_it() {
    let (_d, r, _one, _two) = repo();
    let both = clean_fixture(&r);
    let (one, head) = both.split_once(' ').unwrap();
    let mut vars = paddock_testkit::env_lock();
    vars.set("PADDOCK_BASE_REF", "HEAD");
    vars.set("PADDOCK_PLAN_SELECTION", "{}");
    let mut landable = fake(None, Err("no run"));
    landable.landing = Landing::Landable;
    let run = |a: &PrePushArgs, stdin: &str| {
        let gates = standin_dev();
        let rep = command_in(a, &r, stdin, &landable, crate::local_sccache::Lazy::off(), Some(&gates)).unwrap();
        let told = gates.told.lock().unwrap().iter().find(|(id, _)| id == "conformance").cloned();
        (told.map(|(_, env)| env), rep)
    };
    let env = |of: &[(&str, &str)]| -> Vec<(String, String)> { of.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() };
    let last_word = env(&[("PADDOCK_APPROVAL_STAGE", "landing"), ("PADDOCK_BASE_REF", "origin/main")]);
    let hook = || PrePushArgs {
        root: Some(r.clone()),
        ..args()
    };
    let (main, branch) = (
        format!("refs/heads/x {head} refs/heads/main {one}\n"),
        format!("refs/heads/x {head} refs/heads/x {}\n", "0".repeat(40)),
    );
    let ignored = "not used here: PADDOCK_BASE_REF, PADDOCK_PLAN_SELECTION.";

    let (told, rep) = run(&hook(), &main);
    assert_eq!(told, Some(last_word.clone()), "{}", rep.text);
    assert!(rep.text.contains(ignored), "{}", rep.text);
    // The control: a branch's push is no landing, and it keeps the base that it was given.
    let (told, rep) = run(&hook(), &branch);
    assert_eq!(told, Some(env(&[("PADDOCK_APPROVAL_STAGE", "branch-push")])), "{}", rep.text);
    assert!(!rep.text.contains(ignored), "{}", rep.text);
    let (told, rep) = run(&hook(), &main);
    assert!(told.is_some(), "the branch's own record doesn't hold it: {}", rep.text);

    let land = PrePushArgs {
        refs_from_stdin: false,
        set: Some(crate::pre_push::train_split::RowSet::Land),
        ..hook()
    };
    let (told, rep) = run(&land, "");
    assert_eq!((told, rep.exit), (Some(last_word), Exit::Ok), "{}", rep.text);
    assert!(rep.text.contains(ignored), "{}", rep.text);
    let (told, rep) = run(&hook(), &main);
    assert_eq!(told, None, "the landing's record holds it: {}", rep.text);
}

/// A generator main finds due that the record did not check is run, one the record checked is skipped, and a due list that could not be
/// told is run (ER-33).
#[test]
fn goldens_stands_only_for_the_generators_the_record_checked() {
    let reuse = known::Reusable {
        id: "x@1".into(),
        rows: vec!["goldens".into(), "member-audits".into()],
        generators: Some(vec!["g1".into()]),
        stage: None,
    };
    assert!(reuse.rows_for(&Ok(vec!["g1".into()])).contains(&"goldens".to_string()));
    assert!(!reuse.rows_for(&Ok(vec!["g1".into(), "g2".into()])).contains(&"goldens".to_string()));
    assert!(!reuse.rows_for(&Err("not told".into())).contains(&"goldens".to_string()));
    assert!(reuse.rows_for(&Err("not told".into())).contains(&"member-audits".to_string()));
    // `conformance` stands only when that run judged as a landing does.
    for (stage, stands) in [
        (None, false),
        (Some(paddock_approvals::Stage::BranchPush), false),
        (Some(paddock_approvals::Stage::Landing), true),
    ] {
        let with = known::Reusable {
            rows: vec!["conformance".into()],
            stage,
            ..reuse.clone()
        };
        assert_eq!(with.rows_for(&Ok(vec![])).len(), usize::from(stands), "{stage:?}");
    }
    let none = known::Reusable { generators: None, ..reuse };
    assert!(
        !none.rows_for(&Ok(vec![])).contains(&"goldens".to_string()),
        "a record that names none stands for none"
    );
}

/// A repository whose one crate in `crates/` changed since main: `(folder, root, main's old tip, head)`.
pub(super) fn repo_with_a_crate() -> (tempfile::TempDir, PathBuf, String, String) {
    let (d, r, _one, _two) = repo();
    let write = |file: &str, text: &str| {
        let p = r.join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    write("crates/Cargo.toml", "[workspace]\nmembers = [\"a\"]\nresolver = \"2\"\n");
    write(
        "crates/a/Cargo.toml",
        "[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write("crates/a/src/lib.rs", "//! One.\n");
    write(
        "crates/Cargo.lock",
        "version = 4\n\n[[package]]\nname = \"a\"\nversion = \"0.1.0\"\n",
    );
    clean_fixture(&r);
    let old = git_text(&r, &["rev-parse", "HEAD"]).unwrap().trim().to_string();
    git_text(&r, &["update-ref", "refs/remotes/origin/main", &old]).unwrap();
    write("crates/a/src/lib.rs", "//! Two.\n");
    git_text(&r, &["commit", "-q", "-am", "feat: two"]).unwrap();
    let head = git_text(&r, &["rev-parse", "HEAD"]).unwrap().trim().to_string();
    (d, r, old, head)
}

/// The rows started, and the report, of a push of `stdin`, or by hand (`None`), with the arguments as `with` changes them. The landing
/// of main is held. No earlier run's record stands for it.
pub(super) fn rows_with(r: &Path, stdin: Option<&str>, with: impl Fn(&mut PrePushArgs)) -> (Vec<String>, paddock_cli::Report) {
    let head = git_text(r, &["rev-parse", "HEAD"]).unwrap();
    let record = state(r).join("records").join(format!("{}.json", head.trim()));
    if record.try_exists().unwrap() {
        std::fs::remove_file(&record).unwrap();
    }
    let gates = standin_dev();
    let mut a = PrePushArgs {
        root: Some(r.to_path_buf()),
        refs_from_stdin: stdin.is_some(),
        ..args()
    };
    with(&mut a);
    let mut look = fake(None, Err("no run"));
    look.landing = Landing::Landable;
    let off = crate::local_sccache::Lazy::off();
    let rep = command_in(&a, r, stdin.unwrap_or_default(), &look, off, Some(&gates)).unwrap();
    let mut ran = gates.ran.lock().unwrap().clone();
    ran.sort();
    (ran, rep)
}

/// A push of `stdin`, or a run by hand, with another tool than main's: the rows started, and the report. `main-reads` ends with 5 or 6.
fn with_another_tool(r: &Path, stdin: Option<&str>, set: Option<RowSet>, warns: bool) -> (Vec<String>, paddock_cli::Report) {
    let gates = super::Fake {
        fail: if warns { vec!["main-reads".into()] } else { vec![] },
        ..standin_dev()
    };
    let a = PrePushArgs {
        root: Some(r.to_path_buf()),
        refs_from_stdin: stdin.is_some(),
        set,
        no_reuse: true,
        ..args()
    };
    let mut look = fake(None, Err("no run"));
    look.landing = Landing::Landable;
    look.mains_tool = Err("this one (a) is not main's (b)".into());
    let off = crate::local_sccache::Lazy::off();
    let rep = command_in(&a, r, stdin.unwrap_or_default(), &look, off, Some(&gates)).unwrap();
    let ran = gates.ran.lock().unwrap().clone();
    (ran, rep)
}

/// Roadmap 2165: a commit was made while the check ran. Over HTTP git sent it, and its check had seen the one before.
#[test]
fn a_branch_that_moved_while_it_was_checked_is_not_sent() {
    let (_d, r, old, head) = repo_with_a_crate();
    let zero = "0".repeat(40);
    let git = |args: &[&str]| git_text(&r, args).unwrap();
    git(&["update-ref", "refs/heads/x", &head]);
    let push = |lines: &str, meanwhile: &[&str]| {
        let checked = || {
            if !meanwhile.is_empty() {
                git(meanwhile);
            }
            Ok(paddock_cli::Report::new(serde_json::json!({}), "Safe to push."))
        };
        of_what_is_sent(&r, lines, checked).unwrap()
    };
    let branch = format!("refs/heads/x {head} refs/heads/x {zero}\n");
    let by_commit = format!("{head} {head} refs/heads/y {zero}\n");
    let deleted = format!("(delete) {zero} refs/heads/z {old}\n");
    assert_eq!(push(&(branch.clone() + &by_commit + &deleted), &[]).exit, Exit::Ok);
    let moved = push(&(by_commit + &branch), &["update-ref", "refs/heads/x", &old]);
    assert_eq!(moved.exit, Exit::Findings);
    assert!(
        moved.text.contains(&format!("is at {old} now")) && moved.text.contains("push again"),
        "{}",
        moved.text
    );
    git(&["update-ref", "refs/heads/x", &head]);
    let gone = push(&branch, &["update-ref", "--no-deref", "refs/heads/x", &zero]);
    assert!(gone.exit == Exit::Findings && gone.text.contains("is gone now"), "{}", gone.text);
}

/// Roadmap 1910: when main's tool is another build, a branch's push and a run by hand ask it, and what it says stops nothing: the push ends
/// with 0, the row is no pass, and its name stands on the last line. With main's own build, at a landing and in a push to main it isn't asked.
#[test]
fn graph_main_reads_warns_and_stops_no_push() {
    let (_d, r, old, head) = repo_with_a_crate();
    let zero = "0".repeat(40);
    let push = format!("refs/heads/x {head} refs/heads/feat/x {zero}\n");
    let shown = |rep: &paddock_cli::Report| {
        let gates = rep.data["gates"].as_array().unwrap();
        gates.iter().find(|g| g["id"] == "main-reads").unwrap().clone()
    };
    let asked = |ran: &[String]| ran.iter().filter(|id| *id == "main-reads").count();
    for stdin in [Some(push.as_str()), None] {
        let (ran, rep) = with_another_tool(&r, stdin, None, true);
        assert_eq!(asked(&ran), 1, "{stdin:?}: {ran:?}");
        assert_eq!(rep.exit, Exit::Ok, "{}", rep.text);
        assert_eq!(shown(&rep)["verdict"], "warning", "{}", rep.text);
        assert_eq!(rep.data["warned"], 1);
        assert_eq!(rep.data["failed"], 0);
        let last = rep.text.lines().last().unwrap();
        assert_eq!(last, "WARNING (1, stops nothing, see above): main-reads");
        assert!(rep.text.contains("Safe to push."), "{}", rep.text);
        assert!(!rep.text.contains("ok            main-reads"), "never a pass: {}", rep.text);
    }
    // The control: it passes, and nothing is said.
    let (ran, rep) = with_another_tool(&r, Some(&push), None, false);
    assert_eq!((asked(&ran), rep.exit), (1, Exit::Ok), "{}", rep.text);
    assert!(shown(&rep)["verdict"] == "passed" && !rep.text.contains("WARNING"), "{}", rep.text);

    let to_main = format!("refs/heads/x {head} refs/heads/main {old}\n");
    for (name, stdin, set) in [("land", None, Some(RowSet::Land)), ("main", Some(to_main.as_str()), None)] {
        let (ran, rep) = with_another_tool(&r, stdin, set, true);
        assert_eq!(asked(&ran), 0, "{name}");
        assert!(shown(&rep)["verdict"] == "skipped", "{name}: {}", rep.text);
        assert!(
            rep.text.contains("at a landing main's own tool judges the branch"),
            "{name}: {}",
            rep.text
        );
    }
    // The same build as main's: `rows_with` says so.
    let (ran, rep) = rows_with(&r, Some(&push), |_| {});
    assert_eq!(asked(&ran), 0);
    assert!(rep.text.contains("the same build as main's tool"), "{}", rep.text);
}

/// How often a push of `stdin` made the tree ready.
pub(super) fn readied(r: &Path, stdin: &str) -> usize {
    let gates = super::Fake {
        not_ready: Some(Vec::new()),
        ..standin_dev()
    };
    let a = PrePushArgs {
        root: Some(r.to_path_buf()),
        ..args()
    };
    let off = crate::local_sccache::Lazy::off();
    command_in(&a, r, stdin, &fake(None, Err("no run")), off, Some(&gates)).unwrap();
    gates.readied.lock().unwrap().len()
}

/// The other tool than main's (an older hook started the worktree's own) refuses a red proof before any row, and so does a push that
/// carries more than the proof. Every other push does not ask.
#[test]
fn graph_a_red_proof_is_checked_by_mains_tool_alone_and_goes_alone() {
    let (_d, r, old, head) = repo_with_a_crate();
    let zero = "0".repeat(40);
    let push = |local: &str, remote: &str, mains_tool: Result<(), String>| {
        let gates = standin_dev();
        let a = PrePushArgs {
            root: Some(r.clone()),
            ..args()
        };
        let mut look = fake(None, Err("no run"));
        look.landing = Landing::Landable;
        look.mains_tool = mains_tool;
        let was = if remote == "refs/heads/main" { &old } else { &zero };
        let line = format!("{local} {head} {remote} {was}\n");
        let off = crate::local_sccache::Lazy::off();
        let rep = command_in(&a, &r, &line, &look, off, Some(&gates)).unwrap();
        let ran = gates.ran.lock().unwrap().len();
        (ran, rep)
    };
    let other = || Err("this one (a) is not main's (b)".to_string());
    let git = |a: &[&str]| git_text(&r, a).unwrap();
    let (feat, proof) = ("refs/heads/feat/x", "refs/heads/measure/x");

    let (ran, rep) = push(feat, proof, other());
    assert_eq!((ran, rep.exit), (0, Exit::NotMeasured), "{}", rep.text);
    assert!(
        rep.text.contains("not main's (b)") && rep.text.contains("./dev hooks install") && rep.text.contains("<sha>:refs/heads/measure/"),
        "{}",
        rep.text
    );
    let (ran, rep) = push(feat, feat, other());
    assert!(ran > 0 && rep.exit == Exit::Ok, "another branch keeps its own tool: {}", rep.text);
    // Known by its local name, and by the branch of the worktree.
    assert_eq!(push(proof, feat, Ok(())).1.exit, Exit::Findings);
    git(&["checkout", "-q", "-b", "measure/x"]);
    for (local, remote) in [("HEAD", feat), (&head, "refs/tags/v2"), (&head, "refs/heads/main")] {
        let (ran, rep) = push(local, remote, Ok(()));
        assert_eq!((ran, rep.exit), (0, Exit::Findings), "{remote}: {}", rep.text);
        assert!(rep.text.contains("is pushed alone") && rep.text.contains(remote), "{}", rep.text);
    }
    let (ran, rep) = push("HEAD", proof, Ok(()));
    assert!(ran > 0 && rep.exit == Exit::Ok, "{}", rep.text);
    // Git that cannot say which branch it is: refused.
    std::fs::write(r.join(".git/HEAD"), "ref: \n").unwrap();
    let said = super::super::proof_guard::check(&r, "", &|| Ok(())).unwrap();
    assert!(said.1.contains("is not known"), "{}", said.1);
}

/// A question the gate can't go on without stops the push with git's words and a next step.
#[test]
fn a_push_stops_when_git_cannot_say_what_it_brings() {
    let (_d, r, _one, two) = repo();
    let run = |base: Option<String>| {
        let a = PrePushArgs {
            root: Some(r.clone()),
            base,
            ..args()
        };
        let looks = fake(None, Err("no run"));
        let gates = super::Fake::default();
        let got = command_in(&a, &r, &push_line(&two), &looks, crate::local_sccache::Lazy::off(), Some(&gates));
        got.map(|report| report.text).map_err(|e| format!("{e:?}"))
    };
    let stranger = git_text(&r, &["commit-tree", "HEAD^{tree}", "-m", "alone"]).unwrap();
    let why = run(Some(stranger.trim().to_string())).unwrap_err();
    assert!(why.contains("There is no merge base") && why.contains("git fetch origin"), "{why}");

    std::fs::write(r.join(".git/index"), "no index").unwrap();
    let why = run(Some("HEAD~1".into())).unwrap_err();
    assert!(
        why.contains("what the working tree changes") && why.contains("Run `git status`"),
        "{why}"
    );
}

/// A push of a worktree's clean HEAD builds in the worktree's own folder, which goes with it (roadmap 1783). It built in `target` inside the
/// worktree, everything a second time beside the builder's.
#[test]
fn graph_a_push_from_a_worktree_builds_in_the_worktrees_own_recorded_folder() {
    let (d, r, _one, two) = repo();
    let targets = d.path().join("dev-targets");
    // The run that started this test names the machine's own folder.
    let mut env = paddock_testkit::env_lock();
    env.set(crate::places::DEV_TARGETS_ENV, &targets);
    env.remove("CARGO_TARGET_DIR");
    let wt = targets.join("wt").join("one");
    let git = |at: &Path, a: &[&str]| git_text(at, a).unwrap_or_else(|| panic!("git {a:?}"));
    git(&r, &["worktree", "add", "-q", "-b", "feat/x", &wt.to_string_lossy(), &two]);
    std::fs::create_dir_all(wt.join("crates/a/src")).unwrap();
    std::fs::write(wt.join("crates/Cargo.toml"), "[workspace]\nmembers = [\"a\"]\nresolver = \"3\"\n").unwrap();
    std::fs::write(
        wt.join("crates/a/Cargo.toml"),
        "[package]\nname = \"a\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    std::fs::write(
        wt.join("crates/Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"a\"\nversion = \"0.0.0\"\n",
    )
    .unwrap();
    std::fs::write(wt.join("crates/a/src/lib.rs"), "").unwrap();
    git(&wt, &["add", "crates"]);
    git(&wt, &["commit", "-q", "-m", "three"]);
    let three = git(&wt, &["rev-parse", "HEAD"]).trim().to_string();
    let run = |dry_run: bool| {
        let a = PrePushArgs {
            root: Some(wt.clone()),
            dry_run,
            ..args()
        };
        command_in(
            &a,
            &wt,
            &push_line(&three),
            &fake(Some(""), Ok(1)),
            crate::local_sccache::Lazy::off(),
            Some(&standin_dev()),
        )
        .unwrap()
    };
    let own = crate::worktree::build_dir::folder_for(&targets, &wt, "crates");
    let listed = run(true);
    let clippy = listed.data["gates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == "clippy crates")
        .expect("the row is due");
    assert!(clippy["command"].as_str().unwrap().contains(&*own.to_string_lossy()), "{clippy}");
    assert!(!own.try_exists().unwrap(), "a list makes nothing");
    run(false);
    let record = crate::disk::record::read(&own).unwrap().expect("the folder has an owner record");
    assert_eq!(record.link, crate::worktree::git::key(&wt), "so it goes with the worktree");
}

/// A record that is there and cannot be read proves nothing, and the reason stands in the trail.
#[test]
fn a_pass_record_that_cannot_be_read_is_no_pass_and_the_trail_says_why() {
    use known::Scope;
    let (_d, r, one, two) = repo();
    let l = fake(None, Err("no run"));
    let pushed = std::slice::from_ref(&two);
    let file = state(&r).join("records").join(format!("{two}.json"));
    known::write_record(&r, &state(&r), &two, "origin/main", &["goldens".into()], 7, &pass_for(&r, &two)).unwrap();
    assert!(known::has_record(&r, &state(&r), &two), "the control");
    let unread = |what: &str| {
        let (found, trail) = known::find(&r, &state(&r), None, pushed, &["origin/main"], &l);
        assert!(found.is_none(), "{what}: {trail:?}");
        assert!(
            trail[0].contains("the pass record") && trail[0].contains("cannot be read"),
            "{what}: {trail:?}"
        );
        assert!(!known::has_record(&r, &state(&r), &two), "{what}");
        assert!(
            known::reusable_rows(&r, &state(&r), &two, "origin/main", Scope::Land).is_none(),
            "{what}"
        );
    };
    std::fs::write(&file, "{ cut").unwrap();
    unread("cut");
    // `./dev branches open` must not call a branch unfinished whose record it can't read.
    let shown = |head: &str| crate::pre_push::open_records::pass_record(&r, head, "origin/main");
    let why = shown(&two).unwrap_err();
    assert!(why.contains("cannot be read"), "{why}");
    assert_eq!(shown(&one), Ok(None), "a head without a record");
    // One that is there and does not count says why, too.
    let pass = pass_for(&r, &two);
    let write = |scope| known::write_record_scoped(&r, &state(&r), &two, "origin/main", &["fmt".into()], 7, &pass, scope).unwrap();
    write(Scope::Full);
    let good = std::fs::read_to_string(&file).unwrap();
    assert!(shown(&two).unwrap().is_some(), "the control");
    write(Scope::Land);
    assert!(shown(&two).unwrap_err().contains("left the host tests"));
    assert!(!known::has_record(&r, &state(&r), &two), "no full record");
    let written = serde_json::from_str::<serde_json::Value>(&good).unwrap();
    let base = written["base_commit"].to_string();
    let tree = written["evidence"]["subject"]["tree"].as_str().expect("the tree it was made on");
    for (from, to, says) in [
        (r#""scope":"full""#, r#""scope":"odd""#, "scope"),
        (&format!(r#""base_commit":{base}"#), r#""base_commit":1"#, "measured from"),
        (r#""gates":["fmt"]"#, r#""gates":1"#, "rows"),
        (&format!(r#""sha":"{two}","tree""#), r#""sha":"0","tree""#, "another commit"),
        (tree, &"0".repeat(40), "does not prove this commit: the tree of"),
    ] {
        assert!(good.contains(from), "{from} in {good}");
        std::fs::write(&file, good.replace(from, to)).unwrap();
        let why = shown(&two).unwrap_err();
        assert!(why.contains(says), "{says}: {why}");
    }
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    unread("a folder in its place");
}

/// What an app declares is not known: its Windows lint runs, and an app without a contract has none.
#[test]
fn an_app_whose_contract_cannot_be_read_gets_its_windows_lint() {
    let d = tempfile::tempdir().unwrap();
    let app = d.path().join("apps/x");
    std::fs::create_dir_all(&app).unwrap();
    let plan = serde_json::json!({ "packages": { "apps/x": ["x-app"] } });
    let lints = || {
        let env = std::collections::HashMap::new();
        super::super::read_facts(d.path(), &plan, &env, &super::Fake::default())
            .windows_clippy
            .len()
    };
    assert_eq!(lints(), 0, "it has none");
    std::fs::write(app.join("paddock.ci.json"), "{ cut").unwrap();
    assert_eq!(lints(), 1);
}

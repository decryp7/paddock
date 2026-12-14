//! `merge ready-check` against fixture repositories (`paddock_testkit::git_fixture`, rule 102) with a stand-in for the static rows: the
//! stand-in reads the MERGED tree it is handed, so a branch that merges textually and no longer builds goes red for the right reason.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use crate::ci_runs::rule54::member::MemberState;
use crate::merge_check::gates::GateRun;
use crate::merge_check::sync_member::Made;
use paddock_testkit::git_fixture::{copy_tree, lf_only, template};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

/// A git of the fixture (waits for it, reads what it printed: no kill, no pid).
#[allow(clippy::disallowed_methods)]
fn git(dir: &Path, args: &[&str]) -> String {
    let out = crate::git_env::git()
        .arg("-C")
        .arg(dir)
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
}

fn commit(d: &Path, files: &[(&str, &str)], subject: &str) {
    for (f, t) in files {
        std::fs::write(d.join(f), t).unwrap();
    }
    git(d, &["add", "--all"]);
    git(d, &["commit", "-q", "-m", subject]);
}

/// `main` (and `origin/main`) moved on from `base`: `gone.txt` is deleted and `a.txt` line 2 is `Y`. Branches made on `base`:
/// `clean` (a new file), `conflict` (`a.txt` line 2 is `X`), `broken` (a new file that needs `gone.txt`, which main deleted: it merges
/// textually and no longer builds), `old` (`base` itself: already in main).
struct Fixture {
    dir: tempfile::TempDir,
    /// The test's own dev-targets folder (its worktree root is `wt` below it), removed with the value.
    _targets: tempfile::TempDir,
    wt_root: PathBuf,
}

fn repo() -> Fixture {
    let t = template("ready-check", include_str!("tests.rs"), |b, _| {
        git(b, &["init", "-q", "-b", "main"]);
        lf_only(b);
        commit(b, &[("a.txt", "1\n2\n3\n"), ("gone.txt", "x\n")], "base");
        git(b, &["branch", "old"]);
        git(b, &["checkout", "-q", "-b", "clean"]);
        commit(b, &[("clean.txt", "c\n")], "feat: clean");
        git(b, &["checkout", "-q", "-b", "conflict", "main"]);
        commit(b, &[("a.txt", "1\nX\n3\n")], "feat: conflict");
        git(b, &["checkout", "-q", "-b", "broken", "main"]);
        commit(b, &[("uses.txt", "needs gone.txt\n")], "feat: broken");
        git(b, &["checkout", "-q", "main"]);
        std::fs::remove_file(b.join("gone.txt")).unwrap();
        commit(b, &[("a.txt", "1\nY\n3\n")], "feat: main moves on");
        git(b, &["update-ref", "refs/remotes/origin/main", "main"]);
        // Every branch is pushed: a member's commit is origin's head (decision 364).
        for name in ["old", "clean", "conflict", "broken"] {
            git(b, &["update-ref", &format!("refs/remotes/origin/{name}"), name]);
        }
    });
    let dir = tempfile::tempdir().unwrap();
    copy_tree(&t, dir.path());
    // The worktree root and its parent (the dev-targets folder) are the test's own, outside the repository.
    let targets = tempfile::tempdir().unwrap();
    let wt_root = targets.path().join("wt");
    std::fs::create_dir_all(&wt_root).unwrap();
    git(dir.path(), &["config", "paddock.worktreeRoot", &wt_root.display().to_string()]);
    Fixture {
        dir,
        _targets: targets,
        wt_root,
    }
}

impl Fixture {
    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Everything the command must not touch: every ref and what HEAD names.
    fn refs(&self) -> String {
        format!(
            "{}\n{}",
            git(self.path(), &["for-each-ref"]),
            git(self.path(), &["rev-parse", "HEAD"])
        )
    }

    /// The worktrees git lists (the primary only, when nothing is left) and the folders under the worktree root.
    fn left_behind(&self) -> (usize, Vec<String>) {
        let listed = git(self.path(), &["worktree", "list", "--porcelain"])
            .lines()
            .filter(|l| l.starts_with("worktree "))
            .count();
        let folders = std::fs::read_dir(&self.wt_root)
            .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        (listed, folders)
    }
}

/// A stand-in for the rows, built from a closure that sees the checkout the rows are run in.
struct Fake<F: Fn(&Path) -> Result<GateRun, String> + Sync>(F);

impl<F: Fn(&Path) -> Result<GateRun, String> + Sync> StaticGates for Fake<F> {
    fn run(&self, root: &Path, _base: &str, since: &Result<String, String>) -> Result<GateRun, String> {
        assert!(since.is_ok(), "the fork point is read for every merged branch");
        (self.0)(root)
    }
}

fn answer(code: i32, rows: &[(&str, &str, &str)]) -> Result<GateRun, String> {
    let gates: Vec<_> = rows
        .iter()
        .map(|(id, v, why)| json!({"id": id, "verdict": v, "reason": why, "log": format!("/runs/{id}.log")}))
        .collect();
    Ok(GateRun {
        code: Some(code),
        text: String::new(),
        wire: Some(json!({"ok": true, "gates": gates})),
    })
}

const GREEN: [(&str, &str, &str); 6] = [
    ("conformance", "passed", ""),
    ("gates-register", "passed", ""),
    ("clippy crates", "passed", ""),
    ("clippy-windows crates", "passed", ""),
    ("goldens", "skipped", ""),
    ("overlap-tests", "skipped", ""),
];

/// "The compiler": a checkout whose `uses.txt` needs a file the tree no longer has fails Clippy with the first error line.
fn compiles(root: &Path) -> Result<GateRun, String> {
    if let Ok(uses) = std::fs::read_to_string(root.join("uses.txt")) {
        let needed = uses.trim().strip_prefix("needs ").unwrap().to_string();
        if !root.join(&needed).exists() {
            let mut rows = GREEN.to_vec();
            rows[2] = ("clippy crates", "failed", "error[E0432]: unresolved import `gone`\nsecond line");
            return answer(5, &rows);
        }
    }
    answer(0, &GREEN)
}

/// "The planner and the trial reader": what a branch reaches and what its trial says, by branch name; `NoRelease` reaches no app.
struct FakeLook {
    required: &'static [&'static str],
    state: fn(&BTreeSet<String>) -> MemberState,
    asked: Mutex<Vec<(String, String)>>,
}

impl Look for FakeLook {
    fn required(&self, _root: &Path, _head: &str, _bases: &[String]) -> Result<BTreeSet<String>, String> {
        Ok(self.required.iter().map(|a| (*a).to_string()).collect())
    }

    fn state(&self, _root: &Path, head: &str, synced: Option<&str>, _bases: &[String]) -> MemberState {
        self.asked
            .lock()
            .unwrap()
            .push((synced.unwrap_or("").to_string(), head.to_string()));
        (self.state)(&self.required.iter().map(|a| (*a).to_string()).collect())
    }
}

struct NoRelease;

impl Look for NoRelease {
    fn required(&self, _root: &Path, _head: &str, _bases: &[String]) -> Result<BTreeSet<String>, String> {
        Ok(BTreeSet::new())
    }

    fn state(&self, _root: &Path, _head: &str, _synced: Option<&str>, _bases: &[String]) -> MemberState {
        panic!("a branch that reaches no release app reads no trial")
    }
}

/// A tree with no prerequisites register: nothing to prepare (what the other fixtures are).
struct NoRegister;

impl Readiness for NoRegister {
    fn ready(&self, _root: &Path, _needs: &[String]) -> Result<Option<Made>, String> {
        Ok(None)
    }
}

/// The real step's stand-in: records what each tree was asked for and makes `ui/dist` in the tree when asked for `ui-dist`, or says
/// `answer` when that is a refusal.
struct FakeReady {
    asked: Mutex<Vec<Vec<String>>>,
    exit: Exit,
}

impl Readiness for FakeReady {
    fn ready(&self, root: &Path, needs: &[String]) -> Result<Option<Made>, String> {
        self.asked.lock().unwrap().push(needs.to_vec());
        if self.exit == Exit::Ok && needs.iter().any(|n| n == "ui-dist") {
            std::fs::create_dir_all(root.join("ui/dist")).unwrap();
        }
        let text = if self.exit == Exit::Ok {
            vec!["ready: ui-dist made (0.0 s)".to_string()]
        } else {
            vec!["::error::ready: ui-dist NOT MEASURED: the build failed. Next step: ./dev deps ui".to_string()]
        };
        Ok(Some(Made {
            text,
            exit: self.exit,
            data: json!([]),
            not_ready: Vec::new(),
        }))
    }
}

/// `needs-ui`: a branch whose change makes the generator `ui-gen` due, and that generator needs `ui-dist` (docs/generators.toml of the
/// branch itself, as the register is part of the tree the rows read).
fn needs_ui_branch(r: &Fixture) {
    git(r.path(), &["checkout", "-q", "-b", "needs-ui", "old"]);
    std::fs::create_dir_all(r.path().join("docs")).unwrap();
    std::fs::create_dir_all(r.path().join("ui")).unwrap();
    commit(
        r.path(),
        &[
            (
                "docs/generators.toml",
                "version = 1\n[[generator]]\nid = \"ui-gen\"\nwhat = \"w\"\ncheck = [\"true\"]\nregenerate = \"true\"\npaths = [\"ui/**\"]\ncost = \"fast\"\nneeds = [\"ui-dist\"]\n",
            ),
            (
                "docs/prerequisites.toml",
                "version = 1\n[[prerequisite]]\nid = \"ui-dist\"\nwhat = \"w\"\nscope = \"worktree\"\nwhen = \"on-demand\"\ncost = \"heavy\"\ncheck = \"setup\"\nsetup = \"./dev x\"\nlock = \"l\"\nowner = \"o\"\n",
            ),
            ("ui/x.ts", "1\n"),
        ],
        "feat: needs ui",
    );
    git(r.path(), &["update-ref", "refs/remotes/origin/needs-ui", "needs-ui"]);
    git(r.path(), &["checkout", "-q", "main"]);
}

/// "The generator row": it reads `ui/dist` of the merged tree and cannot look without it, as `gen_dir check` cannot.
fn reads_ui_dist(root: &Path) -> Result<GateRun, String> {
    if root.join("ui/x.ts").exists() && !root.join("ui/dist").exists() {
        let mut rows = GREEN.to_vec();
        rows[4] = (
            "goldens",
            "not measured",
            "ui/dist is missing: ./dev worktree ready --needs ui-dist",
        );
        return answer(6, &rows);
    }
    answer(0, &GREEN)
}

#[test]
fn a_branch_whose_due_generator_needs_ui_dist_is_measured_because_ready_check_made_it_first() {
    let r = repo();
    needs_ui_branch(&r);
    let ready = FakeReady {
        asked: Mutex::new(Vec::new()),
        exit: Exit::Ok,
    };
    let names = vec!["needs-ui".to_string()];
    let (report, _) = run(
        Some(r.path()),
        &names,
        "origin/main",
        &Fake(reads_ui_dist),
        &NoRelease,
        &ready,
        1,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert_eq!(verdicts(&report), [("needs-ui".to_string(), "ok".to_string())]);
    // asked once for what the due generator needs, in the merged tree, and for nothing else
    assert_eq!(ready.asked.lock().unwrap().as_slice(), [vec!["ui-dist".to_string()]]);
}

#[test]
fn positive_control_without_the_preparation_the_same_branch_is_not_measured() {
    let r = repo();
    needs_ui_branch(&r);
    let names = vec!["needs-ui".to_string()];
    let (report, _) = run(
        Some(r.path()),
        &names,
        "origin/main",
        &Fake(reads_ui_dist),
        &NoRelease,
        &NoRegister,
        1,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(
        verdicts(&report),
        [("needs-ui".to_string(), "not measured".to_string())],
        "{}",
        report.text
    );
}

#[test]
fn a_tree_that_cannot_be_made_ready_is_not_measured_with_the_cause_and_the_rows_do_not_run() {
    let r = repo();
    needs_ui_branch(&r);
    let ready = FakeReady {
        asked: Mutex::new(Vec::new()),
        exit: Exit::NotMeasured,
    };
    let never = Fake(|_: &Path| -> Result<GateRun, String> { panic!("rows on a tree that is not ready are not run") });
    let names = vec!["needs-ui".to_string()];
    let (report, _) = run(
        Some(r.path()),
        &names,
        "origin/main",
        &never,
        &NoRelease,
        &ready,
        1,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(
        verdicts(&report),
        [("needs-ui".to_string(), "not measured".to_string())],
        "{}",
        report.text
    );
    assert!(report.text.contains("ui-dist NOT MEASURED"), "{}", report.text);
}

fn check(r: &Fixture, names: &[&str], rows: &(dyn StaticGates + Sync), lanes: usize) -> (Report, Spawns) {
    let names: Vec<String> = names.iter().map(|n| (*n).to_string()).collect();
    run(
        Some(r.path()),
        &names,
        "origin/main",
        rows,
        &NoRelease,
        &NoRegister,
        lanes,
        &AtomicBool::new(false),
    )
    .unwrap()
}

/// The text with every run of blanks one space: the names are padded to one column.
fn flat(text: &str) -> String {
    text.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
}

fn verdicts(report: &Report) -> Vec<(String, String)> {
    report.data["branches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            (
                b["branch"].as_str().unwrap().to_string(),
                b["verdict"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[test]
fn a_clean_branch_reports_ok() {
    let r = repo();
    let (report, _) = check(&r, &["clean"], &Fake(compiles), 1);
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert!(
        report.text.lines().any(|l| l.split_whitespace().eq(["clean", "ok"])),
        "{}",
        report.text
    );
    assert_eq!(report.data["all_ok"], true);
}

/// Decision 364, the replay of trains bh and bi: `chore/gates-review-deletions` was measured at the main checkout's stale local branch
/// (behind origin), whose old head conflicts with main, while origin's head (which had merged main) is clean. Here `stale` is local at
/// its old head (`a.txt` line 2 is `X`: conflicts with main's `Y`) and origin's head has merged main. Ready-check measures origin's head,
/// says `ok`, and names the local copy with both commits and the fix. Red on the old resolver (local first): `conflict: a.txt`.
#[test]
fn a_stale_local_branch_behind_origin_is_not_measured_origins_head_is_and_the_line_names_both() {
    let r = repo();
    let d = r.path();
    git(d, &["checkout", "-q", "-b", "stale", "old"]);
    commit(d, &[("a.txt", "1\nX\n3\n")], "feat: stale's first head");
    let old = git(d, &["rev-parse", "HEAD"]);
    git(d, &["merge", "-q", "-X", "theirs", "--no-edit", "main"]);
    commit(d, &[("stale.txt", "s\n")], "feat: after merging main");
    let new = git(d, &["rev-parse", "HEAD"]);
    git(d, &["update-ref", "refs/remotes/origin/stale", &new]);
    git(d, &["checkout", "-q", "main"]);
    git(d, &["branch", "-f", "stale", &old]);
    // The shape: the local branch is an ancestor of origin's, its head conflicts with main and origin's does not.
    assert!(crate::git::Git::new(d).is_ancestor(&old, &new).unwrap());
    let (report, _) = check(&r, &["stale"], &Fake(compiles), 1);
    assert_eq!(verdicts(&report), [("stale".to_string(), "ok".to_string())], "{}", report.text);
    assert_eq!(report.data["branches"][0]["sha"], json!(new));
    let line = report.text.lines().find(|l| l.starts_with("stale")).unwrap();
    assert!(
        line.contains(&old[..9]) && line.contains(&new[..9]) && line.contains("git branch -f stale origin/stale"),
        "{line}"
    );
    // Control: once the local copy is put right, nothing is noted.
    git(d, &["branch", "-f", "stale", &new]);
    let (fixed, _) = check(&r, &["stale"], &Fake(compiles), 1);
    assert!(!fixed.text.contains("git branch -f"), "{}", fixed.text);
}

#[test]
fn a_conflicting_branch_reports_conflict_with_its_paths() {
    let r = repo();
    let never = Fake(|_: &Path| -> Result<GateRun, String> { panic!("a conflicting branch is not run through the rows") });
    let (report, _) = check(&r, &["conflict"], &never, 1);
    assert_eq!(report.exit, Exit::Findings, "{}", report.text);
    assert!(report.text.contains("conflict  conflict: a.txt"), "{}", report.text);
    assert_eq!(report.data["branches"][0]["paths"], json!(["a.txt"]));
}

#[test]
fn a_branch_that_no_longer_builds_reports_red_with_the_row_and_its_first_error() {
    let r = repo();
    let (report, _) = check(&r, &["broken"], &Fake(compiles), 1);
    assert_eq!(report.exit, Exit::Findings, "{}", report.text);
    assert!(
        report
            .text
            .contains("broken  red: clippy crates: error[E0432]: unresolved import `gone` (log: /runs/clippy crates.log)"),
        "{}",
        report.text
    );
    assert!(
        !report.text.contains("second line"),
        "only the first error line is shown: {}",
        report.text
    );
    let b = &report.data["branches"][0];
    assert_eq!(
        (b["row"].as_str(), b["log"].as_str()),
        (Some("clippy crates"), Some("/runs/clippy crates.log"))
    );
}

/// Positive control (ER-33): hiding the signal is not a pass. Rows that cannot look, an unknown branch and a rows answer without the
/// required rows are `not measured`, exit 6, never `ok`.
#[test]
fn rows_that_cannot_look_and_unknown_branches_are_not_measured_never_ok() {
    let r = repo();
    let (report, _) = check(&r, &["clean", "nope"], &Fake(|_: &Path| Err("no tool".to_string())), 2);
    assert_eq!(report.exit, Exit::NotMeasured, "{}", report.text);
    let v = verdicts(&report);
    assert_eq!(
        v,
        [
            ("clean".to_string(), "not measured".to_string()),
            ("nope".to_string(), "not measured".to_string())
        ]
    );
    assert!(
        flat(&report.text).contains("nope not measured: nope has no pushed copy"),
        "{}",
        report.text
    );
    let (dropped, _) = check(&r, &["clean"], &Fake(|_: &Path| answer(0, &GREEN[..2])), 1);
    assert_eq!(dropped.exit, Exit::NotMeasured, "{}", dropped.text);
}

#[test]
fn a_branch_already_in_the_base_is_ok_without_running_the_rows() {
    let r = repo();
    let calls = AtomicUsize::new(0);
    let rows = Fake(|_: &Path| {
        calls.fetch_add(1, Ordering::SeqCst);
        answer(0, &GREEN)
    });
    let (report, _) = check(&r, &["old"], &rows, 1);
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert!(report.text.contains("old  ok (already in origin/main)"), "{}", report.text);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

/// One line per branch in the order given, whatever order the lanes finish in; the JSON says the same; any broken branch is non-zero.
#[test]
fn one_line_per_branch_in_the_order_given_and_the_json_agrees() {
    let r = repo();
    let names = ["broken", "clean", "conflict", "old", "nope"];
    let (report, _) = check(&r, &names, &Fake(compiles), 4);
    let lines: Vec<&str> = report
        .text
        .lines()
        .filter(|l| names.iter().any(|n| l.starts_with(&format!("{n} "))))
        .collect();
    let order: Vec<&str> = lines.iter().map(|l| l.split_whitespace().next().unwrap()).collect();
    assert_eq!(order, names, "{}", report.text);
    assert_eq!(report.exit, Exit::Findings);
    assert_eq!(report.data["all_ok"], false);
    let kinds: Vec<String> = verdicts(&report).into_iter().map(|(_, v)| v).collect();
    assert_eq!(kinds, ["red", "ok", "conflict", "ok", "not measured"]);
    assert_eq!(report.json()["ok"], true, "the report is one JSON object");
    assert!(
        report.text.contains("::error::merge ready-check: 3 of 5 branch(es) are not ready"),
        "{}",
        report.text
    );
}

/// The lock file of lane `k` of the fixture.
fn lock_of(r: &Fixture, k: usize) -> PathBuf {
    r.path().join(".git/paddock/ready-check").join(format!("lane-{k}.lock"))
}

/// Whether the lane's lock is free now (a claim that is dropped at once).
fn lane_is_free(r: &Fixture, k: usize) -> bool {
    matches!(
        paddock_proc::InstanceLock::claim(&lock_of(r, k)).unwrap(),
        paddock_proc::Claim::Acquired(_)
    )
}

/// No ref moves, only lane folders are made, and every lock is free again on every way out: ok, conflict, red, rows that cannot look,
/// rows that panic.
#[test]
fn lanes_are_the_only_folders_no_ref_moves_and_every_lock_is_free_after_every_path() {
    let r = repo();
    let before = r.refs();
    let cases: [(&str, &(dyn StaticGates + Sync)); 5] = [
        ("clean", &Fake(compiles)),
        ("conflict", &Fake(compiles)),
        ("broken", &Fake(compiles)),
        ("clean", &Fake(|_: &Path| Err("no tool".to_string()))),
        (
            "clean",
            &Fake(|_: &Path| -> Result<GateRun, String> { panic!("a bug in the rows") }),
        ),
    ];
    for (name, rows) in cases {
        let (report, _) = check(&r, &[name], rows, 1);
        let (listed, folders) = r.left_behind();
        assert_eq!(
            (listed, folders.as_slice()),
            (2, &["ready-check-lane-0".to_string()][..]),
            "after {name}: {}",
            report.text
        );
        assert_eq!(r.refs(), before, "after {name}");
        assert!(lane_is_free(&r, 0), "the lane's lock is held after {name}");
    }
    // The panic is that branch's `not measured`, with its cause; the command goes on with the next branch in the same lane.
    let (report, _) = check(
        &r,
        &["clean", "broken"],
        &Fake(|_: &Path| -> Result<GateRun, String> { panic!("a bug in the rows") }),
        1,
    );
    assert!(
        flat(&report.text).contains("clean not measured: the check of this branch stopped on a bug of the tool: a bug in the rows"),
        "{}",
        report.text
    );
    assert!(
        flat(&report.text).contains("broken not measured: the check of this branch stopped"),
        "{}",
        report.text
    );
}

/// Nothing of the previous branch is in the next one: the file the first branch added (tracked, merged) and the file its rows left
/// (untracked, a nested repository too) are gone when the second branch starts in the same lane.
#[test]
fn no_state_of_the_previous_branch_leaks_into_the_next() {
    let r = repo();
    let seen = Mutex::new(Vec::new());
    let rows = Fake(|root: &Path| {
        let has = |f: &str| root.join(f).exists();
        seen.lock()
            .unwrap()
            .push((has("clean.txt"), has("uses.txt"), has("leak.txt"), has("nested")));
        std::fs::write(root.join("leak.txt"), "x").unwrap();
        std::fs::create_dir(root.join("nested")).unwrap();
        git(&root.join("nested"), &["init", "-q"]);
        compiles(root)
    });
    // `clean` adds clean.txt; `broken` adds uses.txt (needs gone.txt, so it is red, but only the starting state matters here).
    let (report, _) = check(&r, &["clean", "broken"], &rows, 1);
    assert_eq!(report.exit, Exit::Findings, "{}", report.text);
    let seen = seen.into_inner().unwrap();
    // First branch: its own file only. Second: its own file only, none of the first's, no leftover of the rows.
    assert_eq!(seen, [(true, false, false, false), (false, true, false, false)], "{}", report.text);
}

/// The lane is held under its lock for the whole use, a held lane is skipped, and a lane whose holder is gone (the kernel drops a
/// dead holder's lock, `paddock_proc::InstanceLock`) is taken over and its worktree reused, not made again.
#[test]
fn a_lane_is_locked_while_in_use_skipped_when_held_and_taken_over_when_its_holder_is_gone() {
    let r = repo();
    // While the rows run, a second claim of the lane in use is refused.
    let held_during = Mutex::new(None);
    let rows = Fake(|root: &Path| {
        *held_during.lock().unwrap() = Some(lane_is_free(&r, 0));
        assert!(root.ends_with("ready-check-lane-0"), "{}", root.display());
        compiles(root)
    });
    check(&r, &["clean"], &rows, 1);
    assert_eq!(
        held_during.into_inner().unwrap(),
        Some(false),
        "the lane's lock was free while its rows ran"
    );
    assert!(lane_is_free(&r, 0), "and free again after");
    // A live holder of lane 0 (another run): this run uses lane 1.
    let holder = match paddock_proc::InstanceLock::claim(&lock_of(&r, 0)).unwrap() {
        paddock_proc::Claim::Acquired(l) => l,
        other => panic!("{other:?}"),
    };
    let used = Mutex::new(Vec::new());
    let rows = Fake(|root: &Path| {
        used.lock().unwrap().push(root.file_name().unwrap().to_string_lossy().into_owned());
        compiles(root)
    });
    check(&r, &["clean"], &rows, 1);
    assert_eq!(used.lock().unwrap().as_slice(), ["ready-check-lane-1"]);
    // The holder ends (the kernel frees its lock): the next run takes lane 0 over, with the worktree it already has.
    drop(holder);
    let before = r.left_behind();
    used.lock().unwrap().clear();
    let (report, _) = check(&r, &["clean"], &rows, 1);
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert_eq!(used.lock().unwrap().as_slice(), ["ready-check-lane-0"]);
    assert_eq!(r.left_behind(), before, "no new folder: the lane was reused");
}

/// A run that was killed leaves its lanes; the next run uses them and makes no new leftover.
///
/// How many lanes a run makes is the number of lanes it holds at once, which depends on how its threads interleave (a thread that
/// starts late may take a lane an early one already freed): one to three for three branches, and a later run that overlaps more may
/// rightly make one more. So the first run here holds all three lanes at the same time (each stand-in row waits for the other two to
/// arrive, no timing assumed, ER-12): it leaves exactly lanes 0 to 2, and the second run, however its threads interleave, can only
/// take those.
#[test]
fn a_second_run_reuses_the_lanes_of_the_first_and_makes_no_new_folder() {
    let r = repo();
    let meet = Meet::new();
    let together = Fake(|root: &Path| {
        meet.arrive();
        let met = meet.all_here(3);
        let done = if met {
            compiles(root)
        } else {
            Err("the other lanes never arrived".into())
        };
        meet.leave();
        done
    });
    let (report, _) = check(&r, &["clean", "clean", "clean"], &together, 3);
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert_eq!(
        meet.peak.load(Ordering::SeqCst),
        3,
        "the three lanes were never inside the rows together"
    );
    let first = r.left_behind().1;
    assert_eq!(first.len(), 3, "{first:?}");
    check(&r, &["clean", "broken", "conflict"], &Fake(compiles), 3);
    let second = r.left_behind().1;
    assert!(
        second.iter().all(|f| first.contains(f)) && second.len() == first.len(),
        "a new folder was made: {first:?} then {second:?}"
    );
}

/// The interleaving the old assertion ("a second run makes no new folder") got wrong under load, made explicit: a first run that held one
/// lane at a time leaves lane 0 only; a second run that holds three at once reuses lane 0 and makes exactly the two it lacks, never a
/// second folder for a lane that exists and never more than the limit.
#[test]
fn a_run_that_holds_more_lanes_at_once_than_the_earlier_one_makes_only_the_missing_lanes() {
    let r = repo();
    check(&r, &["clean", "clean", "clean"], &Fake(compiles), 1);
    assert_eq!(r.left_behind().1, [scratch::lane_name(0)], "one lane at a time leaves one lane");
    let meet = Meet::new();
    let together = Fake(|root: &Path| {
        meet.arrive();
        let met = meet.all_here(3);
        let done = if met {
            compiles(root)
        } else {
            Err("the other lanes never arrived".into())
        };
        meet.leave();
        done
    });
    let (report, _) = check(&r, &["clean", "clean", "clean"], &together, 3);
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    let mut after = r.left_behind().1;
    after.sort();
    assert_eq!(after, [scratch::lane_name(0), scratch::lane_name(1), scratch::lane_name(2)]);
}

/// With every lane held by other runs nothing is measured, and the verdict says why (never a pass).
#[test]
fn with_every_lane_held_nothing_is_measured_and_the_run_says_why() {
    let r = repo();
    let _held: Vec<_> = (0..MAX_LANES)
        .map(|k| match paddock_proc::InstanceLock::claim(&lock_of(&r, k)).unwrap() {
            paddock_proc::Claim::Acquired(l) => l,
            other => panic!("{other:?}"),
        })
        .collect();
    let (report, _) = check(&r, &["clean"], &Fake(compiles), 2);
    assert_eq!(report.exit, Exit::NotMeasured, "{}", report.text);
    assert!(
        report
            .text
            .contains("every one of the 4 lanes is held by another `merge ready-check` run"),
        "{}",
        report.text
    );
}

/// A rendezvous for the stand-in rows: `arrive` counts a lane in, `all_here` is true once `n` lanes have arrived. Arrivals are never
/// counted out, so a lane that arrived late still sees the others after they have left (a count of the lanes *inside* would not: the
/// first lane to see both leaves at once and the late one then waits for a partner that is gone, until its deadline).
struct Meet {
    arrived: AtomicUsize,
    inside: AtomicUsize,
    peak: AtomicUsize,
}

impl Meet {
    fn new() -> Self {
        Meet {
            arrived: AtomicUsize::new(0),
            inside: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
        }
    }

    fn arrive(&self) {
        self.arrived.fetch_add(1, Ordering::SeqCst);
        let now = self.inside.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
    }

    fn leave(&self) {
        self.inside.fetch_sub(1, Ordering::SeqCst);
    }

    /// Spins until `n` lanes have arrived; the deadline is a hang detector (ER-12), the answer is whether they did.
    fn all_here(&self, n: usize) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while self.arrived.load(Ordering::SeqCst) < n {
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::yield_now();
        }
        true
    }
}

/// The interleaving that made the lane test wait for its whole deadline under load, made explicit and single-threaded: the second lane
/// arrives, the first sees both and leaves, and only then does the second look. It must still see that both arrived.
#[test]
fn a_late_lane_still_sees_the_lane_that_already_left() {
    let m = Meet::new();
    m.arrive();
    m.arrive();
    assert!(m.all_here(2));
    m.leave();
    assert!(m.all_here(2), "the second lane would wait for a partner that is gone");
    m.leave();
}

/// The lanes really run side by side: two stand-ins that each wait for the other can only finish when two lanes run at once. No timing
/// is assumed (ER-12): the wait ends on the other lane's arrival, and its deadline only detects a hang.
#[test]
fn branches_run_in_parallel_lanes_up_to_the_limit() {
    let r = repo();
    let meet = Meet::new();
    let rows = Fake(|root: &Path| {
        meet.arrive();
        let met = meet.all_here(2);
        let done = if met {
            compiles(root)
        } else {
            Err("the other lane never arrived".into())
        };
        meet.leave();
        done
    });
    let (report, _) = check(&r, &["clean", "clean"], &rows, 2);
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert_eq!(meet.peak.load(Ordering::SeqCst), 2, "two lanes were never inside the rows together");
    // With one lane the branches go one after the other.
    let inside = AtomicUsize::new(0);
    let peak = AtomicUsize::new(0);
    let counting = Fake(|root: &Path| {
        let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
        peak.fetch_max(now, Ordering::SeqCst);
        let done = compiles(root);
        inside.fetch_sub(1, Ordering::SeqCst);
        done
    });
    let (_, _) = check(&r, &["clean", "clean", "clean"], &counting, 1);
    assert_eq!(peak.load(Ordering::SeqCst), 1);
}

/// Budget (rule 85): the refs and the base are read once however many branches there are, and each branch costs a fixed number of git
/// starts of its own: N branches cost `shared + N * K`, never N reads of the refs. The first version looked each branch up with its own
/// `git rev-parse`; this pins the shared reads at 2 (the base, the refs) and a branch at 6 (merge, MERGE_HEAD, commit, merge-base, then
/// the lane's reset and clean; a conflict: merge, diff, reset, clean = 4).
#[test]
fn the_git_starts_do_not_grow_with_the_number_of_branches_beyond_a_fixed_cost_each() {
    const SHARED: usize = 2;
    const PER_MERGED_BRANCH: usize = 4 + 2;
    const PER_CONFLICTED_BRANCH: usize = 2 + 2;
    let r = repo();
    for n in [2, 8] {
        let names: Vec<&str> = std::iter::repeat_n("clean", n).collect();
        let (_, spawns) = check(&r, &names, &Fake(compiles), 4);
        assert_eq!(spawns.shared, SHARED, "{n} branches: {spawns:?}");
        assert_eq!(spawns.per_branch, vec![PER_MERGED_BRANCH; n], "{n} branches: {spawns:?}");
    }
    let (_, spawns) = check(&r, &["conflict", "clean"], &Fake(compiles), 2);
    assert_eq!(spawns.per_branch, [PER_CONFLICTED_BRANCH, PER_MERGED_BRANCH], "{spawns:?}");
}

#[test]
fn a_list_file_gives_the_first_word_of_each_line_and_skips_comments_and_blanks() {
    let text = "# the queue\nfix/a c054e61a behind:122 trial of fix/a: run 9675 is red\n\n  fix/b  \nrefactor/c 98692e028\n";
    assert_eq!(parse_list(text), ["fix/a", "fix/b", "refactor/c"]);
}

/// A stop request ends the command with exit 130 and reaches no branch it had not started.
#[test]
fn a_stop_request_is_interrupted_and_starts_no_new_branch() {
    let r = repo();
    let names: Vec<String> = ["clean", "broken"].iter().map(|s| (*s).to_string()).collect();
    let stop = AtomicBool::new(true);
    let (report, spawns) = run(
        Some(r.path()),
        &names,
        "origin/main",
        &Fake(compiles),
        &NoRelease,
        &NoRegister,
        2,
        &stop,
    )
    .unwrap();
    assert_eq!(report.exit, Exit::Interrupted, "{}", report.text);
    assert_eq!(spawns.per_branch, [0, 0]);
    assert!(r.left_behind().1.iter().all(|f| f.starts_with("ready-check-lane-")));
}

/// User decision 340 (ER-21, third instance): a queued branch that reaches a release app and has no green apps-on trial of its head is
/// `not measured: rule54: needed (<apps>)` with the command that makes the trial, never `ok`; with the trial held it is `ok`; a branch that
/// is red keeps its verdict and reads no trial.
#[test]
fn a_clean_branch_that_reaches_a_release_app_without_its_apps_on_trial_is_not_measured_with_the_trial_command() {
    let r = repo();
    let missing = FakeLook {
        required: &["dyno", "pitwall"],
        state: |req| MemberState::Missing(req.clone()),
        asked: Mutex::new(Vec::new()),
    };
    let names = vec!["clean".to_string()];
    let (report, _) = run(
        Some(r.path()),
        &names,
        "origin/main",
        &Fake(compiles),
        &missing,
        &NoRegister,
        1,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(report.exit, Exit::NotMeasured, "{}", report.text);
    assert_eq!(verdicts(&report), [("clean".to_string(), "not measured".to_string())]);
    let line = flat(&report.text);
    assert!(line.contains("rule54: needed (dyno, pitwall)"), "{line}");
    assert!(
        line.contains("./dev ci dispatch ci.yml --trial clean --onto origin/main --activate dyno,pitwall --max 2h"),
        "{line}"
    );
    // its own trial, `trial/<branch>`, of its own head
    let head = git(r.path(), &["rev-parse", "clean"]);
    assert_eq!(missing.asked.lock().unwrap().as_slice(), [("clean".to_string(), head)]);

    // with the green apps-on trial held, the same branch is ok
    let held = FakeLook {
        required: &["dyno", "pitwall"],
        state: |req| MemberState::Held {
            run: Some(9),
            required: req.clone(),
        },
        asked: Mutex::new(Vec::new()),
    };
    let (report, _) = run(
        Some(r.path()),
        &names,
        "origin/main",
        &Fake(compiles),
        &held,
        &NoRegister,
        1,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);

    // a red branch stays red and reads no trial
    let names = vec!["broken".to_string()];
    let (report, _) = run(
        Some(r.path()),
        &names,
        "origin/main",
        &Fake(compiles),
        &missing,
        &NoRegister,
        1,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(verdicts(&report), [("broken".to_string(), "red".to_string())], "{}", report.text);
    assert_eq!(missing.asked.lock().unwrap().len(), 1, "only the clean branch read a trial");
}

// ---- The lanes' build folders (user decision 368; docs/kept-folders.toml, `ready-check-lane-builds`) ----

/// Gives the fixture a Cargo workspace on `main` (`crates/Cargo.toml`) whose build folder git ignores, as the real tree does.
fn with_workspace(r: &Fixture) {
    std::fs::create_dir_all(r.path().join("crates")).unwrap();
    commit(
        r.path(),
        &[("crates/Cargo.toml", "[workspace]\n"), (".gitignore", "/crates/target/\n")],
        "chore: a workspace",
    );
    git(r.path(), &["update-ref", "refs/remotes/origin/main", "main"]);
}

/// Writes `bytes` bytes at `rel` below `dir`.
fn put(dir: &Path, rel: &str, bytes: usize) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, vec![b'x'; bytes]).unwrap();
}

fn capped(r: &Fixture, names: &[&str], rows: &(dyn StaticGates + Sync), cap: u64) -> Report {
    let names: Vec<String> = names.iter().map(|n| (*n).to_string()).collect();
    run_with(
        Some(r.path()),
        &names,
        "origin/main",
        rows,
        &NoRelease,
        &NoRegister,
        1,
        &AtomicBool::new(false),
        &Extras {
            cap,
            dev_targets: Some(r.wt_root.parent().unwrap()),
            ..Extras::quiet()
        },
    )
    .unwrap()
    .0
}

// ---- decisions 386 and 387 (user, 2026-12-11; train bk's phase 1 hung 3 h with no output and its trial lookups said "not measured") ----

use std::time::Duration;

/// A starter of trials that records what it was asked and answers `answer`.
struct FakeStart {
    calls: Mutex<Vec<(String, Vec<String>)>>,
    /// The workflow of each call, in order.
    workflows: Mutex<Vec<String>>,
    answer: Result<u64, String>,
}

impl FakeStart {
    fn answering(answer: Result<u64, String>) -> Self {
        FakeStart {
            calls: Mutex::new(Vec::new()),
            workflows: Mutex::new(Vec::new()),
            answer,
        }
    }
}

impl TrialStarter for FakeStart {
    fn start(&self, _root: &Path, branch: &str, workflow: &str, apps: &[String]) -> Result<u64, String> {
        self.calls.lock().unwrap().push((branch.to_string(), apps.to_vec()));
        self.workflows.lock().unwrap().push(workflow.to_string());
        self.answer.clone()
    }
}

/// The lines `say` was given, in order.
#[derive(Default)]
struct Said(Mutex<Vec<String>>);

impl Said {
    fn put(&self, line: &str) {
        self.0.lock().unwrap().push(line.to_string());
    }

    fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

/// `run_with` for one branch with the look and the starter given and a `say` that records.
fn check_with(r: &Fixture, names: &[&str], look: &(dyn Look + Sync), starter: Option<&(dyn TrialStarter + Sync)>, said: &Said) -> Report {
    let names: Vec<String> = names.iter().map(|n| (*n).to_string()).collect();
    let say = |l: &str| said.put(l);
    run_with(
        Some(r.path()),
        &names,
        "origin/main",
        &Fake(compiles),
        look,
        &NoRegister,
        1,
        &AtomicBool::new(false),
        &Extras {
            starter,
            lane_wait: Duration::ZERO,
            poll: Duration::from_millis(5),
            heartbeat: Duration::from_secs(3600),
            say: &say,
            ..Extras::quiet()
        },
    )
    .unwrap()
    .0
}

fn lane0(r: &Fixture) -> PathBuf {
    r.wt_root.join(scratch::lane_name(0))
}

/// The lane's worktree without git's lock: an eviction then judges it by the lane's own lock alone.
fn unlock(r: &Fixture) {
    git(r.path(), &["worktree", "unlock", &lane0(r).display().to_string()]);
}

/// A second ready-check builds in the build folder the first left in its lane: only a lane's first build is cold.
#[test]
fn a_second_ready_check_reuses_the_build_folder_the_first_left_in_its_lane() {
    let r = repo();
    with_workspace(&r);
    let seen = Mutex::new(Vec::new());
    let rows = Fake(|root: &Path| {
        seen.lock().unwrap().push(root.join("crates/target/debug/warm.rlib").exists());
        put(root, "crates/target/debug/warm.rlib", 16);
        compiles(root)
    });
    check(&r, &["clean"], &rows, 1);
    check(&r, &["clean"], &rows, 1);
    assert_eq!(
        seen.into_inner().unwrap(),
        [false, true],
        "the second run found no build of the first"
    );
}

/// When the lane is done, still under its lock, a build folder over its cap loses its incremental caches first; one under it is left whole.
#[test]
fn a_lane_build_folder_over_its_cap_loses_its_incremental_caches_when_the_lane_is_done() {
    let r = repo();
    with_workspace(&r);
    let rows = Fake(|root: &Path| {
        put(root, "crates/target/debug/incremental/c-1/s.bin", 64 * 1024);
        put(root, "crates/target/debug/kept/c.rlib", 64 * 1024);
        compiles(root)
    });
    let target = lane0(&r).join("crates/target/debug");
    // The lane's gen-check folder (outside the checkout, found by its owner record) holds a workspace folder over the cap too.
    let first = capped(&r, &["clean"], &rows, u64::MAX);
    assert_eq!(first.exit, Exit::Ok, "{}", first.text);
    let gen_ws = r
        .wt_root
        .parent()
        .unwrap()
        .join("gen-check")
        .join(crate::kept_folders::worktree_key(&lane0(&r)))
        .join("crates");
    crate::kept_folders::record_owner(gen_ws.parent().unwrap(), "dev:gen-check", &lane0(&r)).unwrap();
    put(&gen_ws, "debug/incremental/g-1/s.bin", 64 * 1024);
    put(&gen_ws, "debug/kept/g.rlib", 64 * 1024);
    // Positive control: under the cap nothing goes.
    let report = capped(&r, &["clean"], &rows, u64::MAX);
    assert!(target.join("incremental").exists(), "{}", report.text);
    assert!(gen_ws.join("debug/incremental").exists(), "{}", report.text);
    // 100 KiB: over with the incremental caches (128 KiB), under without them (64 KiB).
    let report = capped(&r, &["clean"], &rows, 100 * 1024);
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert!(
        !target.join("incremental").exists(),
        "the folder over its cap kept its incremental caches"
    );
    assert!(
        target.join("kept/c.rlib").exists(),
        "the cap removed more than the incremental caches"
    );
    assert!(
        !gen_ws.join("debug/incremental").exists() && gen_ws.join("debug/kept/g.rlib").exists(),
        "the lane's gen-check workspace folder was not cut to its cap"
    );
    assert!(lane_is_free(&r, 0), "the lane's lock is held after the run");
}

/// A lane a run holds keeps its folders from every eviction, whatever its worktree's git lock says.
#[test]
fn a_lane_a_run_holds_is_held_for_eviction_whatever_its_git_lock_says() {
    let r = repo();
    check(&r, &["clean"], &Fake(compiles), 1);
    unlock(&r);
    let none: crate::safe_remove::ProcessFolders = Ok(Vec::new());
    // Positive control: unlocked, unheld, nothing working in it: it may lose its folders.
    assert_eq!(crate::worktree::expiry::held_reason(&lane0(&r), &none), None);
    let _holder = match paddock_proc::InstanceLock::claim(&lock_of(&r, 0)).unwrap() {
        paddock_proc::Claim::Acquired(l) => l,
        other => panic!("{other:?}"),
    };
    let why = crate::worktree::expiry::held_reason(&lane0(&r), &none);
    assert!(why.as_deref().is_some_and(|w| w.contains("ready-check")), "{why:?}");
}

/// The gen-check eviction takes a lane's folders as one unit (its gen-check folder and its build folders, under the lane's lock), never
/// while a run holds the lane; the checkout itself stays.
#[test]
fn an_eviction_takes_a_lanes_folders_as_one_unit_and_never_while_a_run_holds_it() {
    let r = repo();
    with_workspace(&r);
    let rows = Fake(|root: &Path| {
        put(root, "crates/target/debug/kept/c.rlib", 1024);
        compiles(root)
    });
    check(&r, &["clean"], &rows, 1);
    unlock(&r);
    let lane = lane0(&r);
    let targets = r.wt_root.parent().unwrap().to_path_buf();
    let gen_dir = targets.join("gen-check").join("ready-check-lane-0-test");
    crate::kept_folders::record_owner(&gen_dir, "dev:gen-check", &lane).unwrap();
    put(&gen_dir, "debug/a", 1024);
    // One of the lane's `worktree build-dir` folders, recorded as `./dev worktree build-dir` records it.
    let build_dir = targets.join(format!("{}-crates", crate::kept_folders::worktree_key(&lane)));
    crate::kept_folders::record_owner(&build_dir, "dev:worktree-build", &lane).unwrap();
    put(&build_dir, "debug/b", 1024);
    let none: crate::safe_remove::ProcessFolders = Ok(Vec::new());
    {
        let _holder = match paddock_proc::InstanceLock::claim(&lock_of(&r, 0)).unwrap() {
            paddock_proc::Claim::Acquired(l) => l,
            other => panic!("{other:?}"),
        };
        let out = crate::kept_folders::gen_check::enforce(std::slice::from_ref(&targets), 0, false, &none);
        assert!(
            gen_dir.exists() && build_dir.exists() && lane.join("crates/target").exists(),
            "a held lane lost a folder: {out:?}"
        );
    }
    let out = crate::kept_folders::gen_check::enforce(std::slice::from_ref(&targets), 0, false, &none);
    assert!(!gen_dir.exists(), "{out:?}");
    assert!(
        !lane.join("crates/target").exists(),
        "the lane's build folders did not go with its gen-check folder: {out:?}"
    );
    assert!(!build_dir.exists(), "the lane's build-dir folder did not go with the unit: {out:?}");
    assert!(lane.join("a.txt").exists(), "the checkout itself went");
}

fn missing_look() -> FakeLook {
    FakeLook {
        required: &["dyno", "pitwall"],
        state: |req| MemberState::Missing(req.clone()),
        asked: Mutex::new(Vec::new()),
    }
}

/// Decision 387: a branch that reaches a release app with no trial of its head at all gets the apps-on trial dispatched by ready-check
/// itself, with the planner's apps, and says `waiting: trial <id>`; it is not `ok` (the trial is not green yet).
#[test]
fn a_branch_with_no_apps_on_trial_of_its_head_gets_one_dispatched_and_waits_for_it() {
    let r = repo();
    let start = FakeStart::answering(Ok(10120));
    let said = Said::default();
    let report = check_with(&r, &["clean"], &missing_look(), Some(&start), &said);
    assert_eq!(report.exit, Exit::NotMeasured, "{}", report.text);
    assert_eq!(
        start.calls.lock().unwrap().as_slice(),
        [("clean".to_string(), vec!["dyno".to_string(), "pitwall".to_string()])]
    );
    let line = flat(&report.text);
    assert!(line.contains("not measured: waiting: trial 10120"), "{line}");
    assert!(line.contains("dyno, pitwall"), "{line}");
}

/// "The planner and the trial reader" for a branch that reaches Debrief, whose whole CI is `debrief.yml` (no `ci.yml` leg), and Dyno,
/// a `ci.yml` leg: `ci` and `own` are what each workflow's trial of the head says.
struct OwnLook {
    ci: fn() -> MemberState,
    own: fn() -> MemberState,
}

impl Look for OwnLook {
    fn required(&self, _root: &Path, _head: &str, _bases: &[String]) -> Result<BTreeSet<String>, String> {
        Ok(["debrief", "dyno"].iter().map(|a| (*a).to_string()).collect())
    }

    fn state(&self, _root: &Path, _head: &str, _synced: Option<&str>, _bases: &[String]) -> MemberState {
        (self.ci)()
    }

    fn own_workflows(
        &self,
        _root: &Path,
        _head: &str,
        required: &BTreeSet<String>,
    ) -> Result<std::collections::BTreeMap<String, BTreeSet<String>>, String> {
        assert!(required.contains("debrief"), "{required:?}");
        Ok([("debrief.yml".to_string(), ["debrief".to_string()].into())].into())
    }

    fn own_state(&self, _root: &Path, branch: &str, _head: &str, apps: &BTreeSet<String>, _bases: &[String]) -> MemberState {
        assert_eq!(branch, "clean");
        assert_eq!(apps, &BTreeSet::from(["debrief".to_string()]));
        (self.own)()
    }
}

/// Decision 405: an app with no `ci.yml` leg (Debrief) gets its own workflow dispatched on the branch, through the same starter as the
/// apps-on `ci.yml` trial (which covers only the `ci.yml` legs), and the branch waits for both.
#[test]
fn an_app_with_its_own_workflow_gets_that_workflow_dispatched_beside_the_ci_trial() {
    let r = repo();
    let look = OwnLook {
        ci: || MemberState::Missing(BTreeSet::from(["dyno".to_string()])),
        own: || MemberState::Missing(BTreeSet::from(["debrief".to_string()])),
    };
    let start = FakeStart::answering(Ok(10400));
    let report = check_with(&r, &["clean"], &look, Some(&start), &Said::default());
    assert_eq!(report.exit, Exit::NotMeasured, "{}", report.text);
    assert_eq!(
        start.calls.lock().unwrap().as_slice(),
        [
            ("clean".to_string(), vec!["dyno".to_string()]),
            ("clean".to_string(), vec!["debrief".to_string()])
        ]
    );
    assert_eq!(start.workflows.lock().unwrap().as_slice(), ["ci.yml", "debrief.yml"]);
    let line = flat(&report.text);
    assert!(
        line.contains("waiting: trial 10400 (dyno switched on), trial 10400 (debrief switched on)"),
        "{line}"
    );
}

/// A held `ci.yml` trial does not stand for Debrief: while its `debrief.yml` run is going the branch says `waiting: trial <id>` and
/// starts nothing; once that run is green the branch is `ok`.
#[test]
fn a_branch_waits_for_its_own_workflow_trial_until_it_is_green() {
    let r = repo();
    let held = || MemberState::Held {
        run: Some(10255),
        required: BTreeSet::new(),
    };
    let start = FakeStart::answering(Ok(1));
    let running = OwnLook {
        ci: held,
        own: || MemberState::Running(Some(10258)),
    };
    let report = check_with(&r, &["clean"], &running, Some(&start), &Said::default());
    assert!(
        flat(&report.text).contains("not measured: waiting: trial 10258 (debrief switched on) is still running"),
        "{}",
        report.text
    );
    assert!(start.calls.lock().unwrap().is_empty());
    let green = OwnLook { ci: held, own: held };
    let report = check_with(&r, &["clean"], &green, Some(&start), &Said::default());
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert!(start.calls.lock().unwrap().is_empty());
}

/// One dispatch per head: a later ready-check that reads the trial as running says `waiting: trial <id>` and starts nothing; a red or
/// unreadable trial starts nothing either (a second trial of the same head is not the cure).
#[test]
fn a_running_red_or_unreadable_trial_starts_no_second_one() {
    let r = repo();
    let running = FakeLook {
        required: &["dyno"],
        state: |_| MemberState::Running(Some(10120)),
        asked: Mutex::new(Vec::new()),
    };
    let start = FakeStart::answering(Ok(1));
    let report = check_with(&r, &["clean"], &running, Some(&start), &Said::default());
    assert!(flat(&report.text).contains("not measured: waiting: trial 10120"), "{}", report.text);
    assert_eq!(report.exit, Exit::NotMeasured);
    for state in [
        (|_: &BTreeSet<String>| MemberState::Red(vec!["dyno".into()])) as fn(&BTreeSet<String>) -> MemberState,
        |_| MemberState::NotHeld("the trial was not measured".into()),
    ] {
        let look = FakeLook {
            required: &["dyno"],
            state,
            asked: Mutex::new(Vec::new()),
        };
        let report = check_with(&r, &["clean"], &look, Some(&start), &Said::default());
        assert!(flat(&report.text).contains("rule54: needed (dyno)"), "{}", report.text);
    }
    assert!(start.calls.lock().unwrap().is_empty(), "{:?}", start.calls.lock().unwrap());
}

/// A dispatch that fails is `not measured` with its cause and the command, never a pass and never silent.
#[test]
fn a_dispatch_that_fails_is_not_measured_with_its_cause_and_the_command() {
    let r = repo();
    let start = FakeStart::answering(Err("the runner stayed busy".into()));
    let report = check_with(&r, &["clean"], &missing_look(), Some(&start), &Said::default());
    assert_eq!(report.exit, Exit::NotMeasured);
    let line = flat(&report.text);
    assert!(line.contains("the trial was NOT dispatched: the runner stayed busy"), "{line}");
    assert!(line.contains("--trial clean --onto origin/main --activate dyno,pitwall"), "{line}");
}

/// Positive control: with no starter (the old behaviour) the same branch only names the command and starts nothing.
#[test]
fn positive_control_without_a_starter_the_branch_only_names_the_command() {
    let r = repo();
    let report = check_with(&r, &["clean"], &missing_look(), None, &Said::default());
    assert!(flat(&report.text).contains("rule54: needed (dyno, pitwall)"), "{}", report.text);
}

/// The trial is of origin's head, never a stale local branch (decision 364): the head ready-check measures and asks the trial reader
/// about is `origin/<branch>`.
#[test]
fn the_head_measured_is_origins_copy_not_a_stale_local_branch() {
    let r = repo();
    let local = git(r.path(), &["rev-parse", "clean"]);
    git(r.path(), &["checkout", "-q", "clean"]);
    commit(r.path(), &[("clean2.txt", "c2\n")], "feat: clean again");
    let pushed = git(r.path(), &["rev-parse", "HEAD"]);
    git(r.path(), &["update-ref", "refs/remotes/origin/clean", &pushed]);
    git(r.path(), &["reset", "-q", "--hard", &local]);
    git(r.path(), &["checkout", "-q", "main"]);
    let look = missing_look();
    let report = check_with(&r, &["clean"], &look, None, &Said::default());
    assert_eq!(report.data["branches"][0]["sha"], pushed, "{}", report.text);
    assert_eq!(look.asked.lock().unwrap().as_slice(), [("clean".to_string(), pushed)]);
}

/// Decision 386: a per-branch result line is said as each branch ends, and the report still lists every branch.
#[test]
fn each_branch_says_its_result_line_as_its_lane_ends() {
    let r = repo();
    let said = Said::default();
    let report = check_with(&r, &["clean", "conflict", "broken"], &NoRelease, None, &said);
    let lines = said.lines();
    for (branch, word) in [("clean", "ok"), ("conflict", "conflict:"), ("broken", "red:")] {
        assert!(lines.iter().any(|l| l.contains(branch) && l.contains(word)), "{branch}: {lines:?}");
    }
    assert_eq!(report.data["branches"].as_array().unwrap().len(), 3);
}

/// Holds every lane through the real claim (as another ready-check run does), so each names its holder.
fn hold_all_lanes(r: &Fixture, note: &str) -> Vec<scratch::Lane> {
    let repo = Repo::discover(r.path()).unwrap();
    let sha = git(r.path(), &["rev-parse", "origin/main"]);
    (0..MAX_LANES)
        .map(|k| {
            scratch::Lane::claim(&repo, &r.wt_root, k, &sha, note)
                .unwrap()
                .expect("lane is free")
        })
        .collect()
}

/// Decision 386: a second run finds all lanes held, says whom it waits behind, and goes on when one ends instead of returning
/// `not measured` at once.
#[test]
fn a_second_run_waits_for_a_free_lane_naming_the_holder_and_then_measures() {
    let r = repo();
    let held = hold_all_lanes(&r, "branches: other-a, other-b");
    let said = Said::default();
    let names = vec!["clean".to_string()];
    let say = |l: &str| said.put(l);
    let report = std::thread::scope(|s| {
        // The holder ends once the waiter has said it waits (a real event, not a sleep).
        s.spawn(|| {
            while !said.lines().iter().any(|l| l.contains("waiting for a free lane")) {
                std::thread::yield_now();
            }
            drop(held);
        });
        run_with(
            Some(r.path()),
            &names,
            "origin/main",
            &Fake(compiles),
            &NoRelease,
            &NoRegister,
            1,
            &AtomicBool::new(false),
            &Extras {
                starter: None,
                lane_wait: Duration::from_secs(120),
                poll: Duration::from_millis(5),
                heartbeat: Duration::from_millis(1),
                say: &say,
                ..Extras::quiet()
            },
        )
        .unwrap()
        .0
    });
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    let waiting = said.lines().into_iter().find(|l| l.contains("waiting for a free lane")).unwrap();
    assert!(waiting.contains("pid "), "the holder is named by its pid: {waiting}");
    assert!(waiting.contains("other-a, other-b"), "and by what it checks: {waiting}");
}

/// The wait is bounded by `--max`: past it the verdict is `not measured` and says how long it waited and behind whom.
#[test]
fn the_lane_wait_ends_at_max_and_says_so() {
    let r = repo();
    let _held = hold_all_lanes(&r, "branches: other");
    let names = vec!["clean".to_string()];
    let say = |_: &str| {};
    let (report, _) = run_with(
        Some(r.path()),
        &names,
        "origin/main",
        &Fake(compiles),
        &NoRelease,
        &NoRegister,
        1,
        &AtomicBool::new(false),
        &Extras {
            starter: None,
            lane_wait: Duration::from_millis(30),
            poll: Duration::from_millis(5),
            heartbeat: Duration::from_secs(3600),
            say: &say,
            ..Extras::quiet()
        },
    )
    .unwrap();
    assert_eq!(report.exit, Exit::NotMeasured, "{}", report.text);
    let line = flat(&report.text);
    assert!(
        line.contains("every one of the 4 lanes is held by another `merge ready-check` run"),
        "{line}"
    );
    assert!(line.contains("waited") && line.contains("--max"), "{line}");
}

/// Decision 386: while a branch's rows are queued or running the run says so on a heartbeat (train bk's phase 1 printed nothing for
/// 3 h), naming the branch and how long it has been in.
#[test]
fn a_branch_in_its_rows_is_said_on_a_heartbeat() {
    let r = repo();
    let said = Said::default();
    let slow = Fake(|root: &Path| {
        // the rows end once the heartbeat has been said (a real event)
        while !SAID_PROGRESS.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        compiles(root)
    });
    SAID_PROGRESS.store(false, Ordering::SeqCst);
    let names = vec!["clean".to_string()];
    let say = |l: &str| {
        if l.contains("still checking") {
            SAID_PROGRESS.store(true, Ordering::SeqCst);
        }
        said.put(l);
    };
    let (report, _) = run_with(
        Some(r.path()),
        &names,
        "origin/main",
        &slow,
        &NoRelease,
        &NoRegister,
        1,
        &AtomicBool::new(false),
        &Extras {
            starter: None,
            lane_wait: Duration::ZERO,
            poll: Duration::from_millis(2),
            heartbeat: Duration::from_millis(5),
            say: &say,
            ..Extras::quiet()
        },
    )
    .unwrap();
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    let beat = said.lines().into_iter().find(|l| l.contains("still checking")).unwrap();
    assert!(beat.contains("clean"), "{beat}");
}

static SAID_PROGRESS: AtomicBool = AtomicBool::new(false);

/// Train bk: `merge ready-check` said "the trial was not measured (run null)" for three branches whose apps-on trials `ci trial-verdict`
/// read as green (10112, 10122, 10125). It reads trials through that same reader (`member_trial::Real`, ER-22); what differed was the
/// process: the reader answers `not-measured` when `GITEA_TOKEN` is not set, and the reason was not in the JSON the caller read. A green
/// apps-on trial of the head reads green (the branch is `ok`), a reader that could not look says why, and a run with no token says so
/// before it starts.
#[test]
fn a_green_apps_on_trial_of_the_head_reads_green_and_one_that_could_not_be_read_says_why() {
    use crate::merge_check::member_rule54::state_from_trial;
    let req: BTreeSet<String> = ["dyno".to_string()].into();
    let green = |state: &str, code: i32, extra: serde_json::Value| {
        let mut wire = json!({"ok": true, "state": state, "run": 10112, "branch": "chore/port-conformance-1"});
        if let (Some(w), Some(e)) = (wire.as_object_mut(), extra.as_object()) {
            w.extend(e.clone());
        }
        Ok(GateRun {
            code: Some(code),
            text: wire.to_string(),
            wire: Some(wire),
        })
    };
    assert_eq!(
        state_from_trial(green("green", 0, json!({})), &req),
        MemberState::Held {
            run: Some(10112),
            required: req.clone()
        }
    );
    match state_from_trial(
        green(
            "not-measured",
            6,
            json!({"run": null, "why": "GITEA_TOKEN is not set, so the runs cannot be read"}),
        ),
        &req,
    ) {
        MemberState::NotHeld(why) => assert!(why.contains("GITEA_TOKEN is not set") && !why.contains("\"state\""), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(token_warning(None).is_some_and(|w| w.contains("GITEA_TOKEN is not set") && w.contains("not measured")));
    assert!(token_warning(Some("")).is_some());
    assert_eq!(token_warning(Some("t")), None);
}

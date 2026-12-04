//! `merge ready-check` against fixture repositories (`paddock_testkit::git_fixture`, rule 102) with a stand-in for the static rows: the
//! stand-in reads the MERGED tree it is handed, so a branch that merges textually and no longer builds goes red for the right reason.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::disallowed_methods)]
use super::*;
use crate::merge_check::gates::GateRun;
use paddock_testkit::git_fixture::{copy_tree, lf_only, template};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;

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
    });
    let dir = tempfile::tempdir().unwrap();
    copy_tree(&t, dir.path());
    let wt_root = dir
        .path()
        .join("..")
        .join(format!("rc-{}", dir.path().file_name().unwrap().to_string_lossy()));
    // The worktree root and its parent (the dev-targets folder) are the test's own, outside the repository.
    let wt_root = wt_root.join("dev-targets").join("wt");
    std::fs::create_dir_all(&wt_root).unwrap();
    git(dir.path(), &["config", "paddock.worktreeRoot", &wt_root.display().to_string()]);
    Fixture { dir, wt_root }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // The test's own folder next to the fixture (ER-51: only what it made).
        if let Some(top) = self.wt_root.parent().and_then(Path::parent) {
            let _ = std::fs::remove_dir_all(top);
        }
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

fn check(r: &Fixture, names: &[&str], rows: &(dyn StaticGates + Sync), lanes: usize) -> (Report, Spawns) {
    let names: Vec<String> = names.iter().map(|n| (*n).to_string()).collect();
    run(Some(r.path()), &names, "origin/main", rows, lanes, &AtomicBool::new(false)).unwrap()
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
        flat(&report.text).contains("nope not measured: no branch or ref named nope"),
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

/// The scratch worktree is gone, and no ref moved, on every way out: ok, conflict, red, rows that cannot look, rows that panic.
#[test]
fn the_scratch_worktree_is_removed_on_every_path_and_no_ref_moves() {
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
        assert_eq!((listed, folders.as_slice()), (1, &[][..]), "after {name}: {}", report.text);
        assert_eq!(r.refs(), before, "after {name}");
        assert!(report.data["branches"][0]["scratch_left"].is_null(), "{}", report.text);
    }
    // The panic is that branch's `not measured`, with its cause; the command goes on.
    let (report, _) = check(
        &r,
        &["clean", "broken"],
        &Fake(|_: &Path| -> Result<GateRun, String> { panic!("a bug in the rows") }),
        2,
    );
    assert!(
        flat(&report.text).contains("clean not measured: the check of this branch stopped on a bug of the tool: a bug in the rows"),
        "{}",
        report.text
    );
    assert_eq!(r.left_behind().0, 1);
}

/// A scratch that cannot be removed is told with its folder and the next step, and the branch's verdict stands. A nested repository the
/// rows leave behind is one thing `clean -fd` keeps and the worktree tool refuses to drop over.
#[test]
fn a_scratch_that_cannot_be_removed_is_named_with_the_next_step() {
    let r = repo();
    let rows = Fake(|root: &Path| {
        std::fs::create_dir(root.join("nested")).unwrap();
        git(&root.join("nested"), &["init", "-q"]);
        compiles(root)
    });
    let (report, _) = check(&r, &["clean"], &rows, 1);
    assert_eq!(report.exit, Exit::Ok, "the verdict stands: {}", report.text);
    let left = report.data["branches"][0]["scratch_left"]
        .as_str()
        .expect("scratch_left")
        .to_string();
    assert!(
        left.contains("was not removed") && left.contains("./dev worktree release"),
        "{left}"
    );
    assert!(
        report.text.contains(&format!("::warning::merge ready-check: clean: {left}")),
        "{}",
        report.text
    );
    assert_eq!(r.left_behind().0, 2, "the scratch is still listed: it is named, not hidden");
}

/// The lanes really run side by side: two stand-ins that each wait for the other can only finish when two lanes run at once; the wait is
/// a hang detector (the deadline), not a timing assumption (ER-12).
#[test]
fn branches_run_in_parallel_lanes_up_to_the_limit() {
    let r = repo();
    let inside = AtomicUsize::new(0);
    let peak = AtomicUsize::new(0);
    let meet = Fake(|root: &Path| {
        let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
        peak.fetch_max(now, Ordering::SeqCst);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while inside.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        let done = compiles(root);
        inside.fetch_sub(1, Ordering::SeqCst);
        done
    });
    let (report, _) = check(&r, &["clean", "clean"], &meet, 2);
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert_eq!(peak.load(Ordering::SeqCst), 2, "two lanes were never inside the rows together");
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
/// the removal's reset and clean; a conflict: merge, diff, reset, clean = 4).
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
    let (report, spawns) = run(Some(r.path()), &names, "origin/main", &Fake(compiles), 2, &stop).unwrap();
    assert_eq!(report.exit, Exit::Interrupted, "{}", report.text);
    assert_eq!(spawns.per_branch, [0, 0]);
    assert_eq!(r.left_behind(), (1, vec![]));
}

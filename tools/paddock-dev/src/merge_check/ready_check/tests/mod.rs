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

mod build_folders;
mod lanes;
mod release_apps;
/// A git of the fixture (waits for it, reads what it printed: no kill, no pid).
#[allow(clippy::disallowed_methods)]
mod rows;
mod trials_and_waits;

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
    let t = template("ready-check", include_str!("mod.rs"), |b, _| {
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

fn missing_look() -> FakeLook {
    FakeLook {
        required: &["dyno", "pitwall"],
        state: |req| MemberState::Missing(req.clone()),
        asked: Mutex::new(Vec::new()),
    }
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

static SAID_PROGRESS: AtomicBool = AtomicBool::new(false);

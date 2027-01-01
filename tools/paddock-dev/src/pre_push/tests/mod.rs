//! The push gate with a plan, a list of files and a fake machine: no process starts (ER-14).

use super::budget::Timing;
use super::build_folders::BuildsIn;
use super::exec::{Done, Exec, Kind, Limits, Row, RunOpts, run_all_timed, run_all_with, test_subject};
use super::gates::{AUDIT_PROFILE, Change, Facts, Gate, Need, Planned, audit_dev_filter, plan_gates, windows_skip_reason};
use super::{accept_not_measured, parse_refs, render, render_timed};
use crate::run_step::QUEUE_STALL;
use paddock_cli::Exit;
use serde_json::json;
use std::collections::BTreeSet;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

mod bases_and_queue;
mod execution;
mod planning;
mod shape_and_rows;
mod static_first;
mod worktrees;

/// What stands between a folder and the one in it.
const SEP: char = std::path::MAIN_SEPARATOR;

fn plan() -> serde_json::Value {
    json!({
        "conformance": true,
        "apps": ["dyno", "pitwall"],
        "packages": {
            "crates": ["paddock-proc"],
            "apps/dyno": ["dyno-app"],
            "apps/pitwall": ["pitwall-app"],
            "apps/debrief": ["debrief-core"],
            "apps/debrief/fuzz": ["debrief-fuzz"],
        }
    })
}

fn facts() -> Facts {
    Facts {
        conformance: Some(Ok(Some(
            ["conformance/bin/paddock-conformance.mjs", "--app", "paddock", "--only", "C06"]
                .map(String::from)
                .to_vec(),
        ))),
        conformance_env: None,
        windows_clippy: BTreeSet::from(["apps/dyno".to_string(), "apps/pitwall".to_string()]),
        landing: false,
        is_mains_tool: false,
        builds: BuildsIn::Checkout,
        dev_exe: Ok("/x/dev".into()),
        tree_exe: None,
        target_dir: Some("/t/".into()),
        inactive: Ok(BTreeSet::new()),
        test_filters: Default::default(),
        flaky_reach: Err("not read in this test".into()),
        reached: Default::default(),
        goldens: Ok(Vec::new()),
        repo_inputs: crate::repo_inputs::load(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").as_path()),
    }
}

fn change(files: &[&str]) -> Change {
    Change {
        files: files.iter().map(|f| f.to_string()).collect(),
        ranges: vec!["abc..HEAD".into()],
        base: Some("origin/main".into()),
        moved: false,
    }
}

fn run_gates(planned: &[Planned]) -> Vec<&Gate> {
    planned
        .iter()
        .filter_map(|p| if let Planned::Run(g) = p { Some(g) } else { None })
        .collect()
}

fn ids(planned: &[Planned]) -> Vec<String> {
    run_gates(planned).iter().map(|g| g.id.clone()).collect()
}

/// User decision 400: `registrations` (C175, C178 and the declaration table's order, read together in seconds) is the FIRST row planned for
/// every kind of change, so a layer break fails before any build is queued. The control is the same plan with the row moved: the order check
/// reads the plan, not the table, so it fails when the row is planned anywhere but first. It is also a cheap, build-free row.
#[test]
fn registrations_is_the_first_row_planned_for_every_kind_of_change() {
    for files in [
        &["crates/paddock-proc/src/lib.rs", "apps/dyno/src/a.rs"][..],
        &["tools/paddock-dev/src/check/c178.rs"],
        &["docs/rules.md"],
        &[],
    ] {
        let planned = plan_gates(&plan(), &change(files), &facts());
        let got = ids(&planned);
        assert_eq!(
            got.first().map(String::as_str),
            Some("registrations"),
            "first for {files:?}: {got:?}"
        );
        assert_eq!(
            got.iter().filter(|g| g.as_str() == "registrations").count(),
            1,
            "planned once: {got:?}"
        );
        let row = run_gates(&planned).into_iter().find(|g| g.id == "registrations").unwrap();
        assert!(!row.heavy && row.rank == 0, "a cheap row: it starts before any build");
        assert_eq!(
            row.args,
            ["check", "registrations"],
            "it runs the one command that reads the registers"
        );
    }
    // The control: a plan with the row moved to the end is not "first".
    let planned = plan_gates(&plan(), &change(&["crates/paddock-proc/src/lib.rs"]), &facts());
    let mut moved = ids(&planned);
    let at = moved.iter().position(|g| g == "registrations").unwrap();
    let row = moved.remove(at);
    moved.push(row);
    assert_ne!(moved.first().map(String::as_str), Some("registrations"));
}

#[test]
fn a_crates_change_reaches_every_gate_of_ci_er_9() {
    let planned = plan_gates(
        &plan(),
        &change(&["crates/paddock-proc/src/lib.rs", "apps/dyno/src/a.rs", "apps/pitwall/src/a.rs"]),
        &facts(),
    );
    let got = ids(&planned);
    for want in [
        "fmt crates",
        "lockfile crates",
        "clippy crates",
        "clippy-windows crates",
        "conformance",
        "commit-lint",
        "fmt apps/dyno",
        "clippy-windows apps/dyno",
        "pitwall-deny",
    ] {
        assert!(
            got.iter()
                .any(|g| g == want || (want == "pitwall-deny" && g.starts_with("pitwall-deny"))),
            "{want} is missing from {got:?}"
        );
    }
    assert!(!got.iter().any(|g| g.contains("fuzz")), "a fuzz workspace has its own job: {got:?}");
    let by = |id: &str| run_gates(&planned).into_iter().find(|g| g.id == id).cloned().unwrap();
    // The build folder is cargo configuration right after the subcommand, never a variable (sccache hashes it).
    assert_eq!(&by("clippy crates").args[1..3], ["--config", "build.target-dir='/t'"]);
    assert_eq!(&by("clippy-windows crates").args[2..4], ["--config", "build.target-dir='/t/xwin'"]);
    assert!(
        run_gates(&planned)
            .iter()
            .all(|g| g.env.iter().all(|(k, _)| !k.starts_with("CARGO_")))
    );
    // CI's own command lines (ci.yml: crates lint with every feature; apps without), without that pair.
    let by = |id: &str| {
        let mut g = by(id);
        if let Some(i) = g.args.iter().position(|a| a == "--config") {
            g.args.drain(i..i + 2);
        }
        g
    };
    assert_eq!(
        by("clippy crates").args.join(" "),
        "clippy --workspace --all-targets --all-features --locked -- -D warnings"
    );
    assert_eq!(
        by("clippy apps/dyno").args.join(" "),
        "clippy --workspace --all-targets --locked -- -D warnings"
    );
    assert_eq!(by("fmt crates").args.join(" "), "fmt --all --check");
    assert_eq!(by("lockfile crates").args.join(" "), "metadata --locked --format-version 1");
    assert_eq!(
        by("clippy-windows crates").args.join(" "),
        "xwin clippy --target x86_64-pc-windows-msvc --workspace --all-targets --all-features --locked -- -D warnings"
    );
    assert!(by("clippy-windows crates").env.is_empty());
    assert_eq!(by("clippy-windows crates").need, Need::Tool("cargo-xwin".into()));
    let next = by("clippy-windows crates").next;
    assert!(next.contains("rustup target add x86_64-pc-windows-msvc --toolchain"));
    // rustup adds no target to a toolchain that is used by its path.
    assert!(next.contains("a toolchain of its own") && next.contains("rustup toolchain uninstall <the channel>"));
    assert_eq!(
        (by("conformance").program.as_str(), by("conformance").args.join(" ")),
        ("/x/dev", "ci run conformance paddock".to_string())
    );
    assert_eq!(by("commit-lint").args.join(" "), "conformance commit-lint --range abc..HEAD");
}

/// Run 15321 was red on a form that only CI looked at (roadmap 2045): the push check has each `cargo clippy` of CI's job `kit`, and what stays
/// CI's for Windows stands here.
#[test]
fn the_push_looks_at_the_kit_in_every_form_that_ci_does() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = std::fs::read_to_string(root.join(".gitea/workflows/ci.yml")).unwrap();
    let ci = &yaml_rust2::YamlLoader::load_from_str(&text).unwrap()[0];
    let forms = |words: &str| -> BTreeSet<String> {
        let runs = ci["jobs"]["kit"]["steps"]
            .as_vec()
            .unwrap()
            .iter()
            .filter_map(|s| s["run"].as_str());
        let lines = runs.flat_map(str::lines).filter_map(|l| l.split_once(words));
        lines.map(|(_, form)| form.trim().to_string()).collect()
    };
    let ci = forms("-- cargo clippy ");
    assert_eq!(ci.len(), 2, "{ci:?}");
    let mut plan = plan();
    plan.pointer_mut("/packages").unwrap()["kit"] = json!(["paddock-kit"]);
    let mut facts = facts();
    // Without a folder of its own the arguments are CI's.
    facts.target_dir = None;
    let planned = plan_gates(&plan, &change(&["kit/paddock-kit/src/lib.rs"]), &facts);
    let here = |before: &str| -> BTreeSet<String> {
        let of_kit = run_gates(&planned).into_iter().filter(|g| g.cwd == "kit");
        let args = of_kit.map(|g| g.args.join(" "));
        args.filter_map(|a| a.strip_prefix(before).map(str::to_string)).collect()
    };
    assert_eq!(here("clippy "), ci);
    let windows = here("xwin clippy --config build.target-dir='target/xwin' --target x86_64-pc-windows-msvc ");
    let only_ci: Vec<&String> = ci.difference(&windows).collect();
    assert_eq!(only_ci, ["--workspace --all-targets --locked -- -D warnings"], "{windows:?}");
    // Both looks at this system share the build folder, and so do not run at once.
    let folders: BTreeSet<_> = run_gates(&planned)
        .into_iter()
        .filter(|g| g.args.first().is_some_and(|a| a == "clippy"))
        .map(|g| &g.build_dir)
        .collect();
    assert_eq!(folders.len(), 1, "{folders:?}");
}

/// The registry of the real tree (`docs/generators.toml`): the golden row's inputs are declared there once, so a test of the row reads
/// them from it and not from a hand list (ER-42).
fn real_registry() -> crate::generators::registry::Registry {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    crate::generators::load(&root).unwrap_or_else(|e| panic!("{e:?}"))
}

/// A plan that names the audit Pitwall's elevated-registration test is reached by (what `planned_on_graph` writes for a change to
/// `crates/paddock-proc/src/identity.rs`).
fn plan_with_text_audit() -> serde_json::Value {
    let mut p = plan();
    p["textAudits"] = serde_json::json!([{
        "app": "pitwall", "workspace": "apps/pitwall", "package": "pitwall-server",
        "test": "service::tests::the_elevated_registration_touches_no_folder_the_user_controls",
        "files": ["crates/paddock-proc/src/identity.rs"]
    }]);
    p
}

/// A gate and what it was told in its environment.
type Told = (String, Vec<(String, String)>);

#[derive(Default)]
struct Fake {
    no_tools: Vec<String>,
    fail: Vec<String>,
    unstartable: Vec<String>,
    panics: Vec<String>,
    cut_short: Vec<String>,
    /// What every gate that ran reports as its queue and run time (as `heavy`'s timing line would).
    timing: Option<Timing>,
    /// Gates that never got a slot: `how` is heavy's queue-limit text.
    never_ran: Vec<String>,
    ran: Mutex<Vec<String>>,
    /// The stand-in for this program that the rows `./dev` runs itself start (None: the real answer, a test program is refused).
    dev_program: Option<String>,
    /// The limits every gate was started with.
    limits: Mutex<Vec<(String, Limits)>>,
    /// What each gate that ran was told in its environment.
    told: Mutex<Vec<Told>>,
    /// Decision 356: the entry's readiness step answers through this executor when set: the ids it reports as not ready. Each call
    /// records how many rows had run before it.
    not_ready: Option<Vec<String>>,
    /// The rows that had run at each readiness call.
    readied: Mutex<Vec<usize>>,
}

impl crate::prerequisites::before_rows::Readiness for Fake {
    fn ready(&self, _: &std::path::Path, _: &[String]) -> Result<Option<crate::prerequisites::before_rows::Made>, String> {
        self.readied.lock().unwrap().push(self.ran.lock().unwrap().len());
        let ids = self.not_ready.clone().unwrap_or_default();
        Ok(Some(crate::prerequisites::before_rows::Made {
            text: ids.iter().map(|i| format!("::error::{i}: not ready")).collect(),
            exit: if ids.is_empty() { Exit::Ok } else { Exit::NotMeasured },
            data: serde_json::json!([]),
            not_ready: ids,
        }))
    }
}

impl Exec for Fake {
    fn readiness(&self) -> Result<&dyn crate::prerequisites::before_rows::Readiness, &'static str> {
        self.not_ready
            .as_ref()
            .map(|_| self as &dyn crate::prerequisites::before_rows::Readiness)
            .ok_or("the test gives none")
    }
    fn dev_program(&self) -> Result<String, String> {
        self.dev_program.clone().map_or_else(
            || {
                crate::tool_cache::self_exe()
                    .map(|p| p.to_string_lossy().to_string())
                    .map_err(|e| e.to_string())
            },
            Ok,
        )
    }
    fn has_tool(&self, p: &str) -> bool {
        !self.no_tools.iter().any(|t| t == p)
    }
    fn run(&self, g: &Gate, limits: Limits) -> Result<Done, String> {
        self.limits.lock().unwrap().push((g.id.clone(), limits));
        self.told.lock().unwrap().push((g.id.clone(), g.env.clone()));
        self.ran.lock().unwrap().push(g.id.clone());
        assert!(!self.panics.contains(&g.id), "a runner bug");
        if self.unstartable.contains(&g.id) {
            return Err(format!("{} is not installed on this runner", g.program));
        }
        if self.cut_short.contains(&g.id) {
            return Ok(Done {
                success: false,
                how: "timed out after 900 s".into(),
                tail: String::new(),
                log: Some("/logs/x.log".into()),
                timing: None,
                ending: crate::pre_push::exec::Ending::RowCap,
            });
        }
        if self.never_ran.contains(&g.id) {
            return Ok(Done {
                success: false,
                how: "its build folder is in use by another run of this checkout".into(),
                tail: String::new(),
                log: Some("/logs/q.log".into()),
                timing: Some(Timing { queued: 31.0, ran: 0.0 }),
                ending: crate::pre_push::exec::Ending::FolderInUse,
            });
        }
        let fail = self.fail.iter().any(|f| f == &g.id);
        Ok(Done {
            success: !fail,
            how: if fail { "exit 1".into() } else { "exit 0".into() },
            tail: if fail { "error: boom".into() } else { String::new() },
            log: fail.then(|| format!("/logs/{}.log", g.id)),
            timing: self.timing,
            ending: crate::pre_push::exec::Ending::Exited,
        })
    }
}

/// Every row at once, as the gate runs them.
fn run_all(planned: &[Planned], exec: &dyn Exec) -> Vec<(String, Row)> {
    super::exec::run_all(planned, exec, &test_subject())
}

/// A row's reason and next step when it is a plain not-measured row.
fn nm(row: &Row) -> Option<(String, String)> {
    (row.kind() == Kind::NotMeasured).then(|| (row.reason(), row.next.clone()))
}

fn passed(row: &Row) -> bool {
    row.kind() == Kind::Passed
}

fn verdicts(rows: &[(String, Row)]) -> std::collections::BTreeMap<String, Row> {
    rows.iter().cloned().collect()
}

#[test]
fn a_missing_xwin_is_not_measured_with_the_install_line() {
    let planned = plan_gates(&plan(), &change(&["crates/a.rs"]), &facts());
    let rows = run_all(
        &planned,
        &Fake {
            no_tools: vec!["cargo-xwin".into()],
            ..Fake::default()
        },
    );
    assert!(matches!(nm(&verdicts(&rows)["clippy-windows crates"]), Some((_, next)) if next.contains("cargo install cargo-xwin")));
}

fn crates_gates() -> Vec<Planned> {
    plan_gates(&plan(), &change(&["crates/a.rs"]), &facts())
}

/// A gate that ran and exited 0, as a row.
fn ran_ok(id: &str, secs: f64) -> Row {
    let done = Done {
        success: true,
        how: "exit 0".into(),
        tail: String::new(),
        log: None,
        timing: None,
        ending: crate::pre_push::exec::Ending::Exited,
    };
    Row::from_run(id, &test_subject(), &done, "", secs)
}

mod known_commit;
mod what_runs;

/// A stale npm install made conformance fail with "yaml cannot be loaded", which counted as a finding (2026-11-13).
#[test]
fn a_missing_conformance_install_is_environment_not_ready_never_a_failure_or_pass() {
    let mut f = facts();
    f.conformance_env = Some("node_modules/yaml is missing".into());
    let planned = plan_gates(&plan(), &change(&["conformance/a.mjs"]), &f);
    let Some(Planned::NotMeasured { reason, next, .. }) = planned
        .iter()
        .find(|p| matches!(p, Planned::NotMeasured { id, .. } if id == "conformance"))
    else {
        panic!("conformance must be NotMeasured (exit 6, ADR 0089 A2), not run: {planned:?}");
    };
    assert!(reason.starts_with("environment not ready"), "{reason}");
    assert!(next.contains("npm ci --ignore-scripts -w conformance"), "{next}");
    assert!(!ids(&planned).contains(&"conformance".to_string()), "it does not run");
    // The conformance tests need the same install: not measured too, never a failure.
    assert!(
        planned
            .iter()
            .any(|p| matches!(p, Planned::NotMeasured { id, .. } if id == "conformance-tests")),
        "{planned:?}"
    );
    assert!(!ids(&planned).contains(&"conformance-tests".to_string()), "it does not run");
    // With every check in the Rust host the checks run without the install; the package's own tests still need it.
    f.conformance = Some(Ok(None));
    let planned = plan_gates(&plan(), &change(&["conformance/a.mjs"]), &f);
    let run = ids(&planned);
    assert!(
        run.contains(&"conformance".to_string()) && !run.contains(&"conformance-tests".to_string()),
        "{planned:?}"
    );
}

mod base_choice;

/// A scratch repository with a helper to commit and to fake remote-tracking refs (no network).
struct Repo {
    _d: tempfile::TempDir,
    root: std::path::PathBuf,
}

impl Repo {
    fn new() -> Repo {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("r");
        std::fs::create_dir(&root).unwrap();
        let r = Repo { _d: d, root };
        r.git(&["init", "-q", "-b", "main"]);
        r.git(&["config", "user.email", "t@t"]);
        r.git(&["config", "user.name", "t"]);
        r
    }

    fn git(&self, args: &[&str]) -> String {
        crate::git::git_text(&self.root, args).unwrap_or_else(|| panic!("git {args:?}"))
    }

    /// A commit that changes `file`, on the current branch; its sha.
    fn commit(&self, file: &str) -> String {
        std::fs::write(self.root.join(file), "x\n").unwrap();
        self.git(&["add", file]);
        self.git(&["commit", "-q", "-m", file]);
        self.git(&["rev-parse", "HEAD"]).trim().to_string()
    }

    fn remote(&self, name: &str, sha: &str) {
        self.git(&["update-ref", &format!("refs/remotes/origin/{name}"), sha]);
    }

    /// What `git ls-remote origin` would print for the branches faked with [`Repo::remote`].
    fn live(&self) -> base_choice::Remote {
        base_choice::live(&self.root)
    }

    fn choose(&self, p: &super::Pushed) -> (String, String) {
        // Every commit has evidence here, so these tests are about which candidate is nearest (the evidence rule: base_choice.rs).
        super::choose_base(&self.root, p, Some("origin"), "origin/main", &base_choice::AllProven(&self.live()))
    }
}

fn new_ref(local: &str, sha: &str) -> super::Pushed {
    let zero = "0".repeat(40);
    super::Pushed {
        local_ref: format!("refs/heads/{local}"),
        sha: sha.into(),
        remote_ref: format!("refs/heads/{local}"),
        remote_sha: zero,
    }
}

/// A heavy step that reports `queued` of queue time and then runs at once; it records how many heavy steps of the push were in flight
/// together and the limits each started with.
struct Queued {
    queued: Duration,
    in_flight: std::sync::atomic::AtomicUsize,
    most: std::sync::atomic::AtomicUsize,
    limits: Mutex<Vec<(String, Limits)>>,
    /// The steps in flight, and for each step the ones that were in flight when it entered.
    running: Mutex<Vec<String>>,
    beside: Mutex<Vec<(String, Vec<String>)>>,
    /// Steps that have entered `run`, and a signal for each entry.
    entered: Mutex<usize>,
    entry: std::sync::Condvar,
    /// With a number: every step waits until that many have entered (a first batch that is in flight together by construction, not by
    /// luck of timing under load, ER-12); the wait is bounded only as a hang detector. Zero: the older wait for one more entry.
    batch: usize,
}

impl Queued {
    fn new(queued: Duration) -> Queued {
        Queued {
            queued,
            in_flight: Default::default(),
            most: Default::default(),
            limits: Mutex::new(Vec::new()),
            running: Mutex::new(Vec::new()),
            beside: Mutex::new(Vec::new()),
            entered: Mutex::new(0),
            entry: std::sync::Condvar::new(),
            batch: 0,
        }
    }

    /// Holds every step until `n` of them are in flight together.
    fn with_batch(mut self, n: usize) -> Queued {
        self.batch = n;
        self
    }
}

impl Exec for Queued {
    fn has_tool(&self, _: &str) -> bool {
        true
    }
    fn load(&self) -> Option<f64> {
        Some(28.0)
    }
    fn run(&self, g: &Gate, limits: Limits) -> Result<Done, String> {
        use std::sync::atomic::Ordering::SeqCst;
        self.limits.lock().unwrap().push((g.id.clone(), limits));
        {
            let mut running = self.running.lock().unwrap();
            self.beside.lock().unwrap().push((g.id.clone(), running.clone()));
            running.push(g.id.clone());
        }
        let now = self.in_flight.fetch_add(1, SeqCst) + 1;
        self.most.fetch_max(now, SeqCst);
        // Wait for a second step to enter while this one is in flight: it does at once unless the push holds it back. The
        // bound only ends the wait when it is held back (the expected case), it settles nothing.
        let mut n = self.entered.lock().unwrap();
        *n += 1;
        self.entry.notify_all();
        let mine = *n;
        let _held = if self.batch > 0 {
            // A hang detector, not a timing: it ends only if a step of the batch never arrives (a push that holds it back).
            self.entry
                .wait_timeout_while(n, paddock_testkit::HANG_GUARD, |n| *n < self.batch)
                .unwrap()
                .0
        } else {
            self.entry
                // conformance: expiry-under-test — a window for another row to enter beside this one; its end is the usual case, the batch case above is the hang guard
                .wait_timeout_while(n, Duration::from_millis(200), |n| *n == mine)
                .unwrap()
                .0
        };
        drop(_held);
        self.running.lock().unwrap().retain(|id| *id != g.id);
        self.in_flight.fetch_sub(1, SeqCst);
        Ok(Done {
            success: true,
            how: "exit 0".into(),
            tail: String::new(),
            log: None,
            timing: Some(Timing {
                queued: self.queued.as_secs_f64(),
                ran: 0.0,
            }),
            ending: crate::pre_push::exec::Ending::Exited,
        })
    }
}

fn heavy_gate(id: &str, rank: u8) -> Planned {
    Planned::Run(Gate {
        id: id.into(),
        cwd: String::new(),
        program: "true".into(),
        args: vec![],
        env: Vec::new(),
        heavy: true,
        need: Need::Nothing,
        rank,
        next: "fix it".into(),
        workspaces: Vec::new(),
        notice: None,
        progress: crate::pre_push::progress::Progress::Lines,
        build_dir: None,
        ci_env: false,
        child_builds: false,
        reads_not_measured: false,
        flaky: None,
    })
}

/// One stack shape of the property tests below.
struct Shape {
    /// Commits on the local train, of which the first `pushed` are on the remote's `train/x`.
    train: usize,
    pushed: usize,
    /// A pushed sibling branch at the last train commit (so the remote holds the train through it).
    sibling: bool,
    /// A file added and removed again on the branch.
    undone: bool,
    /// An unpushed local side branch merged in with `--no-ff`.
    merge: bool,
    /// A file added and removed again inside that side branch.
    merge_undone: bool,
    /// The remote has an old `fix` the pushed commit does not contain (a force push).
    force: bool,
    /// The branch moves a file of apps/dyno (that main has) into tools/ with `git mv`.
    rename: bool,
    /// The branch adds a file whose path is not ASCII (git quotes it unless told not to).
    non_ascii: bool,
}

/// Property (review of c4e32e462, P1-1): for the stack `sh`, live and with `git ls-remote` unreadable, every commit the remote
/// lacks has its files in the planned diff, and a commit the remote lacks in apps/dyno (an unpushed train commit, or the old name
/// of a moved file) plans that workspace's Clippy. The oracle lists the files itself (`git log --no-renames -z`), independent of
/// the code under test. The shapes are enumerated, each train state once and each flag on and off in at least one of them, one
/// `#[test]` each so nextest runs them in parallel and a failure names its shape: 2026-11-15 the first version (24 random cases
/// in one test, 1,651 git processes) hit nextest's 60 s limit on the Windows runner (run 8138).
fn check_shape(name: &str, sh: &Shape) {
    let r = Repo::new();
    let add = |path: &str| {
        let full = r.root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, "x\n").unwrap();
        r.git(&["add", path]);
        r.git(&["commit", "-q", "-m", path]);
        r.git(&["rev-parse", "HEAD"]).trim().to_string()
    };
    let undo = |path: &str| {
        add(path);
        r.git(&["rm", "-q", path]);
        r.git(&["commit", "-q", "-m", "undo"]);
    };
    add("README");
    let c0 = add("apps/dyno/src/m.rs");
    r.remote("main", &c0);
    r.git(&["checkout", "-q", "-b", "train/x"]);
    let train: Vec<String> = (0..sh.train).map(|i| add(&format!("apps/dyno/src/t{i}.rs"))).collect();
    if sh.pushed > 0 {
        r.remote("train/x", &train[sh.pushed - 1]);
    }
    if sh.sibling {
        r.remote("feat/sibling", train.last().unwrap());
    }
    let train_tip = train.last().cloned().unwrap_or_else(|| c0.clone());
    r.git(&["checkout", "-q", "-b", "fix"]);
    add("tools/x/f0.rs");
    if sh.undone {
        undo("apps/pitwall/src/undone.rs");
    }
    if sh.rename {
        r.git(&["mv", "apps/dyno/src/m.rs", "tools/x/m.rs"]);
        r.git(&["commit", "-q", "-m", "move"]);
    }
    if sh.non_ascii {
        add("tools/x/n\u{e4}me-\u{fc}.rs");
    }
    let mut side = None;
    if sh.merge {
        r.git(&["checkout", "-q", "-b", "side"]);
        side = Some(add("apps/pitwall/src/side.rs"));
        if sh.merge_undone {
            undo("apps/pitcrew/src/side-undone.rs");
        }
        r.git(&["checkout", "-q", "fix"]);
        add("tools/x/before-merge.rs");
        r.git(&["merge", "-q", "--no-ff", "--no-edit", "side"]);
    }
    let mut push = new_ref("fix", "");
    if sh.force {
        r.git(&["checkout", "-q", "-b", "old-fix", &c0]);
        push.remote_sha = add("tools/x/old.rs");
        r.remote("fix", &push.remote_sha);
        r.git(&["checkout", "-q", "fix"]);
    }
    push.sha = r.git(&["rev-parse", "HEAD"]).trim().to_string();
    let tip = push.sha.clone();
    // The oracle: every commit the remote lacks with its files, in one git process, both names of a move, paths unquoted.
    let log = r.git(&[
        "log",
        "--no-merges",
        "--no-renames",
        "-z",
        "--name-only",
        "--format=commit %H",
        &tip,
        "--not",
        "--remotes=origin",
    ]);
    let (mut lacks, mut wanted) = (Vec::<String>::new(), Vec::<(String, String)>::new());
    for t in log.split('\0').map(|t| t.trim_start_matches('\n')).filter(|t| !t.is_empty()) {
        match t.strip_prefix("commit ") {
            Some(c) => lacks.push(c.to_string()),
            None => wanted.push((lacks.last().cloned().unwrap_or_default(), t.to_string())),
        }
    }
    // The shape is what it says.
    let unpushed_train = train.iter().any(|t| lacks.contains(t));
    assert_eq!(unpushed_train, sh.pushed < sh.train && !sh.sibling, "{name}: train state");
    if let Some(side) = &side {
        assert!(lacks.contains(side), "{name}: the oracle saw the side branch's commit");
    }
    if sh.rename {
        assert!(
            wanted.iter().any(|(_, f)| f == "apps/dyno/src/m.rs"),
            "{name}: the oracle lists the moved file's old name"
        );
    }
    if sh.non_ascii {
        assert!(
            wanted.iter().any(|(_, f)| f == "tools/x/n\u{e4}me-\u{fc}.rs"),
            "{name}: the oracle lists the path unquoted"
        );
    }
    let dyno = unpushed_train || sh.rename;
    for (how, look) in [("live", r.live()), ("unreadable", base_choice::Remote(None))] {
        let (base, why) = super::choose_base(&r.root, &push, Some("origin"), "origin/main", &look);
        if sh.force {
            assert!(why.contains("(a force push)"), "{name} ({how}): {why}");
        }
        let (change, _, _) = super::discover(&r.root, &base, &[], std::slice::from_ref(&tip)).unwrap();
        for (c, f) in &wanted {
            assert!(
                change.files.contains(f),
                "{name} ({how}): {f} of {c} is not planned; base {base} ({why})"
            );
        }
        if dyno {
            let got = ids(&plan_gates(&plan(), &change, &facts()));
            assert!(
                got.contains(&"clippy apps/dyno".to_string()),
                "{name} ({how}): {got:?}; base {base} ({why})"
            );
        }
    }
    if unpushed_train && !sh.rename {
        // The branch's own diff (from the train's local tip) does not reach apps/dyno; the push's check must.
        let (own, _, _) = super::discover(&r.root, &train_tip, &[], std::slice::from_ref(&tip)).unwrap();
        assert!(
            !ids(&plan_gates(&plan(), &own, &facts())).contains(&"clippy apps/dyno".to_string()),
            "{name}"
        );
    }
}

#[rustfmt::skip]
const NONE: Shape = Shape { train: 0, pushed: 0, sibling: false, undone: false, merge: false, merge_undone: false, force: false, rename: false, non_ascii: false };

/// A `cargo` and `cargo-deny` stand-in (ER-14: the real tool never runs, nothing reaches the network): `cargo deny ...` records its
/// arguments and fails like the real one when the checks it was asked for have a finding. `adv` and `lic` are files in its folder
/// that switch an advisory and a licence finding on; a run with no category named checks all four.
#[cfg(unix)]
mod deny_row;

/// The Windows Clippy row's environment (`xwin_env`) through the real executor and a stand-in `cargo`.
#[cfg(unix)]
mod xwin_row;

mod only_selection;

/// The active apps (docs/ci-active-apps.toml, user 2026-11-24): the push check runs the foundation's rows and the active
/// apps' rows; an inactive app's own build checks are named as inactive, never run and never a pass.
mod active_apps;

/// The host tests of the workspaces that a change touches.
mod member_tests;

/// Decision 221 (2026-12-02; ER-33): a plan that names no reach never ends in "Safe to push", in any shape of run.
mod no_reach_is_never_safe;

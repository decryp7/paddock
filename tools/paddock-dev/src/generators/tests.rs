//! The engine with a fake runner: no generator is run.

use super::registry::Registry;
use super::run::{Ran, Runner};
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

const REG: &str = r#"
version = 1
[[generator]]
id = "icons"
what = "icons"
check = ["node", "icons/tools/install.mjs", "--check"]
regenerate = "node icons/tools/install.mjs"
paths = ["icons/**"]
cost = "fast"
[[generator]]
id = "i18n"
what = "catalogue"
check = ["node", "i18n.mjs", "--check"]
regenerate = "npm run i18n"
paths = ["ui/**/*.ts", "ui/i18n/*.xlf"]
cost = "fast"
[[generator]]
id = "hakari"
what = "hack"
check = ["cargo", "hakari", "verify"]
regenerate = "cargo hakari generate"
cwd = "crates"
paths = ["crates/**/Cargo.toml"]
cost = "heavy"
[[generator]]
id = "world-map"
what = "a map from external data"
manual = "needs the Natural Earth download"
regenerate = "node build-world-map.mjs"
paths = ["maps/**"]
cost = "heavy"
[[generator]]
id = "marked"
what = "a cargo test"
check = ["cargo", "marked-test"]
regenerate = "r"
paths = ["marked/**"]
cost = "heavy"
drift_marker = ["test result: FAILED"]
[[generator]]
id = "svg"
what = "svgs"
check = ["node", "scripts/svg-drift.mjs"]
regenerate = "node scripts/svg-drift.mjs --write"
paths = ["**/*.drawio"]
cost = "fast"
requires = ["scripts/svg-drift.mjs"]
"#;

#[derive(Default)]
struct Fake {
    /// The second word of the command (`argv[1]`) -> what it does; a missing one exits 0.
    answers: BTreeMap<String, Ran>,
    files: BTreeSet<String>,
    /// Paths that cannot be looked at.
    unread: BTreeSet<String>,
    started: Mutex<Vec<String>>,
}

impl Runner for Fake {
    fn run(&self, dir: &Path, argv: &[String], _spec: &super::run::Spec) -> Ran {
        self.started
            .lock()
            .unwrap()
            .push(format!("{} :: {}", dir.file_name().unwrap().to_string_lossy(), argv.join(" ")));
        self.answers.get(&argv[1]).cloned().unwrap_or(Ran::exit(0, ""))
    }
    fn subject(&self, _root: &Path) -> paddock_cli::Subject {
        paddock_cli::Subject::Files {
            head: paddock_cli::outcome::Sha::new("h"),
            digest: paddock_cli::outcome::Sha256::new("d"),
        }
    }
    fn exists(&self, path: &Path) -> std::io::Result<bool> {
        let rel = path.strip_prefix("/r").unwrap().to_string_lossy().into_owned();
        if self.unread.contains(&rel) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        Ok(rel.is_empty() || rel == "crates" || self.files.contains(&rel))
    }
}

/// Every lane starts at once, with no thread limit of ours (user decision 652): each check returns only when all of them are in the
/// call together, which a limit of fewer threads than lanes cannot give. Here two fast ones and three heavy ones, each in a workspace of
/// its own.
#[test]
fn every_lane_runs_at_once() {
    use crate::fan_out::rendezvous::Rendezvous;
    struct AllAtOnce(Rendezvous);
    impl Runner for AllAtOnce {
        fn run(&self, _dir: &Path, _argv: &[String], _spec: &super::run::Spec) -> Ran {
            self.0.arrive();
            Ran::exit(0, "")
        }
        fn subject(&self, _root: &Path) -> paddock_cli::Subject {
            Fake::default().subject(Path::new("repo"))
        }
        fn exists(&self, _path: &Path) -> std::io::Result<bool> {
            Ok(true)
        }
    }
    let entry = |i: usize| {
        format!(
            "[[generator]]\nid = \"g{i}\"\nwhat = \"w\"\ncheck = [\"echo\", \"c{i}\"]\nregenerate = \"echo r\"\npaths = [\"p{i}/**\"]\ncwd = \"w{i}\"\ncost = \"{}\"\n",
            if i < 2 { "fast" } else { "heavy" }
        )
    };
    let toml: String = std::iter::once("version = 1\n".to_string()).chain((0..5).map(entry)).collect();
    let reg = Registry::parse(&toml).unwrap();
    let due: Vec<&crate::generators::registry::Generator> = reg.generators.iter().collect();
    assert_eq!(due.len(), 5);
    let runner = AllAtOnce(Rendezvous::new(5));
    let done = super::run::execute(Path::new("repo"), &due, &runner, &|_| {});
    assert_eq!(done.len(), 5);
    assert!(runner.0.all_together(), "fewer threads than lanes: the checks did not run at once");
}

/// The heavy checks of one workspace build in one folder, so the second starts after the first has ended: one thread runs both, in the
/// order of the registry. Which thread a check ran on shows that on a machine of any speed.
#[test]
fn two_heavy_checks_of_one_workspace_run_one_after_the_other() {
    #[derive(Default)]
    struct Threads(Mutex<Vec<(String, std::thread::ThreadId)>>);
    impl Runner for Threads {
        fn run(&self, _dir: &Path, _argv: &[String], spec: &super::run::Spec) -> Ran {
            self.0.lock().unwrap().push((spec.id.into(), std::thread::current().id()));
            Ran::exit(0, "")
        }
        fn subject(&self, _root: &Path) -> paddock_cli::Subject {
            Fake::default().subject(Path::new("repo"))
        }
        fn exists(&self, _path: &Path) -> std::io::Result<bool> {
            Ok(true)
        }
    }
    let entry = |(id, cwd): (&str, &str)| {
        format!(
            "[[generator]]\nid = \"{id}\"\nwhat = \"w\"\ncheck = [\"echo\"]\nregenerate = \"echo r\"\npaths = [\"p\"]\ncwd = \"{cwd}\"\ncost = \"heavy\"\n"
        )
    };
    let entries = [("first", "tool"), ("other", "crates"), ("second", "tool")];
    let toml: String = std::iter::once("version = 1\n".to_string()).chain(entries.map(entry)).collect();
    let reg = Registry::parse(&toml).unwrap();
    let due: Vec<&crate::generators::registry::Generator> = reg.generators.iter().collect();
    let runner = Threads::default();
    super::run::execute(Path::new("repo"), &due, &runner, &|_| {});
    let ran = runner.0.into_inner().unwrap();
    let at = |id: &str| ran.iter().position(|(name, _)| name == id).unwrap();
    assert!(at("first") < at("second"), "{ran:?}");
    assert_eq!(ran[at("first")].1, ran[at("second")].1, "both on one thread: {ran:?}");
    assert_ne!(ran[at("first")].1, ran[at("other")].1, "another workspace has its own: {ran:?}");
}

fn run(fake: &Fake, changed: &[&str], all: bool, only: &[&str]) -> Report {
    let reg = Registry::parse(REG).unwrap();
    let changed: Vec<String> = changed.iter().map(|s| s.to_string()).collect();
    let only: Vec<String> = only.iter().map(|s| s.to_string()).collect();
    check_with(&reg, Path::new("/r"), &changed, all, &only, fake, &|_| {}).unwrap()
}

#[test]
fn only_the_generators_a_change_touches_run_each_in_its_folder() {
    let fake = Fake::default();
    let r = run(&fake, &["icons/tools/build.mjs", "crates/p/Cargo.toml", "README.md"], false, &[]);
    assert_eq!(r.exit, Exit::Ok);
    let mut started = fake.started.lock().unwrap().clone();
    started.sort();
    assert_eq!(
        started,
        ["crates :: cargo hakari verify", "r :: node icons/tools/install.mjs --check"]
    );
    assert!(r.text.starts_with("gen check: 2 of 6 due: icons, hakari"), "{}", r.text);
    assert_eq!(r.data["outcome"], "clean");
}

#[test]
fn a_change_that_touches_nothing_registered_runs_nothing_and_says_so() {
    let fake = Fake::default();
    let r = run(&fake, &["apps/x/src/lib.rs"], false, &[]);
    assert_eq!(r.exit, Exit::Ok);
    assert!(fake.started.lock().unwrap().is_empty());
    assert!(r.text.contains("no generator is due (6 registered"));
}

#[test]
fn drift_is_stale_with_the_regenerate_command_and_exit_5() {
    let mut fake = Fake::default();
    fake.answers.insert("i18n.mjs".into(), Ran::exit(1, "messages.xlf is stale"));
    let r = run(&fake, &["ui/a.ts"], false, &[]);
    assert_eq!(r.exit, Exit::Findings);
    assert_eq!(r.data["outcome"], "stale");
    assert!(
        r.text
            .contains("::error::gen i18n: STALE [node i18n.mjs --check]: messages.xlf is stale. Next step: run `npm run i18n`"),
        "{}",
        r.text
    );
}

/// Seen three times (train 2026-11-25-a and before): a fresh worktree had no `node_modules`, no libduckdb or no `ui/dist`, and the row
/// said only NOT MEASURED. An entry's `needs` names the prerequisites (docs/prerequisites.toml) that make the check runnable; a
/// not-measured row names `./dev worktree ready --needs <ids>`.
#[test]
fn a_not_measured_check_names_the_ready_command_for_its_needs() {
    let reg = Registry::parse(
        r#"
version = 1
[[generator]]
id = "notices"
what = "notices"
check = ["node", "notices.mjs", "--check"]
regenerate = "node notices.mjs"
paths = ["package-lock.json"]
cost = "fast"
requires = ["node_modules/@angular/core/package.json"]
needs = ["node-modules"]
[[generator]]
id = "plain"
what = "no needs"
check = ["node", "plain.mjs"]
regenerate = "node plain.mjs --write"
paths = ["package-lock.json"]
cost = "fast"
requires = ["plain.mjs"]
"#,
    )
    .unwrap();
    let fake = Fake::default();
    let r = check_with(
        &reg,
        Path::new("/r"),
        &["package-lock.json".to_string()],
        false,
        &[],
        &fake,
        &|_| {},
    )
    .unwrap();
    assert_eq!(r.exit, Exit::NotMeasured, "{}", r.text);
    assert!(
        r.text.contains("::error::gen notices: NOT MEASURED")
            && r.text
                .contains("Next step: run `./dev worktree ready --needs node-modules`, then `./dev gen check --only notices`"),
        "{}",
        r.text
    );
    let results = r.data["results"].as_array().unwrap();
    assert_eq!(results[0]["needs"], json!(["node-modules"]));
    // Control: an entry without `needs` keeps the general next step.
    assert!(
        r.text.contains("::error::gen plain: NOT MEASURED") && r.text.contains("make the check runnable"),
        "{}",
        r.text
    );
    assert_eq!(results[1]["needs"], json!([]));
}

#[test]
fn a_missing_tool_a_timeout_and_a_file_not_on_this_tree_are_not_measured_never_a_pass() {
    let mut fake = Fake::default();
    fake.answers
        .insert("hakari".into(), Ran::Unavailable("cargo-hakari is not installed".into()));
    fake.answers.insert("i18n.mjs".into(), Ran::Hung);
    let r = run(&fake, &["crates/p/Cargo.toml", "ui/a.ts", "docs/a.drawio"], false, &[]);
    assert_eq!(r.exit, Exit::NotMeasured, "{}", r.text);
    let results = r.data["results"].as_array().unwrap();
    let by = |id: &str| results.iter().find(|x| x["id"] == id).unwrap().clone();
    assert_eq!(by("hakari")["verdict"], "not measured");
    assert!(by("hakari")["detail"].as_str().unwrap().contains("cargo-hakari is not installed"));
    assert!(by("i18n")["detail"].as_str().unwrap().contains("nothing of it moved"));
    assert!(
        by("svg")["detail"]
            .as_str()
            .unwrap()
            .contains("not on this tree: scripts/svg-drift.mjs is missing")
    );
    assert!(
        !fake.started.lock().unwrap().iter().any(|s| s.contains("svg-drift")),
        "an entry whose file is missing never starts"
    );
}

/// A required file that cannot be looked at is said to be that, not missing, and a folder of the check in the same way.
#[test]
fn what_cannot_be_looked_at_is_not_called_missing() {
    let mut fake = Fake::default();
    fake.unread.extend(["scripts/svg-drift.mjs".to_string(), "crates".to_string()]);
    let r = run(&fake, &["crates/p/Cargo.toml", "docs/a.drawio"], false, &[]);
    assert_eq!(r.exit, Exit::NotMeasured, "{}", r.text);
    for (id, what) in [("svg", "scripts/svg-drift.mjs"), ("hakari", "crates")] {
        let results = r.data["results"].as_array().unwrap();
        let detail = results.iter().find(|x| x["id"] == id).unwrap()["detail"].as_str().unwrap();
        assert!(
            detail.contains(&format!("whether {what} is on this tree is not known")),
            "{id}: {detail}"
        );
    }
}

#[test]
fn stale_beats_not_measured_in_the_exit() {
    let mut fake = Fake::default();
    fake.answers.insert("hakari".into(), Ran::Unavailable("x".into()));
    fake.answers.insert("icons/tools/install.mjs".into(), Ran::exit(1, "differs"));
    let r = run(&fake, &["crates/p/Cargo.toml", "icons/a"], false, &[]);
    assert_eq!(r.exit, Exit::Findings, "{}", r.text);
}

#[test]
fn a_present_required_file_lets_the_entry_run() {
    let mut fake = Fake::default();
    fake.files.insert("scripts/svg-drift.mjs".into());
    let r = run(&fake, &["docs/a.drawio"], false, &[]);
    assert_eq!(r.exit, Exit::Ok);
    assert!(fake.started.lock().unwrap().iter().any(|s| s.contains("svg-drift")));
}

#[test]
fn all_and_only_select_without_a_change_and_an_unknown_id_is_a_usage_error() {
    let fake = Fake::default();
    assert_eq!(run(&fake, &[], true, &[]).data["due"].as_array().unwrap().len(), 5);
    let r = run(&fake, &[], false, &["hakari"]);
    assert_eq!(r.data["due"], json!(["hakari"]));
    let reg = Registry::parse(REG).unwrap();
    let e = check_with(&reg, Path::new("/r"), &[], false, &["nope".into()], &fake, &|_| {}).unwrap_err();
    assert_eq!(e.exit, Exit::Usage);
}

#[test]
fn the_logs_carry_each_command_and_its_duration() {
    let fake = Fake::default();
    let reg = Registry::parse(REG).unwrap();
    let lines = Mutex::new(Vec::new());
    check_with(&reg, Path::new("/r"), &["icons/a".into()], false, &[], &fake, &|l| {
        lines.lock().unwrap().push(l.to_string())
    })
    .unwrap();
    let lines = lines.into_inner().unwrap();
    assert!(
        lines[0].starts_with("gen icons: running [fast] node icons/tools/install.mjs --check"),
        "{lines:?}"
    );
    assert!(lines[1].starts_with("gen icons: current in "), "{lines:?}");
}

#[test]
fn a_manual_entry_is_named_with_its_regenerate_command_and_never_fails_the_run() {
    let fake = Fake::default();
    let r = run(&fake, &["maps/a.json"], false, &[]);
    assert_eq!(r.exit, Exit::Ok);
    assert!(fake.started.lock().unwrap().is_empty());
    assert!(
        r.text
            .contains("gen world-map: no automatic check (needs the Natural Earth download)")
            && r.text.contains("`node build-world-map.mjs`"),
        "{}",
        r.text
    );
    assert_eq!(r.data["manual"], json!(["world-map"]));
}

fn verdict_of(ran: Ran) -> (Exit, String) {
    let mut fake = Fake::default();
    fake.answers.insert("marked-test".into(), ran);
    let r = run(&fake, &["marked/a"], false, &[]);
    (r.exit, r.text)
}

#[test]
fn a_crash_is_never_stale() {
    // A build that does not compile exits 101 like a failing test, without the marker.
    let (exit, text) = verdict_of(Ran::exit(101, "error: could not compile `x` (lib test) due to 1 previous error"));
    assert_eq!(exit, Exit::NotMeasured, "{text}");
    assert!(text.contains("the code does not compile"), "{text}");
    // A failure without the entry's marker did not reach a verdict either.
    let (exit, text) = verdict_of(Ran::exit(101, "thread panicked at src/lib.rs"));
    assert_eq!(exit, Exit::NotMeasured, "{text}");
    assert!(text.contains("without saying the files are stale"), "{text}");
    // nextest found no test to run: a renamed test, never a stale file.
    let (exit, text) = verdict_of(Ran::exit(
        4,
        "Starting 0 tests across 1 binary (120 tests skipped)\nerror: no tests to run",
    ));
    assert_eq!(exit, Exit::NotMeasured, "{text}");
    // The marker makes it drift.
    let (exit, _) = verdict_of(Ran::exit(
        101,
        "test generated::t ... FAILED\ntest result: FAILED. 0 passed; 1 failed",
    ));
    assert_eq!(exit, Exit::Findings);
    // Statuses that mean "could not look", whatever the tool.
    for code in [6, 126, 127] {
        let (exit, _) = verdict_of(Ran::exit(code, "test result: FAILED"));
        assert_eq!(exit, Exit::NotMeasured, "status {code}");
    }
    // Ended by a signal, and the output cap.
    let (exit, _) = verdict_of(Ran::Exited {
        code: None,
        tail: "x".into(),
        text: "x".into(),
    });
    assert_eq!(exit, Exit::NotMeasured);
    let (exit, text) = verdict_of(Ran::OutputCap);
    assert_eq!(exit, Exit::NotMeasured);
    assert!(text.contains("more output than the cap"), "{text}");
}

/// `Real` with a fake `run` (the machine-wide slot) and a fake `cargo` (records what it was started with).
#[cfg(unix)]
mod real {
    use super::super::registry::Cost;
    use super::super::run::{Ran, Real, Runner, Spec, ran_from};
    use paddock_testkit::{Actions, StandIn};
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::time::Duration;

    struct Fixture {
        dir: tempfile::TempDir,
        repo: PathBuf,
        builds: PathBuf,
    }

    /// The runner of the checkout `repo`; what its steps keep stands in the test's own folder.
    fn runner(f: &Fixture, repo: &std::path::Path, env: HashMap<String, String>, roots: Vec<PathBuf>) -> Real {
        Real::with(repo, env, roots, Some(crate::run_step::around_in(f.dir.path())))
    }

    /// A checkout, a folder for its builds, and a `cargo` that writes each call down and then does what `then` says.
    fn fixture(then: Actions) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let builds = dir.path().join("builds");
        let bin = dir.path().join("bin");
        for d in [&repo, &builds, &bin] {
            std::fs::create_dir_all(d).unwrap();
        }
        let calls = dir.path().join("calls");
        StandIn::new(&bin, "cargo")
            .answers(then.appends_with(
                &calls.display().to_string(),
                "cargo jobs={env:CARGO_BUILD_JOBS|} env_target=[{env:CARGO_TARGET_DIR|}] args={args} cwd={cwd}\n",
            ))
            .install()
            .unwrap();
        Fixture { dir, repo, builds }
    }

    fn env(f: &Fixture) -> HashMap<String, String> {
        HashMap::from([
            ("PATH".to_string(), format!("{}:/usr/bin:/bin", f.dir.path().join("bin").display())),
            ("PADDOCK_DEV_TARGET_DIR".to_string(), f.builds.display().to_string()),
        ])
    }

    fn calls(f: &Fixture) -> String {
        std::fs::read_to_string(f.dir.path().join("calls")).unwrap_or_default()
    }

    /// How often a step has written a run log here.
    fn logs(f: &Fixture) -> usize {
        std::fs::read_dir(f.dir.path().join("run-logs/gen-x")).map_or(0, |d| d.count())
    }

    fn argv() -> Vec<String> {
        vec!["cargo".into(), "metadata".into()]
    }

    #[test]
    fn a_check_is_a_step_with_a_run_log_and_builds_in_its_workspaces_kept_folder_with_no_job_number_of_ours() {
        let f = fixture(Actions::new());
        let real = runner(&f, &f.repo, env(&f), Vec::new());
        let ran = real.run(
            &f.repo,
            &argv(),
            &Spec {
                id: "x",
                workspace: "apps/dyno/app/src-tauri",
            },
        );
        assert!(matches!(ran, Ran::Exited { code: Some(0), .. }), "{ran:?}");
        assert_eq!(logs(&f), 1, "its run log");
        let c = calls(&f);
        let want = real.target_dir("apps/dyno/app/src-tauri").unwrap();
        assert!(
            want.starts_with(f.builds.join("gen-check")) && want.ends_with("apps-dyno-app-src-tauri"),
            "{want:?}"
        );
        assert!(c.contains("jobs= env_target"), "no job number is set for cargo: {c}");
        // The folder goes in as cargo configuration after the subcommand, and never as the variable sccache would hash.
        assert!(
            c.contains(&format!("args=metadata --config build.target-dir='{}'", want.display())),
            "{c}"
        );
        assert!(c.contains("env_target=[]"), "{c}");
        assert!(
            paddock_testkit::path::is_dir(&want) && want.join(".paddock-dir").try_exists().unwrap() || paddock_testkit::path::is_dir(&want),
            "kept and recorded"
        );
        assert!(!want.starts_with(&f.repo), "never inside the worktree");
    }

    /// Two worktrees must never share a build folder (cargo's mtime check let an older tree's build.rs poison it: train ai), and one
    /// worktree always gets the same folder (so its builds stay warm).
    #[test]
    fn the_build_folder_is_per_worktree_and_stable_for_one_worktree() {
        let f = fixture(Actions::new());
        let a = f.dir.path().join("wt/alpha");
        let b = f.dir.path().join("wt/beta");
        let c = f.dir.path().join("other/alpha");
        for d in [&a, &b, &c] {
            std::fs::create_dir_all(d).unwrap();
        }
        let dir = |root: &std::path::Path| runner(&f, root, env(&f), Vec::new()).target_dir("crates").unwrap();
        assert_eq!(dir(&a), dir(&a), "the same worktree, the same folder");
        assert_ne!(dir(&a), dir(&b), "two worktrees, two folders");
        assert_ne!(dir(&a), dir(&c), "the same folder name in another place is another worktree");
        assert!(dir(&a).starts_with(f.builds.join("gen-check")));
    }

    /// The worktree's folder carries an owner record that names the worktree: a drop removes the folder with it and `./dev disk clean`
    /// finds it once the worktree is gone (ER-51; `docs/kept-folders.toml`, entry `gen-check`).
    #[test]
    fn the_worktrees_build_folder_has_an_owner_record_that_names_the_worktree() {
        let f = fixture(Actions::new());
        let real = runner(&f, &f.repo, env(&f), Vec::new());
        let dir = real.target_dir("crates").unwrap();
        let folder = dir.parent().unwrap();
        let rec = crate::disk::record::read(folder)
            .unwrap()
            .expect("the folder of the worktree has an owner record");
        assert_eq!(rec.kind, crate::disk::record::Kind::Build);
        assert_eq!(rec.owner, "dev:gen-check");
        assert_eq!(
            rec.link,
            crate::worktree::git::key(&f.repo),
            "the record names the worktree it serves"
        );
        assert_eq!(
            crate::kept_folders::folders_of(&f.builds, &f.repo).folders,
            vec![folder.to_path_buf()],
            "a drop of that worktree finds it"
        );
    }

    fn spec() -> Spec<'static> {
        Spec {
            id: "x",
            workspace: "crates",
        }
    }

    /// One that prints without end is stopped, and nothing is read out of the part that is kept.
    #[cfg(unix)]
    #[test]
    fn a_check_that_prints_more_than_is_kept_is_ended() {
        let f = fixture(Actions::new());
        let real = runner(&f, &f.repo, env(&f), Vec::new());
        let talks = ["/bin/sh", "-c", "exec yes"].map(String::from);
        assert_eq!(real.run(&f.repo, &talks, &spec()), Ran::OutputCap);
    }

    #[test]
    fn the_callers_job_count_wins() {
        let f = fixture(Actions::new());
        let mut e = env(&f);
        e.insert("CARGO_BUILD_JOBS".into(), "3".into());
        let real = runner(&f, &f.repo, e, Vec::new());
        let ran = real.run(&f.repo, &argv(), &Spec { id: "x", workspace: "." });
        assert!(matches!(ran, Ran::Exited { code: Some(0), .. }), "{ran:?}");
        let c = calls(&f);
        assert!(c.contains("jobs=3") && c.contains("gen-check/") && c.contains("/root"), "{c}");
        assert_eq!(Cost::Fast.name(), "fast");
    }

    /// It is ended with everything it started, and is never drift and never a pass.
    #[test]
    fn a_check_of_which_nothing_moves_is_ended_as_hung() {
        let f = fixture(Actions::new().sleeps(Duration::from_secs(100)));
        let mut real = runner(&f, &f.repo, env(&f), Vec::new());
        real.stall = Duration::from_secs(1);
        assert_eq!(real.run(&f.repo, &argv(), &spec()), Ran::Hung);
        assert!(!calls(&f).contains("metadata"), "it was ended in the middle");
    }

    /// What a check says is its verdict, also a code that `run` itself uses (80, 78); one that never started has none, and neither has one
    /// that printed more than is kept.
    #[test]
    fn a_checks_own_end_is_its_verdict_and_a_missing_program_or_a_part_of_its_output_is_none() {
        for own in [0, 3, 78, 80] {
            let f = fixture(Actions::new().stdout("says").stderr("run limit: ").exit(own));
            let ran = runner(&f, &f.repo, env(&f), Vec::new()).run(&f.repo, &argv(), &spec());
            let Ran::Exited { code, text, .. } = &ran else { panic!("{ran:?}") };
            assert_eq!(*code, Some(own));
            assert!(text.contains("says") && text.contains("run limit: "), "{text}");
        }
        let f = fixture(Actions::new());
        let real = Real::with(&f.repo, env(&f), Vec::new(), Some(crate::run_step::around_in(f.dir.path())));
        let gone = [f.dir.path().join("gone").display().to_string()];
        let ran = real.run(&f.repo, &gone, &spec());
        assert!(matches!(&ran, Ran::Unavailable(why) if why.contains("gone")), "{ran:?}");
        let over = paddock_run::runner::Over {
            end: paddock_run::capture::RunEnd {
                exit: 0,
                seconds: 1.0,
                hung: false,
                class: None,
                quiet_max_secs: None,
                held_secs: None,
            },
            by: Some(paddock_run::launch::By::Itself),
            why: "exit code 0".into(),
            status: None,
            log: None,
            waited: Duration::ZERO,
        };
        assert_eq!(ran_from(&over, "a part".into(), true), Ran::OutputCap);
    }

    #[test]
    fn no_build_root_or_one_inside_the_checkout_is_not_measured_rather_than_a_build_in_the_worktree() {
        let f = fixture(Actions::new());
        let mut e = env(&f);
        e.remove("PADDOCK_DEV_TARGET_DIR");
        let real = runner(&f, &f.repo, e.clone(), Vec::new());
        let spec = Spec {
            id: "x",
            workspace: "crates",
        };
        match real.run(&f.repo, &argv(), &spec) {
            Ran::Unavailable(why) => assert!(
                why.contains("no build-folder root") && why.contains("PADDOCK_DEV_TARGET_DIR"),
                "{why}"
            ),
            other => panic!("{other:?}"),
        }
        // A default root that exists is used (the d7 root); one that does not is skipped.
        let d7 = f.dir.path().join("d7");
        std::fs::create_dir_all(&d7).unwrap();
        let real = runner(&f, &f.repo, e.clone(), vec![f.dir.path().join("missing"), d7.clone()]);
        let got = real.target_dir("crates").unwrap();
        assert!(got.starts_with(d7.join("gen-check")) && got.ends_with("crates"), "{got:?}");
        // A root under $HOME is refused, whether configured or one of the default roots.
        let home = f.dir.path().join("home");
        std::fs::create_dir_all(home.join("builds")).unwrap();
        let mut under = e.clone();
        under.insert("HOME".into(), home.display().to_string());
        under.insert("PADDOCK_DEV_TARGET_DIR".into(), home.join("builds").display().to_string());
        let why = runner(&f, &f.repo, under.clone(), Vec::new()).target_dir("crates").unwrap_err();
        assert!(
            why.contains("under your home folder") && why.contains("PADDOCK_DEV_TARGET_DIR"),
            "{why}"
        );
        under.remove("PADDOCK_DEV_TARGET_DIR");
        let why = runner(&f, &f.repo, under, vec![home.join("builds")])
            .target_dir("crates")
            .unwrap_err();
        assert!(why.contains("under your home folder"), "{why}");
        // Configured inside the checkout: refused.
        e.insert("PADDOCK_DEV_TARGET_DIR".into(), f.repo.join("target").display().to_string());
        let real = runner(&f, &f.repo, e, Vec::new());
        assert!(real.target_dir("crates").unwrap_err().contains("inside the checkout"));
        assert!(calls(&f).is_empty());
    }

    #[test]
    fn a_build_root_that_cannot_be_looked_at_is_refused() {
        let f = fixture(Actions::new());
        let mut e = env(&f);
        e.insert("HOME".into(), f.dir.path().display().to_string());
        e.insert("PADDOCK_DEV_TARGET_DIR".into(), "a\0b".into());
        let why = runner(&f, &f.repo, e, Vec::new()).target_dir("crates").unwrap_err();
        assert!(why.contains("is not known"), "{why}");
    }

    #[cfg(unix)]
    #[test]
    fn a_build_root_reached_through_a_link_into_the_home_is_refused_too() {
        // The one home guard (paddock_env::home_guard, shared with heavy) resolves links; a plain prefix test did not.
        let f = fixture(Actions::new());
        let home = f.dir.path().join("home");
        std::fs::create_dir_all(home.join("builds")).unwrap();
        let link = f.dir.path().join("looks-external");
        std::os::unix::fs::symlink(home.join("builds"), &link).unwrap();
        let mut e = env(&f);
        e.insert("HOME".into(), home.display().to_string());
        e.insert("PADDOCK_DEV_TARGET_DIR".into(), link.display().to_string());
        let why = runner(&f, &f.repo, e, Vec::new()).target_dir("crates").unwrap_err();
        assert!(why.contains("under your home folder"), "{why}");
    }
}

/// The default roots come from `./dev disk`'s settings (`PADDOCK_DISK_ROOTS`), not from a path in this module.
#[test]
fn the_default_build_roots_are_the_disk_settings_roots() {
    // The platform's list separator (`:`, `;` on Windows), as `split_paths` reads it.
    let list = std::env::join_paths(["/nope/a", "/nope/b"]).unwrap().into_string().unwrap();
    let env = std::collections::HashMap::from([("PADDOCK_DISK_ROOTS".to_string(), list)]);
    let roots = crate::disk::config::Settings::resolve_with(&Default::default(), &|k| env.get(k).cloned(), &|| {
        Err("tests never derive the dev-targets folder from the real git config".to_string())
    })
    .roots;
    assert_eq!(roots, [std::path::PathBuf::from("/nope/a"), std::path::PathBuf::from("/nope/b")]);
    assert!(!include_str!("run.rs").contains("DEFAULT_ROOTS"), "run.rs names no machine path");
}

/// ADR 0089 amendment 4: the pass is made only by `measure`, from the check's own exit 0, and says what it is a pass of.
#[test]
fn a_current_generator_carries_its_evidence_and_the_exit_comes_only_from_the_outcomes() {
    let fake = Fake::default();
    let r = run(&fake, &["ui/a.ts"], false, &[]);
    assert_eq!(r.exit, Exit::Ok);
    let o = &r.data["results"][0]["outcome"];
    assert_eq!(o["status"], "clean");
    assert_eq!(o["evidence"]["check"], "gen:i18n");
    assert_eq!(o["evidence"]["subject"]["kind"], "files");
}

/// "Delete the check": a generator whose check could not run (the program gone) gives 6, never 0; "skip the gate": a worker
/// that never stored its result gives 6 as well.
#[test]
fn a_deleted_check_and_a_skipped_worker_are_exit_6_not_a_pass() {
    let mut fake = Fake::default();
    fake.answers
        .insert("i18n.mjs".into(), Ran::Unavailable("node is not installed".into()));
    assert_eq!(run(&fake, &["ui/a.ts"], false, &[]).exit, Exit::NotMeasured);
    let lost = super::run::Checked {
        id: "x".into(),
        line: "l".into(),
        regenerate: "r".into(),
        cost: super::registry::Cost::Fast,
        outcome: paddock_cli::Outcome::NotMeasured(paddock_cli::Reason::new("the check did not run (a worker ended early)")),
        took: std::time::Duration::ZERO,
        built: None,
        needs: Vec::new(),
    };
    assert_eq!(super::exit_of(&[lost]), Exit::NotMeasured);
}

/// A cargo check that compiles: its build is a phase of its own, before the run and outside the run's hang guard.
const BUILT: &str = r#"
version = 1
[[generator]]
id = "wire"
what = "TypeScript from Rust"
build = ["cargo", "test", "--no-run", "-p", "app", "--lib"]
check = ["cargo", "test", "-p", "app", "--lib", "generated_types"]
regenerate = "WRITE=1 cargo test -p app --lib generated_types"
cwd = "crates"
paths = ["crates/**"]
cost = "heavy"
drift_marker = ["test result: FAILED"]
"#;

/// Records each start.
#[derive(Default)]
struct Timed {
    /// `argv[2]` (`--no-run` for the build) -> what it does; a missing one exits 0.
    answers: BTreeMap<String, Ran>,
    started: Mutex<Vec<String>>,
}

impl Runner for Timed {
    fn run(&self, _dir: &Path, argv: &[String], spec: &super::run::Spec) -> Ran {
        assert!(
            spec.id == "wire" && spec.workspace == "crates",
            "both phases are steps of this entry in the workspace's folder"
        );
        self.started.lock().unwrap().push(argv.join(" "));
        self.answers.get(&argv[2]).cloned().unwrap_or(Ran::exit(0, ""))
    }
    fn exists(&self, _path: &Path) -> std::io::Result<bool> {
        Ok(true)
    }
    fn subject(&self, _root: &Path) -> paddock_cli::Subject {
        paddock_cli::Subject::Files {
            head: paddock_cli::outcome::Sha::new("h"),
            digest: paddock_cli::outcome::Sha256::new("d"),
        }
    }
}

fn run_built(fake: &Timed) -> (Report, Vec<String>) {
    let reg = Registry::parse(BUILT).unwrap();
    let lines = Mutex::new(Vec::new());
    let r = check_with(&reg, Path::new("/r"), &["crates/a.rs".into()], false, &[], fake, &|l| {
        lines.lock().unwrap().push(l.to_string())
    })
    .unwrap();
    (r, lines.into_inner().unwrap())
}

#[test]
fn the_build_runs_first_as_its_own_phase() {
    let fake = Timed::default();
    let (r, lines) = run_built(&fake);
    assert_eq!(r.exit, Exit::Ok, "{}", r.text);
    let started = fake.started.lock().unwrap().clone();
    assert_eq!(started.len(), 2, "{started:?}");
    assert_eq!(started[0], "cargo test --no-run -p app --lib", "the build comes first");
    assert_eq!(started[1], "cargo test -p app --lib generated_types");
    // Both phases are logged with their own duration (ER-27), and the result carries the build's.
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("gen wire: building [heavy] cd crates && cargo test --no-run")),
        "{lines:?}"
    );
    assert!(lines.iter().any(|l| l.starts_with("gen wire: built in ")), "{lines:?}");
    assert!(lines.iter().any(|l| l.starts_with("gen wire: running [heavy]")), "{lines:?}");
    let res = &r.data["results"][0];
    assert!(res["build_seconds"].is_number(), "{res}");
}

#[test]
fn a_build_that_fails_or_overruns_is_not_measured_and_the_check_never_starts() {
    let mut fake = Timed::default();
    fake.answers.insert("--no-run".into(), Ran::Hung);
    let (r, lines) = run_built(&fake);
    assert_eq!(r.exit, Exit::NotMeasured, "{}", r.text);
    assert_eq!(fake.started.lock().unwrap().len(), 1, "the run is not started after a failed build");
    let detail = r.data["results"][0]["detail"].as_str().unwrap().to_string();
    assert!(
        detail.contains("the build phase") && detail.contains("nothing of it moved"),
        "{detail}"
    );
    assert!(lines.iter().any(|l| l.contains("gen wire: build NOT MEASURED")), "{lines:?}");

    let mut fake = Timed::default();
    fake.answers.insert(
        "--no-run".into(),
        Ran::exit(101, "error: could not compile `app` (lib test) due to 1 previous error"),
    );
    let (r, _) = run_built(&fake);
    assert_eq!(r.exit, Exit::NotMeasured, "a build error is never drift: {}", r.text);
    assert!(r.data["results"][0]["detail"].as_str().unwrap().contains("could not compile"));
}

#[test]
fn a_check_that_still_compiles_after_its_build_is_flagged() {
    // The build command must build what the check runs; a check that compiles anyway was timed with its build in it.
    let mut fake = Timed::default();
    fake.answers.insert(
        "-p".into(),
        Ran::exit(
            0,
            "   Compiling app v0.1.0 (/r/crates/app)\n    Finished `test` profile\ntest result: ok.",
        ),
    );
    let (r, lines) = run_built(&fake);
    assert_eq!(r.exit, Exit::Ok);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("::warning::gen wire: the check compiled after its build phase")),
        "{lines:?}"
    );
}

// ---- The golden entries: every golden test has declared inputs --------------------------------------------------------------------

/// The files of `files` (repository-relative path, text) that hold a golden test: one that compares what the code answers with a
/// recorded file (the testkit's golden check, a recorded expected folder) or that is a `*_golden` module. The markers are built here so
/// this file does not hold them itself.
fn golden_holders(files: &[(String, String)]) -> Vec<String> {
    let markers = [
        ["check_", "golden("].concat(),
        ["golden", "_dir()"].concat(),
        ["tests/golden/", "expected"].concat(),
    ];
    files
        .iter()
        .filter(|(path, text)| {
            let stem = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".rs");
            stem.ends_with("_golden") || markers.iter().any(|m| text.contains(m.as_str()))
        })
        .map(|(path, _)| path.clone())
        .collect()
}

/// The golden holders `reg` leaves out: no `golden = true` entry names their path among its inputs.
fn undeclared_goldens(reg: &Registry, holders: &[String]) -> Vec<String> {
    holders
        .iter()
        .filter(|h| !reg.generators.iter().any(|g| g.golden && g.marks(h)))
        .cloned()
        .collect()
}

/// The sources of the tool read from the real tree: `src/**` and `tests/it/*`, as repository-relative paths.
fn tool_sources() -> Vec<(String, String)> {
    fn walk(dir: &std::path::Path, rel: &str, out: &mut Vec<(String, String)>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().to_string();
            let path = e.path();
            if paddock_testkit::path::is_dir(&path) {
                walk(&path, &format!("{rel}/{name}"), out);
            } else if name.ends_with(".rs") {
                out.push((format!("{rel}/{name}"), std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut out = Vec::new();
    walk(&base.join("src"), "tools/paddock-dev/src", &mut out);
    walk(&base.join("tests/it"), "tools/paddock-dev/tests/it", &mut out);
    out
}

/// A new golden cannot slip through: every file holding a golden test is marked by a `golden = true` entry of the registry, so the
/// pre-push `goldens` row runs it when a change reaches its inputs (ER-21). Positive controls (ER-33): the detector sees a golden
/// holder it is given, a holder no entry names is reported, and the real registry with its golden entries removed leaves the real
/// holders undeclared.
#[test]
fn tree_every_file_with_a_golden_test_is_marked_by_a_golden_entry_of_the_registry() {
    let reg = super::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap_or_else(|e| panic!("{e:?}"));
    let new_golden = [(
        "tools/paddock-dev/tests/it/brand_new.rs".to_string(),
        format!("fn t() {{ {}&p, &s, m) }}", ["check_", "golden("].concat()),
    )];
    let seen = golden_holders(&new_golden);
    assert_eq!(seen, ["tools/paddock-dev/tests/it/brand_new.rs"], "the detector sees a golden test");
    assert_eq!(undeclared_goldens(&reg, &seen), seen, "a golden no entry names is reported");
    let sources = tool_sources();
    let holders = golden_holders(&sources);
    assert!(
        holders.len() >= 5,
        "the real tree holds the goldens this check is about: {holders:?}"
    );
    let no_goldens = Registry::parse(REG_WITHOUT_GOLDENS).unwrap();
    assert_eq!(
        undeclared_goldens(&no_goldens, &holders),
        holders,
        "with no golden entry every real holder is undeclared"
    );
    let missing = undeclared_goldens(&reg, &holders);
    assert!(
        missing.is_empty(),
        "a golden test has no declared inputs: add its files to a `golden = true` entry of docs/generators.toml (check, build, regenerate, paths), then the push gate's `goldens` row runs it when a change reaches them: {missing:?}"
    );
}

const REG_WITHOUT_GOLDENS: &str = r#"
version = 1
[[generator]]
id = "icons"
what = "icons"
check = ["node", "icons/tools/install.mjs", "--check"]
regenerate = "node icons/tools/install.mjs"
paths = ["icons/**"]
cost = "fast"
"#;

/// User decision 336, caller class "generators" (`gen check`'s changed paths): a clone whose `main` and `origin/main` are stale lists
/// only what the topic changed, not what main took since. Red before the resolver: it listed `moved-by-main.toml` too.
#[test]
fn the_paths_changed_since_the_base_ignore_a_stale_main() {
    let s = crate::base_ref::fixture::stale();
    for base in ["origin/main", "main"] {
        assert_eq!(changed_since(&s.clone, base).unwrap(), ["topic.txt"], "base {base}");
    }
}

#[test]
fn a_registry_that_cannot_be_read_needs_nothing_and_says_why() {
    let d = tempfile::tempdir().unwrap();
    let needs = || needs_of(d.path(), &|| Ok(vec!["icons/a.svg".into()]));
    assert_eq!(needs(), (Vec::new(), None), "control: none is there");
    std::fs::create_dir_all(d.path().join(registry::PATH).parent().unwrap()).unwrap();
    std::fs::write(d.path().join(registry::PATH), "version = ").unwrap();
    let cause = load(d.path()).unwrap_err();
    let (none, why) = needs();
    assert!(none.is_empty() && why.unwrap().contains(&cause.to_string()));
}

//! The executor against the script it replaces (`conformance/ci/run-commands.sh`; its cases, from conformance/test/ci-actions.test.mjs,
//! are the oracle) and the contract rules. Fake commands only, in a private folder (ER-14).

use super::*;
use std::sync::atomic::AtomicBool;

struct Repo {
    dir: tempfile::TempDir,
}

impl Repo {
    fn new(contract_for: &str, json: &str) -> Repo {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::create_dir_all(dir.path().join("sub")).unwrap();
        let path = contract::path_of(dir.path(), contract_for);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, json).unwrap();
        Repo { dir }
    }
    fn root(&self) -> &Path {
        self.dir.path()
    }
    fn args(&self, project: &str, phase: &str, extra: impl FnOnce(&mut RunArgs)) -> RunArgs {
        let mut args = RunArgs {
            project: project.into(),
            phase: phase.into(),
            then: Vec::new(),
            keep_going: false,
            kind: paddock_run::programs::Work::Other,
            obey_file_rights: false,
            list: false,
            max_secs: 60,
            windows: false,
            root: Some(self.root().to_path_buf()),
        };
        extra(&mut args);
        args
    }
    fn run(&self, project: &str, phase: &str, extra: impl FnOnce(&mut RunArgs), env: &[(&str, &str)]) -> (i32, String) {
        let args = self.args(project, phase, extra);
        let mut e: HashMap<String, String> = ["PATH", "HOME", "TMPDIR", "SystemRoot", "ComSpec"]
            .iter()
            .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v)))
            .collect();
        e.extend(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        let mut out = Vec::new();
        let code = run_with(
            &args,
            &e,
            &Arc::new(AtomicBool::new(false)),
            &|get, _| match get(RECORDER)?.as_str() {
                NO_ROOM => Some(Box::new(NoRoom) as Box<dyn Records>),
                _ => Some(Box::new(Stuck)),
            },
            NOBODY_ASKS,
            &mut out,
            &mut Vec::new(),
        );
        (code, String::from_utf8(out).unwrap())
    }
}

/// Nobody asks the tests of these lines (`tests/it/ci_step.rs` does, with the real program).
const NOBODY_ASKS: Ask<'static> = &|_, _, phase| phase(&|_| {});

/// Who records these lines: [`NO_ROOM`] or [`Stuck`]; nobody when it is not set.
const RECORDER: &str = "TEST_RECORDER";
const NO_ROOM: &str = "no room";

/// A recorder whose disk takes no record.
struct NoRoom;

impl Records for NoRoom {
    fn run(&self, step: Step, _: &[String], _: &Path, _: Stop<'_>) -> Result<Ended, NotRun> {
        Err(NotRun::Unrecorded(Box::new(step), "no room".into()))
    }
}

/// A recorder whose judge ended the line.
struct Stuck;

impl Records for Stuck {
    fn run(&self, _: Step, _: &[String], _: &Path, _: Stop<'_>) -> Result<Ended, NotRun> {
        Ok(Ended {
            status: None,
            by: By::Judge(launch::Finding {
                what: Ok(paddock_run::programs::Judged::Silence),
                after: Duration::from_secs(1800),
            }),
            quiet: None,
            silent: false,
            took: std::time::Duration::ZERO,
        })
    }
}

/// It was stuck and not too long at work, and the log says which, with the code that `ci step` and `run` have for it.
#[test]
fn a_line_that_the_judge_ended_is_hung_and_not_timed_out() {
    let r = Repo::new("tools", &json(&["true"]));
    let (code, log) = r.run("tools", "checks", |_| {}, &[(RECORDER, "stuck")]);
    assert_eq!(code, paddock_run::exit::HUNG, "{log}");
    assert!(log.contains("hung: stuck? nothing printed") && log.contains("for 1800 s"), "{log}");
    assert!(!log.contains("timed out"), "{log}");
}

/// A record is about a line and never decides whether it runs.
#[test]
fn a_line_that_cannot_be_recorded_still_runs() {
    let r = Repo::new("tools", &json(&["echo ran > here", "exit 7"]));
    let (code, log) = r.run("tools", "checks", |_| {}, &[(RECORDER, NO_ROOM)]);
    assert_eq!(code, 7, "{log}");
    assert!(r.root().join("here").try_exists().unwrap(), "{log}");
}

fn json(lines: &[&str]) -> String {
    serde_json::json!({"checks": lines}).to_string()
}

/// Roadmap 2062: the programs alone, for Windows, from the one list of the contract. A line that isn't a `cargo check` is refused, and nothing runs.
#[test]
fn for_windows_each_cargo_check_runs_with_xwin_and_another_line_is_refused() {
    let r = Repo::new(
        "tools",
        &json(&[
            "cd sub",
            "cargo check --locked --bins -p a",
            "cargo check --locked --lib --bins -p b",
        ]),
    );
    let listed = |args: &mut RunArgs| (args.windows, args.list) = (true, true);
    let (code, log) = r.run("tools", "checks", listed, &[]);
    assert_eq!(code, 0, "{log}");
    assert_eq!(
        log,
        "cd sub\n[sub] cargo xwin check --target x86_64-pc-windows-msvc --locked --bins -p a\n\
         [sub] cargo xwin check --target x86_64-pc-windows-msvc --locked --lib --bins -p b\n"
    );
    let r = Repo::new("tools", &json(&["touch ran", "cargo checker"]));
    let (code, log) = r.run("tools", "checks", |args| args.windows = true, &[]);
    assert_eq!(code, 1, "{log}");
    assert!(log.contains("`touch ran` is no `cargo check`"), "{log}");
    assert!(!r.root().join("ran").try_exists().unwrap(), "{log}");
}

// ---- the cases of run-commands.sh's own test ----

#[test]
fn the_failing_line_names_itself_stops_there_and_a_cd_holds_for_the_lines_after_it() {
    let r = Repo::new("tools", &json(&["cd sub", "pwd > here", "printf x", "exit 7", "touch never"]));
    let (code, log) = r.run("tools", "checks", |_| {}, &[]);
    assert_eq!(code, 7, "the failing command's exit code: {log}");
    assert!(
        log.contains("::error::command failed (exit 7): exit 7 (in sub)"),
        "it names itself: {log}"
    );
    assert!(r.root().join("sub/here").try_exists().unwrap(), "a cd holds for the lines after it");
    assert!(
        !r.root().join("sub/never").try_exists().unwrap(),
        "the lines after a failure do not run"
    );
    assert!(log.contains("Next step:"), "ER-27: the next step is on the error line: {log}");
}

#[test]
fn shell_expansion_pipes_and_blank_lines_work_as_in_the_old_bash_c() {
    let r = Repo::new(
        "tools",
        &json(&[
            "echo one > o",
            "X_INDEX=2 bash -c 'echo $((4359 + X_INDEX))' > n",
            "",
            "  ",
            "echo a | tr a b > p",
        ]),
    );
    let (code, log) = r.run("tools", "checks", |_| {}, &[]);
    assert_eq!(code, 0, "{log}");
    assert_eq!(std::fs::read_to_string(r.root().join("n")).unwrap().trim(), "4361");
    assert_eq!(std::fs::read_to_string(r.root().join("p")).unwrap().trim(), "b");
}

#[test]
fn a_cd_to_a_missing_folder_fails() {
    let r = Repo::new("tools", &json(&["cd nowhere"]));
    let (code, log) = r.run("tools", "checks", |_| {}, &[]);
    assert_eq!(code, 1);
    assert!(log.contains("command failed (exit 1): cd nowhere"), "{log}");
}

#[test]
fn every_line_runs_with_errexit_nounset_and_pipefail_like_the_script() {
    // set -e inside the line: the first failing command of `a; b` ends the line.
    let r = Repo::new("tools", &json(&["false; touch after-false", "touch ok"]));
    let (code, _) = r.run("tools", "checks", |_| {}, &[]);
    assert_ne!(code, 0);
    assert!(!r.root().join("after-false").try_exists().unwrap(), "set -e");
    // set -u: an unset variable is an error
    let r = Repo::new("tools", &json(&["echo $NOT_SET_ANYWHERE > u"]));
    assert_ne!(r.run("tools", "checks", |_| {}, &[]).0, 0, "set -u");
    // pipefail: a failing first stage of a pipeline fails the line
    let r = Repo::new("tools", &json(&["false | cat > /dev/null"]));
    assert_ne!(r.run("tools", "checks", |_| {}, &[]).0, 0, "pipefail");
}

// ---- what the executor adds ----

#[test]
fn keep_going_runs_every_line_and_exits_1_with_one_error_per_failure() {
    let r = Repo::new("tools", &json(&["exit 3", "touch second", "exit 4"]));
    let (code, log) = r.run("tools", "checks", |a| a.keep_going = true, &[]);
    assert_eq!(code, 1);
    assert!(r.root().join("second").try_exists().unwrap());
    assert_eq!(log.matches("::error::").count(), 2, "{log}");
    assert!(log.contains("3 command(s), 2 failed"), "{log}");
}

#[test]
fn every_line_is_logged_with_its_duration_and_how_it_ended() {
    let r = Repo::new("tools", &json(&["true", "exit 2"]));
    let (_, log) = r.run("tools", "checks", |_| {}, &[]);
    assert!(log.contains("::group::true") && log.contains("ran: true (exit 0, "), "{log}");
    assert!(log.contains("ran: exit 2 (exit 2, "), "{log}");
}

#[test]
fn a_line_that_overruns_is_ended_at_the_limit_with_its_whole_tree() {
    let r = Repo::new("tools", &json(&["sleep 30 & wait; touch never"]));
    let started = Instant::now();
    let (code, log) = r.run("tools", "checks", |a| a.max_secs = 1, &[]);
    assert_eq!(code, 124, "{log}");
    assert!(started.elapsed() < Duration::from_secs(20), "bounded");
    assert!(log.contains("timed out after 1 s"), "{log}");
    assert!(!r.root().join("never").try_exists().unwrap());
}

#[test]
fn an_unknown_phase_or_project_is_an_error_never_a_pass() {
    let r = Repo::new("tools", &json(&["true"]));
    let (code, log) = r.run("tools", "typo", |_| {}, &[]);
    assert_eq!(code, 1);
    assert!(log.contains("has no phase `typo` (phases: checks)"), "{log}");
    let (code, log) = r.run("nosuch", "checks", |_| {}, &[]);
    assert_eq!(code, 1);
    assert!(log.contains("apps/nosuch/paddock.ci.json cannot be read"), "{log}");
}

#[test]
fn an_unholdable_cd_is_refused_when_the_phase_is_read() {
    for bad in ["cd $X", "cd \"a b\"", "cd a && ls", "cd ..", "cd /tmp", "cd sub/../../x"] {
        let r = Repo::new("tools", &json(&[bad]));
        let (code, log) = r.run("tools", "checks", |_| {}, &[]);
        assert_eq!(code, 1, "{bad}: {log}");
        assert!(log.contains("::error::"), "{bad}: {log}");
    }
}

#[test]
fn list_prints_the_lines_with_their_folders_and_runs_nothing() {
    let r = Repo::new("tools", &json(&["touch a", "cd sub", "touch b", "cd ../sub", "touch c"]));
    let (code, log) = r.run("tools", "checks", |a| a.list = true, &[]);
    assert_eq!(code, 0);
    assert_eq!(log, "[.] touch a\ncd sub\n[sub] touch b\ncd sub\n[sub] touch c\n");
    assert!(!r.root().join("a").try_exists().unwrap());
}

/// The list is the answer: half of it must not look like all of it.
#[test]
fn a_list_that_cannot_be_written_whole_is_an_error() {
    /// Takes the first line and then nothing more, as a reader that has gone.
    struct Gone(Vec<u8>);
    impl Write for Gone {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.0.contains(&b'\n') {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            self.0.extend(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let lines = expand(&["echo a".into(), "echo b".into()]).unwrap();
    let mut out = Gone(Vec::new());
    let r = Repo::new("tools", &json(&["echo a", "echo b"]));
    let (mut err, args) = (Vec::new(), r.args("tools", "checks", |a| a.list = true));
    let stop = Arc::new(AtomicBool::new(false));
    let code = run_with(&args, &HashMap::new(), &stop, &|_, _| None, NOBODY_ASKS, &mut out, &mut err);
    assert_eq!((code, out.0.as_slice()), (1, &b"[.] echo a\n"[..]));
    let said = String::from_utf8(err).unwrap();
    assert!(said.contains("the list of its lines is cut off"), "{said}");
    let mut out = Gone(Vec::new());
    assert!(print_lines(&lines, &mut out).is_err());
    assert_eq!(out.0, b"[.] echo a\n");
    let mut whole = Vec::new();
    print_lines(&lines, &mut whole).unwrap();
    assert_eq!(whole, b"[.] echo a\n[.] echo b\n");
}

/// `--list` prints the contract's lines whatever the run's selection keeps: it answers what the phase declares (the ESLint wiring test
/// asks it from inside a CI job, which carries `PADDOCK_PLAN_SELECTION`; train run 9240 printed only the skip notice, so the test
/// found no `npm run lint:report` line). A run without `--list` still skips the phase the selection leaves out.
#[test]
fn list_prints_the_declared_lines_even_when_the_runs_selection_skips_the_phase() {
    let r = Repo::new("tools", &json(&["touch a", "cd sub", "touch b"]));
    let sel = [(select::ENV, r#"{"tools": {"phases": ["build"]}}"#)];
    let (code, log) = r.run("tools", "checks", |a| a.list = true, &sel);
    assert_eq!(code, 0);
    assert_eq!(log, "[.] touch a\ncd sub\n[sub] touch b\n");
    // The control: without --list the same selection skips the phase and runs nothing.
    let (code, log) = r.run("tools", "checks", |_| {}, &sel);
    assert_eq!(code, 0);
    assert!(log.contains("skipped, not run: this run's selection"), "{log}");
    assert!(!r.root().join("a").try_exists().unwrap());
}

#[test]
fn the_conformance_field_becomes_the_argument_variable_of_every_line() {
    let c = serde_json::json!({
        "conformance": {"app": "paddock", "root": ".", "only": ["C06", "C14", "C36"], "strict": ["C36"], "rust": ["C39"]},
        "paddock": ["echo \"$PADDOCK_CONFORMANCE_ARGS\" > args", "echo \"$PADDOCK_CONFORMANCE_RUST_ARGS\" > rust-args"]
    })
    .to_string();
    let r = Repo::new("conformance", &c);
    let (code, log) = r.run("conformance", "paddock", |_| {}, &[]);
    assert_eq!(code, 0, "{log}");
    assert_eq!(
        std::fs::read_to_string(r.root().join("args")).unwrap().trim(),
        "--app paddock --root . --only C06,C14,C36 --strict C36"
    );
    assert_eq!(
        std::fs::read_to_string(r.root().join("rust-args")).unwrap().trim(),
        "--app paddock --root . --only C39",
        "the Rust host's list is its own variable"
    );
}

#[test]
fn the_download_token_is_not_passed_on() {
    let r = Repo::new("tools", &json(&["echo \"[${PADDOCK_DEV_TOKEN-gone}]\" > i"]));
    let (code, log) = r.run("tools", "checks", |_| {}, &[("PADDOCK_DEV_TOKEN", "secret")]);
    assert_eq!(code, 0, "{log}");
    assert_eq!(std::fs::read_to_string(r.root().join("i")).unwrap().trim(), "[gone]");
}

#[test]
fn an_export_does_not_carry_to_the_next_line() {
    // Documented: every line is its own shell (as `run-commands.sh`'s `( set -e; eval line )` was).
    let r = Repo::new("tools", &json(&["export X_ONE=1", "echo \"[${X_ONE-unset}]\" > x"]));
    assert_eq!(r.run("tools", "checks", |_| {}, &[]).0, 0);
    assert_eq!(std::fs::read_to_string(r.root().join("x")).unwrap().trim(), "[unset]");
}

#[test]
fn the_job_environment_reaches_the_lines_and_nothing_is_cleared() {
    let r = Repo::new("tools", &json(&["echo \"$GITHUB_STEP_SUMMARY_FAKE-$PW_PORT\" > e"]));
    let (code, _) = r.run("tools", "checks", |_| {}, &[("GITHUB_STEP_SUMMARY_FAKE", "x"), ("PW_PORT", "4300")]);
    assert_eq!(code, 0);
    assert_eq!(std::fs::read_to_string(r.root().join("e")).unwrap().trim(), "x-4300");
}

#[test]
fn a_contract_line_sees_no_credential_of_the_job() {
    let r = Repo::new("tools", &json(&["env | grep -c 'secret-of-the-job' > seen || true"]));
    let given: Vec<(&str, &str)> = ["PADDOCK_DEV_TOKEN", "BUILD_INPUTS_TOKEN", "ACTIONS_RUNTIME_TOKEN"]
        .map(|k| (k, "secret-of-the-job"))
        .to_vec();
    let seen = |env: &[(&str, &str)]| {
        assert_eq!(r.run("tools", "checks", |_| {}, env).0, 0);
        std::fs::read_to_string(r.root().join("seen")).unwrap().trim().to_string()
    };
    assert_eq!(seen(&given), "0");
    assert_eq!(
        seen(&[("A_SETTING", "secret-of-the-job")]),
        "1",
        "control: the line sees what the job does give it"
    );
}

/// More than one phase: the next one starts when the one before it was green, and its failure is the answer.
#[test]
fn the_phases_after_the_first_run_in_order_and_a_red_one_ends_them() {
    let r = Repo::new(
        "tools",
        r#"{"good": ["echo one"], "bad": ["echo two", "exit 7"], "last": ["echo three"]}"#,
    );
    let then = |phases: &[&str]| {
        let phases: Vec<String> = phases.iter().map(|p| p.to_string()).collect();
        move |a: &mut RunArgs| a.then = phases
    };
    let (code, out) = r.run("tools", "good", then(&["last"]), &[]);
    let (one, three) = (out.find("echo one"), out.find("echo three"));
    assert!(code == 0 && one.is_some() && one < three, "{out}");
    let (code, out) = r.run("tools", "good", then(&["bad", "last"]), &[]);
    assert!(code == 7 && !out.contains("echo three"), "{code}: {out}");
    let (code, out) = r.run("tools", "good", then(&["nope"]), &[]);
    assert!(code == 1 && out.contains("has no phase `nope`"), "{code}: {out}");
}

#[test]
fn a_set_stop_flag_ends_the_phase_before_the_next_line() {
    let r = Repo::new("tools", &json(&["touch one", "touch two"]));
    let mut args = RunArgs {
        project: "tools".into(),
        phase: "checks".into(),
        then: Vec::new(),
        keep_going: false,
        kind: paddock_run::programs::Work::Other,
        obey_file_rights: false,
        list: false,
        max_secs: 60,
        windows: false,
        root: Some(r.root().to_path_buf()),
    };
    args.max_secs = 5;
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let stop = Arc::new(AtomicBool::new(true));
    let mut out = Vec::new();
    let code = run_with(&args, &env, &stop, &|_, _| None, NOBODY_ASKS, &mut out, &mut Vec::new());
    assert_eq!(code, 130);
    assert!(!r.root().join("one").try_exists().unwrap());
}

/// A stop while a line runs ends it, long before its limit.
#[test]
fn a_stop_ends_the_line_that_runs() {
    let r = Repo::new("tools", &json(&["touch one && exec sleep 100", "touch two"]));
    let args = RunArgs {
        project: "tools".into(),
        phase: "checks".into(),
        then: Vec::new(),
        keep_going: true,
        kind: paddock_run::programs::Work::Other,
        obey_file_rights: false,
        list: false,
        max_secs: 90,
        windows: false,
        root: Some(r.root().to_path_buf()),
    };
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let stop = Arc::new(AtomicBool::new(false));
    let (code, out) = std::thread::scope(|s| {
        let ran = s.spawn(|| {
            let mut out = Vec::new();
            let code = run_with(&args, &env, &stop, &|_, _| None, NOBODY_ASKS, &mut out, &mut Vec::new());
            (code, String::from_utf8(out).unwrap())
        });
        paddock_testkit::wait::wait_until("the line runs", || r.root().join("one").try_exists().unwrap());
        stop.store(true, Ordering::SeqCst);
        ran.join().unwrap()
    });
    assert_eq!(code, 130, "{out}");
    assert!(out.contains("(cancelled,") && !r.root().join("two").try_exists().unwrap(), "{out}");
}

// ---- parity with what CI ran before the executor (golden from the YAML and scripts at 11c365fc4) ----

/// The root jobs of ci.yml the golden covers.
const JOBS: [&str; 3] = ["conformance", "tools", "crates"];

/// The commands of the root jobs of ci.yml and of the app legs' contract lists, as the CI model reads them from the real tree.
fn modelled_commands() -> std::collections::BTreeSet<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    rows_of(&crate::gates::edge::load_sources(&root).unwrap())
}

/// The golden rows of a CI model's sources. Only the value of the conformance line's `--only` (every check Paddock runs, from
/// conformance/paddock.ci.json) is written as `$ONLY`: that list has its own generator (`conformance-check-lists`), so adding a
/// check changes no row here, while the rest of the line (`--app`, `--root`, `--strict`) stays literal and a change to it does.
/// The rows are ci.yml's only, so the model is built from it and what it calls (with every action and contract): walking the other workflows
/// was about 70% of each build and added no row (docs/benchmarks.md, 2026-11-24; `adding_a_check_...` keeps one full build as the
/// control).
fn rows_of(src: &crate::gates::ci::Sources) -> std::collections::BTreeSet<String> {
    rows_of_model(&crate::gates::ci::build(&ci_yml_only(src)), src)
}

/// The sources with ci.yml and the workflows that it calls: without them the model says that they are not in the checkout.
fn ci_yml_only(src: &crate::gates::ci::Sources) -> crate::gates::ci::Sources {
    let mut s = src.clone();
    let ci = src.workflows[CI_YML].to_string();
    s.workflows
        .retain(|path, _| path == CI_YML || ci.contains(&format!("    uses: ./{path}\n")));
    s
}

const CI_YML: &str = ".gitea/workflows/ci.yml";

/// [`rows_of`] for a model already built.
fn rows_of_model(model: &crate::gates::ci::CiModel, src: &crate::gates::ci::Sources) -> std::collections::BTreeSet<String> {
    assert!(model.problems.is_empty(), "{:?}", model.problems);
    let contract: serde_json::Value = serde_json::from_str(src.root_contracts.get("conformance").expect("a conformance contract")).unwrap();
    let args = contract::conformance_args(&contract).unwrap().unwrap_or_default();
    let only = args
        .iter()
        .position(|a| a == "--only")
        .and_then(|i| args.get(i + 1))
        .map_or("none", String::as_str);
    let only = format!("--only {only}");
    // The Rust host's list is hand-kept (conformance.rust; a test holds it to the registry): its value is `$RUST_ONLY` here too.
    let rust_args = contract::conformance_rust_args(&contract).unwrap();
    let rust_only = format!("--only {}", rust_args[rust_args.iter().position(|a| a == "--only").unwrap() + 1]);
    let jobs = ["conformance", "tools", "crates"];
    let mut out = std::collections::BTreeSet::new();
    for l in model.lines.iter().filter(|l| l.root == CI_YML) {
        let text = match l.text.find(&only) {
            Some(i) if l.text[i + only.len()..].is_empty() || l.text[i + only.len()..].starts_with(' ') => {
                format!("{}--only $ONLY{}", &l.text[..i], &l.text[i + only.len()..])
            }
            _ => l.text.clone(),
        };
        let text = match text.find(&rust_only) {
            Some(i) if text[i + rust_only.len()..].is_empty() || text[i + rust_only.len()..].starts_with(' ') => {
                format!("{}--only $RUST_ONLY{}", &text[..i], &text[i + rust_only.len()..])
            }
            _ => text,
        };
        let row = |kind: &str, who: &str| {
            format!(
                "{kind}\t{who}\t{}\t{}\t{text}",
                l.os.clone().unwrap_or_default(),
                l.cwd.clone().unwrap_or_default(),
            )
        };
        if jobs.contains(&l.job.as_str()) {
            out.insert(row("job", &l.job));
        } else if l.job == "app" && l.origin.is_some() {
            out.insert(row("app", &l.app.clone().unwrap_or_default()));
        }
    }
    out
}

/// Where the golden lives, under the package.
const GOLDEN: &str = "tests/golden/ci-run/commands.tsv";

/// The command that rewrites the golden from the model (paddock-testkit's golden mechanism), as the failure prints it
/// (`docs/generators.toml`, `ci-run-golden`). `--nocapture` shows the rows it adds and removes.
const REGENERATE_GOLDEN: &str = "PADDOCK_UPDATE_GOLDEN=1 cargo nextest run --lib --no-capture ci_run::tests::tree_the_contracts_run_exactly_the_commands_in_the_golden   # in tools/paddock-dev";

/// The golden's header: written by the regenerate, so the file holds no hand-written part.
const GOLDEN_HEADER: &str = "\
# Generated from the CI model by the regenerate command below; do not edit (ER-40). The commands CI runs: `job` rows are every command
# of a root job of ci.yml, `app` rows the commands an app contract adds to its legs, as the CI model reads them from the contracts
# (the paddock.ci.json files) and the workflows (src/ci_run/tests.rs, `tree_the_contracts_run_exactly_the_commands_in_the_golden`). The
# conformance line's `--only` value is `$ONLY` (that list is generated from the check modules; the rest of the line is literal). It began as the commands
# CI ran before the gate executor (11c365fc4, CI-in-Rust WP-3); it is now a reviewed snapshot: a change to a contract or a job shows
# here as added and removed rows in the same commit. Regenerate:
#   PADDOCK_UPDATE_GOLDEN=1 cargo nextest run --lib --no-capture ci_run::tests::tree_the_contracts_run_exactly_the_commands_in_the_golden   # in tools/paddock-dev
# kind<TAB>job or app<TAB>os<TAB>folder<TAB>command
";

/// The golden's text for these rows.
fn golden_text(rows: &std::collections::BTreeSet<String>) -> String {
    let mut out = GOLDEN_HEADER.to_string();
    for r in rows {
        out.push_str(r);
        out.push('\n');
    }
    out
}

/// The first four fields of a row (kind, job or app, os, folder): two rows with one key are the same command changed.
fn row_key(row: &str) -> &str {
    row.match_indices('\t').nth(3).map_or(row, |(i, _)| &row[..i])
}

/// The first word that differs between two commands, as `word <n>: "<old>" -> "<new>"` (a long row is unreadable whole).
fn first_token_difference(old: &str, new: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.split_whitespace().collect(), new.split_whitespace().collect());
    let i = (0..a.len().max(b.len())).find(|&i| a.get(i) != b.get(i)).unwrap_or(a.len());
    let word = |w: Option<&&str>| w.map_or("(end)".to_string(), |w| format!("{w:?}"));
    format!("word {}: {} -> {}", i + 1, word(a.get(i)), word(b.get(i)))
}

/// What the golden misses (`+`, to add) and holds that the model does not (`-`, to remove), one row a line; then, for each row
/// that changed (a removed and an added row with one key), its first differing word.
fn golden_drift(want: &std::collections::BTreeSet<String>, got: &std::collections::BTreeSet<String>) -> Vec<String> {
    let added: Vec<&String> = got.difference(want).collect();
    let removed: Vec<&String> = want.difference(got).collect();
    let mut out: Vec<String> = added.iter().map(|r| format!("+ {r}")).collect();
    out.extend(removed.iter().map(|r| format!("- {r}")));
    for new in &added {
        if let Some(old) = removed.iter().find(|o| row_key(o) == row_key(new)) {
            let cmd = |r: &str| r[row_key(r).len()..].trim_start_matches('\t').to_string();
            out.push(format!(
                "~ {}: {}",
                row_key(new).replace('\t', " | "),
                first_token_difference(&cmd(old), &cmd(new))
            ));
        }
    }
    out
}

/// Whether the golden is checked or rewritten: paddock-testkit's mode from `PADDOCK_UPDATE_GOLDEN`, refused under `CI=true` (CI
/// checks the golden, it never rewrites it).
fn golden_mode(ci: Option<&str>, update: Option<&str>) -> Result<paddock_testkit::golden::GoldenMode, String> {
    let mode = paddock_testkit::golden::GoldenMode::from_var(update);
    if mode == paddock_testkit::golden::GoldenMode::Update && ci == Some("true") {
        return Err(format!(
            "{GOLDEN}: {} is set under CI=true; CI checks the golden and never rewrites it: run `{REGENERATE_GOLDEN}` on your machine",
            paddock_testkit::golden::UPDATE_VAR
        ));
    }
    Ok(mode)
}

#[test]
fn tree_the_contracts_run_exactly_the_commands_in_the_golden() {
    use paddock_testkit::golden::{GoldenMode, UPDATE_VAR, check_golden};
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(GOLDEN);
    let got = modelled_commands();
    for job in JOBS {
        let rows = got.iter().filter(|r| r.starts_with(&format!("job\t{job}\t"))).count();
        assert!(rows > 0, "job {job} has no row in the model: the comparison would prove nothing");
    }
    let mode =
        golden_mode(std::env::var("CI").ok().as_deref(), std::env::var(UPDATE_VAR).ok().as_deref()).unwrap_or_else(|e| panic!("{e}"));
    // The Windows runner checks out with core.autocrlf true.
    let golden = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
    let want: std::collections::BTreeSet<String> = golden.lines().filter(|l| !l.starts_with('#')).map(str::to_string).collect();
    let drift = golden_drift(&want, &got);
    if mode == GoldenMode::Update {
        eprintln!("{GOLDEN}: rewritten ({} lines below)\n{}", drift.len(), drift.join("\n"));
    } else {
        assert!(
            drift.is_empty(),
            "{GOLDEN} is stale ({} lines below): if the change to CI is meant, run `{REGENERATE_GOLDEN}` and commit the file\n{}",
            drift.len(),
            drift.join("\n")
        );
    }
    if let Err(e) = check_golden(&path, &golden_text(&got), mode) {
        panic!("{e}\n(same rows, other text: the header or the order) run `{REGENERATE_GOLDEN}`");
    }
}

#[test]
fn the_golden_drift_names_each_row_to_add_and_to_remove_and_the_first_word_a_changed_row_differs_in() {
    let set = |rows: &[&str]| rows.iter().map(|r| r.to_string()).collect::<std::collections::BTreeSet<String>>();
    let want = set(&[
        "job\tui\t\t\tnpm ci",
        "job\tui\t\t\tnpm test",
        "job\te2e\tlinux\tui\tnpx playwright test --shard=1/2 --x",
    ]);
    let got = set(&[
        "job\tui\t\t\tnpm ci",
        "job\tui\t\t\tnpm run lint",
        "job\te2e\tlinux\tui\tnpx playwright test --shard=1/3 --x",
    ]);
    assert_eq!(
        golden_drift(&want, &got),
        [
            "+ job\te2e\tlinux\tui\tnpx playwright test --shard=1/3 --x",
            "+ job\tui\t\t\tnpm run lint",
            "- job\te2e\tlinux\tui\tnpx playwright test --shard=1/2 --x",
            "- job\tui\t\t\tnpm test",
            "~ job | e2e | linux | ui: word 4: \"--shard=1/2\" -> \"--shard=1/3\"",
            "~ job | ui |  | : word 2: \"test\" -> \"run\"",
        ]
    );
    assert!(golden_drift(&want, &want).is_empty());
    assert_eq!(first_token_difference("a b", "a b c"), "word 3: (end) -> \"c\"");
    assert!(golden_text(&got).starts_with("# Generated from the CI model"));
    assert!(golden_text(&got).ends_with("job\tui\t\t\tnpm run lint\n"));
}

#[test]
fn the_golden_is_rewritten_only_on_request_and_never_under_ci() {
    use paddock_testkit::golden::GoldenMode;
    assert_eq!(golden_mode(None, None).unwrap(), GoldenMode::Check);
    assert_eq!(golden_mode(Some("true"), None).unwrap(), GoldenMode::Check);
    assert_eq!(golden_mode(None, Some("1")).unwrap(), GoldenMode::Update);
    assert_eq!(golden_mode(Some("false"), Some("1")).unwrap(), GoldenMode::Update);
    assert!(golden_mode(Some("true"), Some("1")).unwrap_err().contains("never rewrites it"));
}

#[test]
fn tree_adding_a_check_changes_no_golden_row_but_the_rest_of_the_conformance_line_does() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let src = crate::gates::edge::load_sources(&root).unwrap();
    let rows = rows_of(&src);
    // Control for the narrowing in rows_of: the full model (every workflow) gives the same ci.yml rows.
    assert_eq!(
        rows_of_model(&crate::gates::ci::build(&src), &src),
        rows,
        "ci.yml alone gives every ci.yml row"
    );
    let line = |rows: &std::collections::BTreeSet<String>| {
        rows.iter()
            .find(|r| r.starts_with("job\tconformance\t") && r.contains("node conformance/bin/paddock-conformance.mjs --app "))
            .cloned()
            .expect("the conformance line is a row")
    };
    let conf = line(&rows);
    assert!(conf.contains("--root . --only $ONLY --strict C36"), "{conf}");
    let changed = |edit: &dyn Fn(&mut serde_json::Value)| {
        let mut s = src.clone();
        let c = s.root_contracts.get_mut("conformance").unwrap();
        let mut v: serde_json::Value = serde_json::from_str(c).unwrap();
        edit(&mut v);
        *c = v.to_string();
        line(&rows_of(&s))
    };
    // A new check (one more id in `only`) changes no row.
    assert_eq!(
        changed(&|v| v["conformance"]["only"].as_array_mut().unwrap().push("C99999".into())),
        conf
    );
    // Dropping `strict` (the review's probe) or changing the app does.
    assert_ne!(changed(&|v| v["conformance"]["strict"] = serde_json::json!([])), conf);
    assert_ne!(changed(&|v| v["conformance"]["app"] = "other".into()), conf);
}

/// The probe can see a difference (ER-33): a contract line that was changed shows up as a missing and an extra command.
#[test]
fn tree_the_parity_probe_sees_a_changed_contract_line() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut src = crate::gates::edge::load_sources(&root).unwrap();
    let line = "bash .claude/hooks/run-tests.sh";
    let tools = src.root_contracts.get_mut("tools").unwrap();
    *tools = tools.replace(line, &format!("{line} --changed"));
    let model = crate::gates::ci::build(&src);
    assert!(model.lines.iter().any(|l| l.text == format!("{line} --changed")));
    assert!(!model.lines.iter().any(|l| l.job == "tools" && l.text == line));
}

#[test]
fn tree_every_phase_the_workflows_call_exists_in_its_contract() {
    // The model turns an unknown phase into a problem; the real tree has none.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let src = crate::gates::edge::load_sources(&root).unwrap();
    assert!(crate::gates::ci::build(&src).problems.is_empty());
}

#[test]
fn the_conformance_list_has_one_copy_the_contract() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let args = contract::conformance_rust_args_at(&root).unwrap();
    assert!(args.iter().any(|a| a.starts_with("C06,")), "{args:?}");
    let ci = std::fs::read_to_string(root.join(".gitea/workflows/ci.yml")).unwrap();
    assert!(!ci.contains("--only C06"), "ci.yml holds no copy of the list");
    assert!(!ci.contains("PADDOCK_CONFORMANCE_ARGS:"), "ci.yml sets no copy of the list");
}

#[test]
fn a_cargo_nextest_line_gets_the_gates_build_folder_as_configuration_and_other_lines_do_not() {
    let got = with_build_folder("cargo nextest run --profile ci -E 'test(/^a::/)'", "/t/pd");
    assert_eq!(
        got,
        r#"cargo nextest run --config 'build.target-dir='\''/t/pd'\''' --profile ci -E 'test(/^a::/)'"#
    );
    // never as a variable (sccache hashes CARGO_*), and not twice
    assert_eq!(with_build_folder(&got, "/t/other"), got, "a line that names a folder keeps it");
    assert_eq!(with_build_folder("npm test", "/t/pd"), "npm test");
    assert_eq!(
        with_build_folder("cargo clippy --all-targets", "/t/pd"),
        "cargo clippy --all-targets"
    );
}

/// Rule 89 (amended 2026-11-24): every test step CI runs goes through nextest (its per-test bound, one process per test). Read through
/// the CI model, so a workflow line, an action's line and an app contract's command are all seen, with their variables expanded; the
/// reading is the guard hook's own (`paddock_run::rules::no_plain_cargo_test`). Doctests (`cargo test --doc`) and builds (`--no-run`) pass.
#[test]
fn no_ci_line_runs_a_plain_cargo_test() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let src = crate::gates::edge::load_sources(&root).unwrap();
    let plain = |src: &crate::gates::ci::Sources| -> Vec<String> {
        crate::gates::ci::build(src)
            .lines
            .iter()
            // The model gives single lines: one out of the middle of a command cannot be read on its own, and its words decide.
            .filter(|l| {
                paddock_run::rules::no_plain_cargo_test::runs_plain_cargo_test(&l.text).unwrap_or_else(|_| l.text.contains("cargo test"))
            })
            .map(|l| format!("{}:{} ({}): {}", l.origin.as_deref().unwrap_or(&l.file), l.line, l.job, l.text))
            .collect()
    };
    let found = plain(&src);
    assert!(
        found.is_empty(),
        "plain `cargo test` in CI (use `cargo nextest run` with the workspace's profile, rule 89):\n{}",
        found.join("\n")
    );
    // The control (ER-33): a plain `cargo test` planted in an app contract's command list is found, and a doctest beside it is not.
    let mut planted = src.clone();
    let dyno = planted.contracts.get_mut("dyno").expect("the Dyno contract");
    let mut v: serde_json::Value = serde_json::from_str(dyno).unwrap();
    let list = v
        .as_object_mut()
        .unwrap()
        .values_mut()
        .find_map(|x| x.as_array_mut().filter(|a| a.iter().any(|c| c == "node scripts/check-wording.mjs")))
        .expect("the contract's command list");
    list.push("cargo test --locked -p dyno-agent --test planted".into());
    list.push("cargo test --locked -p dyno-agent --doc".into());
    *dyno = v.to_string();
    let found = plain(&planted);
    assert!(found.iter().any(|f| f.contains("--test planted")), "{found:?}");
    assert!(!found.iter().any(|f| f.contains("--doc")), "{found:?}");
}

/// ER-51: the nightly sweeps the host's user temp folder with `disk temp --apply` (its other call site, `disk clean`, is pinned by
/// `disk::clean::tests::clean_sweeps_the_named_temp_folder_and_none_without_one`). Read through the CI model; the control removes the step.
#[test]
fn the_nightly_sweeps_the_hosts_temp_folder() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let src = crate::gates::edge::load_sources(&root).unwrap();
    let sweeps = |src: &crate::gates::ci::Sources| {
        crate::gates::ci::build(src)
            .lines
            .iter()
            .filter(|l| l.root == ".gitea/workflows/nightly.yml" && l.text.starts_with("./dev disk temp --apply --root "))
            .map(|l| l.job.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(sweeps(&src), ["temp-sweep"]);
    let mut without = src.clone();
    let nightly = without.workflows.get_mut(".gitea/workflows/nightly.yml").unwrap();
    *nightly = nightly.replace("./dev disk temp --apply", "echo no sweep");
    assert!(sweeps(&without).is_empty(), "the probe sees the step go");
}

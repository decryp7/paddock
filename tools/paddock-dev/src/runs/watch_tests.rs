// ci-runs-reader: the tests serve invented runs through the one Gitea reader; no pass/fail verdict on a commit
//! `runs watch`: a command that really runs under a log, and an invented CI.

use super::watch::{CiRun, Here, Landing, Local, View, Watcher, ci, landing, stamp};
use crate::ci_runs::client::Client;
use crate::ci_runs::testutil::Fake;
use paddock_run::capture::{Keep, RunEnd, RunLog, Stream, record_of};
use paddock_run::front::coverage::{Coverage, Gaps};
use paddock_run::launch::{self, By, LocalFacts, Record, Step};
use paddock_run::mask::Secrets;
use paddock_run::programs::About;
use paddock_run::programs::{Id, Title, Work};
use paddock_run::safe::Repeat;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

/// 2026-12-23T10:00:00Z.
const START: i64 = 1_798_020_000_000_000;

/// Whether the first of `all` has all that a command shows. Its processes, its command line and what it says stand in three files that three
/// writers fill, in any order.
fn is_whole(all: &[Local]) -> bool {
    all.first()
        .is_some_and(|l| l.cores.is_some() && l.said.is_some() && l.facts.command.is_some())
}

/// The commands, once the first one is whole.
fn shown(watcher: &mut Watcher, runs: &std::path::Path) -> Vec<Local> {
    paddock_testkit::wait::wait_for("the command with its line and its record", || {
        let all = watcher.look(runs).unwrap().commands;
        is_whole(&all).then_some(all)
    })
}

#[test]
fn a_command_is_shown_while_it_runs_and_not_after() {
    let dir = tempfile::tempdir().unwrap();
    let runs = dir.path();
    let make = |runs: &std::path::Path, agent: &'static str| {
        RunLog::create(
            "land-1",
            runs,
            &agent.into(),
            "20261223T100000.000Z",
            &"x".into(),
            Keep::Masked(Secrets::default()),
        )
        .unwrap()
    };
    let end = RunEnd {
        exit: 0,
        seconds: 1.0,
        hung: false,
        class: None,
        quiet_max_secs: None,
        held_secs: None,
    };
    make(runs, "over").finish(&Default::default(), &end);
    let log = make(runs, "pre-push-5");
    let record = Record {
        folder: record_of(log.path()),
        trace: Id::new("land-1").unwrap(),
        parent: None,
        job: None,
        sample: Duration::from_secs(5),
        judge: None,
        listed: Arc::new(|_| true),
        key: None,
        about: About::default(),
        made: None,
        local: Some(launch::LocalCommand {
            shown: "cargo test --token ***".into(),
            repeat: Repeat::Masked,
        }),
    };
    // It reads until the other end of its input is closed.
    let (input, open) = std::io::pipe().unwrap();
    let mut waits = crate::git_env::git();
    waits.args(["hash-object", "--stdin"]).stdin(input);
    let step = Step::new(waits, "cargo", Title::given(Some("pre-push-5")), Work::Test);
    let step = std::thread::spawn(move || {
        #[expect(clippy::disallowed_methods, reason = "the record of a run is made here without the run")]
        launch::run(step, Some(record), &mut || None).map_err(|_| "it did not run")
    });
    log.write(Stream::Out, b"building\nhalf a li");
    let mut watcher = Watcher::default();
    let found = shown(&mut watcher, runs);
    // The same record while the file of the command line is still to come: a look then is no whole one.
    let other = tempfile::tempdir().unwrap();
    let late = make(other.path(), "pre-push-5");
    late.write(Stream::Out, b"building\n");
    let (from, to) = (record_of(log.path()).join("land-1"), record_of(late.path()).join("land-1"));
    std::fs::create_dir_all(&to).unwrap();
    for file in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
        if file.file_name().to_string_lossy().starts_with("programs-") {
            std::fs::copy(file.path(), to.join(file.file_name())).unwrap();
        }
    }
    let mut early = Watcher::default();
    let early = paddock_testkit::wait::wait_for("the command without its line", || {
        let all = early.look(other.path()).unwrap().commands;
        all.first().is_some_and(|l| l.cores.is_some() && l.said.is_some()).then_some(all)
    });
    assert!(!is_whole(&early), "{early:?}");
    assert_eq!(found.len(), 1, "one is over: {found:?}");
    let l = &found[0];
    assert_eq!((l.agent.as_str(), l.run.as_str(), l.start), ("pre-push-5", "land-1", START));
    assert_eq!(l.facts.command.as_deref(), Some("cargo test --token ***"));
    // With a value hidden there is nothing to type again, and it is said so.
    assert_eq!(
        super::watch::again(log.path()).as_deref(),
        Some("no line to repeat it: a value of the command is hidden")
    );
    assert_eq!(
        l.said.as_ref().map(|s| s.1.as_str()),
        Some("building"),
        "a line is shown when it is whole"
    );
    drop(open);
    assert_eq!(step.join().unwrap().unwrap().by, By::Itself);
    log.finish(&Default::default(), &end);
    drop(log);
    assert_eq!(watcher.look(runs).unwrap(), Here::default());
    assert!(watcher.look(&runs.join("none")).unwrap_err().contains("cannot be read"));
}

/// What a command has no record of is shown where the running commands are (ER-33).
#[test]
fn a_local_step_that_is_not_recorded_is_said_to_be_not_measured() {
    let dir = tempfile::tempdir().unwrap();
    let log = RunLog::create(
        "land-1",
        dir.path(),
        &"pre-push-5".into(),
        "20261223T100000.000Z",
        &"x".into(),
        Keep::Off,
    )
    .unwrap();
    launch::not_recorded(
        &record_of(log.path()),
        &Id::new("land-1").unwrap(),
        "cargo",
        "no thread",
        &Default::default(),
    )
    .unwrap();
    let view = View {
        local: Watcher::default().look(dir.path()),
        ..View::default()
    };
    let lines = view.text(START).join("\n");
    assert!(lines.contains("not measured: a step is not recorded: cargo: no thread"), "{lines}");
    let again = super::watch::again(log.path()).unwrap_or_default();
    assert!(again.contains("a step is not recorded: cargo: no thread"), "{again}");
}

/// A folder of a record that cannot be read, a line of it that is damaged and a log that cannot be read were each left out, and the command
/// stood there as if it had no programs and had said nothing.
#[test]
fn what_cannot_be_read_of_a_running_command_is_said_beside_it() {
    let dir = tempfile::tempdir().unwrap();
    let log = |agent: &'static str| {
        let stamp = "20261223T100000.000Z";
        RunLog::create("land-1", dir.path(), &agent.into(), stamp, &"x".into(), Keep::Off).unwrap()
    };
    let (folder, line) = (log("folder"), log("line"));
    // A file stands where the folder of the record should be.
    std::fs::write(record_of(folder.path()), "").unwrap();
    let record = record_of(line.path()).join("land-1");
    std::fs::create_dir_all(&record).unwrap();
    std::fs::write(record.join("programs-1.clef"), "{\"damaged\n{\"half a li").unwrap();
    let here = Watcher::default().look(dir.path()).unwrap();
    let missing: Vec<&str> = here.commands.iter().flat_map(|l| &l.missing).map(String::as_str).collect();
    assert_eq!(missing.len(), 2, "{missing:?}");
    let of = |agent: &str| here.commands.iter().find(|l| l.agent == agent).unwrap().missing[0].clone();
    assert!(of("folder").starts_with("the folder 20261223T100000.000Z-x.record of its record cannot be read: "));
    assert_eq!(
        of("line"),
        "1 lines of programs-1.clef cannot be read: the programs below it may be others"
    );
    assert!(super::watch::again(folder.path()).unwrap().contains("not measured, the folder"));
    // A line of a newer tool is not damaged.
    let newer = "{\"@t\":\"2026-12-28T00:00:00.000000Z\",\"V\":99}\n";
    std::fs::write(record.join("programs-1.clef"), newer).unwrap();
    let again = Watcher::default().look(dir.path()).unwrap();
    let said = &again.commands.iter().find(|l| l.agent == "line").unwrap().missing[0];
    assert!(
        said.starts_with("1 lines of programs-1.clef cannot be read (the line has format version 99, this reader knows "),
        "{said}"
    );
    std::fs::write(record.join("programs-1.clef"), format!("{newer}{{\"damaged\n")).unwrap();
    let again = Watcher::default().look(dir.path()).unwrap();
    let said = &again.commands.iter().find(|l| l.agent == "line").unwrap().missing[0];
    assert!(
        said.starts_with("2 lines of programs-1.clef cannot be read (1 of them: the line has"),
        "{said}"
    );
    // A command whose own log cannot be read has not "said nothing yet", and with a folder unread there may be one more.
    let mut here = here;
    here.commands[0].log_unread = Some("permission denied".into());
    for l in &mut here.commands {
        l.said = None;
    }
    here.unread = (0..7).map(|n| format!("/runs/{n} cannot be read: permission denied")).collect();
    let text = |here: Here| {
        let view = View {
            local: Ok(here),
            ..View::default()
        };
        view.text(START).join("\n")
    };
    let some = text(here.clone());
    assert!(
        some.contains("    said: not measured: ") && some.matches("said nothing yet").count() == 1,
        "{some}"
    );
    // Another user's folders are many, and the running commands stay on the screen.
    let unread = "  whether more run is not measured; not read: 7 (/runs/0 cannot be read: permission denied; ";
    assert!(some.contains(unread) && some.contains("; and 2 more)"), "{some}");
    assert_eq!(some.matches("/runs/").count(), 5, "{some}");
    here.commands.clear();
    let none = text(here);
    assert!(
        none.contains("; not read: 7 (/runs/0 cannot be read: permission denied; "),
        "{none}"
    );
}

#[test]
fn a_landing_is_shown_only_while_its_own_process_lives() {
    let dir = tempfile::tempdir().unwrap();
    let put = |id: &str, at: &str| {
        let folder = dir.path().join(id);
        std::fs::create_dir_all(&folder).unwrap();
        let line = json!({"@t": at, "SessionId": id, "Event": "start", "SpanId": "a", "Step": "wait", "Branch": "x"});
        std::fs::write(folder.join("events.clef"), line.to_string()).unwrap();
    };
    assert_eq!(landing(dir.path()), Ok(None));
    assert_eq!(landing(&dir.path().join("never")), Ok(None));
    let me = std::process::id();
    let id = format!("land-20990101000000-{me}");
    put(&id, "2099-01-01T00:00:00Z");
    // A newer one that is over hides it not.
    put("land-20990101000001-999999999", "2099-01-01T00:00:01Z");
    let found = landing(dir.path()).unwrap().unwrap();
    assert_eq!((&found.id, found.steps[0].0.as_str()), (&id, "wait"));
    // A line that cannot be read may be a step's.
    let file = dir.path().join(&id).join("events.clef");
    let whole = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{whole}\n{{\"@t\"")).unwrap();
    let why = landing(dir.path()).unwrap_err();
    assert!(why.contains(&id) && why.contains("1 lines of"), "{why}");
    // The same number, but this process began after that landing did.
    put(&id, "2001-01-01T00:00:00Z");
    assert_eq!(landing(dir.path()), Ok(None));
    std::fs::create_dir(dir.path().join(format!("land-20990101000002-{me}"))).unwrap();
    let why = landing(dir.path()).unwrap_err();
    assert!(why.contains("land-20990101000002") && why.contains("cannot be read"), "{why}");
}

const API: &str = "https://gitea.invalid/api/v1/repos/example/paddock/actions";

fn runs() -> Vec<CiRun> {
    let mut f = Fake::default();
    let run = |id: u64| json!({"id": id, "path": "ci.yml@refs/heads/x", "head_branch": "x", "status": "in_progress"});
    f.json(
        &format!("{API}/runs?status=in_progress&limit=50&page=1"),
        json!({"total_count": 1, "workflow_runs": [run(8)]}),
    );
    f.json(
        &format!("{API}/runs?status=queued&limit=50&page=1"),
        json!({"total_count": 1, "workflow_runs": [run(7)]}),
    );
    let job = |id: u64, name: &str, conclusion: &str, started: Value, steps: Value| json!({"id": id, "name": name, "conclusion": conclusion, "status": "x", "started_at": started, "steps": steps});
    let step = |name: &str, from: &str, to: Value| json!({"name": name, "started_at": from, "completed_at": to});
    let at = |t: &str| format!("2026-12-23T{t}Z");
    let jobs = [
        job(1, "docs", "success", json!(at("10:00:00")), json!([])),
        job(2, "lint", "failure", json!(at("10:00:00")), json!([])),
        job(
            3,
            "crate (windows)",
            "",
            json!(at("10:01:00")),
            json!([
                step("Setup", &at("10:01:00"), json!(at("10:02:00"))),
                step("Tests", &at("10:02:00"), Value::Null)
            ]),
        ),
        job(4, "bundle", "", Value::Null, json!([])),
    ];
    f.json(
        &format!("{API}/runs/8/jobs?limit=50&page=1"),
        json!({"total_count": 4, "jobs": jobs}),
    );
    ci(&mut Client::new(&mut f, "https://gitea.invalid", "example/paddock", "x")).unwrap()
}

#[test]
fn a_run_that_waits_for_its_group_is_shown_and_a_server_that_shows_no_list_is_no_quiet_one() {
    let mut f = Fake::default();
    let held = json!({"id": 9, "path": "ci.yml@refs/heads/x", "head_branch": "x", "status": "waiting"});
    f.json(
        &format!("{API}/runs?status=waiting&limit=50&page=1"),
        json!({"total_count": 1, "workflow_runs": [held]}),
    );
    fn client(f: &mut Fake) -> Client<'_> {
        Client::new(f, "https://gitea.invalid", "example/paddock", "x")
    }
    let ids: Vec<u64> = ci(&mut client(&mut f)).unwrap().iter().map(|r| r.0.id).collect();
    assert_eq!(ids, [9]);
    f.error(
        &format!("{API}/runs?status=queued&limit=50&page=1"),
        "curl exited with 22: The requested URL returned error: 404",
    );
    let why = ci(&mut client(&mut f)).unwrap_err();
    assert!(why.contains("a wrong repository name, or a token without access"), "{why}");
}

#[test]
fn the_view_says_what_runs_since_when_and_what_it_said_last() {
    let local = Local {
        agent: "pre-push-5".into(),
        start: START,
        facts: LocalFacts {
            again: None,
            command: Some("cargo nextest run".into()),
            folder: Some("/w".into()),
            cores: vec![("browser".into(), 1.3)],
            bytes: vec![("browser".into(), 3 << 30)],
        },
        programs: [("rustc".to_string(), 8), ("cargo".to_string(), 1)].into(),
        cores: Some(3.44),
        said: Some((START + 176_000_000, "Compiling x".into())),
        ..Local::default()
    };
    let view = View {
        local: Ok(Here {
            commands: vec![local],
            unread: Vec::new(),
        }),
        typed: Some(Coverage {
            off: None,
            fronted: vec!["cargo".into()],
            bare: vec!["git".into()],
            unknown: Vec::new(),
            gaps: Ok(Gaps {
                missing: 1,
                last: Some("the disk is full".into()),
                no_code: 0,
                damaged: 0,
            }),
            blind: Some("not known here"),
        }),
        landing: Ok(Some(Landing {
            id: "land-1".into(),
            steps: vec![("wait".into(), "x".into(), START)],
        })),
        ci: Some((START + 170_000_000, Ok(runs()))),
    };
    let want = [
        "this machine, running: 1",
        "  pre-push-5  3m00s  3.4 cores  cargo nextest run",
        "    runs: cargo, rustc x8",
        "    said 4.0s ago: Compiling x",
        "  other programs, cores: browser 1.3",
        "  other programs, memory: browser 3.0 GiB",
        "typed commands on record, unless they are called by a path: cargo",
        "  not on record, also when a script starts them: git",
        "  not on record, because they only ask: cargo metadata with --locked or --frozen or --no-deps, cargo tree with --locked or --frozen, cargo hakari verify, \
         cargo hakari generate with --diff, cargo --version, cargo -V, cargo nextest --version, cargo xwin --version",
        "  missing since yesterday: 1 that should be on record; the last: the disk is full",
        "  not known here",
        "landing land-1",
        "  wait (x) for 3m00s",
        "CI, asked 10.0s ago, running: 2",
        "  run 7  ci.yml on x: not measured: the server has no jobs of it",
        "  run 8  ci.yml on x: 2 of 4 jobs over, 1 run, 1 wait",
        "    not green: lint (./dev runs log 8 --errors)",
        "    crate (windows)  2m00s  Tests for 1m00s",
    ];
    assert_eq!(view.text(START + 180_000_000), want);
    let none = View {
        local: Err("x cannot be read".into()),
        typed: None,
        landing: Err("land-1 may run".into()),
        ci: Some((START, Err("away".into()))),
    };
    assert_eq!(
        none.text(START),
        [
            "this machine: not measured: x cannot be read",
            "landing: not measured: land-1 may run",
            "CI: not measured: away"
        ]
    );
    assert_eq!(view.json()["typed"]["notRecorded"][0], "git");
    assert_eq!(view.json()["ci"]["runs"][1]["jobs"][2]["step"], "Tests");
    assert_eq!(stamp("20261223T100000.000Z"), Some(START));
}

/// A record that is there and cannot be read says so, running or not (ER-33).
#[test]
fn a_local_record_that_cannot_be_read_is_said_to_be_not_measured() {
    let dir = tempfile::tempdir().unwrap();
    let log = RunLog::create(
        "land-1",
        dir.path(),
        &"pre-push-5".into(),
        "20261223T100000.000Z",
        &"x".into(),
        Keep::Off,
    )
    .unwrap();
    // A folder where a file of the record belongs cannot be read as one.
    let run = record_of(log.path()).join("land-1");
    std::fs::create_dir_all(run.join("local-1-1-1.clef")).unwrap();
    std::fs::create_dir_all(run.join("programs-1-1-1.clef")).unwrap();
    let again = super::watch::again(log.path()).unwrap_or_default();
    assert!(again.contains("not measured"), "{again}");
    let view = View {
        local: Watcher::default().look(dir.path()),
        ..View::default()
    };
    let lines = view.text(START).join("\n");
    assert!(lines.contains("not measured: programs-1-1-1.clef cannot be read"), "{lines}");
    assert!(lines.contains("not measured: local-1-1-1.clef cannot be read"), "{lines}");
}

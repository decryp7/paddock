// ci-runs-reader: the tests serve invented runs through the one Gitea reader; no pass/fail verdict on a commit
//! The reader on an invented server, a small repository with a roadmap, and invented logs and landings.

use super::*;
use crate::ci_runs::testutil::Fake;
use paddock_run::capture::{Keep, RunEnd, RunLog};
use paddock_testkit::git_fixture::{REPO_CONFIG, copy_tree, template_with};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;

const SERVER: &str = "https://gitea.invalid";
const API: &str = "https://gitea.invalid/api/v1/repos/o/r/actions";
const RUNNERS: &str = "https://gitea.invalid/api/v1/admin/actions/runners?limit=50&page=1";
const TOKEN: &str = "0123456789abcdef0123456789abcdef01234567";
const HOUR: Micros = 3_600_000_000;

/// 2026-12-25T12:00:00Z; the local time is 8 hours ahead, so the day began at 2026-12-24T16:00:00Z.
fn noon() -> Micros {
    (crate::rfc3339::parse_ms("2026-12-25T12:00:00Z").unwrap() * 1000.0) as Micros
}

fn at(micros: Micros) -> String {
    paddock_run::timefmt::rfc3339_micros(u64::try_from(micros).unwrap())
}

fn git(dir: &Path, args: &[&str], input: &str) -> String {
    use std::io::Write;
    let mut child = crate::git_env::git()
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8(out.stdout).unwrap()
}

const ENTRIES: &str = r#"format = 1

[[entry]]
id = 1
title = "Answer the letter"
state = "next"
owner = "Ann Tide"
added = 2026-12-01

[[entry]]
id = 2
title = "Tables with leap seconds"
state = "building"
branch = ["feat/leap", "feat/new", "other:feat/x"]
hours = 3.0
note = "Run 9007 is red, 19007 is another."
added = 2026-12-01
started = 2026-12-24T10:00:00Z
moved = 2026-12-24T10:00:00Z
"#;

/// A workflow that a person can start with these inputs.
fn by_hand(inputs: &str) -> String {
    let inputs: String = inputs.split_whitespace().map(|i| format!("      {i}: {{}}\n")).collect();
    let inputs = if inputs.is_empty() {
        inputs
    } else {
        format!("    inputs:\n{inputs}")
    };
    format!("on:\n  workflow_dispatch:\n{inputs}jobs: {{}}\n")
}

/// The main branch with a roadmap and some workflows, and a branch with a commit of its own that names a run.
fn repository(dir: &Path, _: &Path, inputs: &[&str]) {
    git(dir, &["init", "-q", "-b", "main"], "");
    let mut config = std::fs::read_to_string(dir.join(".git/config")).unwrap();
    config.push_str(REPO_CONFIG);
    config.push_str("[user]\n\tname = Ann Tide\n\temail = ann@example.invalid\n");
    std::fs::write(dir.join(".git/config"), config).unwrap();
    let secs: i64 = inputs[0].parse().unwrap();
    let one = |mark: u32, on: &str, from: &str, time: i64, said: &str, files: &[(&str, &str)]| {
        let mut s = format!("commit {on}\nmark :{mark}\ncommitter Ann Tide <ann@example.invalid> {time} +0000\n");
        s.push_str(&format!("data {}\n{said}\n{from}", said.len()));
        for (path, text) in files {
            s.push_str(&format!("M 100644 inline {path}\ndata {}\n{text}\n", text.len()));
        }
        s
    };
    let files = [
        ("roadmap/roadmap.toml", ENTRIES),
        ("roadmap/roadmap-done.toml", "format = 1\n"),
        ("roadmap/notes/2.md", "What run 9007 said.\n"),
        (".gitea/workflows/ci.yml", &by_hand("dispatch_id base since_run os_full")),
        (".gitea/workflows/speed.yml", &by_hand("dispatch_id base")),
        (".gitea/workflows/night.yml", &by_hand("")),
        (".gitea/workflows/torn.yml", "on: ["),
    ];
    let stream = [
        one(1, "refs/heads/main", "", secs - 7200, "first tables", &files),
        one(
            2,
            "refs/heads/feat/leap",
            "from :1\n",
            secs - 3600,
            "fix: the red of 9007\n\nIt was the clock.",
            &[("a", "b")],
        ),
        "reset refs/remotes/origin/main\nfrom :1\n\n".to_string(),
    ];
    git(dir, &["fast-import", "--quiet"], &stream.concat());
    git(dir, &["reset", "-q", "--hard"], "");
}

/// One [`Fake`] behind every connection, so that it knows all that was asked.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Fake>>);

impl Shared {
    fn change(&self, change: impl FnOnce(&mut Fake)) {
        change(&mut self.0.lock().unwrap());
    }
}

impl Http for Shared {
    fn get_json(&mut self, url: &str, token: &str) -> Result<Value, String> {
        self.0.lock().unwrap().get_json(url, token)
    }
    fn get_text(&mut self, url: &str, token: &str) -> Result<String, String> {
        self.0.lock().unwrap().get_text(url, token)
    }
    fn get_bytes(&mut self, url: &str, token: &str, most: u64) -> Result<Vec<u8>, String> {
        self.0.lock().unwrap().get_bytes(url, token, most)
    }
}

struct World {
    _dir: tempfile::TempDir,
    root: PathBuf,
    files: Files,
    server: Shared,
    token: Result<String, String>,
}

/// The repository, no log, no landing, and a server without a run.
fn world() -> World {
    let secs = (noon() / 1_000_000).to_string();
    let of = template_with("overview-tide-tables", include_str!("read_tests.rs"), &[&secs], repository);
    let dir = paddock_testkit::tempdir();
    let root = dir.path().join("project");
    copy_tree(&of, &root);
    let state = dir.path().join("state");
    let files = Files {
        runs: state.join("runs"),
        landings: state.join("land"),
        ended: state.join("land-records.jsonl"),
        flaky: state.join("fix-items.md"),
    };
    std::fs::create_dir_all(&files.runs).unwrap();
    std::fs::create_dir_all(&files.landings).unwrap();
    let server = Shared::default();
    server.change(|f| {
        let runner = json!({"id": 3, "name": "a", "status": "online"});
        f.json(RUNNERS, json!({"total_count": 1, "runners": [runner]}));
        for end in ["failure", "success"] {
            f.json(
                &format!("{API}/jobs?status={end}&limit=50&page=1"),
                json!({"total_count": 0, "jobs": []}),
            );
        }
    });
    World {
        _dir: dir,
        root,
        files,
        server,
        token: Ok(TOKEN.into()),
    }
}

impl World {
    fn facts(&self) -> Facts {
        self.facts_over(&|_| Box::new(self.server.clone()), &|| Duration::ZERO)
    }

    /// The facts through these connections, with this clock.
    fn facts_over(&self, connect: Connect<'_>, elapsed: &(dyn Fn() -> Duration + Sync)) -> Facts {
        let clock = paddock_env::clock::ManualClock::at_unix(u64::try_from(noon() / 1_000_000).unwrap());
        let zone = jiff::tz::TimeZone::fixed(jiff::tz::offset(8));
        facts(&Place::new(
            Repo::discover(&self.root).unwrap(),
            self.files.clone(),
            CiServer {
                address: SERVER.into(),
                repo: "o/r".into(),
                token: self.token.clone(),
                connect,
                elapsed,
            },
            Now::in_zone(&clock, zone).unwrap(),
            [],
        ))
    }

    /// The server's list of runs, the newest first as it gives them.
    fn runs(&self, runs: &[Value]) {
        self.server.change(|f| {
            for (n, page) in runs.chunks(50).enumerate() {
                f.json(
                    &format!("{API}/runs?limit=50&page={}", n + 1),
                    json!({"total_count": runs.len(), "workflow_runs": page}),
                );
            }
            for r in runs {
                f.json(&format!("{API}/runs/{}", r["id"]), r.clone());
            }
        });
    }

    /// One failed job of `run`, with `log`.
    fn red_job(&self, run: u64, name: &str, log: &str) {
        let made = at(noon() - HOUR);
        self.server.change(|f| {
            let job = json!({
                "id": run * 10, "run_id": run, "name": name, "runner_id": 3, "runner_name": "a", "status": "completed", "conclusion": "failure",
                "created_at": made, "started_at": made, "completed_at": at(noon() - HOUR + 60_000_000),
                "steps": [{"name": "Test", "status": "completed", "conclusion": "failure", "started_at": made, "completed_at": at(noon() - HOUR + 60_000_000)}],
            });
            f.json(&format!("{API}/runs/{run}/jobs?limit=50&page=1"), json!({"total_count": 1, "jobs": [job]}));
            f.log(run * 10, log);
        });
    }

    /// The place of a test that asks no server.
    fn place(&self, vars: impl IntoIterator<Item = (String, String)>) -> Place<'static> {
        let server = CiServer {
            address: SERVER.into(),
            repo: "o/r".into(),
            token: Ok(TOKEN.into()),
            connect: &|_| Box::new(Shared::default()),
            elapsed: &|| Duration::ZERO,
        };
        let now = Now::read(&paddock_env::clock::SystemClock).unwrap();
        Place::new(
            Repo::discover(&self.root).unwrap(),
            self.files.clone(),
            server,
            now,
            vars.into_iter().map(|(name, value)| (name.into(), value.into())),
        )
    }

    fn log(&self, stamp: &str) -> RunLog {
        RunLog::create(
            "r",
            &self.files.runs,
            &"ann".into(),
            stamp,
            &"sh".into(),
            Keep::Masked(Secrets::default()),
        )
        .unwrap()
    }
}

/// A run of `ci.yml` that is over.
fn run(id: u64, branch: &str, hours_ago: i64, conclusion: &str) -> Value {
    let made = noon() - hours_ago * HOUR;
    json!({
        "id": id, "path": format!("ci.yml@refs/heads/{branch}"), "event": "push", "status": "completed", "conclusion": conclusion,
        "head_sha": "1111111111111111111111111111111111111111", "head_branch": branch, "run_attempt": 1, "display_title": "ci",
        "created_at": at(made), "started_at": at(made), "completed_at": at(made + 10 * 60_000_000),
    })
}

fn log_of(lines: &[&str]) -> String {
    lines.iter().map(|l| format!("{} {l}\n", at(noon() - HOUR + 30_000_000))).collect()
}

#[test]
fn everything_is_read_from_its_own_source() {
    let w = world();
    let mut again = run(9006, "feat/leap", 2, "success");
    again["display_title"] = json!("ci [dispatch 1a2b3c4d5e6f7a8b.since-9005]");
    let mut trial = run(9004, "trial/feat/leap", 4, "success");
    trial["display_title"] = json!("ci [dispatch 1a2b3c4d5e6f7a8b.member]");
    let mut odd = run(9003, "measure/speed", 6, "timed_out");
    odd["event"] = json!("schedule");
    w.runs(&[run(9007, "feat/leap", 1, "failure"), again, trial, odd]);
    w.red_job(
        9007,
        "crates",
        &log_of(&[
            "    Starting 1 test across 1 binary",
            "        FAIL [   0.010s] (1/1) tides it::rises",
            "     Summary [   0.010s] 1 test run: 0 passed, 1 failed, 0 skipped",
            "##[error]Process completed with exit code 100.",
        ]),
    );
    let f = w.facts();
    let runs = f.runs.as_ref().unwrap();
    let seen: Vec<_> = runs.iter().map(|r| (r.id, r.state.clone(), r.part)).collect();
    let unknown = RunState::Unknown("timed_out".into());
    assert_eq!(
        seen,
        [
            (9007, RunState::Red, Part::Full),
            (9006, RunState::Green, Part::Since(9005)),
            (9004, RunState::Green, Part::Narrowed),
            (9003, unknown, Part::Full),
        ]
    );
    assert!(runs[3].measurement && runs[3].scheduled && !runs[0].measurement && !runs[0].scheduled);
    assert_eq!(
        (runs[0].workflow.as_str(), &runs[0].place, runs[0].made),
        ("ci.yml", &facts::Place::Branch("feat/leap".into()), noon() - HOUR)
    );
    assert_eq!(f.lengths.len(), 4);
    assert_eq!(f.lengths[&9007], Ok(60_000_000), "of its jobs");
    assert_eq!(f.lengths[&9006], Err("the server has no jobs of it".into()));
    let asked = w.server.0.lock().unwrap().requested().to_vec();
    let lists = asked.iter().filter(|u| u.contains("/jobs?status=failure")).count();
    assert_eq!(lists, 1, "\"seen before\" uses the list that is there: {asked:#?}");
    let job = &f.errors[&9007].as_ref().unwrap().jobs[0];
    assert_eq!((job.name.as_str(), job.step.as_ref().unwrap().as_str()), ("crates", "Test"));
    assert_eq!(job.failed, ["tides it::rises".into()]);
    assert!(
        job.seen_before
            .as_ref()
            .unwrap()
            .as_str()
            .starts_with("Whether it was seen before is not known: "),
        "{job:?}"
    );
    assert_eq!(job.cause, Cause::NoFaultFound);
    let m = &f.mentions[&9007];
    assert_eq!((m.entries.as_slice(), m.notes.as_slice()), (&[2][..], &["notes/2.md".into()][..]));
    assert_eq!(m.commits.len(), 1);
    assert_eq!(m.commits[0].1.as_str(), "fix: the red of 9007");
    assert_eq!(m.unread, []);
    let road = f.roadmap.unwrap();
    assert_eq!((road.for_you.len(), road.for_you[0].title.as_str()), (1, "Answer the letter"));
    let building = &road.building[0];
    assert_eq!((building.id, building.hours), (2, Some(3.0)));
    let last: Vec<_> = building.branches.iter().map(|b| b.last.clone()).collect();
    assert_eq!(last[..2], [Ok(Some(noon() - HOUR)), Ok(None)]);
    assert!(last[2].is_err());
    let elsewhere: Vec<bool> = building.branches.iter().map(|b| b.elsewhere).collect();
    assert_eq!(elsewhere, [false, false, true]);
    assert_eq!((f.now, f.offset, f.server.repo.as_str()), (noon(), 8 * 3600, "o/r"));
    assert_eq!((f.nightly, f.flaky, f.going), (Ok(None), Ok(None), Ok(vec![])));
}

/// A server that answers nothing, or that nobody may ask, takes its own parts away, each with the reason; the others stay whole.
#[test]
fn a_source_that_fails_gives_its_reason_and_empties_no_other() {
    let mut w = world();
    w.token = Err("no token here".into());
    let f = w.facts();
    let why = |e: Shown| e.as_str().to_string();
    for (what, said) in [
        ("runs", f.runs.map(drop).map_err(why)),
        ("going", f.going.map(drop).map_err(why)),
        ("nightly", f.nightly.map(drop).map_err(why)),
    ] {
        assert_eq!(said, Err("no token here".into()), "{what}");
    }
    assert!(f.roadmap.is_ok() && f.commands.is_ok() && f.today.is_ok() && f.landings.is_ok());
    assert_eq!(w.server.0.lock().unwrap().requested().len(), 0);
    // This machine's parts fail alone too.
    let away = |path: &Path| std::fs::rename(path, w.root.with_file_name(format!("{} away", path.file_name().unwrap().display()))).unwrap();
    away(&w.files.runs);
    away(&w.files.landings);
    std::fs::write(&w.files.landings, "no folder").unwrap();
    std::fs::create_dir(&w.files.flaky).unwrap();
    std::fs::write(w.root.join("roadmap/roadmap.toml"), "format = 99\n").unwrap();
    w.token = Ok(TOKEN.into());
    w.runs(&[run(9007, "feat/leap", 1, "failure")]);
    let f = w.facts();
    assert!(
        f.commands.is_err() && f.today.is_err() && f.landing.is_err() && f.flaky.is_err(),
        "{f:?}"
    );
    assert_eq!(f.runs.unwrap().len(), 1);
    // The red run is there, and why nothing is known of it.
    assert!(f.errors[&9007].is_err(), "{:?}", f.errors);
    let road = f.roadmap.unwrap();
    assert!(
        road.broken.is_some() && road.building.len() == 1,
        "the last committed version: {road:?}"
    );
    git(
        &w.root,
        &["symbolic-ref", "refs/remotes/origin/main", "refs/remotes/origin/gone"],
        "",
    );
    away(&w.root.join("roadmap"));
    let f = w.facts();
    assert!(f.fetched.is_err() && f.roadmap.is_err());
    assert_eq!(f.mentions[&9007].unread.len(), 1, "{:?}", f.mentions);
}

#[test]
fn a_server_that_answers_half_gives_that_half() {
    let w = world();
    w.runs(&[run(9008, "feat/b", 1, "failure"), run(9007, "feat/leap", 2, "failure")]);
    w.red_job(
        9007,
        "crates",
        &log_of(&["error: it broke", "##[error]Process completed with exit code 1."]),
    );
    w.server.change(|f| {
        f.error(&format!("{API}/runs/9008/jobs?limit=50&page=1"), "HTTP 502");
        f.error(&format!("{API}/runs/9008"), "HTTP 502");
        f.error(&format!("{API}/jobs?status=failure&limit=50&page=1"), "HTTP 503");
        f.error(&format!("{API}/runs?status=queued&limit=50&page=1"), "HTTP 504");
    });
    let f = w.facts();
    assert_eq!(f.errors[&9008], Err("HTTP 502".into()));
    assert_eq!(f.lengths[&9008], Err("HTTP 502".into()));
    assert!(f.lengths[&9007].is_ok());
    // What nobody could read shows no fault, and also not that there was none.
    w.server.change(|f| f.forget_log(90070));
    let without = w.facts().errors[&9007].clone().unwrap().jobs.remove(0);
    let why: Shown = "the server has no log of it".into();
    assert_eq!((without.error, without.cause), (Err(why.clone()), Cause::NotKnown(why)));
    let job = &f.errors[&9007].as_ref().unwrap().jobs[0];
    assert!(job.error.as_ref().unwrap().as_str().contains("it broke"), "{job:?}");
    assert!(job.seen_before == Err("HTTP 503".into()), "{job:?}");
    assert_eq!(f.going, Err("HTTP 504".into()));
}

/// The first attempt was red. The list names the jobs of both, and the parts of two other workflows with one name.
#[test]
fn a_run_has_the_red_and_green_jobs_of_its_newest_attempt() {
    let w = world();
    let mut twice = run(9007, "feat/leap", 1, "success");
    twice["run_attempt"] = json!(2);
    w.runs(&[twice, run(9006, "feat/b", 2, "failure"), run(9005, "feat/c", 3, "cancelled")]);
    let made = at(noon() - HOUR);
    let job = |id: u64, run: u64, attempt: u64, name: &str, end: &str| {
        json!({"id": id, "run_id": run, "run_attempt": attempt, "name": name, "runner_name": "a", "status": "completed", "conclusion": end, "created_at": made,
            "started_at": made, "completed_at": at(noon()), "steps": [{"name": "Test"}]})
    };
    let mut caller = job(7, 9006, 1, "installers", "success");
    caller["runner_name"] = json!("");
    caller["steps"] = json!([]);
    let list = |end: &str, jobs: Vec<Value>| {
        let url = format!("{API}/jobs?status={end}&limit=50&page=1");
        w.server.change(|f| f.json(&url, json!({"total_count": jobs.len(), "jobs": jobs})));
    };
    list(
        "failure",
        vec![job(1, 9007, 1, "crates", "failure"), job(2, 9006, 1, "bundle", "failure")],
    );
    let green = [
        (3, 9007, 2, "crates"),
        (4, 9006, 1, "bundle"),
        (5, 9006, 1, "bundle"),
        (6, 9006, 1, "crates"),
    ];
    let green = green.map(|(id, run, attempt, name)| job(id, run, attempt, name, "success"));
    list("success", green.into_iter().chain([caller]).collect());
    let of = |name: &'static str, green, red| Job {
        name: name.into(),
        green,
        red,
    };
    let jobs = |f: &Facts| f.runs.as_ref().unwrap().iter().map(|r| r.jobs.clone()).collect::<Vec<_>>();
    assert_eq!(
        jobs(&w.facts()),
        [
            Ok(vec![of("crates", 1, 0)]),
            Ok(vec![of("bundle", 2, 1), of("crates", 1, 0)]),
            Ok(vec![])
        ]
    );
    // Without one of the lists nobody knows them, and "none" would settle or open a run.
    w.server
        .change(|f| f.error(&format!("{API}/jobs?status=success&limit=50&page=1"), "HTTP 502"));
    assert_eq!(
        jobs(&w.facts()),
        [Err("HTTP 502".into()), Err("HTTP 502".into()), Err("HTTP 502".into())]
    );
}

#[test]
fn a_run_says_where_it_was_made_and_whether_it_had_other_inputs() {
    use facts::Place::{Branch, NotKnown, Tag, Trial};
    let w = world();
    let git = Repo::discover(&w.root).unwrap().git();
    let place = w.place([]);
    let tested = git.commit_id("refs/remotes/origin/main").unwrap().unwrap();
    let info = |path: &str, event: &str, title: &str| RunInfo {
        head_sha: tested.clone(),
        path: path.into(),
        event: event.into(),
        title: title.into(),
        ..RunInfo::default()
    };
    for (path, want) in [
        ("ci.yml@refs/heads/feat/x", Branch("feat/x".into())),
        ("ci.yml@refs/heads/trial/feat/x", Trial("feat/x".into())),
        ("ci.yml@refs/tags/dyno-v1.2.0", Tag("dyno-v1.2.0".into())),
        ("ci.yml", NotKnown("the server names neither its branch nor its tag".into())),
    ] {
        assert_eq!(place_of(&place, &info(path, "push", "")), want, "{path}");
    }
    let tag = |kind: &str| format!("ci [dispatch 1a2b3c4d5e6f7a8b.{kind}]");
    for (workflow, event, title, hidden) in [
        ("ci.yml", "push", String::new(), None),
        ("ci.yml", "schedule", String::new(), None),
        ("ci.yml", "workflow_dispatch", tag("full.landing"), None),
        ("ci.yml", "workflow_dispatch", tag("since-9005"), None),
        ("ci.yml", "workflow_dispatch", tag("full"), Some("not recorded: os_full")),
        (
            "ci.yml",
            "workflow_dispatch",
            String::new(),
            Some("not recorded: base, since_run, os_full"),
        ),
        (
            "ci.yml",
            "workflow_dispatch",
            tag("member.landing"),
            Some("what its branch changed"),
        ),
        ("ci.yml", "workflow_dispatch", tag("part"), Some("chose a part")),
        ("speed.yml", "workflow_dispatch", tag("full"), None),
        ("speed.yml", "workflow_dispatch", String::new(), Some("not recorded: base")),
        ("night.yml", "workflow_dispatch", String::new(), None),
        ("torn.yml", "workflow_dispatch", tag("full"), Some("cannot be read")),
        (
            "gone.yml",
            "workflow_dispatch",
            tag("full"),
            Some(" has no .gitea/workflows/gone.yml"),
        ),
    ] {
        let got = plain(&place, &git, &info(&format!("{workflow}@refs/heads/x"), event, &title));
        match hidden {
            None => assert_eq!(got, Ok(()), "{workflow} {event} {title}"),
            Some(why) => assert!(
                got.as_ref().is_err_and(|e| e.as_str().contains(why)),
                "{workflow} {event} {title}: {got:?}"
            ),
        }
    }
}

/// A workflow on the main branch can have other inputs by now, so it says nothing of a commit that isn't here.
#[test]
fn the_inputs_of_a_run_are_not_known_when_its_commit_is_not_here() {
    let w = world();
    let git = Repo::discover(&w.root).unwrap().git();
    for (sha, named) in [
        ("1".repeat(40), "the commit 111111111 is"),
        (String::new(), "that the server doesn't name is"),
    ] {
        let run = RunInfo {
            path: "night.yml@refs/heads/x".into(),
            event: "workflow_dispatch".into(),
            head_sha: sha,
            ..RunInfo::default()
        };
        let why = plain(&w.place([]), &git, &run).unwrap_err();
        assert!(
            why.as_str().contains(named) && why.as_str().ends_with("not in this checkout"),
            "{why}"
        );
    }
}

/// What [`SHOWN`] says of a title: an input that is not in the list leaves the kind as it is.
#[test]
fn every_input_that_a_title_shows_changes_its_kind() {
    for input in SHOWN.iter().filter(|i| **i != DISPATCH_ID) {
        assert_ne!(RunKind::of(&[(input.to_string(), "1".into())]), RunKind::Full, "{input}");
    }
}

#[test]
fn a_run_that_goes_on_says_where_and_what_its_jobs_do() {
    let w = world();
    let mut now = run(9009, "trial/feat/leap", 1, "");
    now["status"] = json!("in_progress");
    let started = at(noon() - HOUR);
    let job = |name: &str, status: &str, started: &str| json!({"id": name.len(), "name": name, "status": status, "started_at": started});
    let ended = |name: &str, runner: Option<&str>, end: &str| {
        let mut j = job(name, "completed", &started);
        j["runner_name"] = json!(runner);
        j["conclusion"] = json!(end);
        j["completed_at"] = json!(at(noon() - HOUR + 60_000_000));
        j
    };
    let jobs = [
        job("plan", "completed", &started),
        ended("crate (linux)", Some("a"), "failure"),
        ended("kit tests", Some("a"), "success"),
        ended("a caller", None, "failure"),
        job("crates", "in_progress", &started),
        job("ui", "in_progress", ""),
        job("e2e", "waiting", ""),
    ];
    w.server.change(|f| {
        f.json(
            &format!("{API}/runs?status=in_progress&limit=50&page=1"),
            json!({"total_count": 1, "workflow_runs": [now]}),
        );
        f.json(
            &format!("{API}/runs/9009/jobs?limit=50&page=1"),
            json!({"total_count": 7, "jobs": jobs}),
        );
    });
    let going = w.facts().going.unwrap().remove(0);
    assert_eq!(
        (going.id, going.workflow.as_str(), going.place),
        (9009, "ci.yml", facts::Place::Trial("feat/leap".into()))
    );
    let jobs = going.jobs.unwrap();
    assert_eq!((jobs.all, jobs.over, jobs.waiting), (7, 4, vec!["e2e".into()]));
    assert_eq!(jobs.red, ["crate (linux)".into()], "the caller is red because of it");
    let no_start = Err("the server does not say when it started".into());
    assert_eq!(jobs.running, [("crates".into(), Ok(noon() - HOUR)), ("ui".into(), no_start)]);
}

#[test]
fn whether_a_run_was_complete_is_asked_only_of_the_one_that_could_settle_another() {
    let w = world();
    let mut some = run(9005, "feat/leap", 3, "failure");
    some["path"] = json!("run-test.yml@refs/heads/feat/leap");
    let by_hand = |r: &mut Value, kind: &str| {
        r["event"] = json!("workflow_dispatch");
        r["display_title"] = json!(format!("ci [dispatch 1a2b3c4d5e6f7a8b.{kind}]"));
    };
    by_hand(&mut some, "part");
    let mut full = run(9006, "feat/leap", 2, "success");
    by_hand(&mut full, "full.landing");
    w.runs(&[run(9007, "feat/b", 1, "success"), full, some]);
    w.server
        .change(|f| f.error(&format!("{API}/runs/9006/jobs?limit=50&page=1"), "HTTP 502"));
    let complete: Vec<_> = w.facts().runs.unwrap().into_iter().map(|r| r.complete).collect();
    let not = Err("it was not asked for".into());
    assert_eq!(complete, [not.clone(), Err("HTTP 502".into()), not]);
}

/// The first 50 jobs of a run can't say that all of them ended.
#[test]
fn whether_a_run_was_complete_is_not_known_when_a_part_of_its_jobs_is_missing() {
    let w = world();
    let mut some = run(9005, "feat/leap", 3, "failure");
    some["path"] = json!("run-test.yml@refs/heads/feat/leap");
    w.runs(&[run(9006, "feat/leap", 2, "success"), some]);
    let page = |n| format!("{API}/runs/9006/jobs?limit=50&page={n}");
    let jobs: Vec<Value> = (1..=50)
        .map(|id| json!({"id": id, "name": format!("job {id}"), "status": "completed", "conclusion": "success"}))
        .collect();
    w.server.change(|f| {
        f.json(&page(1), json!({"total_count": 60, "jobs": jobs}));
        f.json(&page(2), json!({"total_count": 60}));
    });
    let why = w.facts().runs.unwrap().remove(0).complete.unwrap_err();
    assert!(why.as_str().ends_with("never as a whole: page 2 holds no list"), "{why}");
}

/// "No fault of the machines" is said only of a log that is there as a whole, and only when the machines could be asked for.
#[test]
fn a_cause_is_ruled_out_only_by_a_whole_log() {
    let cause = |w: &World| w.facts().errors[&9007].clone().unwrap().jobs.remove(0).cause;
    let world = |log: &[&str]| {
        let w = world();
        w.runs(&[run(9007, "feat/leap", 1, "failure")]);
        w.red_job(9007, "crates", &log_of(log));
        w
    };
    let fail = "        FAIL [   0.010s] (1/2) tides it::rises";
    let end = "##[error]Process completed with exit code 100.";
    let sum = "     Summary [   0.010s] 1 test run: 0 passed, 1 failed, 0 skipped";
    let whole = world(&["    Starting 1 test across 1 binary", fail, sum, end]);
    assert_eq!(cause(&whole), Cause::NoFaultFound);
    let cut = cause(&world(&["    Starting 2 tests across 1 binary", fail, end]));
    assert!(matches!(&cut, Cause::NotKnown(_)), "{cut:?}");
    whole.server.change(|f| f.error(RUNNERS, "HTTP 403"));
    let nobody = cause(&whole);
    assert!(
        matches!(&nobody, Cause::NotKnown(why) if why.as_str().contains("HTTP 403")),
        "{nobody:?}"
    );
}

/// The page cuts its last request itself. Called the server's fault, that hid why the rest isn't there.
#[test]
fn a_request_that_the_page_cut_is_not_the_servers_fault() {
    struct Silent(Arc<Mutex<Duration>>, Duration);
    impl Http for Silent {
        fn get_json(&mut self, _: &str, _: &str) -> Result<Value, String> {
            *self.0.lock().unwrap() += self.1;
            Err("curl exited with exit status: 28: Operation timed out".into())
        }
    }
    let asked = |begun: Duration| {
        let clock = Arc::new(Mutex::new(begun));
        let server = CiServer {
            address: SERVER.into(),
            repo: "o/r".into(),
            token: Ok(TOKEN.into()),
            connect: &|most| Box::new(Silent(clock.clone(), most)),
            elapsed: &|| *clock.lock().unwrap(),
        };
        let down = Down::default();
        let mut reached = Reached {
            server: &server,
            down: &down,
        };
        let first = reached.get_json("u", "t").unwrap_err();
        (first, reached.get_json("u", "t").unwrap_err())
    };
    let own = "the 5m for reading the server were over before this was read".to_string();
    assert_eq!(asked(TIME - Duration::from_secs(1)), (own.clone(), own));
    let (first, second) = asked(Duration::ZERO);
    assert!(first.contains("timed out"), "the server had all of a request's time: {first}");
    assert_eq!(first, second, "and is not asked again");
}

/// A server with 25 landings that is gone, or whose proxy says so, and one that fails for every single thing: what is asked, and how long.
#[test]
fn a_server_that_is_down_or_too_slow_costs_minutes_and_not_an_hour() {
    let refused = "curl exited with exit status: 7: Failed to connect";
    let status =
        |n: u32| format!("curl exited with exit status: 22: curl: (22) The requested URL returned error: {n}: the read kept failing");
    let w = world();
    let landed = |n: u64| json!({"branch": format!("feat/{n}"), "head": "h", "outcome": "landed", "run": 9000 + n, "ended_at": at(noon() - HOUR), "land_run": null});
    let lines: Vec<String> = (0..25).map(|n| landed(n).to_string()).collect();
    std::fs::write(&w.files.ended, lines.join("\n")).unwrap();
    /// Every request fails, after this time.
    struct Failing {
        why: String,
        most: Duration,
        spent: Arc<Mutex<(usize, Duration)>>,
    }
    impl Http for Failing {
        fn get_json(&mut self, _: &str, _: &str) -> Result<Value, String> {
            let mut spent = self.spent.lock().unwrap();
            *spent = (spent.0 + 1, spent.1 + self.most);
            Err(self.why.clone())
        }
    }
    let ask = |why: &str| {
        let spent = Arc::new(Mutex::new((0, Duration::ZERO)));
        let connection = |most| Failing {
            why: why.to_string(),
            // A server that is gone refuses at once; only the other kind of failure lets the time go by.
            most: if wait::is_down(why) { Duration::ZERO } else { most },
            spent: spent.clone(),
        };
        let f = w.facts_over(&|most| Box::new(connection(most)), &|| spent.lock().unwrap().1);
        let (asked, time) = *spent.lock().unwrap();
        (f, asked, time)
    };
    for why in [refused.to_string(), status(502), status(503), status(504)] {
        let (f, asked, _) = ask(&why);
        // The runs, what goes on and the nightly are asked at the same time.
        assert!(asked <= 3, "{why}: {asked} requests");
        assert_eq!(f.runs.unwrap_err().as_str(), why);
        let ci = f.landings.unwrap().ended.remove(0).ci.unwrap().unwrap();
        assert_eq!((ci.length.unwrap_err().as_str(), ci.jobs.unwrap_err().as_str()), (&*why, &*why));
    }
    // This one answers, and each answer can be about that one thing only. Here the requests wait one after the other.
    let (f, asked, time) = ask(&status(500));
    assert!(time >= TIME && time < TIME + 3 * HOLD, "{time:?}");
    assert!(asked <= 5, "{asked} requests");
    let ci = f.landings.unwrap().ended.remove(LANDINGS - 1).ci.unwrap().unwrap();
    assert_eq!(
        ci.length,
        Err("the 5m for reading the server were over before this was read".into())
    );
}

/// Each source on this machine that cannot be read, or only in part, says so where its answer stands.
#[test]
fn what_could_not_be_read_on_this_machine_is_named() {
    let w = world();
    w.runs(&[run(9007, "feat/leap", 1, "failure")]);
    w.red_job(
        9007,
        "crates",
        &log_of(&["error: test run failed", "##[error]Process completed with exit code 1."]),
    );
    std::fs::write(&w.files.flaky, "a line that no landing wrote\n").unwrap();
    std::fs::write(w.root.join(".git/refs/heads/torn"), format!("{}\n", "1".repeat(40))).unwrap();
    let f = w.facts();
    let error = f.errors[&9007].as_ref().unwrap().jobs[0].error.clone().unwrap_err();
    assert!(
        error.as_str().starts_with("its log names no test and no error that says why"),
        "{error}"
    );
    let unread = f.flaky.unwrap().unwrap().unread;
    assert!(
        unread.len() == 1 && unread[0].as_str().starts_with("line 1 of the note"),
        "{unread:?}"
    );
    let unread = &f.mentions[&9007].unread;
    assert!(unread.len() == 1 && unread[0].as_str().starts_with("the commits: "), "{unread:?}");
}

/// The last line of a step is no error, also where the failed test is known.
#[test]
fn a_last_line_that_is_no_error_does_not_stand_as_one() {
    let w = world();
    w.runs(&[run(9007, "feat/leap", 1, "failure")]);
    let log = [
        "    Starting 2 tests across 1 binary",
        "        FAIL [   0.010s] (1/2) shop::it cart::pays",
        "     Summary [   0.100s] 2 tests run: 1 passed, 1 failed, 0 skipped",
        "the cleaner was here",
        "##[error]Process completed with exit code 1.",
    ];
    w.red_job(9007, "crates", &log_of(&log));
    let job = w.facts().errors[&9007].clone().unwrap().jobs.remove(0);
    assert_eq!(job.failed.len(), 1, "{job:?}");
    let error = job.error.unwrap_err();
    assert!(
        error.as_str().starts_with("no error found; it ended with: the cleaner was here"),
        "{error}"
    );
    // The control: a line that says only that the tests failed is an error all the same, beside the test's name.
    let log = log.map(|l| l.replace("the cleaner was here", "error: test run failed"));
    w.red_job(9007, "crates", &log_of(&log.each_ref().map(String::as_str)));
    let error = w.facts().errors[&9007].clone().unwrap().jobs.remove(0).error.unwrap();
    assert!(error.as_str().starts_with("error: test run failed"), "{error}");
}

#[test]
fn more_runs_than_one_page_wait_and_each_is_there() {
    let w = world();
    let waits: Vec<Value> = (0..60)
        .map(|n| {
            let mut r = run(9100 + n, "feat/leap", 1, "");
            r["status"] = json!("queued");
            r
        })
        .collect();
    w.server.change(|f| {
        for (n, page) in waits.chunks(50).enumerate() {
            f.json(
                &format!("{API}/runs?status=queued&limit=50&page={}", n + 1),
                json!({"total_count": waits.len(), "workflow_runs": page}),
            );
        }
        for n in 0..60 {
            f.json(
                &format!("{API}/runs/{}/jobs?limit=50&page=1", 9100 + n),
                json!({"total_count": 0, "jobs": []}),
            );
        }
    });
    let going: Vec<u64> = w.facts().going.unwrap().iter().map(|g| g.id).collect();
    assert_eq!(going, (9100..9160).collect::<Vec<u64>>());
}

/// A folder that is a link to itself cannot be read by anybody.
#[cfg(unix)]
#[test]
fn a_folder_of_logs_that_cannot_be_read_is_named_beside_what_runs_and_what_ran() {
    let w = world();
    let folder = w.files.runs.join("bob");
    std::os::unix::fs::symlink(&folder, &folder).unwrap();
    let f = w.facts();
    let why = format!("{} cannot be read: ", folder.display());
    for unread in [f.commands.unwrap().unread, f.today.unwrap().unread] {
        assert!(unread.len() == 1 && unread[0].as_str().starts_with(&why), "{unread:?}");
    }
}

/// The logs are read before what runs. A command that ends in between has an end by then.
#[test]
fn a_command_that_ended_while_the_logs_were_read_is_no_command_without_an_end() {
    let w = world();
    let log = w.log("20261225T010000.000Z");
    let logs = opened_since(&w.files.runs, "").unwrap();
    assert_eq!(logs.found[0].end, Ok(None));
    let end = RunEnd {
        exit: 0,
        seconds: 1.0,
        hung: false,
        class: None,
        quiet_max_secs: None,
        held_secs: None,
    };
    log.finish(&paddock_run::safe::Safe::default(), &end);
    let look = watch::Watcher::default().look(&w.files.runs);
    let today = today(&w.place([]), logs, &look);
    assert_eq!((today.ended, today.no_end, today.unread), (1, 0, vec![]));
}

/// The token in every place that a text comes from, also with a colour in its middle, which would hide it from a mask that looked first.
#[test]
fn a_token_reaches_no_fact() {
    let w = world();
    let torn = format!("{}\u{1b}[31m{}\u{200b}{}", &TOKEN[..10], &TOKEN[10..20], &TOKEN[20..]);
    let mut named = run(9007, &format!("feat/{TOKEN}"), 1, "failure");
    named["path"] = json!(format!("{torn}.yml@refs/heads/x"));
    w.runs(&[named, run(9006, "feat/leap", 2, "failure"), run(9005, "feat/c", 3, "failure")]);
    w.red_job(
        9006,
        &format!("job {torn}"),
        &log_of(&[
            "    Starting 1 test across 1 binary",
            &format!("        FAIL [   0.010s] (1/1) tides {torn}"),
            "     Summary [   0.010s] 1 test run: 0 passed, 1 failed, 0 skipped",
            &format!("::error::it said {torn}"),
            "##[error]Process completed with exit code 1.",
        ]),
    );
    w.server.change(|f| {
        f.error(&format!("{API}/runs/9005/jobs?limit=50&page=1"), &format!("curl said {torn}"));
        f.error(&format!("{API}/jobs?status=failure&limit=50&page=1"), &format!("{TOKEN} refused"));
    });
    std::fs::write(
        w.root.join("roadmap/roadmap.toml"),
        ENTRIES.replace("Answer the letter", &format!("Answer {TOKEN}")),
    )
    .unwrap();
    std::fs::write(&w.files.flaky, format!("a line with {torn}\n")).unwrap();
    std::fs::write(
        &w.files.ended,
        format!("{{\"branch\": \"{TOKEN}\", \"outcome\": \"stopped\", \"head\": \"h\", \"ended_at\": \"{TOKEN}\"}}\n"),
    )
    .unwrap();
    let said = format!("{:?}", w.facts());
    for half in [&TOKEN[..10], &TOKEN[10..20], &TOKEN[20..]] {
        assert!(!said.contains(half), "{said}");
    }
    assert!(said.matches("***").count() >= 8, "{said}");
    assert!(!said.contains("\\u{1b}"), "{said}");
}

#[test]
fn a_text_hides_the_token_and_what_a_variable_calls_secret() {
    let w = world();
    let place = w.place([("MY_PASSWORD".to_string(), "correct horse".to_string())]);
    assert_eq!(place.safe(&format!("{TOKEN} and correct horse")).as_str(), "*** and ***");
}

/// Every file with its content, and what git says: the read leaves the repository as it was.
#[test]
fn the_read_changes_nothing_in_the_repository() {
    fn tree(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            if paddock_testkit::path::is_dir(&path) {
                tree(&path, out);
            } else {
                out.insert(path.clone(), std::fs::read(&path).unwrap());
            }
        }
    }
    let w = world();
    // This landing would be closed, committed and pushed by `./dev roadmap`.
    let landed = json!({"branch": "feat/leap", "head": "abc", "outcome": "landed", "run": 9007, "ended_at": at(noon())});
    std::fs::write(&w.files.ended, format!("{landed}\n")).unwrap();
    let (mut before, mut after) = (BTreeMap::new(), BTreeMap::new());
    tree(&w.root, &mut before);
    assert_eq!(w.facts().roadmap.unwrap().building.len(), 1);
    tree(&w.root, &mut after);
    assert_eq!(before.keys().collect::<Vec<_>>(), after.keys().collect::<Vec<_>>());
    let changed: Vec<_> = before
        .iter()
        .filter(|(path, was)| after[*path] != **was)
        .map(|(path, _)| path)
        .collect();
    // `git status` notes there what it saw of the files' times.
    let index = w.root.join(".git/index");
    assert!(changed.iter().all(|path| **path == index), "{changed:?}");
    assert!(w.server.0.lock().unwrap().posted().is_empty());
}

/// Rule 85: with hundreds of runs the number of requests stays what the page shows, and only the newest 20 open errors are read.
#[test]
fn the_requests_grow_with_what_is_shown_and_not_with_the_runs() {
    let w = world();
    let runs: Vec<Value> = (0..300_u64)
        .map(|n| run(9999 - n, &format!("feat/{n}"), i64::try_from(n / 2).unwrap(), "failure"))
        .collect();
    w.runs(&runs);
    let f = w.facts();
    assert_eq!(f.runs.unwrap().len(), 300);
    assert_eq!(f.errors.keys().copied().collect::<Vec<_>>(), (9980..=9999).collect::<Vec<_>>());
    let asked = w.server.0.lock().unwrap().requested().to_vec();
    // 6 pages of runs, 3 lists of what is not over, the nightly's, 10 lengths, 20 lists of jobs, the red jobs and the green ones.
    assert!(asked.len() <= 46, "{}: {asked:#?}", asked.len());
}

#[test]
fn the_commands_of_the_day_are_counted_by_how_their_logs_end() {
    let w = world();
    let end = |exit, hung| RunEnd {
        exit,
        seconds: 1.0,
        hung,
        class: None,
        quiet_max_secs: None,
        held_secs: None,
    };
    let said = paddock_run::safe::Safe::default();
    // One minute before the local day began.
    w.log("20261224T155900.000Z").finish(&said, &end(1, false));
    w.log("20261224T160000.000Z").finish(&said, &end(0, false));
    w.log("20261225T010000.000Z").finish(&said, &end(1, false));
    w.log("20261225T020000.000Z").finish(&said, &end(81, true));
    drop(w.log("20261225T030000.000Z"));
    let running = w.log("20261225T040000.000Z");
    let f = w.facts();
    let today = f.today.unwrap();
    assert_eq!((today.ended, today.not_zero, today.hung, today.no_end), (3, 2, 1, 1), "{today:?}");
    let commands = f.commands.unwrap();
    assert_eq!(commands.running.len(), 1);
    let (who, what, start) = &commands.running[0];
    assert_eq!((who.as_str(), what.is_err(), *start), ("ann", true, noon() - 8 * HOUR));
    drop(running);
}

#[test]
fn a_landing_says_how_it_ended_how_long_it_took_and_which_run_counted() {
    let w = world();
    let record = |branch: &str, outcome: &str, hours_ago: i64, run: Option<u64>, id: &str| json!({"branch": branch, "head": "h", "outcome": outcome, "run": run, "ended_at": at(noon() - hours_ago * HOUR), "land_run": id});
    let lines = [
        record("feat/a", "stopped", 9, None, "land-20261225020000-1").to_string(),
        "{\"branch\": \"feat/cu".to_string(),
        record("feat/b", "landed", 1, Some(9007), "land-20261225100000-2").to_string(),
        record("feat/gone", "skipped", 12, None, "land-20261224230000-3").to_string(),
    ];
    std::fs::write(&w.files.ended, lines.join("\n")).unwrap();
    let events = |id: &str, lines: &[Value]| {
        let dir = w.files.landings.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("events.clef"), lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    };
    let step = |n: u32, branch: &str, name: &str, from: i64, to: i64, detail: &str| {
        let time = |minutes: i64| at(noon() - 10 * HOUR + minutes * 60_000_000);
        [
            json!({"@t": time(from), "Event": "start", "SpanId": n.to_string(), "Step": name, "Branch": branch}),
            json!({"@t": time(to), "Event": "end", "SpanId": n.to_string(), "Step": name, "Branch": branch, "Outcome": "ok", "Detail": detail}),
        ]
    };
    let red = "Red { run: 9004, reason: \"crates\" }";
    let of_a = [
        step(1, "feat/a", "fetch", 0, 1, ""),
        step(2, "feat/a", "verdict", 1, 60, red),
        step(3, "feat/z", "fetch", 60, 70, ""),
    ];
    events("land-20261225020000-1", &of_a.concat());
    events("land-20261225100000-2", &step(1, "feat/b", "fetch", 0, 20, ""));
    // Killed: a folder and no record. A dry run writes no events; the one of before the first record may have been cut away.
    events("land-20261225110000-4", &step(1, "feat/c", "fetch", 0, 1, ""));
    events("land-20261201110000-5", &step(1, "feat/d", "fetch", 0, 1, ""));
    std::fs::create_dir(w.files.landings.join("land-20261225113000-6")).unwrap();
    w.runs(&[run(9007, "feat/b", 2, "success")]);
    w.server.change(|f| {
        let time = |minutes: i64| at(noon() - 2 * HOUR + minutes * 60_000_000);
        let job = |id: u64, name: &str, runner: &str, end: &str, [made, from, to]: [i64; 3]| {
            json!({"id": id, "name": name, "runner_name": runner, "status": "completed", "conclusion": end,
                "created_at": time(made), "started_at": time(from), "completed_at": time(to)})
        };
        // The last try took ten minutes: "kept" ran in the one before it, and the job of the run's page came after them.
        let jobs = [
            job(1, "x", "a", "success", [0, 0, 7]),
            job(2, "x", "", "skipped", [0, 1, 1]),
            job(3, "x", "b", "failure", [0, 2, 10]),
            job(4, "kept", "b", "success", [0, -90, -60]),
            job(5, "run page", "b", "success", [10, 10, 13]),
        ];
        f.json(
            &format!("{API}/runs/9007/jobs?limit=50&page=1"),
            json!({"total_count": 5, "jobs": jobs}),
        );
    });
    let l = w.facts().landings.unwrap();
    let names: Vec<_> = l.ended.iter().map(|l| l.branch.as_str()).collect();
    assert_eq!(names, ["feat/b", "feat/a", "feat/gone"]);
    assert_eq!((&l.ended[0].end, &l.ended[0].whole), (&LandingEnd::Landed, &Ok(20 * 60_000_000)));
    let counted = LandingCi {
        run: 9007,
        length: Ok(10 * 60_000_000),
        jobs: Ok(3),
    };
    assert_eq!(l.ended[0].ci, Ok(Some(counted)));
    assert_eq!((&l.ended[1].whole, &l.ended[1].ci), (&Ok(60 * 60_000_000), &Ok(None)));
    let why = |n: usize| match &l.ended[n].end {
        LandingEnd::NotLanded { word, why } => (word.as_str(), why.clone()),
        LandingEnd::Landed => panic!("it did not land"),
    };
    let stopped = why(1).1.unwrap();
    assert_eq!((why(1).0, stopped.0.as_str(), stopped.1.as_str()), ("stopped", "verdict", red));
    assert!(why(2).1.unwrap_err().as_str().contains("gone") && l.ended[2].whole.is_err());
    let unread: Vec<_> = l.unread.iter().map(Shown::as_str).collect();
    assert_eq!(unread.len(), 2, "{unread:?}");
    assert!(unread[0].starts_with("line 2 of land-records.jsonl"), "{unread:?}");
    assert_eq!(unread[1], "land-20261225110000-4: feat/c: no end written");
}

/// One landing takes several branches. Each has its own answer, also the one it was killed at after another had landed.
#[test]
fn a_landing_that_was_killed_is_named_with_its_branch_and_one_that_ended_is_not() {
    let w = world();
    let me = std::process::id();
    let record = |branch: &str, outcome: &str, id: &str| {
        json!({"branch": branch, "head": "h", "outcome": outcome, "run": null, "ended_at": at(noon() - HOUR), "land_run": id}).to_string()
    };
    let killed = "land-20261225100000-1";
    let other = "land-20261225110000-2";
    let stops = "land-20261225112000-3";
    let torn = "land-20261225113000-4";
    // The process that asks is one that runs, so its landing does too.
    let runs = &format!("land-20261225114000-{me}");
    let lines = [
        record("feat/a", "landed", killed),
        record("feat/s", "stopped", stops),
        record("feat/t", "stopped", torn),
        record("feat/u", "landed", runs),
    ];
    std::fs::write(&w.files.ended, lines.join("\n")).unwrap();
    // As `./dev land` writes them: whether a step has an end, and whether the landing was done with the branch.
    let write = |id: &str, now: Micros, steps: &[(&str, bool, Option<&str>)]| {
        let file = w.files.landings.join(id).join("events.clef");
        let clock = move || u64::try_from(now).unwrap();
        let mut ev = crate::land::events::Events::new(id.into(), Box::new(clock), Some(file.clone()), Box::new(|_| ()));
        for (branch, ends, over) in steps {
            let step = ev.start(crate::land::Step::Wait, branch, "");
            if *ends {
                ev.end(step, crate::land::events::Outcome::Ok, "it said so");
            }
            if let Some(how) = over {
                ev.branch_over(branch, how);
            }
        }
        file
    };
    let then = noon() - 2 * HOUR;
    // The queue's own step names all of it.
    write(
        killed,
        then,
        &[("feat/a feat/b", true, None), ("feat/a", true, None), ("feat/b", false, None)],
    );
    write(other, then, &[("feat/old", true, Some("already landed"))]);
    write(stops, then, &[("feat/next", true, None), ("feat/s", true, None)]);
    let file = write(torn, then, &[("feat/t", true, None)]);
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.trim_end().trim_end_matches('}')).unwrap();
    // Its first step is not older than the program with its number.
    let soon = Micros::try_from(paddock_env::clock::Clock::unix_secs(&paddock_env::clock::SystemClock)).unwrap() * 1_000_000 + DAY;
    write(runs, soon, &[("feat/u", true, None), ("feat/v", false, None)]);
    let f = w.facts();
    let l = f.landings.unwrap();
    let unread: Vec<_> = l.unread.iter().map(Shown::as_str).collect();
    assert_eq!(unread, [format!("{killed}: feat/b: no end written")]);
    assert_eq!(f.landing.unwrap().unwrap().id.as_str(), runs);
    let torn = l.ended.iter().find(|l| l.branch.as_str() == "feat/t").unwrap();
    let why = "1 lines of its events cannot be read";
    assert_eq!(torn.whole, Err(why.into()));
    assert!(
        matches!(&torn.end, LandingEnd::NotLanded { why: Err(e), .. } if e.as_str() == why),
        "{torn:?}"
    );
}

/// Git itself, with a server of two branches: what it leaves behind after each kind of fetch.
#[test]
fn the_view_of_the_server_is_as_old_as_the_last_fetch_of_all_branches_anywhere() {
    let w = world();
    let server = w.root.with_file_name("server");
    std::fs::create_dir(&server).unwrap();
    copy_tree(&w.root, &server);
    let own = w.root.with_file_name("own");
    let (own_path, server_path) = (own.to_str().unwrap(), server.to_str().unwrap());
    git(&w.root, &["remote", "add", "origin", server_path], "");
    git(&w.root, &["worktree", "add", "-q", "--detach", own_path], "");
    let fetched = || w.facts().fetched;
    assert!(fetched().unwrap_err().as_str().starts_with("no fetch"));
    let of_own = PathBuf::from(git(&own, &["rev-parse", "--path-format=absolute", "--git-path", "FETCH_HEAD"], "").trim());
    let of_main = w.root.join(".git/FETCH_HEAD");
    let set = |file: &Path, hours: i64| {
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_micros(u64::try_from(noon() - hours * HOUR).unwrap());
        std::fs::File::options().write(true).open(file).unwrap().set_modified(time).unwrap();
    };
    git(&own, &["fetch", "-q", "origin"], "");
    set(&of_own, 3);
    assert_eq!(fetched(), Ok(noon() - 3 * HOUR), "another worktree read it for all");
    git(&w.root, &["fetch", "-q", "origin", "main"], "");
    assert_eq!(fetched(), Ok(noon() - 3 * HOUR), "one branch is not all");
    git(&w.root, &["fetch", "-q", "origin"], "");
    set(&of_main, 2);
    assert_eq!(fetched(), Ok(noon() - 2 * HOUR));
    git(&w.root, &["remote", "set-url", "origin", &format!("{server_path} gone")], "");
    let failed = crate::git_env::git()
        .arg("-C")
        .arg(&w.root)
        .args(["fetch", "-q", "origin"])
        .output()
        .unwrap();
    assert!(!failed.status.success() && of_main.metadata().unwrap().len() == 0);
    assert_eq!(fetched(), Ok(noon() - 3 * HOUR), "a fetch that failed read nothing");
}

/// Git says 1 for a setting that is not there, and something else when it cannot say what it is.
#[test]
fn a_folder_of_notes_that_git_cannot_name_is_a_place_that_was_not_searched() {
    let w = world();
    w.runs(&[run(9007, "feat/leap", 1, "failure")]);
    assert_eq!(w.facts().mentions[&9007].unread, []);
    git(&w.root, &["config", roadmap::NOTES, "~nobody-has-this-name/notes"], "");
    let unread = &w.facts().mentions[&9007].unread;
    assert!(unread.len() == 1 && unread[0].as_str().contains(roadmap::NOTES), "{unread:?}");
    git(&w.root, &["config", "--unset", roadmap::NOTES], "");
    git(&w.root, &["config", roadmap::SETTING, "~nobody-has-this-name/roadmap"], "");
    let why = w.facts().roadmap.unwrap_err();
    assert!(why.as_str().contains(roadmap::SETTING), "{why}");
}

#[test]
fn a_number_is_mentioned_only_as_a_word_of_its_own() {
    for (text, there) in [
        ("run 9007 is red", true),
        ("(9007)", true),
        ("runs/9007/jobs", true),
        ("19007 and 90071", false),
        ("commit a9007", false),
        ("90079007", false),
        ("", false),
    ] {
        assert_eq!(names(text, "9007"), there, "{text}");
    }
}

/// A job that was started again after the list was read leaves the run open: its length is not that of the others.
#[test]
fn a_run_with_an_open_job_has_no_length() {
    let job = |started, completed, conclusion: &str| JobTimes {
        conclusion: conclusion.into(),
        created: Some(1),
        started,
        completed,
        ..JobTimes::default()
    };
    let over = job(Some(2), Some(9), "success");
    assert_eq!(length(std::slice::from_ref(&over)), Ok(7), "control: the job that is over has one");
    for (open, why) in [
        (job(Some(4), None, ""), "a job of it still runs"),
        (job(None, None, ""), "a job of it has not begun"),
    ] {
        assert_eq!(length(&[over.clone(), open]), Err(why.into()));
    }
}

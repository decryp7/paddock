// ci-runs-reader: the tests serve recorded runs through the one Gitea reader to explain a landing; no pass/fail verdict on a commit
//! `runs why` on five recorded runs (`tests/fixtures/why`, its README says what was cut): the answer beside the table made by hand on
//! 2026-12-22, what is said when a neighbour, a log, the workflow or the landing file is missing, and how many requests it takes.

use super::model::Micros;
use super::why::{Landing, LandingFiles, Last, RunView, Trusted, Why, executions, landing_files, landings, last, trusted_time, why};
use super::why_text::{last_json, last_text, why_json, why_text};
use crate::ci_runs::client::Client;
use crate::ci_runs::testutil::Fake;
use crate::run_settings::Settings;
use paddock_cli::outcome::Measured;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const S: Micros = 1_000_000;
const SERVER: &str = "https://gitea.invalid";
const API: &str = "https://gitea.invalid/api/v1/repos/example/paddock";

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/why")
}

fn read(name: &str) -> String {
    std::fs::read_to_string(folder().join(name)).unwrap()
}

fn settings() -> Settings {
    Settings::read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// The landing files, without those named.
fn texts(without: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".clef") && !without.iter().any(|w| n.contains(w)))
        .collect();
    names.sort();
    names.iter().map(|n| read(n)).collect()
}

/// The server with the recorded runs, without those in `hidden`.
fn server(hidden: &[u64]) -> Fake {
    server_with(hidden, |_| {})
}

/// The same, after `edit` changed its jobs.
fn server_with(hidden: &[u64], edit: impl Fn(&mut Vec<Value>)) -> Fake {
    server_of(["jobs.json", "runs.json"], hidden, edit)
}

/// The server with the runs of 2026-12-23, one of them with two attempts.
fn server_with_attempts() -> Fake {
    server_of(["jobs-attempts.json", "runs-attempts.json"], &[], |_| {})
}

fn server_of([jobs, runs]: [&str; 2], hidden: &[u64], edit: impl Fn(&mut Vec<Value>)) -> Fake {
    let mut f = Fake::default();
    let list = |name: &str, id: &str| -> Vec<Value> {
        let all: Vec<Value> = serde_json::from_str(&read(name)).unwrap();
        all.into_iter().filter(|v| !hidden.contains(&v[id].as_u64().unwrap())).collect()
    };
    let (mut jobs, mut runs) = (list(jobs, "run_id"), list(runs, "id"));
    edit(&mut jobs);
    for (n, page) in jobs.chunks(50).enumerate() {
        f.json(
            &format!("{API}/actions/jobs?limit=50&page={}", n + 1),
            json!({"total_count": jobs.len(), "jobs": page}),
        );
    }
    for r in &runs {
        f.json(&format!("{API}/actions/runs/{}", r["id"]), r.clone());
        f.file(
            &format!("{API}/raw/.gitea/workflows/ci.yml?ref={}", r["head_sha"].as_str().unwrap()),
            &read("workflow.yml"),
        );
    }
    runs.reverse();
    f.json(
        &format!("{API}/actions/runs?limit=50&page=1"),
        json!({"total_count": runs.len(), "workflow_runs": runs}),
    );
    for job in [86293, 86312, 86316, 86322] {
        f.log(job, &read(&format!("log-{job}.txt")));
    }
    f
}

fn ask(f: &mut Fake, texts: &[String], run: u64, without: &[&str]) -> Result<Why, String> {
    let without: Vec<String> = without.iter().map(|s| (*s).to_string()).collect();
    why(
        &mut Client::new(f, SERVER, "example/paddock", "t"),
        &settings(),
        &LandingFiles {
            texts: texts.to_vec(),
            unread: Vec::new(),
        },
        run,
        &without,
    )
}

fn ask_last(f: &mut Fake, n: usize, without: &[&str]) -> Last {
    let without: Vec<String> = without.iter().map(|s| (*s).to_string()).collect();
    last(
        &mut Client::new(f, SERVER, "example/paddock", "t"),
        &settings(),
        &files(),
        n,
        &without,
    )
    .unwrap()
}

fn files() -> LandingFiles {
    LandingFiles {
        texts: texts(&[]),
        unread: Vec::new(),
    }
}

/// The value of a measurement that must be one.
fn known<T>(m: Measured<T>) -> T {
    match m {
        Measured::Value(v) => v,
        Measured::Not(why) => panic!("not measured: {}", why.as_str()),
    }
}

/// The answer for `run` in the newest two landings.
fn of_two(f: &mut Fake, run: u64, without: &[&str]) -> RunView {
    let l = ask_last(f, 2, without);
    let mut all = l.landings.into_iter().flat_map(|v| v.runs);
    known(all.find(|(r, _)| *r == run).unwrap().1)
}

fn secs(t: Micros) -> i64 {
    (t + S / 2) / S
}

#[test]
fn run_11693_reads_as_the_table_made_by_hand() {
    let w = ask(&mut server(&[]), &texts(&[]), 11693, &[]).unwrap();
    let (length, moved, pieces) = known(w.landing.as_ref());
    assert_eq!((secs(*length), moved.map(secs)), (30 * 60 + 57, Some(29 * 60 + 54)));
    let pieces: Vec<(&str, i64)> = pieces.iter().map(|p| (p.name.as_str(), secs(p.time))).collect();
    assert_eq!(
        pieces,
        [
            ("local checks", 210),
            ("run 11692 (failed-only round)", 365),
            ("dispatch", 12),
            ("run 11693", 1161),
            ("after the run", 109),
            ("of it clean-up", 58)
        ]
    );
    let chain: Vec<(&str, i64, i64)> = w.chain.iter().map(|c| (c.name.as_str(), secs(c.time), secs(c.waited))).collect();
    assert_eq!(
        chain,
        [
            ("plan (affected projects)", 41, 0),
            ("paddock-dev (windows-latest)", 707, 0),
            ("bundle workbench-demo (windows-latest)", 397, 714)
        ]
    );
    assert_eq!(w.chain[2].cause, "waited for a slot, freed by paddock-dev (windows-latest)");
    assert_eq!((secs(w.gain_without_wait), w.held.len()), (161, 0));
    assert!(
        w.repeated
            .iter()
            .any(|r| r.starts_with("crate (windows-latest) (4m10s in run 11692")),
        "{:?}",
        w.repeated
    );
    // The kinds of work on the chain: 58, 18 and 12 per cent by hand.
    let total = |kind: &str| {
        w.chain
            .iter()
            .map(|c| known(c.phases.as_ref()).get(kind).copied().unwrap_or(0))
            .sum::<Micros>()
    };
    let all: Micros = w.chain.iter().map(|c| c.time).sum();
    for (kind, by_hand) in [("compile", 58), ("setup", 18), ("test", 12)] {
        let got = total(kind) * 100 / all;
        assert!((got - by_hand).abs() <= 3, "{kind}: {got} %, by hand {by_hand} %");
    }
    // The last steps keep records; what a job does after its last step is work of no kind.
    assert_eq!(
        (total("records") * 100 / all, total(crate::runs::worklog::REST) * 100 / all),
        (3, 5)
    );
    let text = why_text(&w);
    for says in [
        "main moved at 29m54s",
        "waited 11m54s for a slot",
        "2m41s earlier",
        "slots held meanwhile: no job of another run on that machine in the ",
    ] {
        assert!(text.contains(says), "{says} in\n{text}");
    }
    assert_eq!(why_json(&w)["chain"][2]["waitedMicros"], 714 * S);
}

#[test]
fn a_slot_held_by_a_neighbour_is_named_and_a_neighbour_that_was_not_read_is_not_guessed() {
    let w = ask(&mut server(&[]), &texts(&[]), 11687, &[]).unwrap();
    assert!(w.held.iter().any(|h| h.ends_with("of run 11686")), "{:?}", w.held);
    // Its logs are not in the recording.
    assert!(w.chain.iter().all(|c| matches!(c.phases, Measured::Not(_))));
    assert!(why_text(&w).contains("not measured: the server has no log of it"));
    assert!(w.run.groups[0].gaps.len() > 3 && matches!(w.run.groups[0].trusted, Measured::Not(_)));

    let alone = ask(&mut server(&[11686]), &texts(&[]), 11687, &[]).unwrap();
    assert!(alone.held.is_empty());
    let causes = |w: &Why| w.chain.iter().map(|c| c.cause.clone()).collect::<Vec<_>>().join("; ");
    let (with, without) = (causes(&w), causes(&alone));
    assert!(with.contains("freed by") && !with.contains("not measured"), "{with}");
    assert_eq!(
        without.contains("not measured"),
        with.contains("of run 11686"),
        "{with} | {without}"
    );
}

/// The job that makes a run's page is none of that run's own jobs, however it ended. The slot it held was held: a job of another run waited for it.
#[test]
fn the_job_that_makes_a_page_counts_for_no_run_and_its_slot_is_seen() {
    const RUN: u64 = 11687;
    let end = |j: &Value| j["completed_at"].as_str().unwrap_or_default().to_string();
    let with = |of: u64, conclusion: &str| {
        server_with(&[], |jobs| {
            let mut page = jobs.iter().filter(|j| j["run_id"] == of).max_by_key(|j| end(j)).unwrap().clone();
            page["id"] = json!(999_999);
            page["name"] = json!("run page");
            page["conclusion"] = json!(conclusion);
            page["started_at"] = page["completed_at"].clone();
            jobs.push(page);
        })
    };
    let read = |f: &mut Fake| why_json(&ask(f, &texts(&[]), RUN, &[]).unwrap()).to_string();
    let without = read(&mut server(&[]));
    for conclusion in ["success", "failure"] {
        assert_eq!(
            read(&mut with(RUN, conclusion)),
            without,
            "its own page's job ended with {conclusion}"
        );
    }
    // The neighbour's job that freed the slot is now the one that made its page.
    let holder = |w: &Why| w.held.iter().find(|h| h.ends_with("of run 11686")).cloned();
    let before = holder(&ask(&mut server(&[]), &texts(&[]), RUN, &[]).unwrap()).unwrap();
    let name = before.strip_suffix(" of run 11686").unwrap().to_string();
    let mut f = server_with(&[], |jobs| {
        for j in jobs.iter_mut().filter(|j| j["run_id"] == 11686 && j["name"] == name.as_str()) {
            j["name"] = json!("run page");
        }
    });
    let held = ask(&mut f, &texts(&[]), RUN, &[]).unwrap().held;
    assert!(held.contains(&"run page of run 11686".to_string()), "{before} -> {held:?}");
}

#[test]
fn a_run_without_a_landing_file_or_a_workflow_is_not_measured() {
    let none = ask(&mut server(&[]), &texts(&["land-"]), 11693, &[]).unwrap();
    assert!(matches!(none.landing, Measured::Not(_)) && none.repeated.is_empty());
    assert!(why_text(&none).contains("landing of run 11693: not measured: no kept landing event file"));
    let mut f = server(&[]);
    f.remove_json(&format!(
        "{API}/raw/.gitea/workflows/ci.yml?ref=3897f769068481bf912d2174891c08f9cc612182"
    ));
    let e = ask(&mut f, &texts(&[]), 11693, &[]).unwrap_err();
    assert!(e.contains("ci.yml cannot be read"), "{e}");
    assert!(ask(&mut server(&[]), &texts(&[]), 11694, &[]).unwrap_err().contains("no run 11694"));
}

#[test]
fn the_savings_of_a_landing_count_its_red_run_and_its_logs() {
    let l = ask_last(&mut server(&[]), 2, &[]);
    let v = &l.landings[1];
    let runs: Vec<RunView> = v.runs.iter().map(|(_, r)| known(r.clone())).collect();
    let red: Vec<(u64, bool)> = runs.iter().map(|r| (r.run, r.first_red.is_some())).collect();
    assert_eq!(
        red,
        [(11672, true), (11692, false), (11693, false)],
        "the red run of the earlier start is this landing's"
    );
    assert_eq!((v.run, l.landings[0].run), (Some(11693), Some(11687)));
    let (red, green) = (&runs[0], &runs[2]);
    // Its red job was the last to end, so a stop there saves nothing and cuts nothing.
    assert_eq!(red.first_red.as_deref(), Some("crate (windows-latest)"));
    assert_eq!((&red.stop_at_red, red.hidden_reds.len()), (&Measured::Value(0), 0));
    assert_eq!(green.stop_at_red, Measured::Value(0));
    // What failed must run: no cache takes the red job away, and it set the run's length.
    assert_eq!(red.groups[2].whole.as_seen, 0);
    // The Windows leg's log has 47 trusted packages; the other legs' logs are not here.
    let names: Vec<&str> = green.groups.iter().map(|g| g.group.as_str()).collect();
    assert_eq!(names, ["crates", "dev tool", "crates + dev tool"]);
    assert_eq!(green.groups[0].gaps.len(), 4, "{:?}", green.groups[0].gaps);
    assert!(green.replay_off.abs() < 30 * S, "{}", green.replay_off);
    let text = last_text(&l);
    assert!(text.contains("counted above: 1 of 4: 11672 (crate (windows-latest)"), "{text}");
    assert_eq!(last_json(&l)["landings"][1]["runs"][0]["run"], 11672);
}

/// The cell of the line that begins with `line` in the column whose title begins with `title`.
fn cell(text: &str, line: &str, title: &str) -> String {
    let cells = |l: &str| l.split('|').map(|c| c.trim().to_string()).collect::<Vec<_>>();
    let head = cells(text.lines().find(|l| l.starts_with("| landing |")).unwrap());
    let at = head.iter().position(|t| t.starts_with(title)).unwrap();
    cells(text.lines().find(|l| l.starts_with(line)).unwrap())[at].clone()
}

#[test]
fn what_was_not_measured_is_a_gap_in_every_number_and_never_a_zero() {
    // A log without its count: that column has a gap, the others do not.
    let text = last_text(&ask_last(&mut server(&[]), 2, &[]));
    for line in [
        "| fix/ipc-slow-start-timeout",
        "| fix/slots-no-clock-bounds",
        "| **mean**",
        "| **median**",
        "| **most**",
    ] {
        assert_eq!(cell(&text, line, "dev tool: trusted today"), "not measured", "{line}");
        assert!(!cell(&text, line, "dev tool: whole job").contains("measured"), "{line}");
    }
    let one = why_text(&ask(&mut server(&[]), &texts(&[]), 11693, &[]).unwrap());
    assert!(one.contains("trusted today not measured"), "{one}");

    // A run the server no longer has: its landing has no number at all, and stays out of the mean.
    let l = ask_last(&mut server(&[11687]), 2, &[]);
    let text = last_text(&l);
    for title in [
        "CI",
        "replay off",
        "crates: whole job",
        "crates + dev tool: whole",
        "stop at the first red",
    ] {
        assert_eq!(cell(&text, "| fix/slots-no-clock-bounds", title), "not measured", "{title}");
    }
    let mean = cell(&text, "| **mean**", "crates: whole job");
    let other = cell(&text, "| fix/ipc-slow-start-timeout", "crates: whole job");
    assert_eq!(mean, format!("{} (1 of 2 measured)", other.trim_end_matches('?')));
    assert!(
        text.contains("not measured, so fix/slots-no-clock-bounds is in no mean: run 11687: the server's list has no such run"),
        "{text}"
    );
    assert!(last_json(&l)["landings"][0]["runs"][0]["notMeasured"].is_string());
}

#[test]
fn a_landing_without_a_run_of_the_workflow_is_no_zero() {
    let mut l = ask_last(&mut server(&[]), 2, &[]);
    let before = cell(&last_text(&l), "| fix/ipc-slow-start-timeout", "crates: whole job");
    l.landings[0].runs.clear();
    let text = last_text(&l);
    for title in ["CI", "replay off", "crates: whole job", "stop at the first red"] {
        assert_eq!(cell(&text, "| fix/slots-no-clock-bounds", title), "not measured", "{title}");
    }
    assert_eq!(
        cell(&text, "| **mean**", "crates: whole job"),
        format!("{before} (1 of 2 measured)")
    );
    let why = format!("so fix/slots-no-clock-bounds is in no mean: no run of {}", settings().workflow);
    assert!(text.contains(&why), "{text}");
}

#[test]
fn a_stop_at_the_first_red_pays_for_the_jobs_it_cuts_in_the_next_run() {
    // Run 11672 again, but the dev tool on macOS is red after six minutes. A stop there cuts the crates on Windows, which were red too.
    let early = |jobs: &mut Vec<Value>| {
        let of = |j: &&mut Value| j["run_id"] == 11672 && j["name"] == "paddock-dev (macos-latest)";
        jobs.iter_mut().find(of).unwrap()["conclusion"] = json!("failure");
    };
    let r = of_two(&mut server_with(&[], early), 11672, &[]);
    assert_eq!(r.first_red.as_deref(), Some("paddock-dev (macos-latest)"));
    assert_eq!(r.hidden_reds, ["crate (windows-latest)"]);
    // The failed-only round after it, 11692, did less than what is cut here, so a stop saves less than the time the run went on after the red job.
    let ends = |red: bool| {
        let all: Vec<Value> = serde_json::from_str(&read("jobs.json")).unwrap();
        let of = |j: &&Value| j["run_id"] == 11672 && j["runner_name"].is_string() && (!red || j["name"] == "paddock-dev (macos-latest)");
        let ms = |j: &Value| crate::rfc3339::parse_ms(j["completed_at"].as_str()?);
        all.iter().filter(of).filter_map(ms).fold(0.0, f64::max)
    };
    let (saved, went_on) = (known(r.stop_at_red.clone()), ((ends(false) - ends(true)) * 1000.0) as Micros);
    assert!(saved < went_on - 60 * S, "{} of {}", secs(saved), secs(went_on));
    let text = last_text(&ask_last(&mut server_with(&[], early), 2, &[]));
    assert!(
        cell(&text, "| fix/ipc-slow-start-timeout", "stop at the first red").starts_with("at most "),
        "{text}"
    );
    assert!(
        text.contains("saved at most, for crate (windows-latest) would have been found only in the next round"),
        "{text}"
    );

    // Had 11692 been a full run, today's failed-only round would still come before it: it is rebuilt, and the stop does not count as free.
    // Here the crates on Windows were green, so only a stop makes the round do them.
    let full = |jobs: &mut Vec<Value>| {
        early(jobs);
        let of = |j: &&mut Value| j["run_id"] == 11672 && j["name"] == "crate (windows-latest)";
        jobs.iter_mut().find(of).unwrap()["conclusion"] = json!("success");
        let again: Vec<Value> = jobs.iter().filter(|j| j["run_id"] == 11672).cloned().collect();
        jobs.retain(|j| j["run_id"] != 11692);
        jobs.extend(again.into_iter().map(|mut j| {
            j["id"] = json!(j["id"].as_u64().unwrap() + 1_000_000);
            j["run_id"] = json!(11692);
            j["conclusion"] = json!("success");
            j
        }));
    };
    let r2 = of_two(&mut server_with(&[], full), 11672, &[]);
    assert!(r2.round_rebuilt && !r.round_rebuilt);
    assert!(known(r2.stop_at_red.clone()) < went_on - 60 * S, "{r2:?}");
    assert!(last_text(&ask_last(&mut server_with(&[], full), 2, &[])).contains(", round rebuilt)"));

    // Without that round nobody knows the cost.
    let lost = of_two(&mut server_with(&[11692], early), 11672, &[]);
    assert!(
        matches!(&lost.stop_at_red, Measured::Not(why) if why.as_str().contains("run 11692, which does the cut jobs")),
        "{lost:?}"
    );
}

#[test]
fn an_attempt_counts_a_job_again_only_when_it_ran_again() {
    let mut f = server_with_attempts();
    let day = |t: &str| (crate::rfc3339::parse_ms(t).unwrap() * 1000.0) as Micros;
    let listed = Client::new(&mut f, SERVER, "example/paddock", "t")
        .jobs_between(day("2026-12-22T20:00:00Z"), day("2026-12-23T00:00:00Z"))
        .unwrap();
    let of_nightly = |attempt| listed.iter().filter(|j| j.run == 11736 && j.attempt == attempt).count();
    assert_eq!(of_nightly(1), of_nightly(2), "every job is listed twice");
    let ran: Vec<_> = executions(&listed).into_iter().filter(|(j, _)| j.run == 11736).collect();
    assert_eq!(ran.len(), of_nightly(1) + 1);
    let past: Vec<_> = ran
        .iter()
        .filter(|(_, past)| *past)
        .map(|(j, _)| (&*j.times.name, &*j.times.conclusion))
        .collect();
    assert_eq!(past, [("reference apps (shard 2/2)", "failure")]);
    let again: Vec<_> = ran.iter().filter(|(j, _)| j.attempt == 2).map(|(j, _)| &*j.times.name).collect();
    assert_eq!(again, ["reference apps (shard 2/2)"]);

    // Its neighbour 11737: three slots on Windows, not six, and a replay that ends where the run did.
    let w = ask(&mut f, &texts(&[]), 11737, &[]).unwrap();
    let slots = w.machines.iter().find(|(n, _, _)| n == "runner-3").unwrap().2.clone();
    assert_eq!(slots, Measured::Value(3));
    assert!(w.run.replay_off.abs() < 15 * S, "{}", secs(w.run.replay_off));
    assert!(matches!(w.landing, Measured::Not(_)));

    // A neighbour's job that waited a quarter of an hour for a reason nobody reads: a replay that moved it to its creation would free its slot.
    let late = |jobs: &mut Vec<Value>| {
        let of = |j: &&mut Value| j["run_id"] == 11736 && j["name"] == "paddock-dev (windows-latest)";
        for j in jobs.iter_mut().filter(of) {
            j["started_at"] = json!("2026-12-22T21:49:10Z");
        }
    };
    let mut f = server_of(["jobs-attempts.json", "runs-attempts.json"], &[], late);
    let off = ask(&mut f, &texts(&[]), 11737, &[]).unwrap().run.replay_off;
    assert!(off.abs() < 15 * S, "{}", secs(off));
}

#[test]
fn a_freed_value_inside_the_replays_error_is_marked() {
    let mut l = ask_last(&mut server(&[]), 1, &[]);
    let title = "crates: whole job";
    let shown = |l: &Last| cell(&last_text(l), "| fix/ipc-slow-start-timeout", title);
    let before = shown(&l);
    let Measured::Value(last) = &mut l.landings[0].runs.last_mut().unwrap().1 else {
        panic!()
    };
    last.replay_off = -3_600 * S;
    assert!(
        !before.ends_with('?') && shown(&l) == format!("{before}?"),
        "{before} {}",
        shown(&l)
    );
}

#[test]
fn a_landing_file_that_was_not_read_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let good = r#"{"@t":"2026-12-20T10:00:03Z","Event":"run","Branch":"b","Run":1}"#;
    let torn = format!("{good}\n{{\"@t\"");
    std::fs::create_dir_all(dir.path().join("land-2").join("events.clef")).unwrap();
    for (name, text) in [("land-1", Some(good)), ("land-3", Some(torn.as_str())), ("land-dry", None)] {
        std::fs::create_dir(dir.path().join(name)).unwrap();
        if let Some(text) = text {
            std::fs::write(dir.path().join(name).join("events.clef"), text).unwrap();
        }
    }
    let read = landing_files(dir.path());
    assert_eq!((read.texts.len(), read.unread.len()), (2, 2));
    assert!(read.unread[0].starts_with("land-2: "), "{:?}", read.unread);
    assert_eq!(read.unread[1], "land-3: 1 of its lines");
    let mut l = ask_last(&mut server(&[]), 1, &[]);
    l.unread = read.unread;
    assert!(last_text(&l).contains("a landing may be missing here: 2: land-2: "));
    // Beside a landing that was found, too: the torn line may be its own.
    let files = LandingFiles {
        texts: texts(&[]),
        unread: vec!["land-3: 1 of its lines".into()],
    };
    let mut fake = server(&[]);
    let one = why(
        &mut Client::new(&mut fake, SERVER, "example/paddock", "t"),
        &settings(),
        &files,
        11687,
        &[],
    )
    .unwrap();
    assert!(matches!(one.landing, Measured::Value(_)), "{:?}", one.landing);
    assert!(why_text(&one).contains("it may have done more: landing files not read, or only in part: land-3: 1 of its lines"));
    assert_eq!(why_json(&one)["filesNotRead"][0], "land-3: 1 of its lines");
    assert_eq!(landing_files(&dir.path().join("none")).unread.len(), 1);
}

#[test]
fn a_green_job_that_skipped_the_record_step_saves_nothing_today_for_that_reason() {
    let step = settings().record_step;
    let workflow = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(settings().workflow)).unwrap();
    assert!(workflow.contains(&format!("name: {step}\n")), "{step}");
    let skipped = |jobs: &mut Vec<Value>| {
        let of = |j: &&mut Value| j["run_id"] == 11693 && j["name"].as_str().unwrap().starts_with("paddock-dev (");
        for j in jobs.iter_mut().filter(of) {
            j["steps"] = json!([{"name": step, "conclusion": "skipped"}]);
        }
    };
    let mut f = server_with(&[], skipped);
    let g = ask(&mut f, &texts(&[]), 11693, &[]).unwrap().run.groups[1].clone();
    assert_eq!((g.trusted, g.gaps.len()), (Measured::Value(Default::default()), 0));
    assert!(
        g.nothing.len() >= 4 && g.nothing.iter().all(|(_, why)| why.contains("skipped the step")),
        "{:?}",
        g.nothing
    );
}

#[test]
fn a_machine_has_the_slots_it_showed_in_the_time_of_the_run() {
    // Run 11672 ran hours before 11693. Five more of its Windows jobs at once say nothing about the slots 11693 had.
    let crowd = |jobs: &mut Vec<Value>| {
        let of = |j: &&Value| j["run_id"] == 11672 && j["name"] == "crate (windows-latest)";
        let one = jobs.iter().find(of).unwrap().clone();
        for n in 0..5 {
            let mut more = one.clone();
            more["id"] = json!(80_000 + n);
            jobs.push(more);
        }
    };
    let ask = |f: &mut Fake| last_json(&ask_last(f, 2, &[]))["landings"][1]["runs"][2].clone();
    let (before, after) = (ask(&mut server(&[])), ask(&mut server_with(&[], crowd)));
    assert_eq!(before["run"], 11693);
    assert_eq!(before, after);
}

#[test]
fn a_job_left_out_is_gone_from_the_baseline_too() {
    let (all, some) = (
        ask(&mut server(&[]), &texts(&[]), 11693, &[]).unwrap(),
        ask(&mut server(&[]), &texts(&[]), 11693, &["bundle"]).unwrap(),
    );
    let both = |w: &Why| w.run.groups[2].whole.as_seen;
    // Without the installers the two Windows test jobs end the run: without them too, a Linux job does.
    assert!(both(&some) > both(&all), "{} {}", both(&some), both(&all));
    // What the installers cost by themselves is said apart from it.
    assert_eq!((all.run.left_out.as_seen, secs(some.run.left_out.as_seen)), (0, 374));
    assert!(why_text(&some).contains("the jobs left out, alone: 6m14s") && !why_text(&all).contains("alone"));
    // Three slots in the time of this run, however many the machine has on another day.
    let slots: Vec<usize> = all.machines.iter().map(|(_, _, n)| known(n.clone())).collect();
    assert!(slots.contains(&3), "{slots:?}");
}

#[test]
fn a_landing_takes_the_runs_of_the_starts_before_it_and_the_rest_is_listed_apart() {
    let (landed, open) = landings(&texts(&[]));
    let of = |l: &Landing| (l.branch.clone(), l.all_runs().map(|(r, _)| *r).collect::<Vec<_>>());
    assert!(
        landed
            .iter()
            .map(of)
            .any(|l| l == ("fix/ipc-slow-start-timeout".into(), vec![11672, 11692, 11693]))
    );
    let (landed, open_without) = landings(&texts(&["085847"]));
    assert!(landed.iter().all(|l| l.branch != "fix/ipc-slow-start-timeout"));
    assert!(
        open_without.iter().any(|l| l.runs.iter().any(|(r, _)| *r == 11672))
            && open.iter().all(|l| l.runs.iter().all(|(r, _)| *r != 11672))
    );
}

#[test]
fn the_requests_grow_with_the_pages_and_the_test_jobs_never_with_the_runs() {
    let mut f = server(&[]);
    ask_last(&mut f, 2, &[]);
    let count = |part: &str| f.requested().iter().filter(|u| u.contains(part)).count();
    // Three pages of jobs (one of them read twice: it gives the length of the list), one of runs, twice.
    assert!(count("/actions/jobs?") <= 4 && count("/actions/runs?") <= 2, "{:?}", f.requested());
    assert_eq!(count("/actions/runs/"), 0, "no run is asked for by itself");
    assert_eq!(count("/raw/"), 3, "one workflow file for each commit");
    // Each run has at most five jobs of the crates and five of the dev tool.
    assert!(count("/logs") <= 4 * 10, "{}", count("/logs"));
}

#[test]
fn the_trusted_time_is_a_share_of_the_tests_and_never_of_a_failed_package() {
    let log = |lines: &[&str]| lines.iter().map(|l| (0, (*l).to_string())).collect::<Vec<_>>();
    let run = [
        "    Starting 4 tests across 4 binaries",
        "        PASS [   1.000s] (1/4) a x::one",
        "        PASS [   3.000s] (2/4) b::it x::two",
        "        SLOW [> 60.000s] (---/4) c x::three",
        "  TRY 1 FAIL [  10.000s] (3/4) c x::three",
        "        PASS [   6.000s] (4/4) d x::four",
        "     Summary [  15.000s] 4 tests run",
        "        PASS [   9.000s] (4/4) d x::four",
    ];
    let with = |last: &str| trusted_time(&log(&[&run[..], &[last]].concat()));
    let of = |least, most| {
        Ok(Trusted {
            least: least * S,
            most: most * S,
            why: None,
        })
    };
    // 20 s of tests in 15 s: a and b, or b and d. c failed: it is in the whole and in neither, and its 10 s stay.
    assert_eq!(with("test-cache shadow: matched 2, passed 2, findings 0"), of(3, 5));
    assert_eq!(with("test-cache shadow: matched 0, passed 0, findings 0"), of(0, 0));
    assert_eq!(
        with("test-cache shadow: matched 9, passed 9, findings 0"),
        of(5, 5),
        "no more than passed"
    );
    // Run 11672: a test hung in both its tries and set the length, so no more than 2 s could go.
    let hung = [
        "    Starting 3 tests across 3 binaries",
        "        PASS [   4.000s] (1/3) a x::one",
        "        PASS [   6.000s] (2/3) b::it x::two",
        "  TRY 1 TMT [  45.000s] (3/3) c::it x::three",
        "  TRY 2 TMT [  45.000s] (3/3) c::it x::three",
        "     Summary [  92.000s] 3 tests run",
        "test-cache shadow: matched 2, passed 2, findings 0",
    ];
    assert_eq!(trusted_time(&log(&hung)), of(2, 2));
    assert!(with("nothing of it").unwrap_err().contains("no count"));
    // Why nothing is trusted, when the log says it.
    let never = [
        "test-cache shadow: matched 0, passed 0, findings 0",
        "test-cache lookup: reused 0 of 1; ran because: never cached 1",
    ];
    let t = trusted_time(&log(&[&run[..], &never[..]].concat())).unwrap();
    assert_eq!((t.most, t.why.as_deref()), (0, Some("ran because: never cached 1")));
    assert!(trusted_time(&log(&["test-cache shadow: matched 3, passed 3, findings 0"])).is_err());
}

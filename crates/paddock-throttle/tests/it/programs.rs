//! The record of the programs a step ran (`paddock_throttle::programs`): the sample files read back as they were written, and every
//! broken form of them is refused or "not whole", with its reason. The samples are written by hand after the format's text; no
//! recorder existed when they were made.

use paddock_throttle::programs::read::*;
use paddock_throttle::programs::*;
use paddock_throttle::timefmt::{parse_rfc3339_micros, rfc3339_micros};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::path::Path;

const LINUX: &str = include_str!("../fixtures/programs/linux.clef");
const SECOND: &str = include_str!("../fixtures/programs/linux-second.clef");
const WINDOWS: &str = include_str!("../fixtures/programs/windows.clef");
const MACOS: &str = include_str!("../fixtures/programs/macos.clef");
const FACTS: &str = include_str!("../fixtures/programs/facts.clef");

fn id(text: &str) -> Id {
    Id::new(text).unwrap_or_else(|| panic!("{text}"))
}

/// The step of a file named by the ids of its first line that can be read.
fn read(text: &str) -> Result<StepRecord, String> {
    let first = text.lines().find_map(|l| Line::parse(l.as_bytes()).ok());
    let (trace, span) = first.map_or((id("t"), id("s")), |l| (l.place.trace, l.place.span));
    read_step(&trace, &span, text.as_bytes())
}

fn step(text: &str) -> StepRecord {
    read(text).expect("a record of this version")
}

/// Line `n` (from 0) of a sample with `change` made to its object.
fn changed(text: &str, n: usize, change: impl Fn(&mut serde_json::Map<String, Value>)) -> String {
    let mut v: Value = serde_json::from_str(text.lines().nth(n).unwrap()).unwrap();
    change(v.as_object_mut().unwrap());
    v.to_string()
}

fn refused(line: &str) -> Refusal {
    Line::parse(line.as_bytes()).expect_err(line)
}

#[test]
fn every_line_of_the_samples_reads_back_as_it_was_written() {
    for (name, text) in [
        ("linux", LINUX),
        ("second", SECOND),
        ("windows", WINDOWS),
        ("macos", MACOS),
    ] {
        for (n, l) in text.lines().enumerate() {
            let line =
                Line::parse(l.as_bytes()).unwrap_or_else(|e| panic!("{name} line {}: {e}", n + 1));
            let (want, got): (Value, Value) = (
                serde_json::from_str(l).unwrap(),
                serde_json::from_str(&line.text()).unwrap(),
            );
            assert_eq!(got, want, "{name} line {}", n + 1);
            assert_eq!(Line::parse(line.text().as_bytes()), Ok(line));
        }
        assert_eq!(step(text).why, None, "{name}");
    }
}

#[test]
fn a_step_is_read_from_its_file() {
    let of = |text| (step(text).lines.len(), step(text).dropped);
    assert_eq!((of(LINUX), of(SECOND)), ((8, 0), (3, 3)));
    let Event::ProgramEnd(e) = &step(WINDOWS).lines[4].event else {
        panic!("not an end")
    };
    assert_eq!(
        (e.left, e.outcome),
        (Left::Code(-1_073_741_819), Outcome::Failed)
    );
    let mac = step(MACOS);
    let Event::ProgramEnd(e) = &mac.lines[6].event else {
        panic!("not an end")
    };
    assert_eq!(
        (e.left, e.used.cpu_ms),
        (Left::Unread(Unread::StillRunning), Err(Unread::NotAllowed))
    );
}

#[test]
fn an_unknown_key_event_or_word_is_refused_by_name() {
    let key = changed(LINUX, 0, |o| {
        drop(o.insert("Args".into(), json!("--token x")))
    });
    assert_eq!(refused(&key), Refusal::UnknownKey("Args".into()));
    let event = changed(LINUX, 0, |o| {
        drop(o.insert("Event".into(), json!("program.paused")))
    });
    assert_eq!(refused(&event), Refusal::Event("program.paused".into()));
    let word = changed(LINUX, 7, |o| {
        drop(o.insert("Outcome".into(), json!("fine")))
    });
    assert_eq!(refused(&word), Refusal::Value("Outcome"));
    let gone = changed(LINUX, 7, |o| drop(o.remove("CpuMs")));
    assert_eq!(refused(&gone), Refusal::Missing("CpuMs"));
    for bad in [key, event] {
        let why = step(&LINUX.replacen(LINUX.lines().next().unwrap(), &bad, 1)).why;
        assert!(
            why.as_ref().unwrap().starts_with("line 1: unknown "),
            "{why:?}"
        );
    }
}

#[test]
fn another_version_refuses_the_whole_file_naming_both() {
    let two = changed(LINUX, 7, |o| {
        o.insert("V".into(), json!(2));
        // Version 2 may hold anything: the version is judged first.
        o.insert("New".into(), json!(true));
    });
    assert_eq!(refused(&two), Refusal::Version(2));
    let e = read(&LINUX.replacen(LINUX.lines().nth(7).unwrap(), &two, 1)).unwrap_err();
    assert!(
        e.contains("line 8") && e.contains("version 2") && e.contains("version 1"),
        "{e}"
    );
    let none = changed(LINUX, 0, |o| drop(o.remove("V")));
    assert_eq!(refused(&none), Refusal::Missing("V"));
}

#[test]
fn a_value_that_was_not_read_needs_its_reason_and_nothing_else_has_one() {
    let bare = changed(LINUX, 7, |o| drop(o.insert("CpuMs".into(), Value::Null)));
    assert_eq!(refused(&bare), Refusal::Value("CpuMs"));
    let own_words = changed(LINUX, 7, |o| {
        o.insert("CpuMs".into(), Value::Null);
        o.insert("CpuMsWhy".into(), json!("cannot open /home/someone"));
    });
    assert_eq!(refused(&own_words), Refusal::Value("CpuMs"));
    let both = changed(LINUX, 7, |o| {
        drop(o.insert("CpuMsWhy".into(), json!("not offered")))
    });
    assert_eq!(refused(&both), Refusal::UnknownKey("CpuMsWhy".into()));
}

#[test]
fn values_that_contradict_each_other_are_refused() {
    let cases = [
        (LINUX, 7, "Signal", json!(9), "ExitCode"),
        (LINUX, 7, "ExitCode", json!(101), "Outcome"),
        (SECOND, 2, "ExitCode", json!(0), "Outcome"),
        (LINUX, 6, "Outcome", json!("ok"), "Outcome"),
        (LINUX, 6, "Outcome", json!("failed"), "Outcome"),
        (LINUX, 6, "Outcome", json!("released"), "Outcome"),
        (LINUX, 6, "ExitCodeWhy", json!("still running"), "Outcome"),
        (LINUX, 7, "Outcome", json!("not known"), "Outcome"),
        (MACOS, 4, "Outcome", json!("ok"), "Outcome"),
        (MACOS, 6, "Outcome", json!("not known"), "Outcome"),
        (LINUX, 0, "Kind", json!("tests"), "Kind"),
        (LINUX, 7, "EndedBy", json!("judge"), "EndedBy"),
        (MACOS, 4, "Judged", json!("alive"), "Judged"),
        (MACOS, 4, "Judged", json!("waiting"), "Judged"),
        (SECOND, 1, "Stale", json!("file x"), "Stale"),
        (LINUX, 3, "Reason", json!("too old"), "Reason"),
        (LINUX, 4, "ReusedFrom", json!("ci-1"), "ReusedFrom"),
        (LINUX, 4, "Reason", Value::Null, "Reason"),
        (
            LINUX,
            5,
            "Answer",
            json!("503 for https://host/x"),
            "Answer",
        ),
    ];
    for (text, n, key, value, blamed) in cases {
        let line = changed(text, n, |o| drop(o.insert(key.into(), value.clone())));
        assert_eq!(refused(&line), Refusal::Value(blamed), "{key} = {value}");
    }
    // A wait for a lock is a finding of its own; only it never ends a program (the case above).
    let waiting = changed(LINUX, 7, |o| {
        drop(o.insert("Judged".into(), json!("waiting")))
    });
    let Event::StepEnd(e) = Line::parse(waiting.as_bytes()).unwrap().event else {
        panic!("not an end")
    };
    assert_eq!(e.judge.found, Ok(Judged::Waiting));
    let signal = changed(LINUX, 7, |o| {
        o.insert("ExitCode".into(), Value::Null);
        o.insert("Signal".into(), json!(9));
    });
    assert_eq!(
        refused(&signal),
        Refusal::Value("Outcome"),
        "ok with a signal"
    );
    let released = changed(LINUX, 7, |o| {
        o.insert("ExitCode".into(), Value::Null);
        o.insert("ExitCodeWhy".into(), json!("still running"));
        o.insert("Outcome".into(), json!("released"));
    });
    assert_eq!(
        refused(&released),
        Refusal::Value("Outcome"),
        "a step's own command is never released"
    );
}

#[test]
fn a_program_is_named_only_when_the_settings_list_it() {
    let listed = |n: &str| n == "cargo" || n == "a/b";
    let name = |file: &str| Program::of(file, listed).as_str().to_string();
    assert_eq!(
        (name("cargo"), name("Cargo.EXE")),
        ("cargo".into(), "cargo".into())
    );
    for foreign in [
        "private-app",
        "a/b",
        "/usr/bin/cargo",
        "C:\\tools\\cargo.exe",
        "",
    ] {
        assert_eq!(name(foreign), OTHER, "{foreign}");
    }
    for form in ["/usr/bin/cargo", "cargo test", "Cargo", ""] {
        let line = changed(LINUX, 0, |o| drop(o.insert("Program".into(), json!(form))));
        assert_eq!(refused(&line), Refusal::Value("Program"), "{form}");
    }
}

#[test]
fn a_service_has_a_plain_name_and_never_an_address_or_a_token() {
    let token = "a94a8fe5ccb19ba61c4c0873d391e987982fbbd3";
    for bad in [
        "192.0.2.7",
        "host.example",
        "https://host",
        token,
        "Registry",
        "s3--x",
        "-s3",
        "3s",
        "",
    ] {
        assert_eq!(Slug::new(bad), None, "{bad}");
        for (n, key) in [(5, "Service"), (3, "KeyKind")] {
            let line = changed(LINUX, n, |o| drop(o.insert(key.into(), json!(bad))));
            assert_eq!(refused(&line), Refusal::Value(key), "{bad}");
        }
    }
    assert!(Slug::new("package-registry").is_some() && Slug::new("s3-store").is_some());
    assert_eq!(Key::new("Cargo.toml"), None);
}

#[test]
fn a_title_keeps_its_words_and_puts_a_mark_for_a_path_an_address_or_a_setting() {
    for good in [
        "Tests with the optional features off",
        "crate (ubuntu-latest, 1/3)",
        "Clippy (workspace, every feature)",
        "Test cache: record",
        "Größe",
    ] {
        assert_eq!(Title::given(Some(good)).as_str(), good);
    }
    let token = "a94a8fe5ccb19ba61c4c0873d391e987982fbbd3";
    for (bad, want) in [
        ("Build ./dev", "Build ?"),
        ("Run ./.gitea/actions/setup-rust", "Run ?"),
        ("cat /etc/hosts now", "cat ? now"),
        ("to host.example", "to ?"),
        ("ask 192.0.2.7", "ask ?"),
        ("TOKEN=abc", UNNAMED),
        ("C:\\tools", UNNAMED),
        ("echo $HOME", "echo ?"),
        ("two\nlines", "two lines"),
        (token, UNNAMED),
        ("", UNNAMED),
        // No mark of a command: only the caller can keep it out, and the contract says so.
        ("npm run build", "npm run build"),
    ] {
        let title = Title::given(Some(bad));
        assert_eq!(title.as_str(), want, "{bad}");
        assert_eq!(Title::given(Some(want)), title, "a title given again stays");
        assert_eq!(Title::new(want), Some(title));
        if bad != want {
            let line = changed(LINUX, 0, |o| drop(o.insert("Step".into(), json!(bad))));
            assert_eq!(refused(&line), Refusal::Value("Step"), "{bad}");
        }
    }
    assert_eq!(Title::given(None).as_str(), UNNAMED);
    let long = Title::given(Some(&"word ".repeat(90)));
    assert!(long.as_str().ends_with("word ?") && Title::new(long.as_str()) == Some(long.clone()));
    assert!((190..=200).contains(&long.as_str().len()));
}

#[test]
fn an_id_is_a_plain_name_of_a_folder_and_a_file() {
    let (trace, span) = (id("ci-12001-1-crates"), id("4100-1766484000000250-1"));
    let file = file_of(Path::new("records"), &trace, &span);
    let want = [
        "records",
        "ci-12001-1-crates",
        "programs-4100-1766484000000250-1.clef",
    ];
    assert_eq!(file.iter().collect::<Vec<_>>(), want);
    for bad in [".", "..", "a.", ".a", "-a", "a/b", "a\\b", "c:", ""] {
        assert_eq!(Id::new(bad), None, "{bad}");
        let line = changed(LINUX, 0, |o| drop(o.insert("TraceId".into(), json!(bad))));
        assert_eq!(refused(&line), Refusal::Value("TraceId"), "{bad}");
    }
}

/// The sample with the lines of `at` replaced, taken out (`None`) or, in `after`, followed by another line.
fn edited(at: usize, line: Option<String>, after: Option<String>) -> String {
    let mut out: Vec<String> = LINUX.lines().map(str::to_string).collect();
    out.splice(at..=at, line.into_iter().chain(after));
    out.join("\n") + "\n"
}

/// `line` of the sample's first step with its `record.end` counting `n` lines.
fn counting(text: &str, n: u64) -> String {
    let end = LINUX.lines().nth(8).unwrap();
    text.replacen(
        end,
        &changed(LINUX, 8, |o| drop(o.insert("Lines".into(), json!(n)))),
        1,
    )
}

#[test]
fn a_step_is_whole_only_with_one_end_and_nothing_of_another_step() {
    let line = |n: usize| LINUX.lines().nth(n).unwrap().to_string();
    let with = |n: usize, key: &str, value: Value| {
        changed(LINUX, n, |o| drop(o.insert(key.into(), value.clone())))
    };
    let other = |n: usize, key: &str, value: Value| edited(n, Some(with(n, key, value)), None);
    let cases = [
        (
            "no end",
            counting(&edited(7, None, None), 7),
            "no `step.end`",
        ),
        (
            "two ends",
            counting(&edited(7, Some(line(7)), Some(line(7))), 9),
            "after `step.end`",
        ),
        (
            "a line after the end",
            counting(&edited(7, Some(line(7)), Some(line(2))), 9),
            "after `step.end`",
        ),
        (
            "two starts",
            counting(&edited(0, Some(line(0)), Some(line(0))), 9),
            "second `step.start`",
        ),
        (
            "a line after all",
            edited(8, Some(line(8)), Some(line(2))),
            "after `record.end`",
        ),
        (
            "another run",
            other(2, "TraceId", json!("ci-11999-1-ui")),
            "line 3: `TraceId`",
        ),
        (
            "another step",
            other(2, "Step", json!("Lint")),
            "line 3: `Step`",
        ),
        ("another job", other(1, "Job", json!("ui")), "line 2: `Job`"),
        (
            "another span",
            other(2, "SpanId", json!("s2")),
            "line 3: `SpanId`",
        ),
        (
            "a program in the step's span",
            other(1, "SpanId", json!("s1")),
            "line 2: `SpanId`",
        ),
        (
            "another parent",
            other(3, "ParentSpanId", json!("p")),
            "line 4: `ParentSpanId`",
        ),
        (
            "another step's record.end",
            other(8, "SpanId", json!("s2")),
            "line 9: `SpanId`",
        ),
        (
            "a start from nowhere",
            edited(0, Some(line(2)), None),
            "not begin with `step.start`",
        ),
        (
            "a start alone",
            counting(&edited(6, None, None), 7),
            "s1.1 has no end",
        ),
        (
            "an end alone",
            counting(&edited(1, None, None), 7),
            "s1.1 ends without a start",
        ),
        (
            "a program ends twice",
            counting(&edited(6, Some(line(6)), Some(line(6))), 9),
            "s1.1 ends twice",
        ),
        (
            "a program starts twice",
            counting(&edited(1, Some(line(1)), Some(line(1))), 9),
            "s1.1 starts twice",
        ),
        (
            "an end below another",
            other(6, "ParentSpanId", json!("s9")),
            "s1.1 has another parent",
        ),
    ];
    for (name, text, says) in cases {
        let why = step(&text).why.unwrap_or_else(|| panic!("{name}: whole"));
        assert!(why.contains(says), "{name}: {why}");
    }
}

#[test]
fn a_file_belongs_to_the_run_and_the_step_in_its_name() {
    let (trace, span) = (id("ci-12001-1-crates"), id("s1"));
    let why = |t: &Id, s: &Id| read_step(t, s, LINUX.as_bytes()).unwrap().why;
    assert_eq!(why(&trace, &span), None);
    assert!(why(&id("ci-1"), &span).unwrap().contains("`TraceId`"));
    assert!(why(&trace, &id("s2")).unwrap().contains("`SpanId`"));
}

/// Puts `text` where a launcher would, with its run, span and parent changed.
fn put(folder: &Path, text: &str, (trace, span, parent): (&str, &str, Option<&str>)) {
    let all: String = text
        .lines()
        .map(|l| {
            let mut l = Line::parse(l.as_bytes()).unwrap();
            let program = matches!(l.event, Event::ProgramStart(_) | Event::ProgramEnd(_));
            l.place.trace = id(trace);
            if program {
                l.place.parent = Some(id(span));
            } else {
                (l.place.span, l.place.parent) = (id(span), parent.map(id));
            }
            l.text() + "\n"
        })
        .collect();
    let file = file_of(folder, &id(trace), &id(span));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, all).unwrap();
}

#[test]
fn a_run_is_read_from_the_files_of_its_launchers_and_no_other_run() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path();
    // One launcher inside another, one beside them, and what an earlier job left.
    put(at, LINUX, ("ci-2-1-crates", "a", None));
    put(at, LINUX, ("ci-2-1-crates", "a-in", Some("a")));
    put(at, SECOND, ("ci-2-1-crates", "b", None));
    put(at, LINUX, ("ci-1-1-crates", "old", None));
    let run = read_folder(at, &id("ci-2-1-crates")).unwrap();
    let spans: Vec<&str> = run
        .steps
        .iter()
        .map(|s| s.place().unwrap().span.as_str())
        .collect();
    assert_eq!((spans, &run.refused[..]), (vec!["a", "a-in", "b"], &[][..]));
    assert!(run.steps.iter().all(StepRecord::whole));
    // Both launchers of the nested pair saw the program `s1.1`: the inner one has it, and it is counted once.
    let programs = run.programs();
    assert_eq!(programs.len(), 1);
    assert_eq!(
        (
            programs[0].step.span.as_str(),
            programs[0].place.span.as_str()
        ),
        ("a-in", "s1.1")
    );

    // The inner record is cut: the outer one still knows the program.
    let inner = file_of(at, &id("ci-2-1-crates"), &id("a-in"));
    let text = std::fs::read_to_string(&inner).unwrap();
    std::fs::write(&inner, &text[..text.len() / 2]).unwrap();
    let run = read_folder(at, &id("ci-2-1-crates")).unwrap();
    assert_eq!(run.programs()[0].step.span.as_str(), "a");

    assert!(
        read_folder(at, &id("ci-3-1-crates"))
            .unwrap_err()
            .contains("no record")
    );
}

#[test]
fn a_bad_file_of_a_run_is_named_and_hides_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path();
    let trace = id("ci-2-1-crates");
    put(at, LINUX, ("ci-2-1-crates", "a", None));
    let file = |span: &str| file_of(at, &trace, &id(span));
    std::fs::write(file("empty"), "").unwrap();
    std::fs::write(file("large"), vec![b' '; MAX_BYTES + 1]).unwrap();
    std::fs::write(file("newer"), LINUX.replace("\"V\":1", "\"V\":2")).unwrap();
    std::fs::create_dir(file("folder")).unwrap();
    let folder = at.join("ci-2-1-crates");
    std::fs::write(folder.join("programs-..clef"), LINUX).unwrap();
    std::fs::write(folder.join("facts-a.clef"), FACTS).unwrap();
    let run = read_folder(at, &trace).unwrap();
    assert!(run.steps.len() == 1 && run.steps[0].whole());
    let mut refused = run.refused;
    refused.sort();
    for (got, says) in refused.iter().zip([
        "empty: ",
        "folder: not a file",
        "large: ",
        "newer: line 1: ",
        "no usable span",
    ]) {
        assert!(got.contains(says), "{refused:?}");
    }
    assert_eq!(refused.len(), 5, "{refused:?}");

    for n in 0..MAX_FILES {
        put(at, SECOND, ("ci-9-1-crates", &format!("s{n:04}"), None));
    }
    let full = || read_folder(at, &id("ci-9-1-crates")).unwrap();
    assert_eq!((full().steps.len(), full().refused.len()), (MAX_FILES, 0));
    put(at, SECOND, ("ci-9-1-crates", "s9998", None));
    put(at, SECOND, ("ci-9-1-crates", "s9999", None));
    assert_eq!(full().steps.len(), MAX_FILES);
    assert!(
        full().refused[0].starts_with("2 of 258 files are past"),
        "{:?}",
        full().refused
    );
}

/// The lines a launcher has written: the ones [`Room`] took.
#[derive(Default)]
struct Written {
    room: Room,
    file: String,
}

impl Written {
    fn put(&mut self, line: &Line) -> bool {
        let text = line.text();
        let taken = self.room.takes(line, &text);
        if taken {
            self.file += &(text + "\n");
        }
        taken
    }

    /// Line `n` of the sample, for program `span` when it is given.
    fn line(n: usize, span: Option<&str>) -> Line {
        let mut l = Line::parse(LINUX.lines().nth(n).unwrap().as_bytes()).unwrap();
        if let Some(s) = span {
            l.place.span = id(s);
        }
        l
    }

    fn read_back(mut self) -> StepRecord {
        assert!(
            self.put(&Written::line(7, None)),
            "step.end always has room"
        );
        let end = Line {
            event: self.room.end(),
            ..Written::line(8, None)
        };
        assert!(self.put(&end), "record.end always has room");
        assert!(self.file.len() <= MAX_BYTES, "{}", self.file.len());
        let s = step(&self.file);
        assert_eq!(s.why, None);
        s
    }
}

const START: usize = 1;
const SAMPLE: usize = 2;
const FACT: usize = 3;
const END: usize = 6;

#[test]
fn the_first_program_ends_last_after_thousands_and_its_end_is_there() {
    let mut w = Written::default();
    assert!(w.put(&Written::line(0, None)) && w.put(&Written::line(START, Some("first"))));
    let mut offered = 2;
    for n in 0..3324 {
        let span = format!("p{n}");
        let started = w.put(&Written::line(START, Some(&span)));
        assert_eq!(
            w.put(&Written::line(END, Some(&span))),
            started,
            "{span}: an end goes with its start"
        );
        offered += 2;
    }
    assert_eq!(w.room.open().map(Id::as_str).collect::<Vec<_>>(), ["first"]);
    assert!(
        w.put(&Written::line(END, Some("first"))),
        "the first program ends last"
    );
    let s = w.read_back();
    let kept = s.lines.len() as u64;
    assert!(
        kept > 2_500 && s.dropped > 0,
        "{kept} lines, {} left out",
        s.dropped
    );
    assert_eq!(
        kept + s.dropped,
        offered + 2,
        "every line is one of the two"
    );
    assert_eq!(
        RunRecord {
            steps: vec![s],
            refused: vec![]
        }
        .programs()
        .iter()
        .filter(|p| p.place.span == id("first"))
        .count(),
        1
    );
}

#[test]
fn programs_that_all_run_at_once_keep_room_for_every_end() {
    let mut w = Written::default();
    w.put(&Written::line(0, None));
    let started: Vec<String> = (0..5_000)
        .map(|n| format!("p{n}"))
        .filter(|s| w.put(&Written::line(START, Some(s))))
        .collect();
    assert!(started.len() > 500, "{}", started.len());
    for s in &started {
        assert!(w.put(&Written::line(END, Some(s))), "{s}");
    }
    assert!(
        !w.put(&Written::line(END, Some("p4999"))),
        "its start was left out"
    );
    w.read_back();
}

#[test]
fn full_samples_or_programs_leave_room_for_a_fact_and_a_fact_for_them() {
    let kinds = [START, SAMPLE, FACT];
    for full in kinds {
        let mut w = Written::default();
        w.put(&Written::line(0, None));
        let mut n = 0;
        let mut next = |w: &mut Written, kind| {
            n += 1;
            let span = format!("p{n}");
            let started = w.put(&Written::line(kind, (kind == START).then_some(&span)));
            started && (kind != START || w.put(&Written::line(END, Some(&span))))
        };
        let filled = (0..20_000).any(|_| !next(&mut w, full));
        assert!(filled, "the share of line {full} has no end");
        for other in kinds.into_iter().filter(|k| *k != full) {
            assert!(
                next(&mut w, other),
                "line {other} after a full share of line {full}"
            );
        }
        assert!(
            full != SAMPLE || w.file.lines().count() > 720,
            "an hour of samples, one every 5 s"
        );
        w.room.lost(4);
        assert_eq!(
            w.read_back().dropped,
            5,
            "one line did not fit, four facts were refused"
        );
    }
}

#[test]
fn the_longest_line_is_shorter_than_a_line_may_be() {
    let end = changed(MACOS, 6, |o| {
        for key in ["Job", "Step"] {
            o.insert(key.into(), json!(vec!["\u{20000}".repeat(24); 8].join(" ")));
        }
        for key in ["TraceId", "SpanId", "ParentSpanId"] {
            o.insert(key.into(), json!("i".repeat(128)));
        }
        for key in [
            "DurationMs",
            "Looks",
            "LooksNotMeasured",
            "JudgeDue",
            "JudgeLooks",
            "JudgeNotMeasured",
        ] {
            o.insert(key.into(), json!(u64::MAX));
        }
    });
    assert!(
        Line::parse(end.as_bytes()).is_ok() && end.len() < MAX_LINE,
        "{}",
        end.len()
    );
}

#[test]
fn an_end_is_never_longer_than_the_room_its_start_kept() {
    let mut place = Written::line(START, None);
    place.place.step = Title::new(&vec!["\u{20000}".repeat(24); 8].join(" ")).unwrap();
    let start = place.text().len();
    for reading in [Ok(u64::MAX), Err(Unread::Gone)] {
        let used = Used {
            cpu_ms: reading,
            idle_ms: reading,
            peak_bytes: reading,
            read_bytes: reading,
            written_bytes: reading,
            output_bytes: reading,
            longest_quiet_ms: reading,
            last_sign: Err(Unread::Gone),
        };
        let judge = Judge {
            found: Err(Unread::Gone),
            due: u64::MAX,
            looks: u64::MAX,
            not_measured: u64::MAX,
        };
        let looks = Looks {
            taken: u64::MAX,
            not_measured: u64::MAX,
        };
        let end = End {
            left: Left::Unread(Unread::Gone),
            outcome: Outcome::SteppedDown,
            duration_ms: u64::MAX,
            used,
            looks,
            judge,
        };
        let text = Line {
            event: Event::ProgramEnd(end),
            ..place.clone()
        }
        .text();
        assert!(text.len() <= start + 1024, "{} after {start}", text.len());
    }
}

#[test]
fn a_missing_line_a_missing_end_and_a_cut_file_are_not_whole() {
    let why = |n: usize| step(&edited(n, None, None)).why.expect("not whole");
    assert!(
        why(2).contains("wrote 8 lines and 7 are here"),
        "{}",
        why(2)
    );
    assert!(why(8).contains("no `record.end`"), "{}", why(8));
    // Cut at every byte: never whole, never a panic.
    for cut in 1..LINUX.len() - 1 {
        assert!(!step(&LINUX[..cut]).whole(), "cut at {cut}");
    }
    assert!(read("").unwrap_err().contains("empty"));
    let large = read_step(&id("t"), &id("s"), &vec![b' '; MAX_BYTES + 1]);
    assert!(large.unwrap_err().contains("more than"));
    assert_eq!(
        Line::parse(&vec![b' '; MAX_LINE + 1]),
        Err(Refusal::TooLong(MAX_LINE + 1))
    );
}

#[test]
fn a_fact_gets_its_place_from_the_launcher_and_may_not_bring_one() {
    let Facts {
        facts,
        refused,
        lost,
    } = read_facts(FACTS.as_bytes());
    assert_eq!((facts.len(), refused.len(), lost), (4, 0, 0));
    let Ok(want) = Line::parse(LINUX.lines().nth(3).unwrap().as_bytes()) else {
        panic!("sample")
    };
    assert_eq!(
        FactLine::parse(facts[0].text().as_bytes()).as_ref(),
        Ok(&facts[0])
    );
    assert_eq!(facts[0].clone().at_place(want.place.clone()), want);

    let placed = LINUX.lines().nth(3).unwrap();
    let start = LINUX.lines().next().unwrap();
    let two = changed(FACTS, 0, |o| drop(o.insert("V".into(), json!(2))));
    let Facts {
        facts,
        refused,
        lost,
    } = read_facts(format!("{placed}\n{start}\n{two}\n{FACTS}").as_bytes());
    assert_eq!((facts.len(), lost), (4, 3));
    assert!(refused[0].contains("line 1: unknown key"), "{refused:?}");
    assert!(
        refused[1].contains("line 2: unknown event \"step.start\""),
        "{refused:?}"
    );
    assert!(
        refused[2].contains("version 2") && refused[2].contains("version 1"),
        "{refused:?}"
    );
}

#[test]
fn every_line_of_a_facts_file_that_is_too_large_is_counted() {
    let one = FACTS.lines().next().unwrap();
    let all = 2 * MAX_BYTES / (one.len() + 1);
    let got = read_facts(format!("{one}\n").repeat(all).as_bytes());
    assert_eq!(
        got.facts.len(),
        MAX_BYTES / (one.len() + 1),
        "nothing past the limit is read"
    );
    assert_eq!(got.facts.len() as u64 + got.lost, all as u64);
    assert!(
        got.refused.last().unwrap().contains("lines past"),
        "{:?}",
        got.refused
    );
}

#[test]
fn a_time_reads_back_only_as_it_is_written() {
    assert_eq!(
        parse_rfc3339_micros("2026-12-23T10:00:00.000250Z")
            .map(rfc3339_micros)
            .as_deref(),
        Some("2026-12-23T10:00:00.000250Z")
    );
    for bad in [
        "2026-02-30T10:00:00.000000Z",
        "2026-12-23T24:00:00.000000Z",
        "2026-12-23T10:00:00Z",
        "2026-12-23T10:00:00.000000+01:00",
        "1969-12-31T23:59:59.000000Z",
        "2026-12-23T10:00:00.00000é",
    ] {
        assert_eq!(parse_rfc3339_micros(bad), None, "{bad}");
    }
}

fn reading() -> impl Strategy<Value = Reading<u64>> {
    prop_oneof![
        any::<u64>().prop_map(Ok),
        proptest::sample::select(Unread::ALL).prop_map(Err)
    ]
}

fn left() -> impl Strategy<Value = Left> {
    prop_oneof![
        Just(Left::Code(0)),
        any::<i32>().prop_map(Left::Code),
        any::<i32>().prop_map(Left::Signal),
        proptest::sample::select(Unread::ALL).prop_map(Left::Unread)
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, ..ProptestConfig::default() })]

    #[test]
    fn no_bytes_make_the_reader_panic(bytes in proptest::collection::vec(any::<u8>(), 0..2048)) {
        let _ = Line::parse(&bytes);
        let _ = read_step(&id("t"), &id("s"), &bytes);
        let _ = read_facts(&bytes);
    }

    /// One byte of a good file changed: the reader answers, and a line break or a brace more or less is never "whole and shorter".
    #[test]
    fn a_damaged_record_is_never_whole_with_lines_missing(at in 0..LINUX.len(), byte in 0x20u8..0x7f) {
        let mut b = LINUX.as_bytes().to_vec();
        b[at] = byte;
        if let Ok(s) = read_step(&id("ci-12001-1-crates"), &id("s1"), &b) {
            prop_assert!(!s.whole() || s.lines.len() == 8);
        }
    }

    #[test]
    fn an_end_reads_back(
        left in left(), outcome in proptest::sample::select(Outcome::ALL), at in 0u64..4_000_000_000_000_000, duration_ms in any::<u64>(),
        r in proptest::array::uniform7(reading()), sign in proptest::sample::select(Sign::ALL), n in proptest::array::uniform5(any::<u64>()),
    ) {
        let used = Used {
            cpu_ms: r[0], idle_ms: r[1], peak_bytes: r[2], read_bytes: r[3], written_bytes: r[4], output_bytes: r[5],
            longest_quiet_ms: r[6], last_sign: Ok(sign),
        };
        let judge = Judge { found: Ok(Judged::Silence), due: n[0], looks: n[1], not_measured: n[2] };
        let end = End { left, outcome, duration_ms, used, looks: Looks { taken: n[3], not_measured: n[4] }, judge };
        let place = Place { trace: id("t"), span: id("s"), parent: Some(id("p")), job: None, step: Title::new("Größe").unwrap() };
        let line = Line { at, place, event: Event::ProgramEnd(end) };
        prop_assert!(line.text().len() <= MAX_LINE);
        // What the reader takes is what the outcome allows: every pair of the two is tried.
        let want = if outcome.fits(left) { Ok(line.clone()) } else { Err(Refusal::Value("Outcome")) };
        prop_assert_eq!(Line::parse(line.text().as_bytes()), want);
    }

    #[test]
    fn two_decimals_read_back(h in any::<u32>()) {
        let text = changed(LINUX, 2, |o| drop(o.insert("CoresBusy".into(), json!(f64::from(h) / 100.0))));
        let line = Line::parse(text.as_bytes()).unwrap();
        let Event::Sample(s) = line.event else { return Err(TestCaseError::fail("not a sample")) };
        prop_assert_eq!(s.cores_busy, Ok(Hundredths(h)));
    }
}

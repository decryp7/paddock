//! The record of the programs a step ran (`paddock_throttle::programs`): the sample files read back as they were written, and every
//! broken form of them is refused or "not whole", with its reason. The samples are written by hand after the format's text; no
//! recorder existed when they were made.

use paddock_throttle::programs::read::{Facts, StepRecord, read_all, read_facts};
use paddock_throttle::programs::*;
use paddock_throttle::timefmt::{parse_rfc3339_micros, rfc3339_micros};
use proptest::prelude::*;
use serde_json::{Value, json};

const LINUX: &str = include_str!("../fixtures/programs/linux.clef");
const WINDOWS: &str = include_str!("../fixtures/programs/windows.clef");
const MACOS: &str = include_str!("../fixtures/programs/macos.clef");
const FACTS: &str = include_str!("../fixtures/programs/facts.clef");

fn steps(text: &str) -> Vec<StepRecord> {
    read_all(text.as_bytes()).expect("a record of this version")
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
    for (name, text) in [("linux", LINUX), ("windows", WINDOWS), ("macos", MACOS)] {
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
        assert!(steps(text).iter().all(StepRecord::whole), "{name}");
    }
}

#[test]
fn a_record_is_read_step_by_step() {
    let s = steps(LINUX);
    assert_eq!(
        s.iter()
            .map(|s| (s.lines.len(), s.dropped))
            .collect::<Vec<_>>(),
        [(8, 0), (2, 3)]
    );
    let Event::ProgramEnd(e) = &steps(WINDOWS)[0].lines[4].event else {
        panic!("not an end")
    };
    assert_eq!(
        (e.left, e.outcome),
        (Left::Code(-1_073_741_819), Outcome::Failed)
    );
    let mac = steps(MACOS);
    let Event::ProgramEnd(e) = &mac[0].lines[6].event else {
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
    // Each makes its own step not whole and leaves the other one alone.
    for bad in [key, event] {
        let s = steps(&LINUX.replacen(LINUX.lines().next().unwrap(), &bad, 1));
        assert!(!s[0].whole() && s[1].whole(), "{s:?}");
        assert!(
            s[0].why.as_ref().unwrap().starts_with("line 1: unknown "),
            "{:?}",
            s[0].why
        );
    }
}

#[test]
fn another_version_refuses_the_whole_record_naming_both() {
    let two = changed(LINUX, 9, |o| {
        o.insert("V".into(), json!(2));
        // Version 2 may hold anything: the version is judged first.
        o.insert("New".into(), json!(true));
    });
    assert_eq!(refused(&two), Refusal::Version(2));
    let e = read_all(
        LINUX
            .replacen(LINUX.lines().nth(9).unwrap(), &two, 1)
            .as_bytes(),
    )
    .unwrap_err();
    assert!(
        e.contains("line 10") && e.contains("version 2") && e.contains("version 1"),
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
        (LINUX, 10, "ExitCode", json!(0), "Outcome"),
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
        "172.16.1.220",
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
fn a_title_is_a_name_and_a_command_a_path_or_an_address_becomes_unnamed() {
    for good in [
        "Tests with the optional features off",
        "crate (ubuntu-latest, 1/3)",
        "Clippy (workspace, every feature)",
        "Test cache: record",
        "Größe",
    ] {
        assert_eq!(Title::given(Some(good)).as_str(), good);
    }
    let token = "x a94a8fe5ccb19ba61c4c0873d391e987982fbbd3";
    for bad in [
        "curl -H Bearer 172.16.1.220",
        "./run crates fmt",
        "npm run build",
        "cat /etc/hosts",
        "to host.example",
        "ask 172.16.1.220",
        "TOKEN=abc",
        "C:\\tools",
        "echo $HOME",
        "two\nlines",
        token,
        "",
    ] {
        // `npm run build` has no mark of a command: only the caller can keep it out, and the contract says so.
        let want = if bad == "npm run build" { bad } else { UNNAMED };
        assert_eq!(Title::given(Some(bad)).as_str(), want, "{bad}");
        if want == UNNAMED {
            let line = changed(LINUX, 0, |o| drop(o.insert("Step".into(), json!(bad))));
            assert_eq!(refused(&line), Refusal::Value("Step"), "{bad}");
        }
    }
    assert_eq!(Title::given(None).as_str(), UNNAMED);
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
            "another step",
            edited(2, Some(with(2, "Step", json!("Lint"))), None),
            "line 3: `Step`",
        ),
        (
            "another job",
            edited(1, Some(with(1, "Job", json!("ui"))), None),
            "line 2: `Job`",
        ),
        (
            "another span",
            edited(2, Some(with(2, "SpanId", json!("s2"))), None),
            "line 3: `SpanId`",
        ),
        (
            "a program in the step's span",
            edited(1, Some(with(1, "SpanId", json!("s1"))), None),
            "line 2: `SpanId`",
        ),
        (
            "another parent",
            edited(3, Some(with(3, "ParentSpanId", json!("p"))), None),
            "line 4: `ParentSpanId`",
        ),
        (
            "another step's record.end",
            edited(8, Some(with(8, "SpanId", json!("s2"))), None),
            "line 9: `SpanId`",
        ),
        (
            "a start from nowhere",
            edited(0, Some(line(2)), None),
            "no `step.start`",
        ),
    ];
    for (name, text, says) in cases {
        let s = steps(&text);
        let why = s[0].why.clone().unwrap_or_else(|| panic!("{name}: whole"));
        assert!(why.contains(says), "{name}: {why}");
        assert!(
            s.last().unwrap().whole() && s.len() == 2,
            "{name}: the second step is untouched"
        );
    }
}

#[test]
fn a_file_with_lines_of_two_runs_is_refused() {
    let other = |n: usize| {
        changed(LINUX, n, |o| {
            drop(o.insert("TraceId".into(), json!("ci-11999-1-ui")))
        })
    };
    let one = edited(2, Some(other(2)), None);
    let second_step: String = LINUX
        .lines()
        .take(9)
        .map(|l| format!("{l}\n"))
        .chain((9..12).map(|n| other(n) + "\n"))
        .collect();
    for (text, at) in [(one, "line 3"), (second_step, "line 10")] {
        let e = read_all(text.as_bytes()).unwrap_err();
        assert!(
            e.contains(at) && e.contains("ci-12001-1-crates") && e.contains("ci-11999-1-ui"),
            "{e}"
        );
    }
}

#[test]
fn a_launcher_ended_in_the_middle_of_a_line_does_not_hide_the_next_step() {
    let second: String = LINUX.lines().skip(9).map(|l| format!("{l}\n")).collect();
    let torn = &LINUX[..LINUX.lines().take(4).map(|l| l.len() + 1).sum::<usize>() + 60];
    let joined =
        |first: &str| format!("{first}{}{second}", before_first_line(first.bytes().last()));
    let s = steps(&joined(torn));
    assert_eq!(
        s.iter().map(StepRecord::whole).collect::<Vec<_>>(),
        [false, true],
        "{s:?}"
    );
    let first: String = LINUX.lines().take(9).map(|l| format!("{l}\n")).collect();
    assert_eq!(
        joined(&first),
        LINUX,
        "no break is added after a whole line"
    );
    assert_eq!(before_first_line(None), "");
}

/// What a launcher writes for a step that starts `programs` programs and is looked at `samples` times.
fn written(file: &mut String, step: usize, programs: usize, samples: usize) {
    let mut room = Room::after(file.len()).expect("room for the step's own lines");
    let sample_line = |n: usize| {
        let mut l = Line::parse(LINUX.lines().nth(n).unwrap().as_bytes()).unwrap();
        l.place.span = Id::new(&format!("s{step}")).unwrap();
        l
    };
    let (mut lines, mut dropped) = (0, 0);
    let mut put = |l: &Line| {
        let text = l.text();
        if room.takes(&l.event, &text) {
            lines += 1;
            *file += &(text + "\n");
        } else {
            dropped += 1;
        }
    };
    put(&sample_line(0));
    for n in 0..programs.max(samples) {
        for at in [1, 6].into_iter().filter(|_| n < programs) {
            let mut l = sample_line(at);
            l.place.span = Id::new(&format!("s{step}.{n}")).unwrap();
            put(&l);
        }
        if n < samples {
            put(&sample_line(2));
        }
    }
    put(&sample_line(7));
    let mut end = sample_line(8);
    end.event = Event::RecordEnd { lines, dropped };
    *file += &(end.text() + "\n");
}

#[test]
fn a_step_with_thousands_of_programs_loses_some_of_them_and_nothing_else() {
    let mut file = String::new();
    written(&mut file, 1, 3324, 700);
    written(&mut file, 2, 5, 5);
    let s = steps(&file);
    assert!(
        s.iter().all(StepRecord::whole),
        "{:?}",
        s.iter().map(|s| &s.why).collect::<Vec<_>>()
    );
    let count =
        |s: &StepRecord, of: fn(&Event) -> bool| s.lines.iter().filter(|l| of(&l.event)).count();
    let program = |e: &Event| matches!(e, Event::ProgramStart(_) | Event::ProgramEnd(_));
    assert_eq!(
        count(&s[0], |e| matches!(e, Event::Sample(_))),
        700,
        "samples go on"
    );
    let kept = count(&s[0], program);
    assert!(
        kept > 1000 && s[0].dropped == 2 * 3324 - kept as u64,
        "{kept} kept, {} dropped",
        s[0].dropped
    );
    assert_eq!(
        (count(&s[1], program), s[1].dropped),
        (10, 0),
        "the next step has room"
    );
}

#[test]
fn every_step_of_a_job_full_of_large_ones_keeps_its_result() {
    let mut file = String::new();
    for step in 1..=STEPS {
        written(&mut file, step, 3324, 100);
    }
    assert!(file.len() <= MAX_BYTES, "{}", file.len());
    let s = steps(&file);
    assert!(s.len() == STEPS && s.iter().all(StepRecord::whole));
    assert_eq!(
        Room::after(MAX_BYTES),
        None,
        "a step that cannot end is not begun"
    );
}

#[test]
fn programs_leave_room_for_the_samples_and_facts_after_them() {
    let mut room = Room::after(0).expect("an empty file has room");
    let line = |n: usize| Line::parse(LINUX.lines().nth(n).unwrap().as_bytes()).unwrap();
    let (program, sample) = (line(1), line(2));
    let mut fits = |l: &Line| room.takes(&l.event, &l.text());
    let written = (0..MAX_BYTES).take_while(|_| fits(&program)).count();
    assert!(written > 1_000 && !fits(&program), "{written}");
    // An hour of samples, one every 5 s.
    let samples = (0..720).filter(|_| fits(&sample)).count();
    assert_eq!(samples, 720, "the programs took the room of the samples");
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
fn a_missing_line_a_missing_end_and_a_cut_file_are_not_whole() {
    let without = |n: usize| {
        let kept: Vec<&str> = LINUX
            .lines()
            .enumerate()
            .filter(|(i, _)| *i != n)
            .map(|(_, l)| l)
            .collect();
        kept.join("\n") + "\n"
    };
    let why = |text: &str| {
        let s = steps(text);
        assert!(
            s.last().unwrap().whole(),
            "the second step is untouched: {s:?}"
        );
        s[0].why.clone().expect("not whole")
    };
    assert!(
        why(&without(2)).contains("wrote 8 lines and 7 are here"),
        "{}",
        why(&without(2))
    );
    assert!(
        why(&without(8)).contains("no `record.end`"),
        "{}",
        why(&without(8))
    );
    assert!(!why(&without(0)).is_empty());

    // Cut in the middle of a line, at every byte of the file: never whole to the end, never a panic.
    for cut in 1..LINUX.len() - 1 {
        let s = steps(&LINUX[..cut]);
        assert!(s.len() < 2 || !s[1].whole(), "cut at {cut}");
    }
    assert!(read_all(b"").is_err());
    assert!(
        read_all(&vec![b' '; MAX_BYTES + 1])
            .unwrap_err()
            .contains("more than")
    );
    assert_eq!(
        Line::parse(&vec![b' '; MAX_LINE + 1]),
        Err(Refusal::TooLong(MAX_LINE + 1))
    );
}

#[test]
fn an_end_without_its_start_is_not_whole() {
    let end = changed(LINUX, 8, |o| drop(o.insert("Lines".into(), json!(0))));
    assert!(
        steps(&end)[0]
            .why
            .as_ref()
            .unwrap()
            .contains("no `step.start`")
    );
    let other = LINUX.replacen(
        LINUX.lines().nth(8).unwrap(),
        LINUX.lines().nth(11).unwrap(),
        1,
    );
    assert!(!steps(&other)[0].whole());
}

#[test]
fn a_fact_gets_its_place_from_the_launcher_and_may_not_bring_one() {
    let Facts {
        facts,
        refused,
        lost,
    } = read_facts(FACTS.as_bytes());
    assert_eq!((facts.len(), refused.len(), lost), (3, 0, 0));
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
    assert_eq!((facts.len(), lost), (3, 3));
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
        let _ = read_all(&bytes);
        let _ = read_facts(&bytes);
    }

    /// One byte of a good file changed: the reader answers, and a line break or a brace more or less is never "whole and shorter".
    #[test]
    fn a_damaged_record_is_never_whole_with_lines_missing(at in 0..LINUX.len(), byte in 0x20u8..0x7f) {
        let mut b = LINUX.as_bytes().to_vec();
        b[at] = byte;
        if let Ok(steps) = read_all(&b) {
            let good = steps.iter().filter(|s| s.whole()).map(|s| s.lines.len()).sum::<usize>();
            prop_assert!(steps.iter().any(|s| !s.whole()) || good == 10);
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
        let id = |s| Id::new(s).unwrap();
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

//! The record of the programs a step ran (`paddock_throttle::programs`): the sample files read back as they were written, and every
//! broken form of them is refused or "not whole", with its reason. The samples are written by hand after the format's text; no
//! recorder existed when they were made.

use paddock_throttle::programs::read::{StepRecord, read_all, read_facts};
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
}

#[test]
fn a_path_an_argument_or_an_address_has_no_place_in_a_line() {
    for bad in [
        "/usr/bin/cargo",
        "C:\\tools\\cargo.exe",
        "cargo test",
        "https://host",
        "",
    ] {
        assert_eq!(Name::new(bad), None, "{bad}");
    }
    assert_eq!(Key::new("Cargo.toml"), None);
    assert_eq!(Title::new("two\nlines"), None);
    assert!(Name::new("cargo-nextest").is_some() && Name::new(OTHER).is_some());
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
    let (facts, refused) = read_facts(FACTS.as_bytes());
    assert_eq!((facts.len(), refused.len()), (3, 0));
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
    let (facts, refused) = read_facts(format!("{placed}\n{start}\n{two}\n{FACTS}").as_bytes());
    assert_eq!(facts.len(), 3);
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
        let place = Place { trace: id("t"), span: id("s"), parent: Some(id("p")), job: None, step: Title::new("Größe \"x\"").unwrap() };
        let line = Line { at, place, event: Event::ProgramEnd(end) };
        prop_assert!(line.text().len() <= MAX_LINE);
        prop_assert_eq!(Line::parse(line.text().as_bytes()), Ok(line));
    }

    #[test]
    fn two_decimals_read_back(h in any::<u32>()) {
        let text = changed(LINUX, 2, |o| drop(o.insert("CoresBusy".into(), json!(f64::from(h) / 100.0))));
        let line = Line::parse(text.as_bytes()).unwrap();
        let Event::Sample(s) = line.event else { return Err(TestCaseError::fail("not a sample")) };
        prop_assert_eq!(s.cores_busy, Ok(Hundredths(h)));
    }
}

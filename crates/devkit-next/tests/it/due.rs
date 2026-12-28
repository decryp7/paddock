//! The brakes: who is woken, when and how often.

use devkit_next::{CheckIn, Due, Finding, Judged, Kind, Maybe, NotKnown, Record, What, due};

/// Midnight at UTC+8.
const NOW: i64 = 1_798_387_200;
const MIN: i64 = 60;
const HOUR: i64 = 3_600;

fn red(run: u64, since: Option<i64>) -> Finding {
    let kind = Kind::Red { entry: 7, run };
    Finding { kind, since }
}

fn free() -> Finding {
    let kind = Kind::Free {
        ready: 3,
        held: vec![],
        by: None,
    };
    Finding { kind, since: None }
}

fn judged(findings: Vec<Finding>) -> Judged {
    Judged {
        findings,
        read: 5,
        ..Judged::default()
    }
}

/// What is due of `look` at `now` without a check-in, by key.
fn said(look: &Judged, record: &Record, now: i64) -> Vec<String> {
    let due = due(look, Some(record), CheckIn::Off, NOW, now);
    due.findings.iter().map(|f| f.kind.key()).collect()
}

#[test]
fn each_kind_waits_its_time_first() {
    let kinds = [
        (free().kind, 5),
        (
            Kind::Cleared {
                entry: 7,
                branch: "work/7".into(),
                commit: "1a2b3c4".into(),
            },
            5,
        ),
        (Kind::Stopped { entry: 7 }, 5),
        (Kind::Changed { entry: 7 }, 5),
        (
            Kind::Idle {
                entry: 7,
                review: false,
            },
            10,
        ),
        (red(50, None).kind, 15),
        (
            Kind::Nightly {
                run: 90,
                jobs: 1,
                holds: vec![],
            },
            15,
        ),
    ];
    for (kind, minutes) in kinds {
        let key = kind.key();
        let look = judged(vec![Finding { kind, since: None }]);
        let record = Record::default().seen(&look, NOW);
        let at = NOW + minutes * MIN;
        assert_eq!(said(&look, &record, at - 1), [""; 0], "{key}");
        assert_eq!(said(&look, &record, at).concat(), key);
    }
}

/// The time of the run or the roadmap counts, not the first look. One after now is none: the first look counts then.
#[test]
fn the_age_is_the_finding_s_own_when_it_has_one() {
    let rows = [
        ("old", Some(NOW - 15 * MIN), NOW, true),
        ("too young", Some(NOW - 15 * MIN + 1), NOW, false),
        ("after now", Some(NOW + HOUR), NOW, false),
        (
            "after now, seen for long enough",
            Some(NOW + HOUR),
            NOW + 15 * MIN,
            true,
        ),
    ];
    for (name, since, now, expected) in rows {
        let look = judged(vec![red(50, since)]);
        let record = Record::default().seen(&look, NOW);
        assert_eq!(!said(&look, &record, now).is_empty(), expected, "{name}");
    }
    // Never seen before, and without a time of its own: it is new now.
    assert!(said(&judged(vec![free()]), &Record::default(), NOW).is_empty());
}

/// Two times: at once and two hours later. It is new again only after it was gone.
#[test]
fn one_finding_is_said_twice_until_it_was_gone() {
    let look = judged(vec![free()]);
    let mut record = Record::default();
    let mut times = Vec::new();
    for minute in 0..24 * 60 {
        let now = NOW + minute * MIN;
        record = record.seen(&look, now);
        let due = due(&look, Some(&record), CheckIn::Off, NOW, now);
        if !due.is_empty() {
            record = record.woke(&due, now);
            times.push(minute);
        }
    }
    assert_eq!(times, [5, 125]);
    let late = NOW + 24 * HOUR;
    let gone = record.clone().seen(&judged(vec![]), late).seen(&look, late);
    assert_eq!(said(&look, &gone, late + 5 * MIN), ["free"]);
    // Not known or only possible is not gone.
    let blind = Judged {
        not_known: vec![NotKnown {
            what: What::Nightly,
            entries: vec![],
            why: "lost",
        }],
        ..judged(vec![])
    };
    let maybe = Judged {
        maybe: vec![Maybe {
            finding: free(),
            why: vec!["lost"],
        }],
        ..judged(vec![])
    };
    for between in [blind, maybe] {
        let kept = record.clone().seen(&between, late).seen(&look, late);
        assert_eq!(said(&look, &kept, late + 5 * MIN), [""; 0], "{between:?}");
    }
}

#[test]
fn what_is_not_certain_wakes_nobody() {
    let look = Judged {
        maybe: vec![Maybe {
            finding: red(50, Some(NOW - HOUR)),
            why: vec!["lost"],
        }],
        not_known: vec![NotKnown {
            what: What::Landing,
            entries: vec![],
            why: "lost",
        }],
        ..judged(vec![])
    };
    let record = Record::default().seen(&look, NOW - HOUR);
    assert!(due(&look, Some(&record), CheckIn::Off, NOW - HOUR, NOW).is_empty());
}

/// 20 in any 24 hours, over midnight too, and one waking with several findings is one.
#[test]
fn a_day_has_a_limit() {
    let mut record = Record::default();
    let mut woken = Vec::new();
    for n in 0..30 {
        let now = NOW - 5 * HOUR + n * 30 * MIN;
        let run = 100 + n.unsigned_abs();
        let old = Some(now - HOUR);
        let look = judged(vec![red(run, old), red(run + 1_000, old)]);
        record = record.seen(&look, now);
        let due = due(&look, Some(&record), CheckIn::Off, NOW, now);
        if !due.is_empty() {
            assert_eq!(due.findings.len(), 2);
            record = record.woke(&due, now);
            woken.push(now);
        }
    }
    assert_eq!(woken.len(), 20);
    let look = judged(vec![red(50, Some(NOW - HOUR))]);
    let day = woken[0] + 24 * HOUR;
    assert_eq!(said(&look, &record, day - 1), [""; 0]);
    assert_eq!(said(&look, &record, day), ["red 7 50"]);
}

#[test]
fn a_check_in_counts_from_the_last_one_and_has_no_other_brake() {
    let nothing = judged(vec![]);
    let half = CheckIn::default();
    assert_eq!(half, CheckIn::Every(30 * MIN));
    let only = Due {
        findings: vec![],
        check_in: true,
    };
    let done = |at: i64| Record::default().woke(&only, at);
    let rows: [(&str, Option<Record>, CheckIn, i64, bool); 8] = [
        (
            "too early",
            Some(done(NOW - 30 * MIN + 1)),
            half,
            NOW - HOUR,
            false,
        ),
        ("in time", Some(done(NOW - 30 * MIN)), half, NOW - 1, true),
        // The Mac slept: one check-in, and the next is counted from it.
        ("after a night", Some(done(NOW - 9 * HOUR)), half, NOW, true),
        (
            "never one, new watcher",
            Some(Record::default()),
            half,
            NOW - 1,
            false,
        ),
        (
            "never one, old watcher",
            Some(Record::default()),
            half,
            NOW - 30 * MIN,
            true,
        ),
        ("no record, new watcher", None, half, NOW - 1, false),
        ("no record, old watcher", None, half, NOW - 30 * MIN, true),
        (
            "off",
            Some(done(NOW - HOUR)),
            CheckIn::Off,
            NOW - HOUR,
            false,
        ),
    ];
    for (name, record, every, began, expected) in rows {
        let due = due(&nothing, record.as_ref(), every, began, NOW);
        assert_eq!(due.check_in, expected, "{name}");
    }
}

/// Without a record nobody knows what was said, so only the check-in is left.
#[test]
fn without_a_record_no_finding_wakes_anybody() {
    let look = judged(vec![red(50, Some(NOW - HOUR))]);
    let due = due(&look, None, CheckIn::default(), NOW - HOUR, NOW);
    assert!(due.findings.is_empty() && due.check_in);
}

/// The clock was set back by a day after everything had been said once: nothing stays silent for that day, and nothing is said more often.
#[test]
fn a_clock_that_was_set_back_heals_with_the_next_look() {
    let look = judged(vec![free()]);
    let late = NOW + 24 * HOUR;
    let all = Due {
        findings: vec![free()],
        check_in: true,
    };
    let ahead = Record::default().seen(&look, late).woke(&all, late);
    assert_eq!(
        said(&look, &ahead, NOW),
        [""; 0],
        "it was said a moment ago"
    );
    let record = ahead.seen(&look, NOW);
    let half = |now| due(&look, Some(&record), CheckIn::default(), NOW - 1, now);
    assert!(half(NOW + 30 * MIN - 1).is_empty());
    assert!(half(NOW + 30 * MIN).check_in);
    assert_eq!(said(&look, &record, NOW + 2 * HOUR), ["free"]);
    let twice = record.woke(&all, NOW + 2 * HOUR);
    assert_eq!(said(&look, &twice, NOW + 9 * HOUR), [""; 0]);
    // The day's limit was reached a month ahead: it holds for a day from the first look, not for a month.
    let month = NOW + 30 * 24 * HOUR;
    let full = (0..20).fold(Record::default(), |r, _| r.woke(&all, month));
    let look = judged(vec![red(50, Some(NOW - HOUR))]);
    let full = full.seen(&look, NOW);
    assert_eq!(said(&look, &full, NOW + 24 * HOUR - 1), [""; 0]);
    assert_eq!(said(&look, &full, NOW + 24 * HOUR), ["red 7 50"]);
}

#[test]
fn the_record_is_read_back_and_a_damaged_one_is_no_empty_one() {
    let look = judged(vec![free(), red(50, None)]);
    let both = Due {
        findings: vec![free()],
        check_in: true,
    };
    let record = Record::default().seen(&look, NOW).woke(&both, NOW + 1);
    let text = record.render().unwrap();
    let read = Record::parse(&text).unwrap();
    assert_eq!(read.render().unwrap(), text);
    assert_eq!(
        said(&look, &read, NOW + HOUR),
        ["red 7 50"],
        "free was said"
    );
    let bad = [
        String::new(),
        "{}".into(),
        text[..text.len() - 2].into(),
        text.replace("\"format\":1", "\"format\":2"),
        text.replace("\"times\":1", "\"times\":-1"),
        text.replace("\"wakes\"", "\"waves\""),
    ];
    for text in bad {
        assert!(Record::parse(&text).is_err(), "{text}");
    }
    let odd = paddock_testkit::never_panics(&paddock_testkit::corpus(text.as_bytes()), |t| {
        if let Ok(read) = Record::parse(&String::from_utf8_lossy(t)) {
            let read = read.seen(&look, NOW);
            due(&look, Some(&read), CheckIn::default(), NOW, NOW);
        }
    });
    assert!(odd.is_empty());
}

#[test]
fn the_record_does_not_grow_without_an_end() {
    let blind = |run| Judged {
        not_known: vec![NotKnown {
            what: What::Nightly,
            entries: vec![],
            why: "lost",
        }],
        ..judged(vec![red(run, None)])
    };
    let mut record = Record::default();
    for run in 0..510 {
        record = record.seen(&blind(run), NOW + i64::try_from(run).unwrap());
    }
    let text = record.render().unwrap();
    assert_eq!(text.matches("\"first\"").count(), 500);
    assert!(text.contains("red 7 509") && !text.contains("\"red 7 9\""));
}

#[test]
fn the_time_of_the_check_in_is_a_setting() {
    let ok = [
        ("30m", CheckIn::Every(1_800)),
        (" 45m ", CheckIn::Every(2_700)),
        ("5m", CheckIn::Every(300)),
        ("12h", CheckIn::Every(43_200)),
        ("1h30m", CheckIn::Every(5_400)),
        ("off", CheckIn::Off),
    ];
    for (text, expected) in ok {
        assert_eq!(CheckIn::parse(text), Ok(expected), "{text}");
    }
    for text in ["", "4m59s", "12h1s", "0", "never", "-30m", "half an hour"] {
        assert!(CheckIn::parse(text).is_err(), "{text}");
    }
}

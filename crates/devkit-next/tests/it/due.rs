//! The brakes: who is woken, when and how often. Whole days are played through, a look a minute, with the record written after each.

use devkit_next::{CheckIn, Due, Finding, Judged, Kind, Maybe, NotKnown, Record, What, due};

/// Midnight at UTC+8.
const NOW: i64 = 1_798_387_200;
const MIN: i64 = 60;
const HOUR: i64 = 3_600;
const DAY: i64 = 24 * 60;

/// Its run began two hours before the first look.
fn red(entry: u32, run: u64) -> Finding {
    let kind = Kind::Red { entry, run };
    let since = Some(NOW - 2 * HOUR);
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

fn cleared() -> Finding {
    let kind = Kind::Cleared {
        entry: 7,
        branch: "work/7".into(),
        commit: "1a2b3c4".into(),
    };
    let since = Some(NOW - 2 * HOUR);
    Finding { kind, since }
}

fn nightly() -> Finding {
    let kind = Kind::Nightly {
        run: 90,
        jobs: 1,
        holds: vec![],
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

/// `look` while `what` is not known about `entries`.
fn blind(look: Judged, what: What, entries: &[u32]) -> Judged {
    let gap = NotKnown {
        what,
        entries: entries.to_vec(),
        why: "lost",
    };
    Judged {
        not_known: vec![gap],
        ..look
    }
}

/// `f` when `there`.
fn when(there: bool, f: Finding) -> Vec<Finding> {
    there.then_some(f).into_iter().collect()
}

fn keys(due: &Due) -> Vec<String> {
    due.findings.iter().map(|f| f.kind.key()).collect()
}

/// Every finding that is said in `minutes`, with its minute.
fn play(minutes: i64, look: impl Fn(i64) -> Judged) -> Vec<(i64, String)> {
    let mut record = Some(Record::default());
    let mut said = Vec::new();
    for minute in 0..minutes {
        let (due, next) = due(&look(minute), record, CheckIn::Off, NOW, NOW + minute * MIN);
        // As it is kept: written and read back.
        record = next.map(|r| Record::parse(&r.render().unwrap()).unwrap());
        said.extend(keys(&due).into_iter().map(|key| (minute, key)));
    }
    said
}

/// The minutes at which `key` was said.
fn at(said: &[(i64, String)], key: &str) -> Vec<i64> {
    said.iter().filter(|s| s.1 == key).map(|s| s.0).collect()
}

/// What stands there in each minute, and when each finding is said.
#[test]
fn days_played_through() {
    type Look = fn(i64) -> Judged;
    type Row = (
        &'static str,
        i64,
        Look,
        &'static [(&'static str, &'static [i64])],
    );
    let rows: [Row; 13] = [
        (
            "it stands all day: when it is new, and once more after two hours",
            DAY,
            |_| judged(vec![free()]),
            &[("free", &[5, 125])],
        ),
        (
            "a nightly waits longer",
            DAY,
            |_| judged(vec![nightly()]),
            &[("nightly 90", &[15, 135])],
        ),
        (
            "every 6 minutes a command runs in its checkout for one look",
            DAY,
            |m| judged(when(m % 6 != 0, red(7, 50))),
            &[("red 7 50", &[])],
        ),
        (
            "the same every 10 minutes: only twice, and the nightly of the afternoon is said",
            DAY,
            |m| {
                let mut all = when(m % 10 != 0, red(7, 50));
                all.extend(when(m >= 900, nightly()));
                judged(all)
            },
            &[("red 7 50", &[6, 126]), ("nightly 90", &[915, 1_035])],
        ),
        (
            "cleared, behind landings of 20 minutes with a minute between them",
            DAY,
            |m| judged(when(m % 21 == 20, cleared())),
            &[("cleared 7", &[])],
        ),
        (
            "gone for less than two hours: still the same one",
            600,
            |m| judged(when(!(130..249).contains(&m), free())),
            &[("free", &[5, 125])],
        ),
        (
            "gone for two hours: a new one",
            600,
            |m| judged(when(!(130..249).contains(&m) && m != 249, free())),
            &[("free", &[5, 125, 255, 375])],
        ),
        (
            "twice a day for 5 days, while the runs of another entry can't be read",
            5 * DAY,
            |m| blind(judged(when(m % 720 < 60, free())), What::Runs, &[9]),
            &[(
                "free",
                &[
                    5, 725, 1_445, 2_165, 2_885, 3_605, 4_325, 5_045, 5_765, 6_485,
                ],
            )],
        ),
        (
            "gone for three hours, while its own runs can't be read: nobody knows that it was gone",
            600,
            |m| match (130..310).contains(&m) {
                true => blind(judged(vec![]), What::Runs, &[7]),
                false => judged(vec![red(7, 50)]),
            },
            &[("red 7 50", &[5, 125])],
        ),
        (
            "a free place is hidden while nobody knows whether another entry can land",
            600,
            |m| match (130..310).contains(&m) {
                true => blind(judged(vec![]), What::Clearance, &[9]),
                false => judged(vec![free()]),
            },
            &[("free", &[5, 125])],
        ),
        (
            "the same with the runs of another entry",
            600,
            |m| match (130..310).contains(&m) {
                true => blind(judged(vec![]), What::Runs, &[9]),
                false => judged(vec![red(7, 50)]),
            },
            &[("red 7 50", &[5, 125, 315, 435])],
        ),
        (
            "not known for a day: then it is a new one all the same",
            2 * DAY,
            |m| match (130..1_580).contains(&m) {
                true => blind(judged(vec![]), What::Nightly, &[]),
                false => judged(vec![cleared()]),
            },
            &[("cleared 7", &[5, 125, 1_585, 1_705])],
        ),
        (
            "what may stand still wakes nobody, and isn't gone",
            600,
            |m| match (130..310).contains(&m) {
                true => Judged {
                    maybe: vec![Maybe {
                        finding: red(7, 50),
                        why: vec!["lost"],
                    }],
                    ..judged(vec![])
                },
                false => judged(vec![red(7, 50)]),
            },
            &[("red 7 50", &[5, 125])],
        ),
    ];
    for (name, minutes, look, expected) in rows {
        let said = play(minutes, look);
        let mut count = 0;
        for (key, minutes) in expected {
            assert_eq!(at(&said, key), *minutes, "{name}");
            count += minutes.len();
        }
        assert_eq!(said.len(), count, "{name}: {said:?}");
    }
}

#[test]
fn what_is_only_possible_or_not_known_wakes_nobody() {
    let look = |_| {
        let maybe = Maybe {
            finding: red(7, 50),
            why: vec!["lost"],
        };
        let look = Judged {
            maybe: vec![maybe],
            ..judged(vec![])
        };
        blind(look, What::Landing, &[])
    };
    assert_eq!(play(DAY, look), []);
}

/// A finding that is hidden for a while is said at once when it can be seen again: it stood there all the time.
#[test]
fn a_gap_in_the_reading_starts_no_new_wait() {
    let said = play(60, |m| match m {
        3..20 => blind(judged(vec![]), What::Nightly, &[]),
        _ => judged(vec![cleared()]),
    });
    assert_eq!(at(&said, "cleared 7"), [20]);
}

/// 20 in any 24 hours, over midnight too, and one waking with several findings is one.
#[test]
fn a_day_has_a_limit() {
    // Every half an hour two new runs are red.
    let said = play(2 * DAY, |m| {
        let run = u64::try_from(m / 30).unwrap();
        judged(vec![red(7, run), red(8, run)])
    });
    let mut minutes: Vec<i64> = said.iter().map(|s| s.0).collect();
    assert_eq!(minutes.len(), 80);
    minutes.dedup();
    let first: Vec<i64> = (0..20).map(|n| 5 + 30 * n).collect();
    let second: Vec<i64> = first.iter().map(|m| m + DAY).collect();
    assert_eq!(minutes, [first, second].concat());
}

/// A session that ends a turn every so many minutes, and so starts a new watcher each time, for 10 hours.
#[test]
fn a_busy_session_gets_its_check_ins() {
    for turn in [10, 20, 29, 31, 600] {
        let mut record = Some(Record::default());
        let mut times = Vec::new();
        for minute in 0..=600 {
            let now = NOW + minute * MIN;
            let began = NOW + (minute - minute % turn) * MIN;
            let (due, next) = due(&judged(vec![]), record, CheckIn::default(), began, now);
            record = next;
            if due.check_in {
                times.push(minute);
            }
        }
        let every_half_hour: Vec<i64> = (1..=20).map(|n| n * 30).collect();
        assert_eq!(times, every_half_hour, "a turn of {turn} minutes");
    }
}

#[test]
fn a_check_in_counts_from_the_last_one() {
    let nothing = judged(vec![]);
    let first = |every| due(&nothing, Some(Record::default()), every, NOW, NOW).1;
    let half = CheckIn::default();
    assert_eq!(half, CheckIn::Every(30 * MIN));
    let rows = [
        ("too early", first(half), half, 30 * MIN - 1, false),
        ("in time", first(half), half, 30 * MIN, true),
        ("another time", first(half), CheckIn::Every(300), 300, true),
        ("off", first(half), CheckIn::Off, HOUR, false),
        ("no record, new watcher", None, half, 30 * MIN - 1, false),
        ("no record, old watcher", None, half, 30 * MIN, true),
    ];
    for (name, record, every, later, expected) in rows {
        let (due, _) = due(&nothing, record, every, NOW, NOW + later);
        assert_eq!(due.check_in, expected, "{name}");
    }
    // The Mac slept for 9 hours: one check-in, and the next is counted from it.
    let (one, record) = due(&nothing, first(half), half, NOW, NOW + 9 * HOUR);
    let (two, _) = due(&nothing, record, half, NOW, NOW + 9 * HOUR + MIN);
    assert!(one.check_in && two.is_empty());
}

/// Without a record nobody knows what was said, so only the check-in is left.
#[test]
fn without_a_record_no_finding_wakes_anybody() {
    let look = judged(vec![red(7, 50)]);
    for later in [0, HOUR] {
        let (due, record) = due(&look, None, CheckIn::Off, NOW, NOW + later);
        assert!(due.is_empty() && record.is_none());
    }
}

/// The clock was a month ahead for `ahead` minutes. The minutes after it was set back at which `key` is said.
fn set_back(ahead: i64, after: i64, look: impl Fn(i64) -> Judged, key: &str) -> Vec<i64> {
    let mut record = Some(Record::default());
    let mut said = Vec::new();
    for minute in -ahead..after {
        let month = if minute < 0 { 30 * DAY } else { 0 };
        let now = NOW + (minute + month) * MIN;
        let (due, next) = due(&look(minute), record, CheckIn::Off, NOW, now);
        record = next;
        if minute >= 0 && keys(&due).iter().any(|k| k == key) {
            said.push(minute);
        }
    }
    said
}

#[test]
fn a_clock_that_was_set_back_heals_with_the_next_look() {
    let stands = |_| judged(vec![free()]);
    assert_eq!(set_back(1, DAY, stands, "free"), [5, 125], "only seen");
    assert_eq!(set_back(6, DAY, stands, "free"), [120], "said once");
    assert_eq!(set_back(126, DAY, stands, "free"), [0; 0], "said twice");
    let gone = |m| judged(when(!(0..180).contains(&m), free()));
    assert_eq!(set_back(126, DAY, gone, "free"), [185, 305], "then gone");
    // The day's limit was reached: it holds for one more day, not for a month.
    let runs = |m: i64| match m {
        ..0 => judged(vec![red(7, u64::try_from(1_000 + m / 10).unwrap())]),
        _ => judged(vec![free()]),
    };
    assert_eq!(set_back(300, 2 * DAY, runs, "free"), [DAY, DAY + 120]);

    let nothing = judged(vec![]);
    let half = CheckIn::default();
    let ahead = due(
        &nothing,
        Some(Record::default()),
        half,
        NOW,
        NOW + 720 * HOUR,
    )
    .1;
    let back = due(&nothing, ahead, half, NOW, NOW).1;
    assert!(
        due(&nothing, back.clone(), half, NOW, NOW + 30 * MIN - 1)
            .0
            .is_empty()
    );
    assert!(due(&nothing, back, half, NOW, NOW + 30 * MIN).0.check_in);
}

#[test]
fn a_damaged_record_is_no_empty_one_and_a_newer_one_is_not_called_damaged() {
    let look = judged(vec![free(), red(7, 50)]);
    let first = due(&look, Some(Record::default()), CheckIn::Off, NOW, NOW).1;
    let (_, record) = due(&look, first, CheckIn::Off, NOW, NOW + 5 * MIN);
    let text = record.unwrap().render().unwrap();
    assert_eq!(Record::parse(&text).unwrap().render().unwrap(), text);
    let with = |from: &str, to: &str| {
        assert!(text.contains(from), "{text}");
        text.replacen(from, to, 1)
    };
    let damaged = "the record is damaged";
    let begun = format!("\"begun\":{NOW}");
    let seen = format!("\"seen\":{}", NOW + 5 * MIN);
    let said = format!("\"said\":{}", NOW + 5 * MIN);
    let wakes = format!("\"wakes\":[{}]", NOW + 5 * MIN);
    let checked = format!("\"checkedIn\":{NOW}");
    let lowest = i64::MIN;
    let bad = [
        String::new(),
        "{}".into(),
        "[]".into(),
        text[..text.len() - 2].into(),
        with("\"times\":1", "\"times\":-1"),
        with("\"format\":1", "\"format\":1,\"moon\":1"),
        with("\"times\":1", "\"times\":1,\"moon\":1"),
        with(&begun, &format!("\"begun\":{lowest}")),
        with(&seen, "\"seen\":-1"),
        with(&said, "\"said\":-1"),
        with(&wakes, "\"wakes\":[-1]"),
        with(&checked, "\"checkedIn\":-1"),
    ];
    for text in bad {
        assert_eq!(Record::parse(&text), Err(damaged), "{text}");
    }
    let newer = Record::parse(&with("\"format\":1", "\"format\":2,\"moon\":1"));
    let why = newer.unwrap_err();
    assert!(why.contains("another version"), "{why}");
    let odd = paddock_testkit::never_panics(&paddock_testkit::corpus(text.as_bytes()), |t| {
        if let Ok(read) = Record::parse(&String::from_utf8_lossy(t)) {
            due(&look, Some(read), CheckIn::default(), NOW, NOW);
        }
    });
    assert!(odd.is_empty());
}

#[test]
fn the_record_does_not_grow_without_an_end() {
    let mut record = Some(Record::default());
    for n in 0..510 {
        let run = u64::try_from(n).unwrap();
        let look = blind(judged(vec![red(7, run)]), What::Nightly, &[]);
        record = due(&look, record, CheckIn::Off, NOW, NOW + n).1;
    }
    let text = record.unwrap().render().unwrap();
    assert_eq!(text.matches("\"begun\"").count(), 500);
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

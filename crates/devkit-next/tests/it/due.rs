//! The brakes: who is woken, when and how often. Whole days are played through, a look a minute, with the record written after each.

use devkit_next::{CheckIn, Due, Finding, Judged, Kind, Maybe, NotKnown, Record, Unread, What};

/// Midnight at UTC+8.
const NOW: i64 = 1_798_387_200;
const MIN: i64 = 60;
const HOUR: i64 = 3_600;
const DAY: i64 = 24 * 60;

/// One look, and the waking when something is due, as a watcher does it that may always wake.
pub(crate) fn due(
    judged: &Judged,
    record: Option<Record>,
    every: CheckIn,
    began: i64,
    now: i64,
) -> (Due, Option<Record>) {
    let (due, record) = devkit_next::due(judged, record, every, began, now);
    let woken = record.map(|r| if due.is_empty() { r } else { r.woke(&due, now) });
    (due, woken)
}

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

/// `first` and each `step` minutes after it, `times` in all.
fn each(first: i64, step: i64, times: i64) -> Vec<i64> {
    (0..times).map(|n| first + n * step).collect()
}

/// What stands there in each minute, and when each finding is said.
#[test]
fn days_played_through() {
    type Look = fn(i64) -> Judged;
    type Row = (&'static str, i64, Look, Vec<(&'static str, Vec<i64>)>);
    let rows: Vec<Row> = vec![
        (
            "it stands all day: when it is new, and every two hours",
            DAY,
            |_| judged(vec![free()]),
            vec![("free", each(5, 120, 12))],
        ),
        (
            "a nightly waits longer",
            DAY,
            |_| judged(vec![nightly()]),
            vec![("nightly 90", each(15, 120, 12))],
        ),
        (
            "a command runs in its checkout in one minute of 6",
            DAY,
            |m| judged(when(m % 6 != 0, red(7, 50))),
            vec![],
        ),
        (
            "in one minute of 10: not every 10 minutes, and the nightly of the afternoon goes with it",
            DAY,
            |m| {
                let mut all = when(m % 10 != 0, red(7, 50));
                all.extend(when(m >= 900, nightly()));
                judged(all)
            },
            vec![
                ("red 7 50", each(6, 120, 12)),
                ("nightly 90", [vec![915], each(966, 120, 4)].concat()),
            ],
        ),
        (
            "in 15 minutes of 40",
            DAY,
            |m| judged(when(m % 40 >= 15, red(7, 50))),
            vec![("red 7 50", each(20, 120, 12))],
        ),
        (
            "cleared, behind landings of 20 minutes with a minute between them",
            DAY,
            |m| judged(when(m % 21 == 20, cleared())),
            vec![],
        ),
        (
            "with 6 minutes between them",
            DAY,
            |m| judged(when(m % 26 >= 20, cleared())),
            vec![("cleared 7", each(25, 130, 11))],
        ),
        (
            "free, said twice, taken for 100 minutes, then free all night",
            DAY,
            |m| judged(when(!(130..230).contains(&m), free())),
            vec![("free", [each(5, 120, 2), each(245, 120, 10)].concat())],
        ),
        (
            "free again just before the two hours are over: the wait begins again",
            240,
            |m| judged(when(!(100..123).contains(&m), free())),
            vec![("free", vec![5, 128])],
        ),
        (
            "free for an hour, taken for 110 minutes, and so on",
            DAY,
            |m| judged(when(m % 170 < 60, free())),
            vec![("free", each(5, 170, 9))],
        ),
        (
            "twice a day for 5 days, while the runs of another entry can't be read",
            5 * DAY,
            |m| blind(judged(when(m % 720 < 60, free())), What::Runs, &[9]),
            vec![("free", each(5, 720, 10))],
        ),
        (
            "not known for three hours: it is said at once when it can be seen again",
            600,
            |m| match (130..310).contains(&m) {
                true => blind(judged(vec![]), What::Runs, &[7]),
                false => judged(vec![red(7, 50)]),
            },
            vec![("red 7 50", vec![5, 125, 310, 430, 550])],
        ),
        (
            "the same while only the runs of another entry can't be read: it was gone",
            600,
            |m| match (130..310).contains(&m) {
                true => blind(judged(vec![]), What::Runs, &[9]),
                false => judged(vec![red(7, 50)]),
            },
            vec![("red 7 50", vec![5, 125, 315, 435, 555])],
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
            vec![("red 7 50", vec![5, 125, 310, 430, 550])],
        ),
    ];
    for (name, minutes, look, expected) in rows {
        let said = play(minutes, look);
        let mut count = 0;
        for (key, minutes) in expected {
            assert_eq!(at(&said, key), minutes, "{name}");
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

/// It stood there all the time.
#[test]
fn a_gap_in_the_reading_starts_no_new_wait() {
    let said = play(60, |m| match m {
        3..20 => blind(judged(vec![]), What::Nightly, &[]),
        _ => judged(vec![cleared()]),
    });
    assert_eq!(at(&said, "cleared 7"), [20]);
}

/// Of whatever kind the two are, and what fell into the pause comes right after it.
#[test]
fn between_two_wakings_lie_15_minutes() {
    // A new run is red every 10 minutes.
    let runs = |m: i64| judged(vec![red(7, u64::try_from(m / 10).unwrap())]);
    let said = play(2 * DAY, runs);
    let minutes: Vec<i64> = said.iter().map(|s| s.0).collect();
    assert_eq!(minutes, each(5, 20, 144));

    // The check-in is due at 30, 5 minutes after a waking; then the runs of 35 to 55 wait for it.
    let mut record = Some(Record::default());
    let mut woken = Vec::new();
    for minute in 0..60 {
        let now = NOW + minute * MIN;
        let (due, next) = due(&runs(minute), record, CheckIn::default(), NOW, now);
        record = next;
        if !due.is_empty() {
            woken.push((minute, due.findings.len(), due.check_in));
        }
    }
    assert_eq!(
        woken,
        [(5, 1, false), (25, 1, false), (40, 0, true), (55, 1, false)]
    );
}

/// The text names only the first five.
#[test]
fn what_is_new_stands_first() {
    let said = play(300, |m| {
        let mut all: Vec<Finding> = (1..9).map(|entry| red(entry, 50)).collect();
        all.extend(when(m >= 100, free()));
        judged(all)
    });
    let of = |minute: i64| -> Vec<&str> {
        let now = said.iter().filter(|s| s.0 == minute);
        now.map(|s| s.1.as_str()).collect()
    };
    let old = [
        "red 1 50", "red 2 50", "red 3 50", "red 4 50", "red 5 50", "red 6 50", "red 7 50",
        "red 8 50",
    ];
    assert_eq!(of(5), old);
    assert_eq!(of(105), [&["free"][..], &old].concat());

    // One that was said at another time than the others: the older saying stands first.
    let mut record = Some(Record::default());
    let mut last = Vec::new();
    for minute in 0..=245 {
        let mut all = when(!(110..245).contains(&minute), red(1, 50));
        all.extend(when(minute >= 100, red(2, 50)));
        all.insert(0, nightly());
        let now = NOW + minute * MIN;
        let (due, next) = due(&judged(all), record, CheckIn::Off, NOW, now);
        record = next;
        if !due.is_empty() {
            last = keys(&due);
        }
    }
    assert_eq!(last, ["nightly 90", "red 2 50"]);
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
        ("another time", first(half), CheckIn::Every(900), 900, true),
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
    assert_eq!(set_back(1, DAY, stands, "free"), each(5, 120, 12), "seen");
    assert_eq!(set_back(6, DAY, stands, "free"), each(120, 120, 11), "said");
    // Somebody was woken a month from now, for something else: that holds nothing back.
    let runs = |m: i64| match m {
        ..0 => judged(vec![red(7, 50)]),
        _ => judged(vec![free()]),
    };
    assert_eq!(set_back(6, DAY, runs, "free"), each(5, 120, 12), "woken");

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
    let begun = format!("\"begun\":{NOW}");
    let said = format!("\"said\":{}", NOW + 5 * MIN);
    let woken = format!("\"woken\":{}", NOW + 5 * MIN);
    let checked = format!("\"checkedIn\":{NOW}");
    let looked = format!("\"looked\":{}", NOW + 5 * MIN);
    let lowest = i64::MIN;
    let bad = [
        String::new(),
        "{}".into(),
        "[]".into(),
        text[..text.len() - 2].into(),
        with(&begun, "\"begun\":true"),
        with("\"woken\"", "\"moon\":1,\"woken\""),
        with(&begun, &format!("{begun},\"moon\":1")),
        with(&begun, &format!("\"begun\":{lowest}")),
        with(&said, "\"said\":-1"),
        with(&woken, "\"woken\":-1"),
        with(&checked, "\"checkedIn\":-1"),
        with(&looked, "\"looked\":-1"),
    ];
    for text in bad {
        assert_eq!(Record::parse(&text), Err(Unread::Damaged), "{text}");
    }
    let newer = Record::parse(&with("\"format\":1", "\"format\":2,\"moon\":1"));
    assert_eq!(newer, Err(Unread::Newer));
    let older = Record::parse(&with("\"format\":1", "\"format\":0"));
    assert_eq!(older, Err(Unread::Older));
    let odd = paddock_testkit::never_panics(&paddock_testkit::corpus(text.as_bytes()), |t| {
        if let Ok(read) = Record::parse(&String::from_utf8_lossy(t)) {
            due(&look, Some(read), CheckIn::default(), NOW, NOW);
        }
    });
    assert!(odd.is_empty());
}

/// A look that failed as a whole takes nothing back: the red run goes on standing from its first look.
#[test]
fn a_failed_look_starts_no_new_wait() {
    let seen = judged(vec![red(7, 50), nightly()]);
    let looks = [(0, &seen), (3, &Judged::unread("lost")), (5, &seen)];
    let mut record = Some(Record::default());
    let mut last = Due::default();
    for (minute, look) in looks {
        (last, record) = due(look, record, CheckIn::Off, NOW, NOW + minute * MIN);
    }
    assert_eq!(keys(&last), ["red 7 50"]);
}

/// The whole text. Whoever has to change it raises the number of the format: an older devkit takes an unknown field for damage.
#[test]
fn the_written_form_of_the_record_is_fixed() {
    let look = judged(vec![red(7, 50)]);
    let mut record = Some(Record::default());
    for minute in [0, 5, 20] {
        let now = 1_000 + minute * MIN;
        record = due(&look, record, CheckIn::Every(1_200), 1_000, now).1;
    }
    assert_eq!(
        record.unwrap().render().unwrap(),
        r#"{"format":1,"kept":{"findings":{"red 7 50":{"begun":1000,"said":1300}},"woken":2200,"checkedIn":2200,"looked":2200}}"#
    );
}

/// Whoever may not wake keeps the look, and the same is due a minute later.
#[test]
fn what_was_not_said_is_due_again() {
    let look = judged(vec![red(7, 50)]);
    let every = CheckIn::default();
    let mut record = Some(Record::default());
    for minute in 0..=40 {
        let (due, after) = devkit_next::due(&look, record, every, NOW, NOW + minute * MIN);
        assert_eq!(
            (due.findings.len(), due.check_in),
            (usize::from(minute >= 5), minute >= 30)
        );
        record = after;
    }
}

/// It holds what stands there and what was said in the last two hours.
#[test]
fn the_record_does_not_grow() {
    let mut record = Some(Record::default());
    let mut most = 0;
    for minute in 0..2 * DAY {
        // Every 10 minutes another run is red.
        let look = judged(vec![red(7, u64::try_from(minute / 10).unwrap())]);
        record = due(&look, record, CheckIn::Off, NOW, NOW + minute * MIN).1;
        let text = record.as_ref().unwrap().render().unwrap();
        most = most.max(text.matches("\"begun\"").count());
    }
    // One is said every 20 minutes, which is every second one.
    assert_eq!(most, 7);
}

#[test]
fn the_time_of_the_check_in_is_a_setting() {
    let ok = [
        ("30m", CheckIn::Every(1_800)),
        (" 45m ", CheckIn::Every(2_700)),
        ("15m", CheckIn::Every(900)),
        ("12h", CheckIn::Every(43_200)),
        ("1h30m", CheckIn::Every(5_400)),
        ("off", CheckIn::Off),
    ];
    for (text, expected) in ok {
        assert_eq!(CheckIn::parse(text), Ok(expected), "{text}");
    }
    for text in ["", "14m59s", "12h1s", "0", "never", "-30m", "half an hour"] {
        assert!(CheckIn::parse(text).is_err(), "{text}");
    }
}

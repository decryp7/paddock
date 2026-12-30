//! Which session is watched.

use devkit_next::{
    Answer, Asker, Event, Fact, Idle, Pause, Place, Process, Unread, Watching, step, watching,
};

const NOW: i64 = 1_798_423_200;
const WHY: &str = "lost";
const EARLIER: i64 = NOW - 10;
const LATER: i64 = NOW - 9;

const fn process(pid: u32) -> Process {
    Process {
        pid,
        started: 1_798_000_000_000_000,
    }
}

const WATCHER: Process = process(90);

fn asker(session: &str, pid: u32) -> Asker {
    Asker {
        session: session.into(),
        process: process(pid),
        at: Some(LATER),
        may: Fact::Is(true),
    }
}

fn held() -> Place {
    Place {
        session: "tide".into(),
        process: process(7),
        since: NOW - 900,
        last: EARLIER,
        watcher: Some(process(80)),
        paused: None,
        failed: None,
        jobs: None,
    }
}

fn ended(helpers: Fact<usize>) -> Event {
    Event::TurnEnded {
        helpers,
        jobs: Some(2),
        watcher: WATCHER,
    }
}

/// The place is held, or was held, by session "tide" in process 7.
#[test]
fn who_gets_the_place() {
    use Answer::{Free, MayNot, Mine, NotKnown, Others};
    let one = || ended(Fact::Is(1));
    let alone = || ended(Fact::Is(0));
    let esc = || Event::Paused(Pause::Stopped);
    let runs = || Some(Fact::Is(true));
    let gone = || Some(Fact::Is(false));
    let lost = || Some(Fact::NotKnown(WHY));
    // (what it is, whether the holder runs or `None` without a place, who asks, what happens, the answer)
    let rows = [
        ("its own turn", runs(), ("tide", 7), alone(), Mine),
        ("after /clear", runs(), ("neap", 7), alone(), Mine),
        ("itself, unseen", lost(), ("tide", 7), alone(), Mine),
        ("its own Esc", runs(), ("tide", 7), esc(), Mine),
        ("another turn", runs(), ("neap", 8), one(), Others),
        ("another asks", runs(), ("neap", 8), Event::Asked, Others),
        ("another's Esc", runs(), ("neap", 8), esc(), Others),
        (
            "the same number elsewhere",
            runs(),
            ("tide", 8),
            one(),
            Others,
        ),
        ("another wants it", runs(), ("neap", 8), Event::Here, Mine),
        (
            "holder not known",
            lost(),
            ("neap", 8),
            one(),
            NotKnown(WHY),
        ),
        (
            "not known, wants it",
            lost(),
            ("neap", 8),
            Event::Here,
            Mine,
        ),
        ("no answer", Some(Fact::HasNone), ("neap", 8), one(), {
            NotKnown("nobody says whether its process runs")
        }),
        ("goes on after an end", gone(), ("tide", 8), alone(), Mine),
        ("gone, with a helper", gone(), ("neap", 8), one(), Mine),
        ("gone, alone", gone(), ("neap", 8), alone(), Free),
        ("gone, asks", gone(), ("neap", 8), Event::Asked, Mine),
        ("gone, Esc", gone(), ("tide", 8), esc(), Free),
        ("gone, failed", gone(), ("tide", 8), Event::Failed, Free),
        ("another failed", runs(), ("neap", 8), Event::Failed, Others),
        ("new, with a helper", None, ("neap", 8), one(), Mine),
        ("new, alone", None, ("neap", 8), alone(), Free),
        (
            "helpers not known",
            None,
            ("neap", 8),
            ended(Fact::NotKnown(WHY)),
            NotKnown(WHY),
        ),
        (
            "not known, the same session",
            gone(),
            ("tide", 8),
            ended(Fact::NotKnown(WHY)),
            Mine,
        ),
        (
            "no helpers ever",
            None,
            ("neap", 8),
            ended(Fact::HasNone),
            Free,
        ),
        ("new, asks", None, ("neap", 8), Event::Asked, Mine),
    ];
    for (name, runs, (session, pid), event, expected) in rows {
        let before = runs.is_some().then(held);
        let who = asker(session, pid);
        let runs = runs.unwrap_or(Fact::Is(false));
        let look = |who: &Asker| step(before.clone(), runs.clone(), who, event.clone(), NOW);
        let (after, answer) = look(&who);
        assert_eq!(answer, expected, "{name}");
        let same = before.as_ref().is_some_and(|b| b.process == who.process);
        if answer != Mine {
            assert_eq!(after, before, "{name}: nothing changes");
        } else {
            let after = after.unwrap();
            assert_eq!(
                (after.session.as_str(), after.process),
                (session, who.process)
            );
            assert_eq!(after.since, if same { NOW - 900 } else { NOW }, "{name}");
            assert!(same || after.last == LATER, "{name}");
        }
        // Who may not have a place gets none, whatever happens. Who has it keeps it.
        for (may, expected) in [
            (Fact::Is(false), MayNot),
            (Fact::NotKnown("odd"), NotKnown("odd")),
            (
                Fact::HasNone,
                NotKnown("nobody says what kind of session it is"),
            ),
        ] {
            let (after, other) = look(&Asker { may, ..who.clone() });
            if answer == Mine && !same {
                assert_eq!((after, other), (before.clone(), expected), "{name}");
            } else {
                // Helpers that nobody knows of matter only in a session that may be watched at all.
                let never = name == "helpers not known" && expected == MayNot;
                assert_eq!(other, if never { MayNot } else { answer }, "{name}");
            }
        }
    }
}

/// Only a turn that ends normally names a watcher and ends a pause.
#[test]
fn a_pause_lasts_until_a_turn_ends_normally() {
    let me = asker("tide", 7);
    let mut place = Some(held());
    let old = Some(process(80));
    let rows = [
        (Event::Failed, old, None),
        (Event::Paused(Pause::Limit), old, Some(Pause::Limit)),
        (Event::Paused(Pause::Stopped), old, Some(Pause::Stopped)),
        (Event::Asked, old, Some(Pause::Stopped)),
        (Event::Here, old, Some(Pause::Stopped)),
        (ended(Fact::NotKnown(WHY)), Some(WATCHER), None),
    ];
    for (event, watcher, paused) in rows {
        place = step(place, Fact::Is(true), &me, event.clone(), NOW).0;
        let now = place.as_ref().unwrap();
        assert_eq!((now.watcher, now.paused), (watcher, paused), "{event:?}");
        let turn = matches!(event, Event::TurnEnded { .. });
        // Only the failed turn leaves its time, until one ends normally. A pause does not end with it.
        assert_eq!(now.failed, (!turn).then_some(NOW), "{event:?}");
        assert_eq!(now.jobs, turn.then_some(2), "{event:?}");
    }
    // A new holder begins without a watcher of the old one.
    let (moved, _) = step(place, Fact::Is(true), &asker("neap", 8), Event::Here, NOW);
    let moved = moved.unwrap();
    assert_eq!((moved.watcher, moved.paused), (None, None));
}

#[test]
fn a_damaged_place_is_no_free_one() {
    let mut place = held();
    place.paused = Some(Pause::Limit);
    let text = place.render().unwrap();
    assert_eq!(Place::parse(&text), Ok(place));
    let with = |from: &str, to: &str| {
        assert!(text.contains(from), "{text}");
        text.replacen(from, to, 1)
    };
    let bad = [
        String::new(),
        "{}".into(),
        text[..text.len() - 2].into(),
        with("\"since\"", "\"moon\":1,\"since\""),
        with("\"pid\"", "\"moon\":1,\"pid\""),
        with("\"pid\":7", "\"pid\":-7"),
        with("\"limit\"", "\"tired\""),
    ];
    for text in bad {
        assert_eq!(Place::parse(&text), Err(Unread::Damaged), "{text}");
    }
    let newer = with("\"format\":1", "\"format\":2");
    assert_eq!(Place::parse(&newer), Err(Unread::Newer));
    let older = with("\"format\":1", "\"format\":0");
    assert_eq!(Place::parse(&older), Err(Unread::Older));
    let odd = paddock_testkit::never_panics(&paddock_testkit::corpus(text.as_bytes()), |t| {
        let read = Place::parse(&String::from_utf8_lossy(t));
        assert!(read.is_ok() || !read.unwrap_err().to_string().is_empty());
    });
    assert!(odd.is_empty());
}

/// Hooks overtake each other, for example while the tool builds itself: what happened later holds, whichever is told last.
#[test]
fn an_older_event_changes_nothing() {
    use Answer::{Mine, Overtaken};
    let esc = || Event::Paused(Pause::Stopped);
    let turn = || ended(Fact::Is(1));
    let (limit, stopped) = (Some(Pause::Limit), Some(Pause::Stopped));
    let month = LATER + 30 * 86_400;
    // (what it is, when the last one happened, the event and when, the answer, the pause after it); before it there is the pause `Limit`
    let rows = [
        ("in time", EARLIER, turn(), LATER, Mine, None),
        ("at the same moment", LATER, turn(), LATER, Mine, None),
        (
            "the late end of a turn",
            LATER,
            turn(),
            EARLIER,
            Overtaken,
            limit,
        ),
        (
            "the late error",
            LATER,
            Event::Failed,
            EARLIER,
            Overtaken,
            limit,
        ),
        (
            "the error in time",
            EARLIER,
            Event::Failed,
            LATER,
            Mine,
            limit,
        ),
        ("the late Esc", LATER, esc(), EARLIER, Overtaken, limit),
        ("the Esc in time", EARLIER, esc(), LATER, Mine, stopped),
        (
            "the last one is a month ahead",
            month,
            turn(),
            LATER,
            Mine,
            None,
        ),
        (
            "this one is a month ahead",
            EARLIER,
            turn(),
            month,
            Mine,
            None,
        ),
        ("who asks late", LATER, Event::Asked, EARLIER, Mine, limit),
        (
            "who wants it late",
            LATER,
            Event::Here,
            EARLIER,
            Mine,
            limit,
        ),
        (
            "who asks in time",
            EARLIER,
            Event::Asked,
            LATER,
            Mine,
            limit,
        ),
    ];
    let known = rows.map(|(name, last, event, at, expected, paused)| {
        (name, last, event, Some(at), expected, paused)
    });
    // Nobody knows when it happened.
    let unknown = [
        ("some turn", LATER, turn(), None, Mine, None),
        ("some Esc", LATER, esc(), None, Mine, stopped),
        ("some error", LATER, Event::Failed, None, Mine, limit),
    ];
    for (name, last, event, at, expected, paused) in known.into_iter().chain(unknown) {
        let before = Place {
            last,
            paused: limit,
            ..held()
        };
        let who = Asker {
            at,
            ..asker("tide", 7)
        };
        let tells = matches!(
            event,
            Event::TurnEnded { .. } | Event::Paused(_) | Event::Failed
        );
        let (after, answer) = step(Some(before.clone()), Fact::Is(true), &who, event, NOW);
        let after = after.unwrap();
        assert_eq!((answer, after.paused), (expected, paused), "{name}");
        if tells && answer == Mine {
            assert_eq!(after.last, at.unwrap_or(last), "{name}");
        } else {
            assert_eq!(after, before, "{name}");
        }
    }
    // Another session wants it, but the holder told something later. When the holder is gone, that holds nothing back.
    let here = |last, at, runs| {
        let before = Place { last, ..held() };
        let who = Asker {
            at: Some(at),
            ..asker("neap", 8)
        };
        step(Some(before), Fact::Is(runs), &who, Event::Here, NOW).1
    };
    assert_eq!(here(LATER, EARLIER, true), Overtaken);
    assert_eq!(here(EARLIER, LATER, true), Mine);
    assert_eq!(here(month, LATER, true), Mine);
    assert_eq!(here(LATER, EARLIER, false), Mine);
}

/// A turn that ended before the failed one is told after it. No other watcher begins, so its own may stay, and the failure stays known.
#[test]
fn a_late_turn_end_may_watch_after_a_failed_one() {
    let me = Asker {
        at: Some(EARLIER),
        ..asker("tide", 7)
    };
    let failed = Place {
        last: LATER,
        failed: Some(NOW),
        ..held()
    };
    let told = |place: &Place, event| step(Some(place.clone()), Fact::Is(true), &me, event, NOW);
    let watched = Place {
        watcher: Some(WATCHER),
        ..failed.clone()
    };
    assert_eq!(
        told(&failed, ended(Fact::Is(0))),
        (Some(watched), Answer::Mine)
    );
    let paused = Place {
        paused: Some(Pause::Stopped),
        ..failed
    };
    // After a normal end of a turn, which began a watcher of its own, the late one gets nothing either.
    let normal = Place {
        last: LATER,
        ..held()
    };
    for place in [paused, normal] {
        let same = (Some(place.clone()), Answer::Overtaken);
        assert_eq!(told(&place, ended(Fact::Is(0))), same);
    }
}

/// The processes decide, and what the place says is only the reason.
#[test]
fn whether_somebody_watches_is_asked_of_the_processes() {
    let (runs, gone) = (|| Fact::Is(true), || Fact::Is(false));
    let lost = || Fact::NotKnown(WHY);
    let calm = held();
    let failed = Place {
        failed: Some(NOW - 5),
        ..held()
    };
    let paused = Place {
        paused: Some(Pause::Limit),
        ..failed.clone()
    };
    let before = Some(EARLIER - 1);
    let rows = [
        ("free", None, gone(), gone(), None, Watching::Nobody),
        (
            "closed",
            Some(&paused),
            gone(),
            runs(),
            None,
            Watching::Gone,
        ),
        ("runs", Some(&calm), runs(), runs(), before, Watching::Runs),
        // The one of the turn before.
        (
            "still runs",
            Some(&failed),
            runs(),
            runs(),
            None,
            Watching::Runs,
        ),
        (
            "holder lost",
            Some(&calm),
            lost(),
            runs(),
            None,
            Watching::Runs,
        ),
        (
            "watcher lost",
            Some(&failed),
            runs(),
            lost(),
            None,
            Watching::NotKnown(WHY),
        ),
        (
            "paused",
            Some(&paused),
            runs(),
            gone(),
            Some(NOW),
            Watching::Idle(Idle::Paused(Pause::Limit, EARLIER)),
        ),
        (
            "failed",
            Some(&failed),
            runs(),
            gone(),
            Some(NOW),
            Watching::Idle(Idle::Failed(NOW - 5)),
        ),
        (
            "woken, and nothing followed",
            Some(&calm),
            runs(),
            gone(),
            Some(EARLIER),
            Watching::Idle(Idle::Woken(EARLIER)),
        ),
        (
            "crashed",
            Some(&calm),
            runs(),
            gone(),
            before,
            Watching::Idle(Idle::Ended),
        ),
        (
            "none began",
            Some(&calm),
            runs(),
            Fact::HasNone,
            None,
            Watching::Idle(Idle::Ended),
        ),
    ];
    for (name, place, holder, watcher, woken, expected) in rows {
        assert_eq!(watching(place, holder, watcher, woken), expected, "{name}");
    }
}

/// The whole text. Whoever has to change it raises the number of the format: an older devkit takes an unknown field for damage.
#[test]
fn the_written_form_of_the_place_is_fixed() {
    let place = Place {
        paused: Some(Pause::Stopped),
        failed: Some(NOW),
        jobs: Some(2),
        ..held()
    };
    assert_eq!(
        place.render().unwrap(),
        concat!(
            r#"{"format":1,"kept":{"session":"tide","process":{"pid":7,"started":1798000000000000},"since":1798422300,"#,
            r#""last":1798423190,"watcher":{"pid":80,"started":1798000000000000},"paused":"stopped","failed":1798423200,"jobs":2}}"#
        )
    );
}

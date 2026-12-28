//! Which session is watched.

use devkit_next::{Answer, Asker, Event, Fact, Pause, Place, Process, Unread, step};

const NOW: i64 = 1_798_423_200;
const WHY: &str = "lost";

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
        may: Fact::Is(true),
    }
}

fn held() -> Place {
    Place {
        session: "tide".into(),
        process: process(7),
        since: NOW - 900,
        watcher: Some(process(80)),
        paused: None,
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
        ("new, with a helper", None, ("neap", 8), one(), Mine),
        ("new, alone", None, ("neap", 8), alone(), Free),
        (
            "helpers not known",
            None,
            ("neap", 8),
            { ended(Fact::NotKnown(WHY)) },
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
        }
        // Who may not have a place gets none, whatever happens. Who has it keeps it.
        for (may, expected) in [
            (Fact::Is(false), MayNot),
            (Fact::NotKnown(WHY), NotKnown(WHY)),
            (
                Fact::HasNone,
                NotKnown("nobody says what kind of session it is"),
            ),
        ] {
            let (after, other) = look(&Asker { may, ..who.clone() });
            if answer == Mine && !same {
                assert_eq!((after, other), (before.clone(), expected), "{name}");
            } else {
                assert_eq!(other, answer, "{name}");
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
    assert_eq!(Place::parse(&newer), Err(Unread::Other));
    let odd = paddock_testkit::never_panics(&paddock_testkit::corpus(text.as_bytes()), |t| {
        let read = Place::parse(&String::from_utf8_lossy(t));
        assert!(read.is_ok() || !read.unwrap_err().to_string().is_empty());
    });
    assert!(odd.is_empty());
}

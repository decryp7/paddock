//! What a watcher does next, and the hours in which nobody is woken.

use devkit_next::{Around, End, Fact, Next, Pause, Place, Process, Quiet, Watcher};

const BEGAN: i64 = 1_798_423_200;
const MIN: i64 = 60;
const ME: Process = Process {
    pid: 80,
    started: 1_798_423_200_000_000,
};

fn place(watcher: Option<Process>, paused: Option<Pause>) -> Fact<Option<Place>> {
    Fact::Is(Some(Place {
        session: "tide".into(),
        process: Process { pid: 7, ..ME },
        since: BEGAN,
        last: 0,
        watcher,
        paused,
        failed: None,
        jobs: None,
    }))
}

#[test]
fn a_watcher_ends_when_nobody_would_hear_it() {
    use Next::{End as Ends, Look, Renew, Wait};
    const LOST: Fact<bool> = Fact::NotKnown("lost");
    let mine = || place(Some(ME), None);
    let (yes, no) = (Fact::Is(true), Fact::Is(false));
    let other = Process { pid: 81, ..ME };
    let same_number = Process { started: 1, ..ME };
    // (what it is, the session runs, the hook runs, the place, its minutes, minutes since its last look, what it does)
    let rows = [
        ("at once", &yes, &yes, mine(), 0, None, Look),
        ("a moment later", &yes, &yes, mine(), 1, Some(1), Wait),
        ("almost", &yes, &yes, mine(), 9, Some(4), Wait),
        ("after 5 minutes", &yes, &yes, mine(), 10, Some(5), Look),
        (
            "the clock was set back",
            &yes,
            &yes,
            mine(),
            10,
            Some(-60),
            Look,
        ),
        (
            "the session is gone",
            &no,
            &yes,
            mine(),
            10,
            Some(5),
            Ends(End::Session),
        ),
        (
            "the hook is gone",
            &yes,
            &no,
            mine(),
            10,
            Some(5),
            Ends(End::Hook),
        ),
        (
            "nobody knows of either",
            &LOST,
            &LOST,
            mine(),
            10,
            Some(5),
            Look,
        ),
        (
            "a newer one",
            &yes,
            &yes,
            place(Some(other), None),
            1,
            Some(1),
            Ends(End::Replaced),
        ),
        (
            "the same number",
            &yes,
            &yes,
            place(Some(same_number), None),
            1,
            Some(1),
            Ends(End::Replaced),
        ),
        (
            "another session took it",
            &yes,
            &yes,
            place(None, None),
            1,
            Some(1),
            Ends(End::Replaced),
        ),
        (
            "the place is free",
            &yes,
            &yes,
            Fact::Is(None),
            1,
            Some(1),
            Ends(End::Replaced),
        ),
        (
            "paused",
            &yes,
            &yes,
            place(Some(ME), Some(Pause::Stopped)),
            10,
            Some(5),
            Ends(End::Paused),
        ),
        (
            "the place can't be read",
            &yes,
            &yes,
            Fact::NotKnown("lost"),
            10,
            Some(5),
            Wait,
        ),
        (
            "23 hours, almost",
            &yes,
            &yes,
            mine(),
            23 * 60 - 1,
            Some(5),
            Look,
        ),
        ("23 hours", &yes, &yes, mine(), 23 * 60, Some(5), Renew),
        (
            "tried a moment ago",
            &yes,
            &yes,
            mine(),
            23 * 60 + 1,
            Some(1),
            Wait,
        ),
        (
            "23 hours and a half",
            &yes,
            &yes,
            mine(),
            23 * 60 + 30,
            Some(5),
            Ends(End::Over),
        ),
        (
            "the same, unread",
            &yes,
            &yes,
            Fact::NotKnown("lost"),
            24 * 60,
            Some(5),
            Ends(End::Over),
        ),
    ];
    for (name, session, hook, place, ran, looked, expected) in rows {
        let now = BEGAN + ran * MIN;
        let watcher = Watcher {
            process: ME,
            began: BEGAN,
            looked: looked.map(|ago| now - ago * MIN),
            tries: if ran >= 23 * 60 + 30 { 6 } else { 0 },
        };
        let around = Around {
            session: session.clone(),
            hook: hook.clone(),
            place,
        };
        assert_eq!(watcher.next(&around, now), expected, "{name}");
    }
}

#[test]
fn the_quiet_hours_may_go_over_midnight() {
    let at = |text: &str| {
        let (h, m) = text.split_once(':').unwrap();
        h.parse::<u16>().unwrap() * 60 + m.parse::<u16>().unwrap()
    };
    let rows = [
        (
            "23:00-07:00",
            ["23:00", "00:00", "06:59"],
            ["22:59", "07:00", "12:00"],
        ),
        (
            " 12:30 - 13:00 ",
            ["12:30", "12:45", "12:59"],
            ["12:29", "13:00", "00:00"],
        ),
        ("00:00-23:59", ["00:00", "12:00", "23:58"], ["23:59"; 3]),
    ];
    for (text, quiet, loud) in rows {
        let hours = Quiet::parse(text).unwrap();
        let shown: Vec<String> = hours
            .to_string()
            .split(" to ")
            .map(str::to_string)
            .collect();
        assert_eq!(Quiet::parse(&shown.join("-")), Ok(hours));
        for minute in quiet {
            assert!(hours.holds(at(minute)), "{text} {minute}");
        }
        for minute in loud {
            assert!(!hours.holds(at(minute)), "{text} {minute}");
        }
    }
    let odd = [
        "",
        "23:00",
        "23:00-",
        "24:00-07:00",
        "23:60-07:00",
        "7:00-9:00",
        "07:00-07:00",
        "+1:00-07:00",
        "23:00-07:00-08:00",
        "$(id)",
    ];
    for text in odd {
        assert!(Quiet::parse(text).is_err(), "{text}");
    }
}

/// It sleeps with the machine for as long as that takes. Six tries are left after it, a look apart, however long it sleeps between them.
#[test]
fn it_tries_six_times_to_be_renewed() {
    let around = |known| Around {
        session: Fact::Is(true),
        hook: Fact::Is(true),
        place: if known {
            place(Some(ME), None)
        } else {
            Fact::NotKnown("lost")
        },
    };
    let now = BEGAN + 60 * 60 * MIN;
    for (tries, ago, expected) in [
        (0, 5, Next::Renew),
        (5, 540, Next::Renew),
        (5, 4, Next::Wait),
        (6, 4, Next::Wait),
        (6, 5, Next::End(End::Over)),
    ] {
        let watcher = Watcher {
            process: ME,
            began: BEGAN,
            looked: Some(now - ago * MIN),
            tries,
        };
        for known in [true, false] {
            let next = watcher.next(&around(known), now);
            assert_eq!(next, expected, "{tries} {ago} {known}");
        }
    }
}

use super::*;

const NOW: i64 = 10_000;
const ME: Process = Process { pid: 7, started: 1 };

/// The times stand there as they are.
fn said(change: impl FnOnce(&mut Watched, &mut Place)) -> String {
    let mut place = Place {
        session: "tide".into(),
        process: ME,
        since: 100,
        last: 300,
        watcher: Some(Process { pid: 80, started: 1 }),
        paused: None,
        failed: None,
        jobs: Some(1),
    };
    let mut watched = Watched {
        own: Some(ME),
        place: Ok(None),
        session: Fact::Is(true),
        watcher: Fact::Is(true),
        every: CheckIn::default(),
        checked_in: Some(400),
        woken: None,
        quiet: None,
        aside: vec![],
        last: vec!["ends: it ran".into()],
    };
    change(&mut watched, &mut place);
    if watched.place == Ok(None) && watched.session != Fact::HasNone {
        watched.place = Ok(Some(place));
    }
    lines(&watched, NOW, &|at| format!("<{at}>")).join("\n")
}

const EVERY: &str = "\n  check-in every 30 min, counted from <400> (git config devkit.checkin)";
const OWN: &str = "\n  the session's own scheduled prompts, which wake it too: 1";

#[test]
fn it_says_who_is_watched_and_what_starts_the_watcher() {
    type Change = fn(&mut Watched, &mut Place);
    let rows: [(Change, &str); 10] = [
        (|_, _| (), "WATCHER  runs, for this session since <100>"),
        (|w, _| w.own = None, "WATCHER  runs, for the session in process 7 since <100>"),
        (
            |w, _| w.watcher = Fact::Is(false),
            "WATCHER  doesn't run, for this session since <100>. The next normal end of a turn starts it",
        ),
        (
            |w, p| (w.watcher, p.failed) = (Fact::Is(false), Some(350)),
            "WATCHER  doesn't run since <350>, because a turn failed or was ended by a program, for this session since <100>. \
             The next normal end of a turn starts it",
        ),
        (
            |w, _| (w.watcher, w.woken) = (Fact::Is(false), Some(500)),
            "WATCHER  doesn't run: it woke the session at <500>, and no turn has ended since, for this session since <100>. \
             The next normal end of a turn starts it",
        ),
        // The one from the turn before still runs.
        (|_, p| p.failed = Some(350), "WATCHER  runs, for this session since <100>"),
        (
            |w, p| (w.watcher, p.paused) = (Fact::Is(false), Some(Pause::Stopped)),
            "WATCHER  paused since <300>, because a turn was stopped, for this session since <100>. The next normal end of a turn starts it",
        ),
        (
            |w, p| (w.watcher, p.paused) = (Fact::Is(false), Some(Pause::Limit)),
            "WATCHER  paused since <300>, because the plan's limit is used up, for this session since <100>. The next normal end of a turn starts it",
        ),
        (
            |w, _| w.watcher = Fact::NotKnown("lost"),
            "WATCHER  not known: lost, for this session since <100>. The next normal end of a turn starts it",
        ),
        (
            |w, _| w.session = Fact::NotKnown("lost"),
            "WATCHER  runs, for this session since <100>",
        ),
    ];
    for (change, expected) in rows {
        let said = said(change);
        let last = if expected.ends_with("starts it") {
            "\n  last said: ends: it ran"
        } else {
            ""
        };
        assert_eq!(said, format!("{expected}{last}{EVERY}{OWN}"));
    }
    let gone = said(|w, _| w.session = Fact::Is(false));
    assert!(
        gone.contains("the session it watched is gone. Next: `./dev next --here`") && gone.lines().count() == 1,
        "{gone}"
    );
    let free = said(|w, _| w.session = Fact::HasNone);
    assert!(
        free.starts_with("WATCHER  watches nobody. Next: ") && free.lines().count() == 1,
        "{free}"
    );
    let lost = said(|w, _| w.place = Err("place.json is damaged".into()));
    assert_eq!(lost, "WATCHER  not known: place.json is damaged");
}

#[test]
fn it_says_what_is_not_said_any_more() {
    let off = said(|w, _| w.every = CheckIn::Off);
    assert!(
        off.contains("the check-in is off (git config devkit.checkin), so nobody asks for"),
        "{off}"
    );
    let quiet = said(|w, _| w.quiet = Quiet::parse("23:00-07:00").ok());
    assert!(quiet.contains("nobody is woken from 23:00 to 07:00"), "{quiet}");
    let alone = said(|_, p| p.jobs = Some(0));
    assert!(
        alone.contains("no scheduled prompt of its own, so nobody notices a turn that fails"),
        "{alone}"
    );
    assert!(said(|_, p| p.jobs = None).contains("scheduled prompt of its own is not known"));
    let aside = said(|w, _| w.aside = vec!["/x/place.json.damaged".into()]);
    assert!(aside.contains("put aside: /x/place.json.damaged. Look at it"), "{aside}");
}

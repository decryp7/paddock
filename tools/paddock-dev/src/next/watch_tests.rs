use super::*;
use devkit_next::{Answer, Asker, Event, Finding, Kind, Pause};
use std::cell::{Cell, RefCell};

const NOW: i64 = 1_798_423_200;
const MIN: i64 = 60;

/// A machine whose clock moves on a minute with each rest.
struct Made {
    folder: Folder,
    now: Cell<i64>,
    /// Asked with the minutes since the beginning.
    session: fn(i64) -> Fact<bool>,
    hook: fn(i64) -> Fact<bool>,
    may: fn(i64) -> Fact<bool>,
    /// Since when a run is red, in minutes.
    red: Option<i64>,
    settings: fn(i64) -> Settings,
    /// Happens while the look is under way.
    during: fn(&Folder, i64),
    /// Happens at each rest.
    then: fn(&Folder, i64),
    log: RefCell<Vec<String>>,
}

impl Made {
    fn ran(&self) -> i64 {
        (self.now.get() - NOW) / MIN
    }
}

impl World for Made {
    fn now(&self) -> i64 {
        self.now.get()
    }
    /// It begins at 22:00.
    fn minute(&self) -> u16 {
        u16::try_from((22 * 60 + self.ran()) % (24 * 60)).unwrap()
    }
    fn session(&self) -> Fact<bool> {
        (self.session)(self.ran())
    }
    fn hook(&self) -> Fact<bool> {
        (self.hook)(self.ran())
    }
    fn settings(&self, _last: Settings) -> Settings {
        (self.settings)(self.ran())
    }
    fn judged(&self, _silence: Silence) -> Judged {
        (self.during)(&self.folder, self.ran());
        let red = self.red.filter(|at| *at <= self.ran());
        let kind = Kind::Red { entry: 7, run: 50 };
        Judged {
            findings: red.map(|_| Finding { kind, since: None }).into_iter().collect(),
            ..Judged::default()
        }
    }
    fn may_wake(&self) -> Fact<bool> {
        (self.may)(self.ran())
    }
    fn rest(&self) {
        self.now.set(self.now.get() + MIN);
        (self.then)(&self.folder, self.ran());
    }
    fn log(&self, line: &str) {
        self.log.borrow_mut().push(line.into());
    }
}

const ME: Process = Process { pid: 80, started: 1 };
const YES: fn(i64) -> Fact<bool> = |_| Fact::Is(true);

fn asker() -> Asker {
    Asker {
        session: "tide".into(),
        process: Process { pid: 7, started: 1 },
        at: None,
        may: Fact::Is(true),
    }
}

fn change(folder: &Folder, event: Event) {
    let changed = folder.change(&asker(), event, &|| NOW, &mut |_| ());
    assert_eq!(changed, Ok(Answer::Mine));
}

fn turn(watcher: Process) -> Event {
    Event::TurnEnded {
        helpers: Fact::Is(1),
        jobs: Some(0),
        watcher,
    }
}

/// The session's turn has ended, and `ME` watches. It checks in every 30 minutes.
fn made(dir: &tempfile::TempDir) -> Made {
    let folder = Folder::for_test(dir.path());
    change(&folder, turn(ME));
    Made {
        folder,
        now: Cell::new(NOW),
        session: YES,
        hook: YES,
        may: YES,
        red: None,
        settings: |_| Settings::default(),
        during: |_, _| (),
        then: |_, _| (),
        log: RefCell::default(),
    }
}

/// What came of it: the minutes it ran, the reasons in its words, and the last line of the log.
fn run(world: &Made) -> (i64, Vec<String>, String) {
    let text = watch(&world.folder, ME, world).unwrap_or_default();
    let reasons = text.lines().filter_map(|l| l.strip_prefix("Reason: ").map(str::to_string));
    (world.ran(), reasons.collect(), world.log.borrow().last().unwrap().clone())
}

const OFF: fn(i64) -> Settings = |_| Settings {
    every: CheckIn::Off,
    silence: Silence::parse("30m").unwrap(),
    quiet: None,
};

#[test]
fn it_wakes_for_a_finding_and_for_the_check_in() {
    let dir = tempfile::tempdir().unwrap();
    let mut world = made(&dir);
    world.red = Some(7);
    // Seen at 10 minutes, and said when it stood there for 5.
    let (ran, reasons, log) = run(&world);
    assert_eq!((ran, reasons.len()), (15, 1));
    assert!(reasons[0].starts_with("entry 7 has the red run 50"), "{reasons:?}");
    assert!(log.starts_with("wakes the session:\nFrom the devkit: "), "{log}");
    // The next one goes on with the same record: the check-in counts from the first look.
    change(&world.folder, turn(ME));
    let (ran, reasons, _) = run(&world);
    assert_eq!((ran, reasons), (30, vec!["check-in, 30 minutes are over.".to_string()]));
}

#[test]
fn it_ends_without_a_word_when_nobody_would_hear_it() {
    type Change = (&'static str, fn(&mut Made), i64, &'static str);
    let rows: [Change; 6] = [
        ("session", |w| w.session = |m| Fact::Is(m < 3), 3, "the session is gone"),
        ("hook", |w| w.hook = |m| Fact::Is(m < 3), 3, "the harness ended the hook"),
        (
            "Esc",
            |w| {
                w.then = |f, m| {
                    if m == 4 {
                        change(f, Event::Paused(Pause::Stopped))
                    }
                }
            },
            4,
            "paused",
        ),
        (
            "limit",
            |w| {
                w.then = |f, m| {
                    if m == 4 {
                        change(f, Event::Paused(Pause::Limit))
                    }
                }
            },
            4,
            "paused",
        ),
        (
            "newer",
            |w| {
                w.then = |f, m| {
                    if m == 4 {
                        change(f, turn(Process { pid: 81, started: 1 }))
                    }
                }
            },
            4,
            "a newer watcher",
        ),
        // A turn that failed begins no new watcher, so the old one goes on until something else ends it.
        (
            "failed",
            |w| {
                w.then = |f, m| {
                    if m == 4 {
                        change(f, Event::Failed)
                    }
                };
                w.session = |m| Fact::Is(m < 9);
            },
            9,
            "the session is gone",
        ),
    ];
    for (name, set, ran, why) in rows {
        let dir = tempfile::tempdir().unwrap();
        let mut world = made(&dir);
        set(&mut world);
        let (at, reasons, log) = run(&world);
        assert_eq!((at, reasons.len()), (ran, 0), "{name}");
        assert!(log.starts_with("ends: ") && log.contains(why), "{name}: {log}");
    }
}

/// Each of these holds the check-in back for a while, and it comes at the next look after that. The log says why, once.
#[test]
fn what_holds_a_wake_up_back_only_delays_it() {
    type Change = (&'static str, fn(&mut Made), i64, &'static str);
    let rows: [Change; 5] = [
        (
            "open question",
            |w| w.may = |m| Fact::Is(m >= 47),
            50,
            "a question or a permission is open",
        ),
        (
            "no answer",
            |w| {
                w.may = |m| {
                    if m < 47 {
                        Fact::NotKnown("claude gave no list")
                    } else {
                        Fact::Is(true)
                    }
                }
            },
            50,
            "claude gave no list",
        ),
        (
            "quiet hours",
            |w| {
                w.settings = |_| Settings {
                    quiet: Quiet::parse("22:03-22:52").ok(),
                    ..Settings::default()
                }
            },
            55,
            "quiet hours",
        ),
        (
            "another setting",
            |w| {
                w.settings = |m| Settings {
                    every: CheckIn::parse(if m < 20 { "2h" } else { "50m" }).unwrap(),
                    ..Settings::default()
                }
            },
            50,
            "",
        ),
        (
            "unread place",
            |w| {
                w.then = |f, m| {
                    // Another program damaged the file, and somebody asked for the place on purpose.
                    if m == 28 {
                        f.damage_for_test()
                    }
                    if m == 44 {
                        change(f, Event::Here);
                        change(f, turn(ME))
                    }
                }
            },
            44,
            "can't be read",
        ),
    ];
    for (name, set, ran, why) in rows {
        let dir = tempfile::tempdir().unwrap();
        let mut world = made(&dir);
        set(&mut world);
        let (at, reasons, _) = run(&world);
        assert_eq!((at, reasons.len()), (ran, 1), "{name}: {reasons:?}");
        let log = world.log.borrow();
        let said = log.iter().filter(|l| l.starts_with("wakes nobody: ") && l.contains(why)).count();
        assert_eq!(said, usize::from(!why.is_empty()), "{name}: {log:?}");
    }
}

/// An Esc in the middle of the look: the look says that something is due, and the place says no.
#[test]
fn it_looks_again_right_before_it_wakes() {
    let dir = tempfile::tempdir().unwrap();
    let mut world = made(&dir);
    world.during = |f, m| {
        if m == 30 {
            change(f, Event::Paused(Pause::Stopped))
        }
    };
    let (at, reasons, log) = run(&world);
    assert_eq!((at, reasons.len()), (31, 0), "{log}");
}

/// The harness ends it after a day without a word. It has itself renewed before that, in the quiet hours too.
#[test]
fn it_is_renewed_before_the_day_is_over() {
    let day = 23 * 60;
    let quiet: fn(i64) -> Settings = |_| Settings {
        quiet: Quiet::parse("20:00-23:00").ok(),
        ..OFF(0)
    };
    let dir = tempfile::tempdir().unwrap();
    let mut world = made(&dir);
    world.settings = quiet;
    let (ran, reasons, _) = run(&world);
    assert_eq!((ran, reasons.len()), (day, 1));
    assert!(reasons[0].contains("renewed"), "{reasons:?}");
    // The next waking comes 15 minutes later at the earliest.
    change(&world.folder, turn(ME));
    world.settings = |_| Settings {
        every: CheckIn::parse("15m").unwrap(),
        ..Settings::default()
    };
    assert_eq!(run(&world).0, day + 15);
    // A question is open all the time: it gives up, and says so.
    let dir = tempfile::tempdir().unwrap();
    let mut world = made(&dir);
    world.settings = OFF;
    world.may = |_| Fact::Is(false);
    let (ran, reasons, log) = run(&world);
    assert_eq!((ran, reasons.len()), (day + 30, 0));
    assert!(log.contains("could not wake the session"), "{log}");
}

/// Two at once: the older one still holds the lock, and the new one wakes only when it is gone.
#[test]
fn only_the_holder_of_the_lock_wakes() {
    let dir = tempfile::tempdir().unwrap();
    let mut world = made(&dir);
    world.session = |m| Fact::Is(m < 40);
    let other = world.folder.clone();
    let _held = other.watch().unwrap().unwrap();
    let (ran, reasons, _) = run(&world);
    assert_eq!((ran, reasons.len()), (40, 0));
}

/// Nobody knows for a while whether the session may be watched, for example because `claude` gave no list.
#[test]
fn it_asks_again_until_somebody_knows_whether_it_may_watch() {
    type Row = (&'static str, fn(i64) -> Result<Answer, String>, bool, i64, &'static str);
    let rows: [Row; 6] = [
        ("at once", |_| Ok(Answer::Mine), true, 0, ""),
        ("another's", |_| Ok(Answer::Others), false, 0, ""),
        (
            "later",
            |m| {
                Ok(if m < 3 {
                    Answer::NotKnown("claude gave no list")
                } else {
                    Answer::Mine
                })
            },
            true,
            3,
            "claude gave no list",
        ),
        (
            "a full disk",
            |m| {
                if m < 3 {
                    Err("place.json can't be written".into())
                } else {
                    Ok(Answer::Mine)
                }
            },
            true,
            3,
            "can't be written",
        ),
        (
            "a newer turn",
            |m| Ok(if m < 3 { Answer::NotKnown("lost") } else { Answer::Overtaken }),
            false,
            3,
            "lost",
        ),
        ("never", |_| Ok(Answer::NotKnown("lost")), false, 30, "ends: for half an hour"),
    ];
    for (name, answer, expected, ran, why) in rows {
        let dir = tempfile::tempdir().unwrap();
        let world = made(&dir);
        assert_eq!((claim(&world, &|| answer(world.ran())), world.ran()), (expected, ran), "{name}");
        let log = world.log.borrow();
        let said = log.iter().filter(|l| l.contains(why)).count();
        assert_eq!(
            (log.is_empty(), said),
            (why.is_empty(), usize::from(!why.is_empty())),
            "{name}: {log:?}"
        );
    }
    for (gone, why) in [("session", "the session is gone"), ("hook", "ended the hook")] {
        let dir = tempfile::tempdir().unwrap();
        let mut world = made(&dir);
        let field = if gone == "session" { &mut world.session } else { &mut world.hook };
        *field = |m| Fact::Is(m < 2);
        assert!(!claim(&world, &|| Ok(Answer::NotKnown("lost"))) && world.ran() == 2, "{gone}");
        assert!(world.log.borrow().last().unwrap().contains(why), "{gone}");
    }
}

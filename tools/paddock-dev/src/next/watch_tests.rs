use super::*;
use devkit_next::{Answer, Asker, Event, Finding, Kind, Pause};
use std::cell::{Cell, RefCell};

const NOW: i64 = 1_798_423_200;
const MIN: i64 = 60;

/// A machine whose clock moves on a minute with each rest, or `rests` seconds.
struct Made {
    folder: Folder,
    now: Cell<i64>,
    rests: i64,
    /// Asked with the minutes since the beginning.
    session: fn(i64) -> Fact<bool>,
    hook: fn(i64) -> Fact<bool>,
    may: fn(i64) -> Fact<bool>,
    /// Happens while the question whether it may be woken goes on.
    asked: fn(&Made),
    /// Since when a run is red, in minutes.
    red: Option<i64>,
    settings: fn(i64) -> Settings,
    /// When the look began that is under way, and what it saw then. It takes so many minutes.
    began: RefCell<(i64, Option<Looked>)>,
    takes: fn(i64) -> i64,
    /// Whether the look that began then fails.
    fails: fn(i64) -> bool,
    /// The settings can't be read either.
    mute: bool,
    /// Happens while a look is under way, at this minute.
    during: (i64, fn(&Made)),
    /// The settings that the last answer held: the next look gets them.
    known: Cell<Settings>,
    /// How many looks there were.
    looks: Cell<usize>,
    /// Ended by [`Made::during`].
    gone: Cell<&'static str>,
    /// Another watcher has the right to wake until this minute.
    held: RefCell<Option<(i64, paddock_proc::InstanceLock)>>,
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
        match self.gone.get() {
            "session" => Fact::Is(false),
            _ => (self.session)(self.ran()),
        }
    }
    fn hook(&self) -> Fact<bool> {
        match self.gone.get() {
            "hook" => Fact::Is(false),
            _ => (self.hook)(self.ran()),
        }
    }
    fn begin(&self, last: Settings) {
        assert!(self.began.borrow().1.is_none(), "one look at a time");
        assert_eq!(last, self.known.get());
        self.looks.set(self.looks.get() + 1);
        let red = self.red.filter(|at| *at <= self.ran());
        let kind = Kind::Red { entry: 7, run: 50 };
        let judged = Judged {
            findings: red.map(|_| Finding { kind, since: None }).into_iter().collect(),
            ..Judged::default()
        };
        let settings = (self.settings)(self.ran());
        let quiet = settings.quiet.is_some_and(|q| q.holds(self.minute()));
        let saw = Looked {
            settings: (!self.mute).then_some(settings),
            wrong: String::new(),
            judged: match (self.fails)(self.ran()) {
                true => Err("exit 101".into()),
                false => Ok((!quiet).then_some(judged)),
            },
        };
        *self.began.borrow_mut() = (self.ran(), Some(saw));
    }
    fn looked(&self) -> Option<Looked> {
        if self.ran() == self.during.0 {
            (self.during.1)(self);
        }
        let mut began = self.began.borrow_mut();
        let takes = (self.takes)(began.0);
        if self.ran() < began.0 + takes.min(5) {
            return None;
        }
        let mut saw = began.1.take()?;
        // Whoever looks ends one that hangs.
        if takes > 5 {
            saw.judged = Err("timed out after 300 s".into());
        }
        self.known.set(saw.settings.unwrap_or(self.known.get()));
        Some(saw)
    }
    fn may_wake(&self) -> Fact<bool> {
        (self.asked)(self);
        (self.may)(self.ran())
    }
    fn rest(&self) {
        self.now.set(self.now.get() + self.rests);
        self.held.borrow_mut().take_if(|(until, _)| *until <= self.ran());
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
        rests: MIN,
        session: YES,
        hook: YES,
        may: YES,
        asked: |_| (),
        red: None,
        settings: |_| Settings::default(),
        began: RefCell::default(),
        takes: |_| 0,
        fails: |_| false,
        mute: false,
        during: (-1, |_| ()),
        known: Cell::default(),
        looks: Cell::new(0),
        gone: Cell::new(""),
        held: RefCell::default(),
        then: |_, _| (),
        log: RefCell::default(),
    }
}

/// What came of it: the minutes it ran, the reasons in its words, and the last line of the log.
fn run(world: &Made) -> (i64, Vec<String>, String) {
    // A new watcher knows no settings yet.
    world.known.take();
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
    let rows: [Change; 7] = [
        (
            "session not known",
            |w| {
                w.session = |m| {
                    if m < 47 {
                        Fact::NotKnown("the system is silent")
                    } else {
                        Fact::Is(true)
                    }
                }
            },
            50,
            "the system is silent",
        ),
        (
            "hook not known",
            |w| {
                w.hook = |m| {
                    if m < 47 {
                        Fact::NotKnown("the system is silent")
                    } else {
                        Fact::Is(true)
                    }
                }
            },
            50,
            "the system is silent",
        ),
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
        let said = log.iter().filter(|l| l.contains("wakes nobody: ") && l.contains(why)).count();
        assert_eq!(said, usize::from(!why.is_empty()), "{name}: {log:?}");
    }
}

/// The check-in is due, and what happens in the last moment of the look forbids to say it.
#[test]
fn it_looks_again_right_before_it_wakes() {
    type Row = (&'static str, fn(&Made), &'static str);
    const ASKED: &str = "Esc while it is asked";
    let rows: [Row; 6] = [
        ("session", |w| w.gone.set("session"), "the session is gone"),
        ("hook", |w| w.gone.set("hook"), "the harness ended the hook"),
        ("Esc", |w| change(&w.folder, Event::Paused(Pause::Stopped)), "the session is paused"),
        (
            "newer",
            |w| change(&w.folder, turn(Process { pid: 81, started: 1 })),
            "a newer watcher",
        ),
        ("damaged", |w| w.folder.damage_for_test(), "nobody knows which session"),
        (ASKED, |w| change(&w.folder, Event::Paused(Pause::Stopped)), "the session is paused"),
    ];
    for (name, then, why) in rows {
        let dir = tempfile::tempdir().unwrap();
        let mut world = made(&dir);
        match name {
            ASKED => world.asked = then,
            _ => world.during = (30, then),
        }
        world.session = |m| Fact::Is(m < 31);
        let (at, reasons, _) = run(&world);
        assert_eq!((at, reasons.len()), (31, 0), "{name}");
        let log = world.log.borrow();
        let said = |l: &String| l.contains("wakes nobody: ") && l.contains(why);
        assert!(log.iter().any(said), "{name}: {log:?}");
    }
}

/// The look goes on beside the watcher, which sees everything else meanwhile.
#[test]
fn a_long_look_hides_nothing_and_an_old_one_is_not_used() {
    type Change = (&'static str, fn(&mut Made), i64, Vec<&'static str>);
    let check_in = || vec!["check-in, 30 minutes are over."];
    let rows: [Change; 6] = [
        (
            "the window is closed",
            |w| (w.takes, w.session) = (|_| 50, |m| Fact::Is(m < 3)),
            3,
            vec![],
        ),
        ("slow", |w| w.takes = |at| if at == 30 { 2 } else { 0 }, 32, check_in()),
        (
            "the quiet hours begin",
            |w| {
                w.takes = |at| if at == 30 { 2 } else { 0 };
                w.settings = |_| Settings {
                    quiet: Quiet::parse("22:31-23:00").ok(),
                    ..Settings::default()
                }
            },
            62,
            check_in(),
        ),
        (
            // The red run is an old story.
            "the machine sleeps",
            |w| {
                (w.red, w.takes) = (Some(1), |at| if at == 10 { 1 } else { 0 });
                w.during = (11, |w| w.now.set(w.now.get() + 540 * MIN));
            },
            551,
            check_in(),
        ),
        // Those that began at 5, 15 and 25: each is given up 5 minutes later.
        ("each hangs", |w| w.takes = |at| if at == 0 { 0 } else { 1_000 }, 30, check_in()),
        // Its settings come before it hangs. The one that began at 30 is given up first.
        ("each hangs from the first on", |w| w.takes = |_| 1_000, 35, check_in()),
    ];
    for (name, set, ran, expected) in rows {
        let dir = tempfile::tempdir().unwrap();
        let mut world = made(&dir);
        set(&mut world);
        let (at, reasons, _) = run(&world);
        assert_eq!((at, reasons), (ran, expected.iter().map(|r| r.to_string()).collect()), "{name}");
        if ran < 40 && ran > 20 {
            // The time is read when the look is over.
            let said = world.folder.said().unwrap().unwrap();
            assert_eq!(
                (said.checked_in(), said.looked()),
                (Some(NOW + ran * MIN), Some(NOW + ran * MIN)),
                "{name}"
            );
        }
        let old = world.log.borrow().iter().filter(|l| l.contains("longer than 5 minutes")).count();
        assert_eq!(old, usize::from(name == "the machine sleeps"), "{name}");
        let hangs = "it can't look, so only the check-in is left: timed out after 300 s (since 22:10)";
        let said = world.log.borrow().iter().filter(|l| *l == hangs).count();
        assert_eq!(said, usize::from(name == "each hangs"), "{name}");
    }
    // Before any look has ended nobody knows whether there is a check-in at all.
    let dir = tempfile::tempdir().unwrap();
    let mut world = made(&dir);
    (world.takes, world.mute, world.session) = (|_| 1_000, true, |m| Fact::Is(m < 60));
    assert_eq!(run(&world).0, 60);
    let log = world.log.borrow();
    assert!(
        log.iter()
            .any(|l| l.starts_with("it can't look, and its settings are not known, so it says nothing: ")),
        "{log:?}"
    );
}

/// A red run is seen at 5 minutes and said when it stood there for 5. A look that comes to nothing meanwhile starts no new wait.
#[test]
fn a_look_without_an_answer_forgets_nothing() {
    type Change = (&'static str, fn(&mut Made), i64);
    let rows: [Change; 4] = [
        ("each works", |_| (), 10),
        ("one fails", |w| w.fails = |at| at == 10, 15),
        ("one hangs", |w| w.takes = |at| if at == 10 { 1_000 } else { 0 }, 20),
        (
            "the machine sleeps",
            |w| {
                w.takes = |at| if at == 10 { 1 } else { 0 };
                w.during = (11, |w| w.now.set(w.now.get() + 10 * MIN));
            },
            22,
        ),
    ];
    for (name, set, ran) in rows {
        let dir = tempfile::tempdir().unwrap();
        let mut world = made(&dir);
        world.red = Some(1);
        set(&mut world);
        let (at, reasons, _) = run(&world);
        assert_eq!((at, reasons.len()), (ran, 1), "{name}");
        assert!(reasons[0].starts_with("entry 7 has the red run 50"), "{name}: {reasons:?}");
    }
}

/// The settings stand before the facts, so the check-in comes also when no look at the facts ever works.
#[test]
fn the_settings_of_a_failed_look_hold() {
    let dir = tempfile::tempdir().unwrap();
    let mut world = made(&dir);
    world.fails = |_| true;
    world.session = |m| Fact::Is(m < 60);
    world.settings = |_| Settings {
        every: CheckIn::parse("15m").unwrap(),
        ..Settings::default()
    };
    let (ran, reasons, _) = run(&world);
    assert_eq!((ran, reasons), (15, vec!["check-in, 15 minutes are over.".to_string()]));
}

/// The page shows the last line alone, so it holds everything that is wrong at that time, and since when.
#[test]
fn the_last_line_says_all_that_is_wrong_now() {
    let dir = tempfile::tempdir().unwrap();
    let mut world = made(&dir);
    world.takes = |at| if at == 10 { 1_000 } else { 0 };
    world.may = |m| {
        if m < 24 {
            Fact::Is(false)
        } else {
            Fact::NotKnown("claude gave no list")
        }
    };
    world.session = |m| Fact::Is(m < 29);
    world.settings = |_| Settings {
        every: CheckIn::parse("15m").unwrap(),
        ..Settings::default()
    };
    run(&world);
    let look = "it can't look, so only the check-in is left: timed out after 300 s (since 22:15)";
    let wake = "wakes nobody: a question or a permission is open in the session (since 22:15)";
    let log = world.log.borrow();
    assert!(log.contains(&format!("{look}; {wake}")), "{log:?}");
    assert!(log.contains(&wake.to_string()), "{log:?}");
    // Another reason has a time of its own.
    assert!(
        log.contains(&"wakes nobody: claude gave no list (since 22:25)".to_string()),
        "{log:?}"
    );
}

/// Nobody could be woken, and then there is no reason to wake anybody any more.
#[test]
fn a_trouble_that_is_over_is_said_to_be_over() {
    let dir = tempfile::tempdir().unwrap();
    let mut world = made(&dir);
    world.may = |_| Fact::Is(false);
    world.session = |m| Fact::Is(m < 29);
    world.settings = |m| Settings {
        every: CheckIn::parse(if m < 18 { "15m" } else { "off" }).unwrap(),
        ..Settings::default()
    };
    run(&world);
    let wake = "wakes nobody: a question or a permission is open in the session (since 22:15)";
    assert_eq!(
        *world.log.borrow(),
        ["begins to watch", wake, "all is well again", "ends: the session is gone"]
    );
}

/// A turn ends each minute, and each end begins a new watcher.
#[test]
fn busy_turns_share_one_look_every_five_minutes() {
    let dir = tempfile::tempdir().unwrap();
    let mut world = made(&dir);
    let next = |m: i64| Process {
        pid: 100 + u32::try_from(m).unwrap(),
        started: 1,
    };
    world.then = |f, m| {
        change(
            f,
            turn(Process {
                pid: 100 + u32::try_from(m).unwrap(),
                started: 1,
            }),
        )
    };
    change(&world.folder, turn(next(0)));
    for m in 0..20 {
        assert_eq!((world.ran(), watch(&world.folder, next(m), &world)), (m, None));
    }
    assert_eq!(world.looks.get(), 4);
}

/// Without a record nobody knows what was said, so only the check-in and the renewal are left. Without the lock nothing is.
#[test]
fn a_file_that_can_not_be_used_is_said_and_the_watch_goes_on() {
    for (settings, ran, reason) in [(None, 30, "check-in"), (Some(OFF), 23 * 60, "the watch is renewed")] {
        let dir = tempfile::tempdir().unwrap();
        let mut world = made(&dir);
        std::fs::create_dir(dir.path().join("record.json")).unwrap();
        world.settings = settings.unwrap_or(world.settings);
        let (at, reasons, _) = run(&world);
        assert_eq!((at, reasons.len()), (ran, 1), "{reason}");
        assert!(reasons[0].starts_with(reason), "{reasons:?}");
        assert!(world.log.borrow().iter().any(|l| l.contains("record.json")));
    }
    let dir = tempfile::tempdir().unwrap();
    let mut world = made(&dir);
    std::fs::create_dir(dir.path().join("watch.lock")).unwrap();
    world.session = |m| Fact::Is(m < 40);
    assert_eq!(run(&world).0, 40);
    let log = world.log.borrow();
    assert_eq!(log.iter().filter(|l| l.contains("watch.lock")).count(), 1, "{log:?}");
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
    assert!(log.contains("tried six times to wake"), "{log}");
}

/// Two at once: the older one still holds the lock, and the new one looks and wakes only when it is gone.
#[test]
fn only_the_holder_of_the_lock_wakes() {
    let dir = tempfile::tempdir().unwrap();
    let mut world = made(&dir);
    world.red = Some(1);
    let lock = paddock_proc::InstanceLock::claim(&dir.path().join("watch.lock")).unwrap();
    let paddock_proc::Claim::Acquired(lock) = lock else {
        panic!("the lock is free");
    };
    world.held = RefCell::new(Some((6, lock)));
    let (ran, reasons, _) = run(&world);
    assert_eq!((ran, reasons.len()), (11, 1));
    let log = world.log.borrow();
    assert_eq!(log.iter().filter(|l| l.contains("another watcher still has")).count(), 1, "{log:?}");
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

#[test]
fn it_asks_again_once_a_minute_also_when_the_clock_was_set_back() {
    let dir = tempfile::tempdir().unwrap();
    let world = Made { rests: 20, ..made(&dir) };
    let asked = Cell::new(0);
    let ask = || {
        asked.set(asked.get() + 1);
        Ok(Answer::NotKnown("lost"))
    };
    assert!(!claim(&world, &ask));
    assert_eq!((asked.get(), world.ran()), (31, 30), "at the start and after each minute");

    let world = Made { rests: 20, ..made(&dir) };
    let back = NOW - 60 * MIN;
    let second = Cell::new(NOW);
    let ask = || {
        if world.now.get() == NOW {
            world.now.set(back);
            return Ok(Answer::NotKnown("lost"));
        }
        second.set(world.now.get());
        Ok(Answer::Mine)
    };
    assert!(claim(&world, &ask));
    assert!(second.get() < back + MIN, "the second time is right after the first");
}

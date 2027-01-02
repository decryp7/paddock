//! No brake shuts for ever: each kind of finding stands for a day, with each trouble, and is said again and again within a set time.
//!
//! Three times a brake was found that stayed shut after an event that never came. So this asks the judgement and the brakes together, and the
//! kinds come from the type: a new one doesn't compile until it has its facts here.

use devkit_next::{
    Active, AfterLanding, CheckIn, CiServer, Clearance, Fact, Facts, Kind, Landing, Nightly,
    Record, RedRun, Silence, Stage, Work, judge,
};

use crate::due::due;

const NOW: i64 = 1_798_387_200;
const MIN: i64 = 60;
const DAY: i64 = 24 * 60;
/// The longest that a finding may stand before it is said, and between two sayings, in minutes: two hours, its wait and one busy time.
const SET: i64 = 150;
const WHY: &str = "nobody answered";

/// The kind after `kind`; `None` is before the first and after the last one.
fn next(kind: Option<&Kind>) -> Option<Kind> {
    let entry = 7;
    Some(match kind {
        None => Kind::Nightly {
            run: 90,
            jobs: 1,
            holds: vec![],
        },
        Some(Kind::Nightly { .. }) => Kind::AfterLanding { run: 91, jobs: 1 },
        Some(Kind::AfterLanding { .. }) => Kind::Cleared {
            entry,
            branch: "work/7".into(),
            commit: "1a2b3c4".into(),
        },
        Some(Kind::Cleared { .. }) => Kind::Stopped { entry },
        Some(Kind::Stopped { .. }) => Kind::Changed { entry },
        Some(Kind::Changed { .. }) => Kind::Red { entry, run: 50 },
        Some(Kind::Red { .. }) => Kind::Idle {
            entry,
            review: false,
        },
        Some(Kind::Idle { .. }) => Kind::Free {
            ready: 3,
            held: vec![],
            by: None,
        },
        Some(Kind::Free { .. }) => Kind::Ill {
            parts: vec!["the database".into()],
        },
        Some(Kind::Ill { .. }) => Kind::Forgotten {
            run: 60,
            runs: 2,
            works: false,
        },
        Some(Kind::Forgotten { .. }) => return None,
    })
}

fn active(id: u32, stage: Stage) -> Active {
    Active {
        id,
        branches: vec![format!("work/{id}")],
        stage,
        since: Some(NOW - 9_000),
        red: Fact::Is(None),
        signs: vec![Fact::Is(None), Fact::Is(Some(NOW - 9_000)), Fact::Is(None)],
    }
}

fn red(id: u32, run: u64) -> Active {
    let since = Some(NOW - 9_000);
    Active {
        red: Fact::Is(Some(RedRun { run, since })),
        ..active(id, Stage::Building)
    }
}

/// Everything is known, and nothing stands still.
fn quiet() -> Facts {
    Facts {
        now: NOW,
        silence: Silence::default(),
        work: Fact::Is(Work {
            free: false,
            ready: 3,
            active: vec![],
        }),
        landing: Fact::Is(Landing::None),
        nightly: Fact::Is(Nightly::Clear),
        after_landing: Fact::Is(AfterLanding::Clear),
        server: Fact::HasNone,
        helpers: Fact::Is(1),
    }
}

fn work(facts: &mut Facts) -> &mut Work {
    match &mut facts.work {
        Fact::Is(work) => work,
        lost => panic!("{lost:?}"),
    }
}

/// Lets `kind` stand in `facts`.
fn stands(kind: &Kind, facts: &mut Facts) {
    let cleared = |holds, stopped: Option<i64>| {
        active(
            7,
            Stage::Cleared(Clearance {
                branch: "work/7".into(),
                commit: "1a2b3c4".into(),
                holds: Fact::Is(holds),
                stopped: Fact::Is(stopped),
                night: Fact::Is(Nightly::Clear),
            }),
        )
    };
    let entry = match kind {
        Kind::Nightly { .. } => {
            facts.nightly = Fact::Is(Nightly::Holds { run: 90, jobs: 1 });
            return;
        }
        Kind::AfterLanding { .. } => {
            facts.after_landing = Fact::Is(AfterLanding::Red { run: 91, jobs: 1 });
            return;
        }
        Kind::Ill { .. } => {
            facts.server = Fact::Is(CiServer::Ill(vec!["the database"]));
            return;
        }
        Kind::Forgotten { .. } => {
            let (runs, works) = (vec![60, 59], false);
            facts.server = Fact::Is(CiServer::Forgot { runs, works });
            return;
        }
        Kind::Free { .. } => {
            work(facts).free = true;
            // Without another cleared entry it would not depend on whether one can land.
            work(facts).active.push(cleared(false, None));
            return;
        }
        Kind::Cleared { .. } => cleared(true, None),
        Kind::Stopped { .. } => cleared(true, Some(NOW - 9_000)),
        Kind::Changed { .. } => cleared(false, None),
        Kind::Red { .. } => red(7, 50),
        Kind::Idle { .. } => active(7, Stage::Building),
    };
    work(facts).active.push(entry);
}

/// What can't be read in a look.
type Lose = fn(&mut Facts);

fn each(facts: &mut Facts, change: fn(&mut Active)) {
    work(facts).active.iter_mut().for_each(change);
}

fn clearances(facts: &mut Facts, change: fn(&mut Clearance)) {
    for e in &mut work(facts).active {
        if let Stage::Cleared(c) = &mut e.stage {
            change(c);
        }
    }
}

const LOST: [(&str, Lose); 9] = [
    ("the roadmap", |f| f.work = Fact::NotKnown(WHY)),
    ("the landing", |f| f.landing = Fact::NotKnown(WHY)),
    ("the nightly", |f| f.nightly = Fact::NotKnown(WHY)),
    ("the server", |f| f.server = Fact::NotKnown(WHY)),
    ("the helpers", |f| f.helpers = Fact::NotKnown(WHY)),
    ("the runs", |f| each(f, |e| e.red = Fact::NotKnown(WHY))),
    ("the signs", |f| {
        each(f, |e| e.signs.fill(Fact::NotKnown(WHY)));
    }),
    ("the clearance", |f| {
        clearances(f, |c| c.holds = Fact::NotKnown(WHY));
    }),
    ("the ended landings", |f| {
        clearances(f, |c| c.stopped = Fact::NotKnown(WHY));
    }),
];

/// Whether the finding of another entry stands in this minute: 20 to 60 minutes there, 20 to 60 gone, and each entry at its own times.
fn comes_and_goes(entry: i64, minute: i64) -> bool {
    let there = 20 + entry * 13 % 41;
    let gone = 20 + entry * 29 % 41;
    (minute + entry * 37) % (there + gone) < there
}

/// The minutes at which `key` is said during a day, and how often somebody is woken in all. It stands from minute `from` on; `trouble` changes the facts of each minute.
fn day(kind: &Kind, from: i64, trouble: &dyn Fn(i64, &mut Facts)) -> (Vec<i64>, usize) {
    let mut record = Some(Record::default());
    let (mut said, mut woken) = (Vec::new(), 0);
    for minute in 0..DAY {
        let mut facts = quiet();
        facts.now += minute * MIN;
        if minute >= from {
            stands(kind, &mut facts);
        }
        trouble(minute, &mut facts);
        let (due, after) = due(&judge(&facts), record, CheckIn::Off, NOW, facts.now);
        record = after;
        woken += usize::from(!due.is_empty());
        if due.findings.iter().any(|f| f.kind.key() == kind.key()) {
            said.push(minute);
        }
    }
    (said, woken)
}

#[test]
fn every_kind_is_said_within_a_set_time_whatever_the_trouble() {
    let mut shut = Vec::new();
    let mut days = 0;
    let mut most = (0, String::new());
    let mut play = |kind: &Kind, from: i64, name: String, trouble: &dyn Fn(i64, &mut Facts)| {
        days += 1;
        let (said, woken) = day(kind, from, trouble);
        if woken > most.0 {
            most = (woken, format!("{}, {name}", kind.word()));
        }
        let ends = [&[from][..], &said, &[DAY]].concat();
        let longest = ends.windows(2).map(|w| w[1] - w[0]).max().unwrap();
        if longest > SET {
            shut.push(format!(
                "{}, {name}: {longest} minutes of silence",
                kind.word()
            ));
        }
    };
    let mut kinds = 0;
    let mut last = None;
    while let Some(kind) = next(last.as_ref()) {
        kinds += 1;
        play(&kind, 0, "no trouble".into(), &|_, _| ());
        for (what, lose) in LOST {
            for n in [15, 5, 2] {
                let name = format!("{what} not read in one look of {n}");
                play(&kind, 0, name, &|minute, facts| {
                    if minute % n == n - 1 {
                        lose(facts);
                    }
                });
            }
        }
        for from in [0, 700, 1_285] {
            let name = format!("four others all day, from minute {from}");
            play(&kind, from, name, &|minute, facts| {
                for (id, begins) in [(71, 0), (72, 30), (73, 60), (74, 90)] {
                    if minute >= begins {
                        work(facts).active.push(red(id, 50));
                    }
                }
            });
        }
        for others in [2, 3, 4, 6] {
            for from in [0, 700] {
                let name = format!("{others} others that come and go, from minute {from}");
                play(&kind, from, name, &|minute, facts| {
                    let here = (1..=others).filter(|n| comes_and_goes(*n, minute));
                    let here = here.map(|n| red(70 + u32::try_from(n).unwrap(), 50));
                    work(facts).active.extend(here);
                });
            }
        }
        for every in [10, 40] {
            let name = format!("another entry with a new red run every {every} minutes");
            play(&kind, 700, name, &|minute, facts| {
                let run = u64::try_from(1_000 + minute / every).unwrap();
                work(facts).active.push(red(71, run));
            });
        }
        play(&kind, 0, "busy 10 minutes in an hour".into(), &|m, f| {
            if m % 60 < 10 {
                f.landing = Fact::Is(Landing::Runs(Some(vec!["work/7".into()])));
            }
        });
        for days in [1, -1] {
            let name = format!("the clock jumps by {days} day for 10 minutes");
            play(&kind, 0, name, &|minute, facts| {
                if (600..610).contains(&minute) {
                    facts.now += days * DAY * MIN;
                }
            });
        }
        last = Some(kind);
    }
    assert_eq!((kinds, days), (10, 10 * 44));
    assert!(shut.is_empty(), "{} days:\n{}", shut.len(), shut.join("\n"));
    // One in 15 minutes is the most that the pause lets through.
    println!("the most in a day: {} wakings, {}", most.0, most.1);
    assert!(most.0 <= 96, "{most:?}");
}

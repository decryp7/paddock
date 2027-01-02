//! From a roadmap to the facts.

use devkit_next::{
    AfterLanding, CiServer, Eyes, Fact, Facts, Landing, Nightly, RedRun, Run, Silence, Stage,
};
use devkit_roadmap::{Cleared, Entry, Kind, Roadmap, Settings, State};

const AT: &str = "2026-12-28T10:00:00+08:00";

/// [`AT`] in seconds.
const TEN: i64 = 1_798_423_200;

/// The answers of `holds`, and those of `red`, `command` and `changed`, by branch.
struct Seen(Ask, Ask);

type Ask = fn(&str) -> Fact<bool>;

impl Eyes for Seen {
    fn landing(&self) -> Fact<Landing> {
        Fact::Is(Landing::None)
    }
    fn nightly(&self) -> Fact<Nightly> {
        Fact::HasNone
    }
    fn night(&self, _: &str) -> Fact<Nightly> {
        Fact::HasNone
    }
    fn after_landing(&self) -> Fact<AfterLanding> {
        Fact::HasNone
    }
    fn server(&self) -> Fact<CiServer> {
        Fact::HasNone
    }
    fn holds(&self, branch: &str, commit: &str) -> Fact<bool> {
        assert_eq!(commit, "1a2b3c4");
        (self.0)(branch)
    }
    fn stopped(&self, _: &str, since: i64) -> Fact<Option<i64>> {
        Fact::Is(Some(since + 1))
    }
    fn red(&self, branch: &str) -> Fact<Option<RedRun>> {
        let red = RedRun {
            run: 50,
            since: None,
        };
        (self.1)(branch).map(|is| is.then_some(red))
    }
    fn command(&self, branch: &str) -> Fact<bool> {
        (self.1)(branch)
    }
    fn changed(&self, branch: &str) -> Fact<Option<i64>> {
        (self.1)(branch).map(|is| is.then_some(TEN - 9))
    }
    fn runs(&self, branch: &str) -> Fact<Vec<Run>> {
        (self.1)(branch).map(|is| {
            let run = Run {
                made: TEN - 9,
                ended: Some(TEN - 5),
            };
            is.then_some(run).into_iter().collect()
        })
    }
    fn helpers(&self) -> Fact<usize> {
        Fact::NotKnown("only a turn's end tells it")
    }
}

fn entry(id: u32, state: State) -> Entry {
    let mut e = Entry::new(
        id,
        format!("entry {id}"),
        state,
        "2026-12-01".parse().unwrap(),
    );
    e.moved = Some(AT.parse().unwrap());
    if state.active() {
        e.branch = vec![format!("work/{id}")];
    }
    if state == State::Landing {
        e.cleared = Some(Cleared {
            head: "1a2b3c4".into(),
            review: "review.md".into(),
            at: AT.parse().unwrap(),
        });
    }
    e
}

fn read(entries: Vec<Entry>, holds: Ask) -> Facts {
    read_with(
        entries,
        Settings::default(),
        Seen(holds, |_| Fact::Is(false)),
    )
}

fn read_with(entries: Vec<Entry>, settings: Settings, eyes: Seen) -> Facts {
    let map = Roadmap::new(entries, Vec::new());
    Facts::read(Fact::Is((&map, &settings)), &eyes, TEN, Silence::default())
}

#[test]
fn the_roadmap_says_who_has_begun_what_and_what_could_begin() {
    let owned = Entry {
        owner: Some("ann".into()),
        ..entry(4, State::Next)
    };
    let waits = Entry {
        needs: vec![4],
        ..entry(5, State::Next)
    };
    let decided = Entry {
        kind: Kind::Decision,
        ..entry(6, State::Next)
    };
    let heading = entry(8, State::Next);
    let serves = Entry {
        serves: vec![8],
        ..entry(9, State::Next)
    };
    let no_branch = Entry {
        branch: vec![],
        ..entry(10, State::Building)
    };
    let f = read(
        vec![
            entry(1, State::Landing),
            entry(2, State::Review),
            entry(3, State::Next),
            owned,
            waits,
            decided,
            heading,
            serves,
            no_branch,
            entry(11, State::Inbox),
        ],
        |_| Fact::Is(true),
    );
    let work = f.work.is().unwrap();
    assert!(work.free, "an entry without a branch takes no place");
    assert_eq!(work.ready, 2, "3 and 9");
    let ids: Vec<u32> = work.active.iter().map(|a| a.id).collect();
    assert_eq!(ids, [1, 2]);
    let at = 1_798_423_200;
    assert_eq!(work.active[0].since, Some(at));
    let Stage::Cleared(c) = &work.active[0].stage else {
        panic!("{:?}", work.active[0]);
    };
    assert_eq!(
        c.stopped,
        Fact::Is(Some(at + 1)),
        "asked from the review on"
    );
    let taken = read(vec![entry(1, State::Building)], |_| Fact::Is(true));
    assert!(!taken.work.is().unwrap().free);
    let urgent = Entry {
        urgent: Some("the nightly is red".into()),
        ..entry(1, State::Building)
    };
    let beside = read(vec![urgent], |_| Fact::Is(true));
    assert!(
        beside.work.is().unwrap().free,
        "the roadmap lets another one begin"
    );
}

/// The place is free by the project's own limit.
#[test]
fn a_second_entry_may_be_built_where_the_limit_is_two() {
    let mut settings = Settings::default();
    settings.limits.building = 2;
    let eyes = || Seen(|_| Fact::Is(true), |_| Fact::Is(false));
    let one = || vec![entry(1, State::Building)];
    let two = || vec![entry(1, State::Building), entry(2, State::Building)];
    let free = |entries| {
        let f = read_with(entries, settings.clone(), eyes());
        f.work.is().unwrap().free
    };
    assert!(free(one()) && !free(two()));
}

/// Of the branches `a` and `b`: a "yes" of one is enough, a "no" needs both.
#[test]
fn every_branch_of_an_entry_is_asked() {
    let rows: [(Ask, Fact<bool>); 5] = [
        (|b| Fact::Is(b == "b"), Fact::Is(true)),
        (
            |b| match b {
                "a" => Fact::NotKnown("lost"),
                _ => Fact::Is(true),
            },
            Fact::Is(true),
        ),
        (
            |b| match b {
                "a" => Fact::Is(false),
                _ => Fact::NotKnown("lost"),
            },
            Fact::NotKnown("lost"),
        ),
        (|_| Fact::Is(false), Fact::Is(false)),
        (|_| Fact::HasNone, Fact::HasNone),
    ];
    for (ask, answer) in rows {
        let both = Entry {
            branch: vec!["a".into(), "b".into()],
            ..entry(1, State::Landing)
        };
        let f = read_with(vec![both], Settings::default(), Seen(ask, ask));
        let active = &f.work.is().unwrap().active[0];
        assert_eq!(active.branches, ["a", "b"]);
        let Stage::Cleared(c) = &active.stage else {
            panic!("{active:?}");
        };
        assert_eq!(c.holds, answer);
        assert_eq!(active.red.clone().map(|run| run.is_some()), answer);
        let signs = |b: &str| [TEN, TEN - 9, TEN - 5].map(|at| ask(b).map(|is| is.then_some(at)));
        assert_eq!(active.signs, [signs("a"), signs("b")].concat());
        if answer == Fact::Is(true) {
            assert_eq!(c.branch, "b", "the branch that is at the commit");
        }
    }
}

/// A day alone could stand for a moment before or after a stopped landing.
#[test]
fn a_clearance_without_a_time_of_day_knows_no_stopped_landing() {
    let mut day = entry(1, State::Landing);
    if let Some(cleared) = &mut day.cleared {
        cleared.at = "2026-12-28".parse().unwrap();
    }
    let f = read(vec![day], |_| Fact::Is(true));
    let Stage::Cleared(c) = &f.work.is().unwrap().active[0].stage else {
        panic!("{f:?}");
    };
    assert!(c.stopped.not_known().is_some(), "{c:?}");
}

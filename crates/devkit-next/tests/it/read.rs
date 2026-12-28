//! From a roadmap to the facts.

use devkit_next::{Eyes, Fact, Facts, Landing, Nightly, RedRun, Stage};
use devkit_roadmap::{Cleared, Entry, Kind, Roadmap, Settings, State};

const AT: &str = "2026-12-28T10:00:00+08:00";

struct Seen(fn(&str) -> Fact<bool>);

impl Eyes for Seen {
    fn landing(&self) -> Fact<Landing> {
        Fact::Is(Landing::None)
    }
    fn nightly(&self) -> Fact<Nightly> {
        Fact::HasNone
    }
    fn holds(&self, branch: &str, commit: &str) -> Fact<bool> {
        assert_eq!(commit, "1a2b3c4");
        (self.0)(branch)
    }
    fn stopped(&self, _: &str, since: i64) -> Fact<Option<i64>> {
        Fact::Is(Some(since + 1))
    }
    fn red(&self, _: &str) -> Fact<Option<RedRun>> {
        Fact::HasNone
    }
    fn command(&self, _: &str) -> Fact<bool> {
        Fact::Is(false)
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

fn read(entries: Vec<Entry>, holds: fn(&str) -> Fact<bool>) -> Facts {
    let map = Roadmap::new(entries, Vec::new());
    let settings = Settings::default();
    Facts::read(0, Fact::Is((&map, &settings)), &Seen(holds))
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
}

/// One branch at the cleared commit is enough. "It moved on" needs an answer for each.
#[test]
fn of_several_branches_one_that_holds_counts_and_one_that_is_not_known_is_not_older() {
    let two = || {
        vec![Entry {
            branch: vec!["a".into(), "b".into()],
            ..entry(1, State::Landing)
        }]
    };
    type Row = (fn(&str) -> Fact<bool>, &'static str, Fact<bool>);
    let rows: [Row; 3] = [
        (|b| Fact::Is(b == "b"), "b", Fact::Is(true)),
        (
            |b| match b {
                "a" => Fact::Is(false),
                _ => Fact::NotKnown("lost"),
            },
            "b",
            Fact::NotKnown("lost"),
        ),
        (|_| Fact::Is(false), "a", Fact::Is(false)),
    ];
    for (eyes, branch, holds) in rows {
        let f = read(two(), eyes);
        let active = &f.work.is().unwrap().active[0];
        let Stage::Cleared(c) = &active.stage else {
            panic!("{active:?}");
        };
        assert_eq!((active.branch.as_str(), &c.holds), (branch, &holds));
    }
}

//! The signs that somebody works.

use devkit_next::{Eyes, Fact, Facts, Landing, Nightly, RedRun, Session, TurnEnd, helpers};
use devkit_roadmap::{Entry, Roadmap, Settings, State};

const NOW: i64 = 1_798_423_200;

/// A checkout whose newest change is this.
struct Checkout(Fact<Option<i64>>);

impl Eyes for Checkout {
    fn landing(&self) -> Fact<Landing> {
        Fact::HasNone
    }
    fn nightly(&self) -> Fact<Nightly> {
        Fact::HasNone
    }
    fn holds(&self, _: &str, _: &str) -> Fact<bool> {
        Fact::HasNone
    }
    fn stopped(&self, _: &str, _: i64) -> Fact<Option<i64>> {
        Fact::HasNone
    }
    fn red(&self, _: &str) -> Fact<Option<RedRun>> {
        Fact::HasNone
    }
    fn command(&self, _: &str) -> Fact<bool> {
        Fact::HasNone
    }
    fn changed(&self, _: &str) -> Fact<Option<i64>> {
        self.0.clone()
    }
    fn helpers(&self) -> Fact<usize> {
        Fact::HasNone
    }
}

/// A change of the last 15 minutes is somebody at work. An older one says nothing, and one after now is not known.
#[test]
fn a_new_change_is_somebody_at_work_and_an_old_one_says_nothing() {
    let late = Fact::NotKnown("the newest change in its checkout has a time after now");
    let rows = [
        (Fact::Is(Some(NOW)), Fact::Is(true)),
        (Fact::Is(Some(NOW - 900)), Fact::Is(true)),
        (Fact::Is(Some(NOW - 901)), Fact::Is(false)),
        (Fact::Is(None), Fact::Is(false)),
        // The look itself takes a moment.
        (Fact::Is(Some(NOW + 60)), Fact::Is(true)),
        (Fact::Is(Some(NOW + 61)), late),
        (Fact::NotKnown("shut"), Fact::NotKnown("shut")),
        (Fact::HasNone, Fact::HasNone),
    ];
    for (changed, expected) in rows {
        let mut e = Entry::new(1, "tables", State::Building, "2026-12-01".parse().unwrap());
        e.branch = vec!["tables".into()];
        let map = Roadmap::new(vec![e], vec![]);
        let settings = Settings::default();
        let eyes = Checkout(changed.clone());
        let facts = Facts::read(Fact::Is((&map, &settings)), &eyes, NOW);
        let fresh = &facts.work.is().unwrap().active[0].fresh;
        assert_eq!(*fresh, expected, "{changed:?}");
    }
}

struct Told(Fact<TurnEnd>, Fact<bool>);

impl Session for Told {
    fn turn_end(&self) -> Fact<TurnEnd> {
        self.0.clone()
    }
    fn turn_runs(&self) -> Fact<bool> {
        self.1.clone()
    }
}

#[test]
fn helpers_count_only_from_what_the_session_said_in_time() {
    let end = |ago: i64, helpers| {
        Fact::Is(TurnEnd {
            at: NOW - ago,
            helpers,
        })
    };
    let (yes, no) = (Fact::Is(true), Fact::Is(false));
    let lost = Fact::NotKnown("lost");
    type Row = (
        &'static str,
        Fact<TurnEnd>,
        Fact<bool>,
        Result<Fact<usize>, ()>,
    );
    let rows: [Row; 12] = [
        (
            "two work",
            end(60, Fact::Is(2)),
            yes.clone(),
            Ok(Fact::Is(2)),
        ),
        (
            "two, half an hour ago",
            end(1_800, Fact::Is(2)),
            yes.clone(),
            Ok(Fact::Is(2)),
        ),
        (
            "nobody has heard of them since",
            end(1_801, Fact::Is(2)),
            yes.clone(),
            Err(()),
        ),
        (
            "none, and no turn",
            end(60, Fact::Is(0)),
            no.clone(),
            Ok(Fact::Is(0)),
        ),
        (
            "none, and no turn for a day",
            end(86_400, Fact::Is(0)),
            no.clone(),
            Ok(Fact::Is(0)),
        ),
        ("a turn may begin one", end(60, Fact::Is(0)), yes, Err(())),
        (
            "whether a turn runs is not known",
            end(60, Fact::Is(0)),
            lost.clone(),
            Err(()),
        ),
        (
            "nobody can say whether one runs",
            end(60, Fact::Is(0)),
            Fact::HasNone,
            Err(()),
        ),
        (
            "it gave no list of helpers",
            end(60, Fact::NotKnown("lost")),
            no.clone(),
            Err(()),
        ),
        (
            "no end is known",
            Fact::NotKnown("lost"),
            no.clone(),
            Err(()),
        ),
        (
            "it ended after now",
            end(-61, Fact::Is(2)),
            no.clone(),
            Err(()),
        ),
        ("no session of agents", Fact::HasNone, no, Ok(Fact::HasNone)),
    ];
    for (name, end, runs, expected) in rows {
        let said = helpers(&Told(end, runs), NOW);
        match expected {
            Ok(value) => assert_eq!(said, value, "{name}"),
            Err(()) => assert!(said.not_known().is_some(), "{name}: {said:?}"),
        }
    }
}

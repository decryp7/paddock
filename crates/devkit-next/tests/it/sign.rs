//! The signs that somebody works.

use devkit_next::{
    AfterLanding, CiServer, Eyes, Fact, Facts, Landing, Nightly, RedRun, Run, Session, Silence,
    TurnEnd, helpers,
};
use devkit_roadmap::{Entry, Roadmap, Settings, State};

const NOW: i64 = 1_798_423_200;

/// The answers of `command`, `changed` and `runs`.
struct Signs(Fact<bool>, Fact<Option<i64>>, Fact<Vec<Run>>);

impl Eyes for Signs {
    fn landing(&self) -> Fact<Landing> {
        Fact::HasNone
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
        self.0.clone()
    }
    fn changed(&self, _: &str) -> Fact<Option<i64>> {
        self.1.clone()
    }
    fn runs(&self, _: &str) -> Fact<Vec<Run>> {
        self.2.clone()
    }
    fn helpers(&self) -> Fact<usize> {
        Fact::HasNone
    }
}

#[test]
fn what_goes_on_now_has_the_time_now_and_a_time_after_now_is_not_known() {
    let late = || Fact::NotKnown("a sign of work on it has a time after now");
    let at = |ago: i64| Fact::Is(Some(NOW - ago));
    let no = || Fact::Is(false);
    let never = || Fact::Is(vec![]);
    let run = |made: i64, ended: Option<i64>| Run {
        made: NOW - made,
        ended: ended.map(|ago| NOW - ago),
    };
    let ended = |ago| Fact::Is(vec![run(7_200, Some(ago))]);
    const SIX: i64 = 6 * 3_600;
    let rows = [
        (
            Signs(no(), Fact::Is(None), never()),
            [Fact::Is(None), Fact::Is(None), Fact::Is(None)],
        ),
        (
            Signs(Fact::Is(true), at(9), Fact::Is(vec![run(SIX, None)])),
            [at(0), at(9), at(0)],
        ),
        // It has waited for a machine for too long, or hangs. What ended meanwhile counts.
        (
            Signs(no(), Fact::Is(None), Fact::Is(vec![run(SIX + 1, None)])),
            [Fact::Is(None), Fact::Is(None), Fact::Is(None)],
        ),
        (
            Signs(
                no(),
                Fact::Is(None),
                Fact::Is(vec![
                    run(90, Some(50)),
                    run(SIX + 1, None),
                    run(99, Some(70)),
                ]),
            ),
            [Fact::Is(None), Fact::Is(None), at(50)],
        ),
        // The look itself takes a moment.
        (
            Signs(no(), at(-60), ended(-60)),
            [Fact::Is(None), at(-60), at(-60)],
        ),
        (
            Signs(no(), at(-61), ended(-61)),
            [Fact::Is(None), late(), late()],
        ),
        (
            Signs(Fact::NotKnown("a"), Fact::NotKnown("b"), Fact::HasNone),
            [Fact::NotKnown("a"), Fact::NotKnown("b"), Fact::HasNone],
        ),
    ];
    for (eyes, expected) in rows {
        let mut e = Entry::new(1, "tables", State::Building, "2026-12-01".parse().unwrap());
        e.branch = vec!["tables".into()];
        let map = Roadmap::new(vec![e], vec![]);
        let settings = Settings::default();
        let facts = Facts::read(Fact::Is((&map, &settings)), &eyes, NOW, Silence::default());
        assert_eq!(facts.work.is().unwrap().active[0].signs, expected);
    }
}

#[test]
fn the_time_without_a_sign_is_a_setting() {
    assert_eq!(Silence::parse("30m"), Ok(Silence::default()));
    assert!(Silence::parse("15m").is_ok() && Silence::parse("12h").is_ok());
    for text in ["14m59s", "12h1s", "off", ""] {
        assert!(Silence::parse(text).is_err(), "{text}");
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

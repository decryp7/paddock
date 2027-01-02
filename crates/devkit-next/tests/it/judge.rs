//! The judgement: each finding with every fact as a value, not known and "has none".

use devkit_next::{
    Active, AfterLanding, Clearance, Fact, Facts, Kind, Landing, Maybe, Nightly, RedRun, Silence,
    Stage, What, Work, judge,
};

/// 28 December 2026, 10:00 at UTC+8.
const TEN: i64 = 1_798_423_200;
const WHY: &str = "nobody answered";

fn active(id: u32, stage: Stage) -> Active {
    Active {
        id,
        branches: vec![format!("work/{id}"), format!("more/{id}")],
        stage,
        since: Some(TEN - 7_800),
        red: Fact::Is(None),
        signs: vec![Fact::Is(None), Fact::Is(Some(TEN - 7_200))],
    }
}

fn cleared(id: u32) -> Active {
    active(
        id,
        Stage::Cleared(Clearance {
            branch: format!("work/{id}"),
            commit: "1a2b3c4".into(),
            holds: Fact::Is(true),
            stopped: Fact::Is(None),
            night: Fact::Is(Nightly::Clear),
        }),
    )
}

/// `e` with another clearance.
fn but(mut e: Active, change: impl FnOnce(&mut Clearance)) -> Active {
    if let Stage::Cleared(c) = &mut e.stage {
        change(c);
    }
    e
}

/// Everything is known, nothing runs and the building place is taken.
fn facts(active: Vec<Active>) -> Facts {
    Facts {
        now: TEN,
        silence: Silence::default(),
        work: Fact::Is(Work {
            free: false,
            ready: 250,
            active,
        }),
        landing: Fact::Is(Landing::None),
        nightly: Fact::Is(Nightly::Clear),
        after_landing: Fact::Is(AfterLanding::Clear),
        server: Fact::HasNone,
        helpers: Fact::Is(1),
    }
}

fn free(mut f: Facts) -> Facts {
    if let Fact::Is(work) = &mut f.work {
        work.free = true;
    }
    f
}

fn kinds(f: &Facts) -> Vec<Kind> {
    let judged = judge(f);
    judged.findings.into_iter().map(|f| f.kind).collect()
}

fn missing(f: &Facts) -> Vec<What> {
    let judged = judge(f);
    assert!(judged.not_known.iter().all(|n| n.why == WHY), "{judged:?}");
    judged.not_known.into_iter().map(|n| n.what).collect()
}

fn maybe(f: &Facts) -> Vec<Maybe> {
    judge(f).maybe
}

fn lies(entry: u32) -> Kind {
    Kind::Cleared {
        entry,
        branch: format!("work/{entry}"),
        commit: "1a2b3c4".into(),
    }
}

/// The real case: 1830, 1849 and 1850 were cleared, no landing ran, and nightly 12823 was red without a recorded fix, so no landing could
/// begin. The building place was free as well.
#[test]
fn cleared_work_that_a_red_nightly_holds_does_not_lie_still_but_the_nightly_does() {
    let entries = vec![1830, 1849, 1850];
    let real = |nightly| Facts {
        nightly,
        ..free(facts(entries.iter().map(|id| cleared(*id)).collect()))
    };
    let red = real(Fact::Is(Nightly::Holds {
        run: 12823,
        jobs: 1,
    }));
    assert_eq!(
        kinds(&red),
        [
            Kind::Nightly {
                run: 12823,
                jobs: 1,
                holds: entries.clone(),
            },
            Kind::Free {
                ready: 250,
                held: entries.clone(),
                by: Some(12823),
            },
        ]
    );
    // Invented: the same with a green one. What can land comes before new work.
    let green = real(Fact::Is(Nightly::Clear));
    assert_eq!(kinds(&green), [lies(1830), lies(1849), lies(1850)]);
    let unread = real(Fact::NotKnown(WHY));
    assert_eq!(kinds(&unread), []);
    assert_eq!(missing(&unread), [What::Nightly]);
}

/// Plan 2160, test 8: the app in work is red in the night. Only the cleared branch that changes this app waits for it; the foundation's may land.
#[test]
fn an_apps_red_night_holds_only_the_cleared_branches_of_that_app() {
    let night = Fact::Is(Nightly::Holds {
        run: 12823,
        jobs: 2,
    });
    let debrief = but(cleared(8), |c| c.night = night);
    assert_eq!(
        kinds(&facts(vec![cleared(7), debrief.clone()])),
        [
            Kind::Nightly {
                run: 12823,
                jobs: 2,
                holds: vec![8],
            },
            lies(7),
        ]
    );
    // Whether the night holds this one is not known: it isn't said that it can land, and the missing answer is.
    let unread = but(debrief, |c| c.night = Fact::NotKnown(WHY));
    let f = facts(vec![cleared(7), unread]);
    assert_eq!(kinds(&f), [lies(7)]);
    assert_eq!(missing(&f), [What::Nightly]);
}

/// One changed fact, and what is then said of the entry 7 and of nobody knows what.
type Row = (&'static str, Facts, Vec<Kind>, Vec<What>);

fn check(rows: Vec<Row>) {
    for (name, facts, found, not_known) in rows {
        assert_eq!(kinds(&facts), found, "{name}");
        assert_eq!(missing(&facts), not_known, "{name}");
        assert_eq!(maybe(&facts), [], "{name}");
    }
}

fn with(mut f: Facts, change: impl FnOnce(&mut Facts)) -> Facts {
    change(&mut f);
    f
}

#[test]
fn cleared_work_lies_still_only_when_every_fact_says_so() {
    let one = || facts(vec![cleared(7)]);
    let other = |change: fn(&mut Clearance)| facts(vec![but(cleared(7), change)]);
    check(vec![
        ("nothing runs", one(), vec![lies(7)], vec![]),
        (
            "a landing runs",
            with(one(), |f| f.landing = Fact::Is(Landing::Runs(None))),
            vec![],
            vec![],
        ),
        (
            "whether one runs is not known",
            with(one(), |f| f.landing = Fact::NotKnown(WHY)),
            vec![],
            vec![What::Landing],
        ),
        (
            "the project has no landings",
            with(one(), |f| f.landing = Fact::HasNone),
            vec![],
            vec![],
        ),
        (
            "the project has no nightly",
            with(one(), |f| f.nightly = Fact::HasNone),
            vec![lies(7)],
            vec![],
        ),
        (
            "whether the review holds is not known",
            other(|c| c.holds = Fact::NotKnown(WHY)),
            vec![],
            vec![What::Clearance],
        ),
        (
            "how its last landing ended is not known",
            other(|c| c.stopped = Fact::NotKnown(WHY)),
            vec![],
            vec![What::Stopped],
        ),
        (
            "the runs are not known: they are said to be, and the rest is",
            with(one(), |f| {
                if let Fact::Is(w) = &mut f.work {
                    w.active[0].red = Fact::NotKnown(WHY);
                }
            }),
            vec![lies(7)],
            vec![What::Runs],
        ),
    ]);
    assert_eq!(judge(&one()).findings[0].since, Some(TEN - 7_800));
}

/// What needs a repair is said only when nobody works on it, and once for an entry: with its nearest step.
#[test]
fn an_entry_that_needs_hands_is_named_when_nobody_works_on_it() {
    let red = |run| {
        Fact::Is(Some(RedRun {
            run,
            since: Some(9),
        }))
    };
    let cases: Vec<(&str, Active, Kind)> = vec![
        (
            "building",
            active(7, Stage::Building),
            Kind::Idle {
                entry: 7,
                review: false,
            },
        ),
        (
            "review",
            active(7, Stage::Review),
            Kind::Idle {
                entry: 7,
                review: true,
            },
        ),
        (
            "it moved on after its review",
            but(cleared(7), |c| c.holds = Fact::Is(false)),
            Kind::Changed { entry: 7 },
        ),
        (
            "its landing stopped",
            but(cleared(7), |c| c.stopped = Fact::Is(Some(TEN - 2_400))),
            Kind::Stopped { entry: 7 },
        ),
        (
            "a red run, and it is in building",
            Active {
                red: red(50),
                ..active(7, Stage::Building)
            },
            Kind::Red { entry: 7, run: 50 },
        ),
        (
            "a red run, and its landing stopped",
            Active {
                red: red(51),
                ..but(cleared(7), |c| c.stopped = Fact::Is(Some(TEN - 2_400)))
            },
            Kind::Red { entry: 7, run: 51 },
        ),
    ];
    for (name, entry, kind) in cases {
        let base = facts(vec![entry]);
        let only = vec![kind.clone()];
        assert_eq!(
            kinds(&base),
            only,
            "{name}, and a helper works on something"
        );
        let sign = |sign: Fact<Option<i64>>| {
            with(base.clone(), |f| {
                if let Fact::Is(w) = &mut f.work {
                    w.active[0].signs.push(sign);
                }
            })
        };
        let works = sign(Fact::Is(Some(TEN - 900)));
        assert_eq!(judge(&works).findings, [], "{name}: a sign of its own");
        assert_eq!(maybe(&works), [], "{name}: a sign of its own");
        let unread = sign(Fact::NotKnown(WHY));
        assert_eq!(kinds(&unread), [], "{name}: not known is not nobody");
        let maybe = maybe(&unread);
        assert_eq!(maybe[0].finding.kind, kind, "{name}");
        assert_eq!(maybe[0].why, [WHY], "{name}");
    }
}

/// The age of the newest sign, the helpers of the session, and what is then said of an entry in building.
#[test]
fn an_entry_without_a_sign_of_work_is_named_after_the_set_time() {
    const ONE: Fact<usize> = Fact::Is(1);
    const NONE: Fact<usize> = Fact::Is(0);
    const LOST: Fact<usize> = Fact::NotKnown(WHY);
    let (busy, maybe, says) = ((0, 0), (0, 1), (1, 0));
    let rows = [
        (900, ONE, busy),
        (900, NONE, busy),
        // A helper anywhere is no sign that somebody works on this one.
        (901, ONE, maybe),
        (901, LOST, maybe),
        (901, NONE, says),
        (901, Fact::HasNone, says),
        (1_799, ONE, maybe),
        (1_799, LOST, maybe),
        (1_800, ONE, says),
        (1_800, LOST, says),
    ];
    for (age, helpers, expected) in rows {
        let mut entry = active(7, Stage::Building);
        entry.signs = vec![Fact::Is(Some(TEN - 9_000)), Fact::Is(Some(TEN - age))];
        let look = |entry: &Active| {
            judge(&Facts {
                helpers: helpers.clone(),
                ..facts(vec![entry.clone()])
            })
        };
        let judged = look(&entry);
        let said = (judged.findings.len(), judged.maybe.len());
        assert_eq!(said, expected, "{age} {helpers:?}");
        if said == says {
            assert_eq!(judged.findings[0].since, Some(TEN - age));
        }
        // When the roadmap says that it got to its stage is a sign as well; a time after now is none.
        entry.signs = vec![Fact::Is(None)];
        entry.since = Some(TEN - age);
        assert_eq!(look(&entry).findings.len(), expected.0, "{age} {helpers:?}");
        entry.signs = vec![Fact::Is(Some(TEN - age))];
        entry.since = Some(TEN + 3_600);
        assert_eq!(look(&entry).findings.len(), expected.0, "{age} {helpers:?}");
    }
    let mut set = facts(vec![active(7, Stage::Building)]);
    set.silence = Silence::parse("2h1m").unwrap();
    assert_eq!((judge(&set).findings.len(), judge(&set).maybe.len()), maybe);
    // Without any time nobody can say how long.
    let mut never = active(7, Stage::Building);
    (never.signs, never.since) = (vec![Fact::Is(None)], None);
    let never = judge(&facts(vec![never]));
    assert_eq!((never.findings.len(), never.maybe.len()), maybe);
}

/// The end of its landing is a sign: whoever led it has just seen it stop.
#[test]
fn a_landing_that_stopped_now_has_somebody() {
    let at = |ago: i64| {
        let entry = but(cleared(7), |c| c.stopped = Fact::Is(Some(TEN - ago)));
        kinds(&facts(vec![entry]))
    };
    assert_eq!(at(900), []);
    assert_eq!(at(1_800), [Kind::Stopped { entry: 7 }]);
}

#[test]
fn a_landing_of_the_entry_is_somebody_at_work() {
    let entry = || Active {
        red: Fact::Is(Some(RedRun {
            run: 50,
            since: None,
        })),
        ..cleared(7)
    };
    let landing = |of: Option<&str>| {
        with(facts(vec![entry()]), |f| {
            f.landing = Fact::Is(Landing::Runs(of.map(|b| vec![b.to_string()])));
        })
    };
    assert_eq!(kinds(&landing(Some("work/7"))), []);
    assert_eq!(kinds(&landing(Some("more/7"))), [], "its other branch");
    assert_eq!(
        kinds(&landing(Some("work/8"))),
        [Kind::Red { entry: 7, run: 50 }]
    );
    let unnamed = judge(&landing(None));
    assert_eq!(unnamed.findings, []);
    assert_eq!(unnamed.maybe.len(), 1);
}

/// The repair of a stopped landing doesn't have to wait for another one.
#[test]
fn a_stopped_landing_is_said_beside_another_landing() {
    let entry = but(cleared(7), |c| c.stopped = Fact::Is(Some(TEN - 2_400)));
    let other = Landing::Runs(Some(vec!["work/8".into()]));
    let beside = with(facts(vec![entry]), |f| f.landing = Fact::Is(other));
    assert_eq!(kinds(&beside), [Kind::Stopped { entry: 7 }]);
}

/// Whoever remembers what was said compares keys: a count that moves is no news.
#[test]
fn the_same_finding_keeps_its_key() {
    let place = |ready, held: &[u32]| Kind::Free {
        ready,
        held: held.to_vec(),
        by: Some(90),
    };
    assert_eq!(place(250, &[7]).key(), place(251, &[7, 8]).key());
    let night = |run, jobs, holds: &[u32]| Kind::Nightly {
        run,
        jobs,
        holds: holds.to_vec(),
    };
    assert_eq!(night(90, 1, &[]).key(), night(90, 2, &[7]).key());
    let red = |entry, run| Kind::Red { entry, run };
    let all = [
        place(1, &[]),
        night(90, 1, &[]),
        night(91, 1, &[]),
        red(7, 50),
        red(7, 51),
        red(8, 50),
        lies(7),
        lies(8),
        Kind::Stopped { entry: 7 },
        Kind::Changed { entry: 7 },
        Kind::Idle {
            entry: 7,
            review: true,
        },
    ];
    let keys: std::collections::BTreeSet<String> = all.iter().map(Kind::key).collect();
    assert_eq!(keys.len(), all.len(), "{keys:?}");
}

#[test]
fn a_free_place_is_said_beside_a_landing_and_not_before_work_that_can_land() {
    let place = |held: Vec<u32>, by| {
        vec![Kind::Free {
            ready: 250,
            held,
            by,
        }]
    };
    let stopped = || but(cleared(7), |c| c.stopped = Fact::Is(Some(TEN - 2_400)));
    let red = || Active {
        red: Fact::Is(Some(RedRun {
            run: 50,
            since: None,
        })),
        ..cleared(7)
    };
    let runs = |f: &mut Facts| f.landing = Fact::Is(Landing::Runs(Some(vec!["work/7".into()])));
    let somebody = |f: &mut Facts| {
        if let Fact::Is(w) = &mut f.work {
            w.active[0].signs.push(Fact::Is(Some(TEN)));
        }
    };
    let one = || free(facts(vec![cleared(7)]));
    let moved = || free(facts(vec![but(cleared(7), |c| c.holds = Fact::Is(false))]));
    check(vec![
        (
            "nothing is cleared",
            free(facts(vec![])),
            place(vec![], None),
            vec![],
        ),
        ("something can land", one(), vec![lies(7)], vec![]),
        (
            "a landing runs",
            with(one(), runs),
            place(vec![], None),
            vec![],
        ),
        (
            "the project has no landings",
            with(one(), |f| f.landing = Fact::HasNone),
            place(vec![], None),
            vec![],
        ),
        (
            "whether a landing runs is not known",
            with(free(facts(vec![])), |f| f.landing = Fact::NotKnown(WHY)),
            vec![],
            vec![What::Landing],
        ),
        (
            "whether the nightly holds is not known",
            with(free(facts(vec![])), |f| f.nightly = Fact::NotKnown(WHY)),
            vec![],
            vec![What::Nightly],
        ),
        (
            "whether the review holds is not known",
            free(facts(vec![but(cleared(7), |c| {
                c.holds = Fact::NotKnown(WHY)
            })])),
            vec![],
            vec![What::Clearance],
        ),
        (
            "what changed after its review can't land",
            moved(),
            [vec![Kind::Changed { entry: 7 }], place(vec![], None)].concat(),
            vec![],
        ),
        (
            "somebody repairs what can't land",
            with(free(facts(vec![stopped()])), somebody),
            place(vec![], None),
            vec![],
        ),
        // The nightly is the nearest step: a new landing would end there as well.
        (
            "its landing stopped, and the nightly holds",
            with(free(facts(vec![stopped()])), |f| {
                f.nightly = Fact::Is(Nightly::Holds { run: 90, jobs: 1 })
            }),
            vec![
                Kind::Nightly {
                    run: 90,
                    jobs: 1,
                    holds: vec![7],
                },
                Kind::Free {
                    ready: 250,
                    held: vec![7],
                    by: Some(90),
                },
            ],
            vec![],
        ),
        (
            "somebody repairs its red run",
            with(free(facts(vec![red()])), somebody),
            place(vec![], None),
            vec![],
        ),
        (
            "how the last landing ended is not known",
            free(facts(vec![but(cleared(7), |c| {
                c.stopped = Fact::NotKnown(WHY)
            })])),
            vec![],
            vec![What::Stopped],
        ),
        ("the place is taken", facts(vec![]), vec![], vec![]),
        (
            "nothing is ready",
            with(free(facts(vec![])), |f| {
                if let Fact::Is(w) = &mut f.work {
                    w.ready = 0;
                }
            }),
            vec![],
            vec![],
        ),
    ]);
}

#[test]
fn a_roadmap_that_cannot_be_read_is_not_an_empty_one() {
    let lost = Facts {
        work: Fact::NotKnown(WHY),
        ..facts(vec![])
    };
    assert_eq!(missing(&lost), [What::Roadmap]);
    assert_eq!(judge(&lost).read, 4);
    let nothing = Facts {
        now: TEN,
        silence: Silence::default(),
        work: Fact::NotKnown(WHY),
        landing: Fact::NotKnown(WHY),
        nightly: Fact::NotKnown(WHY),
        after_landing: Fact::NotKnown(WHY),
        server: Fact::HasNone,
        helpers: Fact::NotKnown(WHY),
    };
    assert_eq!(judge(&nothing).read, 0);
}

/// Whoever reviews reads for longer without a sign, and often in a copy of the repository.
#[test]
fn an_entry_in_review_may_be_silent_for_twice_as_long() {
    let rows = [
        (Stage::Building, "30m", 1_800),
        (Stage::Review, "30m", 3_600),
        (Stage::Building, "45m", 2_700),
        (Stage::Review, "45m", 5_400),
    ];
    for (stage, silence, limit) in rows {
        for (age, expected) in [(limit - 1, 0), (limit, 1)] {
            let mut entry = active(7, stage.clone());
            entry.signs = vec![Fact::Is(Some(TEN - age))];
            let judged = judge(&Facts {
                silence: Silence::parse(silence).unwrap(),
                ..facts(vec![entry])
            });
            assert_eq!(judged.findings.len(), expected, "{stage:?} {silence} {age}");
        }
    }
}

/// One line for one cause, however many entries it is about.
#[test]
fn the_same_gap_of_several_entries_is_one_line() {
    let blind = |id| Active {
        red: Fact::NotKnown(WHY),
        ..cleared(id)
    };
    let judged = judge(&facts(vec![blind(7), blind(8)]));
    assert_eq!(judged.not_known.len(), 1);
    assert_eq!(judged.not_known[0].entries, [7, 8]);
}

#[test]
fn a_server_that_cant_be_asked_is_not_known_and_no_finding() {
    let mut f = facts(vec![]);
    f.server = Fact::NotKnown(WHY);
    let judged = judge(&f);
    assert!(judged.findings.is_empty(), "{:?}", judged.findings);
    let missing: Vec<&What> = judged.not_known.iter().map(|n| &n.what).collect();
    assert_eq!(missing, [&What::Server]);
}

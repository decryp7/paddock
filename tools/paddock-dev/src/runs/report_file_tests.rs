use super::super::page::sample::{job, report};
use super::*;
use serde_json::json;

fn known<T>(value: T) -> [Known<T>; 2] {
    [Ok(value), Err("nobody read it".into())]
}

/// A report that has every word of the file and every kind of value at least once.
fn everything() -> Report {
    let step = |outcome| Step {
        name: "a step".into(),
        outcome,
        started: Ok(None),
        ended: Err("no time".into()),
    };
    let outcomes = [
        Outcome::Passed,
        Outcome::Failed,
        Outcome::NotMeasured,
        Outcome::NotKnown("an odd word".into()),
        Outcome::DidNotRun(Ok("left out".into())),
        Outcome::DidNotRun(Err("not said".into())),
        Outcome::Cancelled,
        Outcome::Open,
    ];
    let mut all = report(outcomes.iter().map(|o| job("a job", o.clone())).collect());
    all.run.title = Ok("a \"title\" – ü".into());
    all.run.compared_with = Ok(None);
    let first = &mut all.jobs[0];
    first.steps = outcomes.map(step).into();
    first.machine = Ok(Some(Machine {
        name: "box".into(),
        labels: vec!["linux".into()],
    }));
    first.optional = Err("its file could not be read".into());
    first.needs = Ok(vec![JobAt(1), JobAt(2)]);
    first.last_line = Ok(Some(LastLine {
        at: Ok(-5),
        text: "  the end".into(),
        cut: Some("a test run did not end".into()),
    }));
    let holders = [
        Ok(Holder::Job(JobAt(3))),
        Ok(Holder::OtherRun {
            run: 9,
            job: "other".into(),
        }),
        Err("nobody knows".into()),
    ];
    let other = |held_by| {
        WaitedFor::Other(OtherWork {
            what: "a build".into(),
            held_by,
        })
    };
    let wait = |on| Wait {
        from: 1,
        to: Err("not said".into()),
        on,
    };
    first.waits = Ok(holders.clone().into_iter().map(other).chain([WaitedFor::Room]).map(wait).collect());
    let place = |held_by| Cause::Place { waited: 7, held_by };
    let causes = [
        Cause::First,
        Cause::StartedAgain,
        Cause::NotKnown("no time".into()),
        Cause::Needed(JobAt(2)),
    ];
    let link = |cause| Link { job: JobAt(1), cause };
    all.chain = Ok(Chain {
        links: causes.into_iter().chain(holders.map(place)).map(link).collect(),
        ran_on: 3,
    });
    let kinds = [
        Kind::WaitedForMachine,
        Kind::WaitedForJob,
        Kind::EarlierTry,
        Kind::Work("compile".into()),
        Kind::Other,
        Kind::NotKnown,
    ];
    let part = |kind| TimePart {
        kind,
        took: 4,
        longest_step: None,
        longest_took: Ok(None),
    };
    all.time = Ok(Time {
        length: 24,
        parts: kinds.map(part).into(),
    });
    let round = known(Some(Round { nth: 3, of: 20 }));
    let error = [
        Ok(Error::Why("error: x".into())),
        Ok(Error::Only("error: test run failed".into())),
        Err("no log".into()),
    ];
    let tests = Tests {
        failed: vec![FailedTest {
            name: "shop::it a".into(),
            said: vec!["src/a.rs:1:1".into()],
        }],
        flaky: vec![FailedTest {
            name: "shop::it b".into(),
            said: Vec::new(),
        }],
        more: Some("cut".into()),
    };
    let moment = Moment {
        from: 1,
        to: 2,
        tests: vec!["shop::it a".into()],
        machines: vec!["box: full".into()],
        not_known: vec!["docs: no record".into()],
        sentence: None,
    };
    let todo = [
        ToDo::Test,
        ToDo::Build,
        ToDo::Lint,
        ToDo::Hung,
        ToDo::Network,
        ToDo::Machine,
        ToDo::NotKnown,
    ];
    let tip = |what, saves| Tip {
        what,
        jobs: vec![JobAt(1)],
        saves,
    };
    let twice = |cost| Again {
        what: "Install".into(),
        jobs: vec!["one".into(), "two".into()],
        cost,
    };
    all.advice = Ok(Advice {
        faster: Some(Ok(vec![
            tip(What::Before("building a".into()), Ok(Saving { least: 0, most: 5 })),
            tip(What::Place("box".into()), Err("no record".into())),
            tip(What::PlaceNotKnown("box".into()), Err("no record".into())),
        ])),
        logs: Share { read: 1, of: 2 },
        again: vec![twice(Ok(3)), twice(Err("not told".into()))],
        records: Share { read: 0, of: 2 },
    });
    let lost = MachineFault {
        what: "the runner is gone".into(),
        next: "start it again".into(),
    };
    let fault = [Ok(Some(lost)), Ok(None), Err("no log".into())];
    let failure = |(i, todo): (usize, ToDo)| Failure {
        job: JobAt(1),
        step: known("Tests".into())[i % 2].clone(),
        error: error[i % 3].clone(),
        tests: known(tests.clone())[i % 2].clone(),
        round: round[i % 2].clone(),
        seen_before: known("not before".into())[i % 2].clone(),
        programs: known(vec!["Build: failed".into()])[i % 2].clone(),
        machines: known(vec![moment.clone()])[i % 2].clone(),
        machine_fault: fault[i % 3].clone(),
        kept: known(vec!["test-results".into()])[i % 2].clone(),
        todo,
    };
    all.failures = Ok(todo.into_iter().enumerate().map(failure).collect());
    let gap = || Gap {
        what: "a log".into(),
        why: "gone".into(),
    };
    let counted = Counted { ran: 5, left_out: 2 };
    let left_out = |tests| LeftOut { job: JobAt(0), tests };
    all.not_measured = Ok(NotMeasured {
        blind: vec![Blind {
            job: JobAt(0),
            tests: [
                Ok(Before::Also(7)),
                Ok(Before::NotNamed(7)),
                Err("no page".into()),
                Ok(Before::Better((7, Places { looked: 2, blind: 1 }))),
                Ok(Before::OtherReason((7, "no display".into()))),
            ]
            .map(|before| BlindTest {
                what: "a test".into(),
                why: "no display".into(),
                places: Places { looked: 0, blind: 1 },
                before,
            })
            .into(),
            maybe_more: vec!["cut".into()],
        }],
        left_out: known(counted).map(left_out).into(),
        gaps: vec![gap()],
        logs: Share { read: 1, of: 2 },
        records: Share { read: 0, of: 2 },
        unrecorded: vec![JobAt(1)],
    });
    all.repeat = Ok(Repeat {
        command: Ok("git switch".into()),
        tools: Ok(vec![Tools {
            machine: "box".into(),
            versions: vec![
                ("rustc".into(), Ok("1.100.0".into())),
                ("git".into(), Err("it said nothing".into())),
            ],
        }]),
    });
    all
}

#[test]
fn what_is_written_reads_back_the_same() {
    let mut all = everything();
    let roles = [Role::Landing, Role::Rule54, Role::Trial, Role::Main, Role::Scheduled, Role::Other];
    let landing = |end| Here::Landing {
        end,
        steps: Vec::new(),
        gaps: vec![Gap {
            what: "a line".into(),
            why: "damaged".into(),
        }],
    };
    let heres = [
        Here::NotAsked,
        Here::NoLanding,
        Here::NotKnown("no file".into()),
        landing(LandingEnd::Landed(8)),
        landing(LandingEnd::DidNotLand("red".into())),
        landing(LandingEnd::WentOn(9)),
        landing(LandingEnd::Goes),
        landing(LandingEnd::NotKnown("cut".into())),
    ];
    for (here, role) in heres.into_iter().zip(roles.into_iter().cycle()) {
        (all.here, all.run.role) = (here, role);
        let back = read(&write(&all));
        assert_eq!(back.as_ref(), Ok(&all));
    }
}

/// The form of the file is a promise to programs: these words don't follow a new name in the code.
#[test]
fn an_unknown_value_has_its_reason_and_a_known_none_is_null() {
    let all: Value = serde_json::from_str(&write(&everything())).unwrap();
    assert_eq!((&all["form"], &all["run"]["comparedWith"]), (&json!(1), &Value::Null));
    assert_eq!(all["run"]["ref"], json!({"notKnown": "not asked for"}));
    assert_eq!(all["jobs"][1]["outcome"], "failed");
    assert_eq!(all["jobs"][3]["outcome"], json!({"notKnown": "an odd word"}));
    assert_eq!(all["jobs"][5]["outcome"], json!({"didNotRun": {"notKnown": "not said"}}));
    assert_eq!(
        all["jobs"][0]["waits"][0]["for"]["otherJob"]["heldBy"],
        json!({"ofThisRun": {"job": 3}})
    );
    assert_eq!(all["failures"][0]["error"], json!({"why": "error: x"}));
    assert_eq!(all["failures"][0]["round"], json!({"nth": 3, "of": 20}));
}

#[test]
fn a_section_that_the_file_does_not_have_is_not_known_and_every_other_gap_is_an_error() {
    let without = |change: &dyn Fn(&mut Value)| {
        let mut all: Value = serde_json::from_str(&write(&everything())).unwrap();
        change(&mut all);
        read(&all.to_string())
    };
    let old = without(&|all| drop(all.as_object_mut().unwrap().remove("failures"))).unwrap();
    assert_eq!(old.failures, Err("not in this report".into()));
    // A newer file may say more.
    assert_eq!(without(&|all| all["tests"] = json!([1])), Ok(everything()));
    for (change, why) in [
        (
            (&|all: &mut Value| drop(all["jobs"][1].as_object_mut().unwrap().remove("name"))) as &dyn Fn(&mut Value),
            "jobs: [1]: name: it is missing",
        ),
        (
            &|all| all["jobs"][1]["outcome"] = json!("exploded"),
            "jobs: [1]: outcome: \"exploded\" is no word that this version of the tool knows",
        ),
        (
            &|all| all["jobs"][1]["id"] = json!(-1),
            "jobs: [1]: id: -1 is not the number it should be",
        ),
        (&|all| all["jobs"] = Value::Null, "jobs: null is no list"),
        (
            &|all| all["here"] = json!({}),
            "here: {} is nothing that this version of the tool knows",
        ),
        (
            &|all| all["form"] = json!(2),
            "it has the form 2, and this version of the tool reads only 1",
        ),
        (&|all| all["form"] = Value::Null, "it does not say in which form it is written"),
    ] {
        let said = without(change).unwrap_err();
        assert!(said.starts_with(why), "{said}");
    }
    assert!(read("{\"form\":1").unwrap_err().starts_with("it is no JSON"));
    assert!(read(&" ".repeat(MOST + 1)).unwrap_err().contains("no file of ours has more"));
}

/// Anybody can write such a file, and its texts go onto a page.
#[test]
fn a_text_of_the_file_is_made_fit_for_a_page_again() {
    let mut all: Value = serde_json::from_str(&write(&everything())).unwrap();
    all["run"]["title"] = json!("a\u{1b}[31m\u{202e}b\nc");
    assert_eq!(read(&all.to_string()).unwrap().run.title, Ok(log_text(&Secrets::default(), "ab c")));
}

/// Another run reads only what could not look, and that also from a file whose other parts it does not know.
#[test]
fn what_could_not_look_is_read_from_a_file_with_other_parts() {
    let text = write(&everything());
    let whole = ran(&text).unwrap();
    assert_eq!(
        (whole.jobs[0].blind.len(), whole.jobs[0].maybe_more, whole.every_log),
        (5, true, false)
    );
    let mut other: Value = serde_json::from_str(&text).unwrap();
    for key in ["run", "load", "chain", "time", "failures", "here", "repeat"] {
        other[key] = "of a later version".into();
    }
    assert!(read(&other.to_string()).is_err(), "control");
    assert_eq!(ran(&other.to_string()), Ok(whole));
    // A job that was left out or still goes says nothing of its tests.
    let mut report = everything();
    let mut jobs = |outcome| {
        report.jobs[0].outcome = outcome;
        ran(&write(&report)).unwrap().jobs.len()
    };
    let with = jobs(Outcome::Failed);
    for outcome in [Outcome::DidNotRun(Err("why".into())), Outcome::Open] {
        assert_eq!(jobs(outcome.clone()), with - 1, "{outcome:?}");
    }
    for (key, value) in [
        ("notMeasured", serde_json::json!({"notKnown": "why"})),
        ("jobs", Value::Null),
        ("form", 2.into()),
    ] {
        let mut torn = other.clone();
        torn[key] = value;
        assert!(ran(&torn.to_string()).is_err(), "{key}");
    }
}

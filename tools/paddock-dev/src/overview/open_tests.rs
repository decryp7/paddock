//! What settles a red run, case by case, on invented runs. The cases are the ones of the review of 26 December and of the rule's six points.

use super::*;
use crate::ci_runs::role::Role;

const HOUR: i64 = 3_600_000_000;

fn safe(text: &str) -> Shown {
    Shown::from(&*text.to_string().leak())
}

/// The jobs in the words of a case: `crates red, docs green`. A job that did not end green or red is not in the list of a run.
fn jobs(text: &str) -> Vec<Job> {
    let mut out: Vec<Job> = Vec::new();
    for (name, end) in text.split(',').filter_map(|j| j.trim().rsplit_once(' ')) {
        let at = out.iter().position(|j| j.name.as_str() == name).unwrap_or_else(|| {
            out.push(Job {
                name: safe(name),
                green: 0,
                red: 0,
            });
            out.len() - 1
        });
        match end {
            "green" => out[at].green += 1,
            "red" => out[at].red += 1,
            word => panic!("a job is green or red, not {word}"),
        }
    }
    out
}

/// A whole run of `ci.yml` on the branch `feat/a` with these jobs, red when one of them is; a greater number is newer.
fn run(id: u64, of: &str) -> Run {
    let jobs = jobs(of);
    Run {
        id,
        workflow: "ci.yml".into(),
        place: Place::Branch("feat/a".into()),
        made: i64::try_from(id).unwrap() * HOUR,
        state: if jobs.iter().any(|j| j.red > 0) {
            RunState::Red
        } else {
            RunState::Green
        },
        part: Part::Full,
        role: Role::Other,
        scheduled: false,
        measurement: false,
        plain: Ok(()),
        jobs: Ok(jobs),
        complete: Err("it was not asked for".into()),
    }
}

fn with(id: u64, of: &str, change: impl FnOnce(&mut Run)) -> Run {
    let mut r = run(id, of);
    change(&mut r);
    r
}

/// Two runs of the same kind.
fn both(older: &str, newer: &str, change: impl Fn(&mut Run)) -> [Run; 2] {
    [with(1, older, &change), with(2, newer, &change)]
}

fn trial(r: &mut Run) {
    r.place = Place::Trial("feat/a".into());
}

fn unread() -> Known<Landings> {
    Err("the record is gone".into())
}

/// A landing of the branch `feat/a` a little after each of these hours.
fn landed(hours: &[i64]) -> Known<Landings> {
    let ended = hours.iter().map(|h| Landing {
        branch: "feat/a".into(),
        at: h * HOUR + 1,
        end: LandingEnd::Landed,
        whole: Err("not asked".into()),
        ci: Ok(None),
    });
    Ok(Landings {
        ended: ended.collect(),
        unread: vec![],
    })
}

type Sorted = (Vec<(u64, String)>, Vec<(u64, Folded)>);

/// The open runs, each with what is left of it, and the folded ones, each with its reason.
fn sorted_with(runs: &[Run], landings: &Known<Landings>) -> Sorted {
    let all = open_errors(runs, landings);
    let red = runs.iter().filter(|r| matches!(counts(r), Counts::Red)).count();
    assert_eq!(
        all.open.len() + all.folded.len(),
        red,
        "every red run stands in one of the two lists"
    );
    let left = |o: &OpenRun<'_>| o.left.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(" ");
    (
        all.open.iter().map(|o| (o.run.id, left(o))).collect(),
        all.folded.iter().map(|(r, why)| (r.id, why.clone())).collect(),
    )
}

fn sorted(runs: &[Run]) -> Sorted {
    sorted_with(runs, &landed(&[]))
}

fn open(of: &[(u64, &str)]) -> Vec<(u64, String)> {
    of.iter().map(|(id, left)| (*id, left.to_string())).collect()
}

fn green_in(ids: &[u64]) -> Folded {
    Folded::Green(ids.iter().copied().collect())
}

// Point 1: per job.

#[test]
fn a_later_green_job_of_the_same_name_settles_it() {
    let green = || run(2, "crates green, docs green");
    assert_eq!(
        sorted(&[run(1, "crates red, docs green"), green()]),
        (vec![], vec![(1, green_in(&[2]))])
    );
    assert_eq!(
        sorted(&[green(), run(1, "crates red")]).1,
        [(1, green_in(&[2]))],
        "whatever the order"
    );
    assert_eq!(sorted(&[run(2, "crates red"), run(1, "crates green")]).0, open(&[(2, "crates")]));
    assert_eq!(sorted(&[]), (vec![], vec![]));
}

#[test]
fn a_round_of_the_failed_jobs_settles_what_it_repaired_and_no_more() {
    let round = |id, of| with(id, of, |r| r.part = Part::Since(1));
    let first = || run(1, "crates red, conformance red, docs green");
    let whole = [first(), round(2, "crates green, conformance green")];
    assert_eq!(sorted(&whole).1, [(1, green_in(&[2]))]);
    // Each job by another run.
    let two = [first(), round(2, "crates green"), round(3, "conformance green")];
    assert_eq!(sorted(&two).1, [(1, green_in(&[2, 3]))]);
    let half = [first(), round(2, "crates green")];
    assert_eq!(sorted(&half).0, open(&[(1, "conformance")]));
    let none = landed(&[]);
    let green = |of: &[Run]| -> Vec<(String, u64)> {
        let all = open_errors(of, &none);
        all.open[0].green.iter().map(|(name, id)| (name.to_string(), *id)).collect()
    };
    assert_eq!(green(&half), [("crates".to_string(), 2)], "and it says what is repaired");
}

/// The scheduled run that made way for a landing: only its first job ran, and the server calls it a success (runs 9525 and 9548).
#[test]
fn a_run_that_did_not_run_the_job_settles_nothing() {
    let nightly = |r: &mut Run| {
        r.workflow = "dev-tool.yml".into();
        r.place = Place::Branch("main".into());
        (r.scheduled, r.role) = (true, Role::Main);
    };
    assert_eq!(
        sorted(&both("skip green, build red", "skip green", nightly)).0,
        open(&[(1, "build")])
    );
    assert_eq!(sorted(&[run(1, "crates red"), run(2, "")]).0, open(&[(1, "crates")]));
    // Two green runs of the same day settle nothing for each other's jobs either.
    assert_eq!(
        sorted(&[run(1, "crates red, docs red"), run(2, "docs green")]).0,
        open(&[(1, "crates")])
    );
}

/// One run can have several jobs of one name.
#[test]
fn all_the_jobs_of_a_name_have_to_be_green() {
    let red = || run(1, "bundle red, bundle green, bundle green");
    assert_eq!(
        sorted(&[red(), run(2, "bundle green, bundle green, bundle green")]).1,
        [(1, green_in(&[2]))]
    );
    assert_eq!(
        sorted(&[red(), run(2, "bundle green")]).0,
        open(&[(1, "bundle")]),
        "which one it was is not known"
    );
    assert_eq!(sorted(&[red(), run(2, "bundle green, bundle green, bundle red")]).0.len(), 1);
    let one = [run(1, "bundle red"), run(2, "bundle green, bundle red")];
    assert_eq!(sorted(&one).1, [(1, Folded::Again(2))]);
    // The round of its own failed jobs leaves the green ones out; the round of another run may have run another one.
    let round = |of| with(2, "bundle green", |r| r.part = Part::Since(of));
    assert_eq!(sorted(&[red(), round(1)]).1, [(1, green_in(&[2]))]);
    assert_eq!(sorted(&[red(), round(7)]).0, open(&[(1, "bundle")]));
}

/// The weekly run of `debrief.yml` tests with settings that a push does not have, under the same job names.
#[test]
fn only_the_schedule_settles_a_run_of_the_schedule() {
    let by = |scheduled| {
        move |id, of| {
            with(id, of, |r| {
                (r.workflow, r.place) = ("debrief.yml".into(), Place::Branch("main".into()));
                (r.scheduled, r.role) = (scheduled, Role::Main);
            })
        }
    };
    let (weekly, push) = (by(true), by(false));
    assert_eq!(sorted(&[weekly(1, "tests red"), push(2, "tests green")]).0, open(&[(1, "tests")]));
    assert_eq!(sorted(&[weekly(1, "tests red"), weekly(2, "tests green")]).1, [(1, green_in(&[2]))]);
    assert_eq!(sorted(&[push(1, "tests red"), weekly(2, "tests green")]).1, [(1, green_in(&[2]))]);
}

// Several red runs of one thing.

#[test]
fn an_older_run_stands_in_the_newer_one_only_when_all_its_red_jobs_do() {
    let same = [run(1, "crates red"), run(2, "crates red"), run(3, "crates red, docs red")];
    let expected = (open(&[(3, "crates docs")]), vec![(2, Folded::Again(3)), (1, Folded::Again(3))]);
    assert_eq!(sorted(&same), expected);
    let one_more = [run(1, "crates red, docs red"), run(2, "crates red")];
    assert_eq!(sorted(&one_more).0, open(&[(2, "crates"), (1, "crates docs")]));
    // The one more was repaired in between.
    let repaired = [run(1, "crates red, docs red"), run(2, "crates red, docs green")];
    assert_eq!(sorted(&repaired), (open(&[(2, "crates")]), vec![(1, Folded::Again(2))]));
    let maybe = both("crates red", "crates red", |r| r.plain = Err("not in its title".into()));
    assert_eq!(sorted(&maybe).0.len(), 2, "whether they are for the same thing is not known");
}

// Point 2: the same thing.

#[test]
fn another_workflow_or_place_settles_nothing() {
    let others: [fn(&mut Run); 4] = [
        |r| r.workflow = "nightly.yml".into(),
        |r| r.place = Place::Branch("feat/b".into()),
        trial,
        |r| r.place = Place::Tag("feat/a".into()),
    ];
    for change in others {
        let runs = [run(1, "crates red"), with(2, "crates green", change)];
        assert_eq!(sorted(&runs).0, open(&[(1, "crates")]));
    }
}

/// `pitcrew-release.yml` with its gates is red, then without them green; `tag.yml` fails for one app and works for another. The server
/// doesn't say what they were started with.
#[test]
fn a_run_with_unknown_inputs_settles_nothing() {
    for workflow in ["pitcrew-release.yml", "tag.yml"] {
        let by_hand = |r: &mut Run| (r.workflow, r.plain) = (workflow.into(), Err("its inputs are not in its title".into()));
        assert_eq!(sorted(&both("tag red", "tag green", by_hand)).0, open(&[(1, "tag")]));
    }
}

#[test]
fn the_green_release_of_another_version_settles_nothing() {
    let tag = |name: &'static str| move |r: &mut Run| r.place = Place::Tag(name.into());
    let runs = [
        with(1, "bundle red", tag("dyno-v1.2.0")),
        with(2, "bundle green", tag("dyno-v1.1.9")),
    ];
    assert_eq!(sorted(&runs).0, open(&[(1, "bundle")]));
}

// Point 3: a run of some tests.

fn some_tests(r: &mut Run) {
    (r.workflow, r.part) = ("run-test.yml".into(), Part::Some);
    r.plain = Err("its title does not name the tests".into());
}

fn complete(id: u64, change: impl FnOnce(&mut Run)) -> Run {
    with(id, "crates green", |r| {
        r.complete = Ok(true);
        change(r);
    })
}

#[test]
fn some_tests_settle_nothing_for_another_run() {
    let some = |id, of| with(id, of, some_tests);
    // Red on Windows, then green on Linux.
    let systems = [some(1, "test (windows) red"), some(2, "test (linux) green")];
    assert_eq!(sorted(&systems).0, open(&[(1, "test (windows)")]));
    // The full run was never repeated: it stays open, whatever the runs of some tests say.
    let never = [run(1, "crates red"), some(2, "test red"), some(3, "test green")];
    assert_eq!(sorted(&never).0, open(&[(1, "crates"), (2, "test")]));
    let part = |id, of| with(id, of, |r| (r.part, r.plain) = (Part::Some, Err("a part".into())));
    let repaired = [
        run(1, "crates red, docs red"),
        with(2, "crates green", |r| r.part = Part::Since(1)),
        part(3, "docs red"),
        part(4, "docs green"),
    ];
    assert_eq!(sorted(&repaired).0, open(&[(3, "docs"), (1, "docs")]));
    assert_eq!(
        sorted(&[run(1, "crates red"), with(2, "crates green", trial)]).0,
        open(&[(1, "crates")])
    );
}

#[test]
fn a_complete_green_run_or_the_landing_settles_a_run_of_some_tests() {
    let red = || with(1, "one red", some_tests);
    assert_eq!(sorted(&[red(), complete(2, |_| {})]).1, [(1, Folded::Complete(2))]);
    assert_eq!(sorted_with(&[red()], &landed(&[1])).1, [(1, Folded::Landed(HOUR + 1))]);
    // Not a complete one, not known to be one, of another branch, only a part, only since a commit, another workflow.
    let not: [fn(&mut Run); 6] = [
        |r| r.complete = Ok(false),
        |r| r.complete = Err("its plan is gone".into()),
        |r| r.place = Place::Branch("feat/b".into()),
        |r| r.part = Part::Some,
        |r| r.part = Part::Narrowed,
        |r| r.workflow = "debrief.yml".into(),
    ];
    for change in not {
        assert_eq!(sorted(&[red(), complete(2, change)]).0, open(&[(1, "one")]));
    }
}

/// Only what changed since a commit, as `./dev ci dispatch --trial` starts it.
fn narrowed(r: &mut Run) {
    (r.part, r.plain) = (Part::Narrowed, Err("it tested only what its branch changed".into()));
}

/// The landing's run leaves out the apps that it doesn't switch on, so neither the landing nor a complete green run says anything of them.
#[test]
fn a_red_job_of_ci_needs_the_same_job_green() {
    let tried = |id, of| {
        with(id, of, |r| {
            trial(r);
            narrowed(r);
        })
    };
    let red = || tried(1, "app pitwall (windows) red, crates green");
    let green = "app pitwall (windows) green";
    let still = open(&[(1, "app pitwall (windows)")]);
    assert_eq!(sorted_with(&[red()], &landed(&[1])).0, still);
    assert_eq!(sorted_with(&[red(), complete(2, |_| {})], &landed(&[3])).0, still);
    let part = with(1, "one red", |r| (r.part, r.plain) = (Part::Some, Err("a part".into())));
    assert_eq!(sorted_with(&[part, complete(2, |_| {})], &landed(&[3])).0, open(&[(1, "one")]));
    // Its branch or a later trial of it, with that job.
    assert_eq!(sorted(&[red(), run(2, green)]).1, [(1, green_in(&[2]))]);
    assert_eq!(sorted(&[red(), tried(2, green)]).1, [(1, green_in(&[2]))]);
    // The trial of another branch, a trial that may have been narrowed, and runs of the branch that were or may have been.
    let unknown = |r: &mut Run| r.plain = Err("not in its title".into());
    let not: [&dyn Fn(&mut Run); 5] = [
        &|r| {
            narrowed(r);
            r.place = Place::Trial("feat/b".into());
        },
        &|r| r.place = Place::Branch("feat/b".into()),
        &|r| {
            trial(r);
            unknown(r);
        },
        &narrowed,
        &unknown,
    ];
    for change in not {
        assert_eq!(sorted(&[red(), with(2, green, change)]).0, still);
    }
    // As many of the name as there were.
    let two = tried(1, "bundle red, bundle green");
    assert_eq!(sorted(&[two, tried(2, "bundle green")]).0, open(&[(1, "bundle")]));
    // The branch of a release workflow is not its trial.
    let release = |r: &mut Run| r.workflow = "dyno-release.yml".into();
    let installer = with(1, "bundle red", |r| {
        trial(r);
        release(r);
    });
    assert_eq!(sorted(&[installer, with(2, "bundle green", release)]).0, open(&[(1, "bundle")]));
}

/// Of another workflow both runs have to be known not to have an input of their own.
#[test]
fn only_a_trial_of_ci_is_read_without_all_its_inputs() {
    let of = |id, of, inputs: fn(&mut Run)| {
        with(id, of, |r| {
            trial(r);
            r.workflow = "dyno-release.yml".into();
            inputs(r);
        })
    };
    let plain: fn(&mut Run) = |_| {};
    assert_eq!(
        sorted(&[of(1, "bundle red", plain), of(2, "bundle green", plain)]).1,
        [(1, green_in(&[2]))]
    );
    assert_eq!(
        sorted(&[of(1, "bundle red", narrowed), of(2, "bundle green", plain)]).0,
        open(&[(1, "bundle")])
    );
    assert_eq!(
        sorted(&[of(1, "bundle red", plain), of(2, "bundle green", narrowed)]).0,
        open(&[(1, "bundle")])
    );
}

/// A name can be used again: the earlier landing says nothing about the new branch.
#[test]
fn only_a_landing_after_the_run_settles_it() {
    let red = [with(5, "one red", some_tests)];
    assert_eq!(sorted_with(&red, &landed(&[4, 3])).0, open(&[(5, "one")]));
    assert_eq!(sorted_with(&red, &landed(&[9, 7, 4])).1, [(5, Folded::Landed(7 * HOUR + 1))]);
    // It stopped, it was another branch, or the record is not there.
    let mut stopped = landed(&[7]);
    stopped.as_mut().unwrap().ended[0].end = LandingEnd::NotLanded {
        word: "stopped".into(),
        why: Err("not asked".into()),
    };
    let mut other = landed(&[7]);
    other.as_mut().unwrap().ended[0].branch = "feat/b".into();
    for landings in [stopped, other, unread()] {
        assert_eq!(sorted_with(&red, &landings).0, open(&[(5, "one")]));
    }
}

// Point 4: a landing settles nothing else.

#[test]
fn a_red_release_or_installer_run_stays_open_after_the_landing() {
    let of: [fn(&mut Run); 4] = [
        |_| {},
        |r| r.workflow = "debrief.yml".into(),
        |r| (r.workflow, r.place) = ("dyno-release.yml".into(), Place::Trial("feat/a".into())),
        |r| (r.workflow, r.role) = ("dyno-release.yml".into(), Role::Rule54),
    ];
    for change in of {
        let runs = [with(1, "bundle red", change), complete(2, |_| {})];
        assert_eq!(sorted_with(&runs, &landed(&[3])).0, open(&[(1, "bundle")]));
    }
}

#[test]
fn a_measurement_is_folded() {
    let measured = with(1, "bench red", |r| r.measurement = true);
    assert_eq!(sorted(&[measured]).1, [(1, Folded::Measurement)]);
}

// Point 5: cancelled runs.

#[test]
fn a_cancelled_run_with_a_red_job_counts_as_red() {
    let cancelled = |of| with(1, of, |r| r.state = RunState::Cancelled);
    assert_eq!(sorted(&[cancelled("crates red")]).0, open(&[(1, "crates")]));
    let (runs, landings) = ([cancelled("crates green"), run(2, "crates green")], landed(&[]));
    let all = open_errors(&runs, &landings);
    assert_eq!((all.open.len(), all.folded.len()), (0, 0));
    assert_eq!(all.cancelled.iter().map(|r| r.id).collect::<Vec<_>>(), [1]);
}

// Point 6: what is not known.

#[test]
fn what_is_not_known_leaves_it_open_with_the_reason() {
    let doubts = |runs: &[Run], landings: &Known<Landings>| -> Vec<(About, String)> {
        let all = open_errors(runs, landings);
        assert_eq!(all.open.len(), 1);
        all.open[0].doubts.iter().map(|d| (d.about, d.why.to_string())).collect()
    };
    let none = landed(&[]);
    let gone = |r: &mut Run| r.jobs = Err("no list".into());
    let itself = [(About::ItsJobs, "no list".to_string())];
    assert_eq!(doubts(&[with(1, "crates red", gone), run(2, "crates green")], &none), itself);
    let cancelled = |r: &mut Run| (r.state, r.jobs) = (RunState::Cancelled, Err("no list".into()));
    assert_eq!(doubts(&[with(1, "", cancelled)], &none), itself);
    let later = with(2, "crates green", gone);
    assert_eq!(
        doubts(&[run(1, "crates red"), later], &none),
        [(About::Later(2), "no list".to_string())]
    );
    let asked = |r: &mut Run| r.plain = Err("not in its title".into());
    let found = [(About::Later(2), "not in its title".to_string())];
    assert_eq!(doubts(&both("crates red", "crates green", asked), &none), found);
    let place = |r: &mut Run| r.place = Place::NotKnown("not in its title".into());
    assert_eq!(doubts(&[run(1, "crates red"), with(2, "crates green", place)], &none), found);
    // A run that would not settle it whatever it was for raises no doubt.
    assert_eq!(doubts(&both("crates red", "docs green", asked), &none), []);
    let later = with(2, "crates green", |r| r.complete = Err("its plan is gone".into()));
    assert_eq!(
        doubts(&[with(1, "one red", some_tests), later], &unread()),
        [
            (About::TheLanding, "the record is gone".to_string()),
            (About::Later(2), "its plan is gone".to_string())
        ]
    );
    // A word that nobody knows is no green, and a red run without a red job is open.
    let word = with(1, "", |r| r.state = RunState::Unknown("exploded".into()));
    assert_eq!(sorted(&[word]).0, open(&[(1, "")]));
}

/// The job stands in no later run that may be for the same thing. A run whose jobs are not known may have had it.
#[test]
fn a_red_job_says_that_no_later_run_had_it() {
    let never = |runs: &[Run]| -> Vec<String> {
        let none = landed(&[]);
        let all = open_errors(runs, &none);
        let first = all.open.iter().find(|o| o.run.id == 1).unwrap();
        first.not_again.iter().map(|n| n.to_string()).collect()
    };
    let red = || run(1, "crates red, docs red");
    assert_eq!(never(&[red()]), ["crates", "docs"]);
    assert_eq!(never(&[red(), run(2, "plan green")]), ["crates", "docs"]);
    let unknown = |r: &mut Run| r.plain = Err("not in its title".into());
    assert_eq!(never(&[red(), with(2, "crates green", unknown)]), ["docs"]);
    let gone = |r: &mut Run| r.jobs = Err("no list".into());
    assert!(never(&[red(), with(2, "", gone)]).is_empty());
    let other = |r: &mut Run| r.place = Place::Branch("feat/b".into());
    assert_eq!(never(&[red(), with(2, "crates green", other)]), ["crates", "docs"]);
}

/// They can hardly be settled, so there are many of them: they stand behind the others, and their errors are read last.
#[test]
fn runs_of_single_tests_stand_behind_the_others() {
    let runs: Vec<Run> = (1..=30)
        .map(|id| {
            with(id, "one red", |r| {
                if id > 12 {
                    some_tests(r);
                }
                r.place = Place::Branch(safe(&format!("feat/{id}")));
            })
        })
        .collect();
    let landings = landed(&[]);
    let all = open_errors(&runs, &landings);
    let ids: Vec<u64> = all.open.iter().map(|o| o.run.id).collect();
    assert!(ids.iter().copied().eq((1..=12).rev().chain((13..=30).rev())), "{ids:?}");
    assert!(all.to_read().map(|r| r.id).eq((1..=12).rev().chain((23..=30).rev())));
    let (others, single) = all.groups();
    assert_eq!((others.len(), single.len()), (12, 18));
}

#[test]
fn only_a_run_that_can_decide_is_asked_whether_it_was_complete() {
    let of = |id, name: &'static str| with(id, "crates green", |r| r.place = Place::Branch(name.into()));
    let red = |id, name: &'static str| {
        with(id, "one red", |r| {
            some_tests(r);
            r.place = Place::Branch(name.into());
        })
    };
    let runs = [
        of(1, "feat/b"),
        red(2, "feat/b"),
        of(3, "feat/b"),
        of(4, "feat/b"),
        // Its landing settles it.
        red(5, "feat/a"),
        of(6, "feat/a"),
        // Not a run of some tests.
        with(7, "crates red", |r| r.place = Place::Branch("feat/c".into())),
        of(8, "feat/c"),
    ];
    assert_eq!(needs_complete(&runs, &landed(&[7])), [4].into(), "the newest one of the branch");
}

#[test]
fn the_newest_stand_first_and_only_so_many_are_read() {
    let runs: Vec<Run> = (1..=23)
        .map(|id| with(id, "crates red", |r| r.place = Place::Branch(safe(&format!("feat/{id}")))))
        .collect();
    let landings = landed(&[]);
    let all = open_errors(&runs, &landings);
    let ids: Vec<u64> = all.open.iter().map(|o| o.run.id).collect();
    assert!(ids.iter().copied().eq((1..=23).rev()), "{ids:?}");
    assert!(all.to_read().map(|r| r.id).eq((4..=23).rev()));
}

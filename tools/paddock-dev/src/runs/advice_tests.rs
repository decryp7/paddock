//! Tests of [`super`].

use super::*;

const S: Micros = 1_000_000;
const M: Micros = 60 * S;

fn job(run: u64, name: &str, pool: &str, start: Micros, end: Micros, needs: &[usize]) -> schedule::Job {
    schedule::Job {
        id: 0,
        run,
        name: name.into(),
        pool: pool.into(),
        created: 0,
        start: start * M,
        end: end * M,
        needs: needs.to_vec(),
        red: false,
        again: false,
        past: run != 1,
    }
}

/// `plan` builds the tool, then `tests` and `lint` run beside each other on a machine with two places, and `last` waits for the one that
/// `lint` leaves.
fn run() -> Vec<schedule::Job> {
    vec![
        job(1, "plan", "small", 0, 5, &[]),
        job(1, "tests", "big", 5, 25, &[0]),
        job(1, "lint", "big", 5, 15, &[0]),
        job(1, "last", "big", 15, 30, &[0]),
    ]
}

fn spent(job: usize, what: &str, minutes: Micros) -> Spent {
    Spent {
        job,
        what: what.into(),
        took: minutes * M,
        said: true,
    }
}

/// What, for which jobs, and how many minutes at least and at most.
type Told = (What, Vec<usize>, Result<(Micros, Micros), String>);

fn asked(jobs: &[schedule::Job], spent: &[Spent], places: &[NoPlace]) -> Vec<Told> {
    let tips = faster(jobs, 1, spent, places, |t| crate::shown::safe(&Default::default(), t));
    let saves = |t: &Tip| match &t.saves {
        Ok(s) => Ok((s.least / M, s.most / M)),
        Err(why) => Err(why.as_str().to_string()),
    };
    tips.iter()
        .map(|t| (t.what.clone(), t.jobs.iter().map(|j| j.0).collect(), saves(t)))
        .collect()
}

fn before(what: &'static str) -> What {
    What::Before(what.into())
}

#[test]
fn only_work_on_the_way_to_the_end_is_advice_and_its_saving_is_that_of_the_run() {
    let jobs = run();
    // Everything after the plan begins earlier: the whole build is saved.
    let all = asked(&jobs, &[spent(0, "building a", 4)], &[]);
    assert_eq!(all, [(before("building a"), vec![0], Ok((4, 4)))]);
    // `tests` ends 5 minutes before the end, so its own time saves nothing.
    assert_eq!(asked(&jobs, &[spent(1, "building a", 4)], &[]), []);
    // `lint` leaves its place earlier: as the waits were seen it saves nothing, with the places given out again 4 minutes.
    let all = asked(&jobs, &[spent(2, "building a", 4)], &[]);
    assert_eq!(all, [(before("building a"), vec![2], Ok((0, 4)))]);
    // Two jobs with the same work are one advice, two works are two, the larger one first.
    let all = asked(
        &jobs,
        &[spent(0, "building a", 2), spent(3, "building b", 4), spent(3, "building a", 1)],
        &[],
    );
    let expected = [
        (before("building b"), vec![3], Ok((4, 4))),
        (before("building a"), vec![0, 3], Ok((3, 3))),
    ];
    assert_eq!(all, expected);
    // One job did it twice.
    let all = asked(&jobs, &[spent(0, "building a", 2), spent(0, "building a", 1)], &[]);
    assert_eq!(all, [(before("building a"), vec![0], Ok((3, 3)))]);
}

#[test]
fn less_than_a_minute_is_no_advice_and_an_end_that_no_log_says_has_no_least() {
    let jobs = run();
    let mut short = spent(0, "building a", 1);
    assert_eq!(asked(&jobs, &[short.clone()], &[]).len(), 1);
    short.took -= S;
    assert_eq!(asked(&jobs, &[short], &[]), []);
    let mut unsaid = spent(0, "installing the toolchain 1", 4);
    unsaid.said = false;
    let all = asked(&jobs, &[unsaid], &[]);
    assert_eq!(all, [(before("installing the toolchain 1"), vec![0], Ok((0, 4)))]);
}

#[test]
fn a_run_that_does_not_play_again_as_it_was_gives_no_number() {
    // Nobody left the place that `last` got: it waited 10 minutes for something that the schedule does not know.
    let mut jobs = run();
    jobs[3].pool = "other".into();
    let all = asked(&jobs, &[spent(0, "building a", 4)], &[]);
    let why = "worked out again, this run ends 5.0 min from its real end, and this would save no more than that";
    assert_eq!(all, [(before("building a"), vec![0], Err(why.into()))]);
    let all = asked(&jobs, &[], &[]);
    assert_eq!(all, [], "nothing to say of");
}

#[test]
fn one_more_place_is_advice_only_on_a_machine_that_had_room() {
    let jobs = run();
    let place = |busy: Known<u64>| [NoPlace { job: 3, busy }];
    let big = || What::Place("big".into());
    // `last` would have begun after the plan, and `tests` ended at 25.
    assert_eq!(asked(&jobs, &[], &place(Ok(ROOM))), [(big(), vec![3], Ok((0, 5)))]);
    assert_eq!(asked(&jobs, &[], &place(Ok(ROOM + 1))), []);
    let both = [place(Ok(10)), place(Ok(ROOM + 1))].concat();
    assert_eq!(asked(&jobs, &[], &both), [], "it was full once");
    let all = asked(&jobs, &[], &place(Err("no record".into())));
    assert_eq!(all, [(What::PlaceNotKnown("big".into()), vec![3], Err("no record".into()))]);
    // Another run has the place then: one more place lets both in.
    let mut with_other = jobs.clone();
    with_other[2].run = 2;
    with_other[2].past = true;
    assert_eq!(asked(&with_other, &[], &place(Ok(10))), [(big(), vec![3], Ok((0, 5)))]);
}

#[test]
fn how_busy_a_machine_was_is_the_average_of_that_time_and_a_gap_in_it_is_not_known() {
    let mut curve = Curve {
        machine: "big".into(),
        from: 100,
        to: 140,
        every: 10,
        busy: vec![Some(1600), Some(400), Some(800), None],
        most: 1600,
        all: Ok(1600),
    };
    assert_eq!(busy_then(&curve, 110, 130), Ok(37));
    assert_eq!(busy_then(&curve, 109, 130), Ok(58), "the first one touches it too");
    let gap = Err("nobody looked the whole time".into());
    assert_eq!(busy_then(&curve, 110, 131), gap);
    assert_eq!(busy_then(&curve, 140, 150), gap, "after its end");
    curve.all = Err("no record says it".into());
    assert_eq!(busy_then(&curve, 110, 130), Err("no record says it".into()));
}

#[test]
fn a_saving_is_told_as_exactly_as_it_is_known() {
    let of = |least, most| {
        Saving {
            least: least * S,
            most: most * S,
        }
        .words()
    };
    assert_eq!(of(0, 240), "up to 4.0 min earlier");
    assert_eq!(of(59, 240), "up to 4.0 min earlier");
    assert_eq!(of(120, 240), "2.0 min to 4.0 min earlier");
    assert_eq!(of(238, 239), "about 3.9 min earlier");
}

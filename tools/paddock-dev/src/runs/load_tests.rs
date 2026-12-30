use super::*;
use crate::runs::log_tests::end;
use paddock_run::programs::{Hundredths, Left, Outcome, Sample, Unread};

const S: Micros = SECOND;

fn sample(busy: Option<u32>) -> Sample {
    Sample {
        cores_busy: busy.map(Hundredths).ok_or(Unread::Failed),
        free_bytes: Ok(8 << 30),
        pressure: Err(Unread::NotOffered),
        other_cores: Ok(Hundredths(100)),
        disk_free_bytes: Err(Unread::NotOffered),
        step_programs: Err(Unread::NotOffered),
        step_threads: Err(Unread::NotOffered),
        all_programs: Err(Unread::NotOffered),
        all_threads: Err(Unread::NotOffered),
        disk_answer: Err(Unread::NotOffered),
    }
}

/// A job with one step from second `at` on, with a reading at each second.
fn job(at: Micros, readings: &[(Micros, Option<u32>)]) -> JobPrograms {
    let mut step = StepView::empty("Tests", "test", Vec::new());
    step.at = at * S;
    step.cores = Some(8);
    step.readings = readings.iter().map(|(at, b)| (at * S, sample(*b))).collect();
    let mut job = JobPrograms::default();
    job.steps = vec![step];
    job
}

fn values(jobs: &[&JobPrograms], to: Micros) -> Vec<Option<u64>> {
    busy(jobs, 0, to * S).unwrap().values
}

#[test]
fn a_curve_has_no_more_values_than_can_be_drawn() {
    assert_eq!(
        [every(0), every(60 * S), every(2400 * S)],
        [10 * S; 3],
        "never shorter than two readings"
    );
    assert_eq!(every(2401 * S), 11 * S);
    for long in [2401, 3600, 86_399] {
        assert!((long * S + every(long * S) - 1) / every(long * S) <= 240, "{long}");
    }
}

#[test]
fn a_reading_counts_for_the_time_since_the_one_before_it() {
    let one = job(0, &[(5, Some(200)), (10, Some(400)), (30, Some(800))]);
    assert_eq!(values(&[&one], 45), [Some(300), Some(800), Some(800), None, None]);
    let all = busy(&[&one], 0, 45 * S).unwrap();
    assert_eq!((all.most, all.cores), (800, Some(8)));
    let half = job(5, &[(15, Some(600))]);
    assert_eq!(values(&[&half], 20), [Some(600), Some(600)], "the time before it changes nothing");
    let two = job(0, &[(5, Some(200)), (10, Some(400)), (30, Some(800))]);
    assert_eq!(
        values(&[&one, &two], 45),
        values(&[&one], 45),
        "two jobs of one machine read the same"
    );
}

/// Nobody looked is not nothing to do.
#[test]
fn a_time_without_a_reading_is_a_gap() {
    let late = job(25, &[(30, Some(0))]);
    assert_eq!(values(&[&late], 40), [None, None, Some(0), None]);
    let blind = job(0, &[(10, None), (20, Some(100))]);
    assert_eq!(values(&[&blind], 20), [None, Some(100)]);
    assert_eq!(busy(&[&job(0, &[(10, None)])], 0, 20 * S), None);
    assert_eq!(busy(&[], 0, 20 * S), None);
    let mut torn = job(0, &[(10, Some(100)), (40, Some(800))]);
    assert_eq!(values(&[&torn], 40), [Some(100), Some(800), Some(800), Some(800)], "control");
    torn.steps[0].lose_a_line();
    let kept = values(&[&torn], 40);
    assert_eq!(kept, [Some(100), None, None, Some(800)], "the reading before it may be lost");
}

#[test]
fn a_reading_from_before_or_after_the_time_is_left_out() {
    let early = job(0, &[(10, Some(700)), (30, Some(200))]);
    let of = busy(&[&early], 20 * S, 40 * S).unwrap();
    assert_eq!((of.values, of.most), (vec![Some(200), None], 200));
}

#[test]
fn what_was_read_after_the_time_is_not_the_most_of_it() {
    let late = job(0, &[(10, Some(300)), (30, Some(200)), (50, Some(800))]);
    let of = busy(&[&late], 0, 20 * S).unwrap();
    assert_eq!((of.values, of.most), (vec![Some(300), Some(200)], 300));
}

#[test]
fn the_machines_busy_processors_are_an_average_over_the_readings() {
    let share = did(&job(0, &[(10, Some(300)), (20, None), (40, Some(600))])).busy;
    let Measured::Value(Some(share)) = share else { panic!("{share:?}") };
    assert_eq!((share.all, share.seen), (500, 30 * S));
}

/// Steps with their beginning, length and processor time in seconds.
fn ended(steps: &[(Micros, u64, Result<u64, Unread>)]) -> JobPrograms {
    let mut out = JobPrograms::default();
    out.steps = steps
        .iter()
        .map(|(at, long, cpu)| {
            let mut step = job(*at, &[]).steps.remove(0);
            step.end = Some(end(Left::Code(0), Outcome::Ok, long * 1000, cpu.map(|s| s * 1000)));
            step
        })
        .collect();
    out
}

/// The readings miss what begins and ends between two of them, so a job's own part comes from the ends of its steps.
#[test]
fn a_jobs_own_part_is_what_its_steps_used() {
    let own = |steps: &[_]| did(&ended(steps)).own;
    assert_eq!(own(&[(0, 100, Ok(250)), (100, 100, Ok(50))]), Measured::Value(Some(150)));
    // The time between two steps is none of theirs, and steps beside each other share their time.
    assert_eq!(own(&[(0, 100, Ok(100)), (300, 100, Ok(100))]), Measured::Value(Some(100)));
    assert_eq!(
        own(&[(0, 100, Ok(100)), (50, 50, Ok(100)), (90, 20, Ok(20))]),
        Measured::Value(Some(200))
    );
    assert_eq!(own(&[(0, 0, Ok(0))]), Measured::Value(None));
    let Measured::Not(why) = own(&[(0, 100, Ok(100)), (100, 100, Err(Unread::Failed))]) else {
        panic!("one of them is not known")
    };
    assert_eq!(why.as_str(), Unread::Failed.word());
}

#[test]
fn a_job_without_a_recorded_step_says_so() {
    let all = did(&JobPrograms::default());
    for w in [
        all.own.map(|_| ()),
        all.busy.map(|_| ()),
        all.quiet.map(|_| ()),
        all.programs.map(|_| ()),
    ] {
        let Measured::Not(why) = w else { panic!("a value") };
        assert_eq!(why.as_str(), "no step of it ran through the launcher");
    }
    let text = JobPrograms::default().text();
    assert_eq!(text, ["not measured: no step of it ran through the launcher"]);
}

#[test]
fn a_job_whose_record_has_a_gap_gives_no_sums() {
    let mut torn = job(0, &[(10, Some(300))]);
    assert!(matches!(did(&torn).least_free, Measured::Value(Some(b)) if b == 8 << 30), "control");
    torn.lose_a_step();
    let Did {
        own,
        busy,
        least_free,
        quiet,
        programs,
    } = did(&torn);
    let words = [
        own.map(|_| ()),
        busy.map(|_| ()),
        least_free.map(|_| ()),
        quiet.map(|_| ()),
        programs.map(|_| ()),
    ];
    for w in words {
        let Measured::Not(why) = w else { panic!("a value") };
        assert!(why.as_str().contains("a step"), "{}", why.as_str());
    }
}

/// Too short for a reading is known; a reading that lacks the number is not.
#[test]
fn a_job_without_a_reading_is_not_one_whose_reading_failed() {
    let short = did(&job(0, &[]));
    assert_eq!((short.busy, short.least_free), (Measured::Value(None), Measured::Value(None)));
    let blind = did(&job(0, &[(10, None)]));
    let Measured::Not(why) = blind.busy else {
        panic!("{:?}", blind.busy)
    };
    assert_eq!(why.as_str(), "no reading says it");
    assert_eq!(blind.least_free, Measured::Value(Some(8 << 30)));
}

use super::*;
use paddock_run::programs::{Hundredths, Sample, Unread};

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
fn a_job_has_its_own_part_of_the_busy_processors() {
    let share = did(&job(0, &[(10, Some(300)), (20, None), (40, Some(600))])).busy;
    let Measured::Value(Some(share)) = share else { panic!("{share:?}") };
    assert_eq!((share.own, share.all, share.seen), (400, 500, 30 * S));
    // Less than the others were said to have is a rounding of two readings.
    let little = did(&job(0, &[(10, Some(50))])).busy;
    let Measured::Value(Some(little)) = little else {
        panic!("{little:?}")
    };
    assert_eq!(little.own, 0);
}

#[test]
fn a_job_whose_record_has_a_gap_gives_no_sums() {
    let mut torn = job(0, &[(10, Some(300))]);
    assert!(matches!(did(&torn).least_free, Measured::Value(Some(b)) if b == 8 << 30), "control");
    torn.lose_a_step();
    let Did {
        busy,
        least_free,
        quiet,
        programs,
    } = did(&torn);
    let words = [busy.map(|_| ()), least_free.map(|_| ()), quiet.map(|_| ()), programs.map(|_| ())];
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

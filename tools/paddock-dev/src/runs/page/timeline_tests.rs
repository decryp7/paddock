use super::*;

const TEN: Micros = 1_798_624_800 * SECOND;

fn scale(from: i64, to: i64) -> Scale {
    Scale {
        from: TEN + from * SECOND,
        to: TEN + to * SECOND,
    }
}

#[test]
fn a_time_has_one_place_and_none_lies_outside() {
    let s = scale(0, 200);
    let at = |seconds: i64| percent(s.at(TEN + seconds * SECOND));
    assert_eq!([at(0), at(1), at(50), at(200)], ["0.00%", "0.50%", "25.00%", "100.00%"]);
    assert_eq!([at(-5), at(900)], ["0.00%", "100.00%"]);
    assert_eq!(s.style(TEN + 50 * SECOND, TEN + 100 * SECOND), "left:25.00%;width:25.00%");
}

#[test]
fn the_clock_has_at_most_six_marks_and_at_least_one_at_every_length() {
    for long in [25, 61, 600, 1321, 7200, 40_000, 86_400, 900_000] {
        let s = scale(7, 7 + long);
        let ticks = s.ticks();
        assert!((1..=6).contains(&ticks.len()), "{long} s: {} marks", ticks.len());
        assert!(ticks.iter().all(|t| s.from < *t && *t < s.to && t % (10 * SECOND) == 0), "{long} s");
    }
    let said = |s: Scale| -> Vec<String> {
        let text = super::super::sample::drawn(&ticks(s, Clock::UTC));
        text.split('<')
            .filter_map(|t| t.split_once('>'))
            .map(|(_, t)| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect()
    };
    assert_eq!(said(scale(0, 49)), ["10:00:10", "10:00:20", "10:00:30", "10:00:40"]);
    assert_eq!(said(scale(0, 700)), ["10:02", "10:04", "10:06", "10:08", "10:10"]);
    let minutes: Vec<i64> = scale(0, 1320).ticks().iter().map(|t| (t - TEN) / MINUTE).collect();
    assert_eq!(minutes, [5, 10, 15, 20]);
}

#[test]
fn the_pieces_of_a_time_are_as_long_as_the_whole() {
    let cut = |waits: &[(i64, i64)]| -> Vec<(i64, i64, bool)> {
        let all = pieces(0, 100, waits);
        assert_eq!(all.iter().map(Piece::long).sum::<i64>(), 100, "{waits:?}");
        all.iter().map(|p| (p.from, p.to, p.waits)).collect()
    };
    assert_eq!(cut(&[]), [(0, 100, false)]);
    assert_eq!(cut(&[(0, 20)]), [(0, 20, true), (20, 100, false)]);
    assert_eq!(
        cut(&[(50, 60), (10, 20)]),
        [(0, 10, false), (10, 20, true), (20, 50, false), (50, 60, true), (60, 100, false)]
    );
    assert_eq!(
        cut(&[(10, 40), (30, 50)]),
        [(0, 10, false), (10, 40, true), (40, 50, true), (50, 100, false)]
    );
    assert_eq!(cut(&[(-30, 10), (90, 400)]), [(0, 10, true), (10, 90, false), (90, 100, true)]);
    assert_eq!(cut(&[(200, 300), (-9, -1)]), [(0, 100, false)]);
}

#[test]
fn a_length_in_a_column_has_minutes_and_seconds() {
    let said = [0, 9, 390, 3729].map(|s| short(s * SECOND));
    assert_eq!(said, ["0:00", "0:09", "6:30", "1:02:09"]);
}

/// The names of the landing's steps are the landing's; the page only has the words for them.
#[test]
fn every_step_of_a_landing_has_its_words() {
    use crate::land::Step as Of;
    let all = [
        Of::Preflight,
        Of::Fetch,
        Of::Head,
        Of::Prepare,
        Of::MergeMain,
        Of::TreeTool,
        Of::Prerequisites,
        Of::MergeCheck,
        Of::NumberRules,
        Of::ReleaseGrowth,
        Of::PushCheck,
        Of::PushBranch,
        Of::Overlap,
        Of::Verdict,
        Of::Round,
        Of::Dispatch,
        Of::CancelRun,
        Of::Wait,
        Of::Rerun,
        Of::Rule54Gates,
        Of::Rule54,
        Of::NightlyHold,
        Of::LandingHeld,
        Of::PushMain,
        Of::Confirm,
        Of::FixItems,
        Of::Front,
        Of::Clean,
        Of::Leftovers,
    ];
    for step in all {
        let name: Shown = step.name().into();
        assert_ne!(landing_step(&name), said(&name), "{name}");
    }
    assert_eq!(
        landing_step(&"new-one".into()),
        said(&"new-one".into()),
        "a step without words keeps its name"
    );
    let read = [crate::runs::landing_events::VERDICT, crate::runs::landing_events::WAIT];
    assert_eq!(read, [Of::Verdict.name(), Of::Wait.name()]);
}

//! The table of the plan, row by row, on invented runs: which red run is open, and why another one is not.

use super::RunState::{Cancelled, Going, Green, Red, Skipped, Unknown};
use super::*;
use paddock_run::safe::Safe;

const HOUR: i64 = 3_600_000_000;

/// A full run of `ci.yml` on the branch `feat/a`; a greater number is newer.
fn run(id: u64, state: RunState) -> Run {
    Run {
        id,
        workflow: "ci.yml".into(),
        branch: "feat/a".into(),
        made: i64::try_from(id).unwrap() * HOUR,
        state,
        part: Part::Full,
        role: Role::Other,
        scheduled: false,
        measurement: false,
        on_main: Ok(false),
    }
}

fn with(id: u64, state: RunState, change: impl FnOnce(&mut Run)) -> Run {
    let mut r = run(id, state);
    change(&mut r);
    r
}

fn part(id: u64, state: RunState, part: Part) -> Run {
    with(id, state, |r| r.part = part)
}

type Open = Vec<(u64, Option<Again>)>;

/// The open and the folded ones by number.
fn sorted(runs: &[Run]) -> (Open, Vec<(u64, Folded)>) {
    let all = open_errors(runs);
    let red = runs.iter().filter(|r| is_red(r)).count();
    assert_eq!(
        all.open.len() + all.folded.len(),
        red,
        "every red run stands in one of the two lists"
    );
    (
        all.open.iter().map(|o| (o.run.id, o.again)).collect(),
        all.folded.iter().map(|(r, why)| (r.id, *why)).collect(),
    )
}

#[test]
fn the_newest_red_run_is_open_and_the_older_ones_are_followed_by_it() {
    assert_eq!(
        sorted(&[run(1, Red), run(3, Red), run(2, Green)]),
        (vec![(3, None)], vec![(1, Folded::Green(2))]),
        "whatever the order they came in"
    );
    assert_eq!(sorted(&[run(2, Red), run(1, Red)]), (vec![(2, None)], vec![(1, Folded::Red(2))]));
    let word = |id| run(id, Unknown("exploded".into()));
    assert_eq!(sorted(&[word(1)]), (vec![(1, None)], vec![]), "a word nobody knows");
    assert_eq!(sorted(&[word(2), run(1, Red)]).0, [(2, None)]);
    assert_eq!(sorted(&[]), (vec![], vec![]));
}

#[test]
fn a_green_full_run_settles_it_and_nothing_that_measured_nothing_does() {
    assert_eq!(sorted(&[run(2, Green), run(1, Red)]), (vec![], vec![(1, Folded::Green(2))]));
    for state in [Going, Cancelled, Skipped] {
        assert_eq!(sorted(&[run(2, state), run(1, Red)]).0, [(1, None)]);
    }
}

#[test]
fn green_failed_jobs_alone_leave_it_open() {
    let since = |id, of| part(id, Green, Part::Since(of));
    let again = |green, of| Some(Again { green, of });
    assert_eq!(sorted(&[since(2, 1), run(1, Red)]), (vec![(1, again(2, 1))], vec![]));
    // The green run names the run whose failed jobs it did, also when a second red one stands between them.
    let chain = [since(3, 1), part(2, Red, Part::Since(1)), run(1, Red)];
    assert_eq!(sorted(&chain), (vec![(2, again(3, 1))], vec![(1, Folded::Red(2))]));
    // A full run after it settles it; a few tests don't.
    assert_eq!(sorted(&[run(3, Green), since(2, 1), run(1, Red)]).1, [(1, Folded::Green(3))]);
    let some = part(3, Green, Part::Some);
    assert_eq!(sorted(&[some, since(2, 1), run(1, Red)]).0, [(1, again(2, 1))]);
}

#[test]
fn a_green_part_folds_it_and_says_that_it_was_a_part() {
    let some = part(2, Green, Part::Some);
    assert_eq!(sorted(&[some, run(1, Red)]), (vec![], vec![(1, Folded::SomeGreen(2))]));
}

#[test]
fn what_never_lands_and_what_landed_is_folded() {
    let one = |change: fn(&mut Run)| sorted(&[with(1, Red, change)]);
    assert_eq!(one(|r| r.measurement = true).1, [(1, Folded::Measurement)]);
    assert_eq!(one(|r| r.role = Role::Rule54).1, [(1, Folded::InstallerTrial)]);
    assert_eq!(one(|r| r.on_main = Ok(true)).1, [(1, Folded::OnMain)]);
    // Also when only its failed jobs are green.
    let landed = with(1, Red, |r| r.on_main = Ok(true));
    assert_eq!(sorted(&[part(2, Green, Part::Since(1)), landed]).1, [(1, Folded::OnMain)]);
}

/// Every commit that main, a schedule or a tag runs on is on main: that says nothing about the error.
#[test]
fn a_run_of_main_itself_stays_open_though_its_commit_is_on_main() {
    let of_main: [fn(&mut Run); 4] = [
        |r| r.role = Role::Main,
        |r| r.role = Role::Scheduled,
        |r| r.scheduled = true,
        |r| r.branch = "".into(),
    ];
    for change in of_main {
        let red = with(1, Red, |r| {
            r.on_main = Ok(true);
            change(r);
        });
        assert_eq!(sorted(&[red]).0, [(1, None)]);
    }
}

#[test]
fn a_run_stays_open_when_nobody_knows_whether_its_commit_is_on_main() {
    let red = with(1, Red, |r| r.on_main = Err(Safe::from("git did not answer")));
    assert_eq!(sorted(&[red]).0, [(1, None)]);
}

#[test]
fn another_workflow_another_branch_and_the_schedule_settle_nothing() {
    let others: [fn(&mut Run); 3] = [
        |r| r.workflow = "nightly.yml".into(),
        |r| r.branch = "feat/b".into(),
        |r| r.scheduled = true,
    ];
    for change in others {
        assert_eq!(sorted(&[with(2, Green, change), run(1, Red)]).0, [(1, None)]);
    }
}

#[test]
fn the_newest_stand_first_and_only_so_many_are_read() {
    let runs: Vec<Run> = (1..=25)
        .map(|id| {
            with(id, Red, |r| {
                r.workflow = if id % 2 == 0 { "a.yml" } else { "b.yml" }.into();
                r.scheduled = id % 3 == 0;
            })
        })
        .collect();
    let all = open_errors(&runs);
    let ids: Vec<u64> = all.open.iter().map(|o| o.run.id).collect();
    assert_eq!(ids, [25, 24, 22, 21]);
    let folded: Vec<u64> = all.folded.iter().map(|(r, _)| r.id).collect();
    assert!(folded.is_sorted_by(|a, b| a > b) && folded.len() == 21, "{folded:?}");

    let one = run(1, Red);
    let many = RedRuns {
        open: vec![OpenRun { run: &one, again: None }; 21],
        folded: vec![],
    };
    assert_eq!(many.to_read().count(), 20);
}

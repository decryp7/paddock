//! The changes and what refuses them.

use crate::common::{MONDAY, at, entry, map, now, titled, with_branch};
use devkit_roadmap::{Clearance, Fields, Landing, Limits, Roadmap, StartAs, State};

const ONE: Limits = Limits {
    building: 1,
    review: 1,
};

fn on(branch: &str) -> StartAs {
    StartAs {
        branch: Some(branch.into()),
        ..StartAs::default()
    }
}

fn urgent(branch: &str) -> StartAs {
    StartAs {
        urgent: Some("main is red".into()),
        ..on(branch)
    }
}

fn state(map: &Roadmap, id: u32) -> State {
    map.get(id).unwrap().state
}

fn clearance() -> Clearance {
    Clearance {
        head: "98ecb7f4f8".into(),
        review: "review.md".into(),
    }
}

#[test]
fn a_start_is_refused_while_another_one_is_in_building_and_names_it() {
    for from in [State::Inbox, State::Next, State::Parked] {
        let mut m = map(vec![with_branch(1, State::Building), entry(2, from)]);
        let no = m.start(2, on("work/2"), &ONE, &now()).unwrap_err();
        assert!(
            no.why.contains("1 of 1")
                && no.why.contains("entry 1")
                && no.next.contains("Finish 1")
                && no.next.contains("`roadmap edit 1 --state next`"),
            "{no}"
        );
        assert_eq!(state(&m, 2), from, "nothing changed");
        assert!(m.get(2).unwrap().branch.is_empty());
        // The control: with the first one finished the same start goes through.
        m.done(1, "run 1", &now()).unwrap();
        m.start(2, on("work/2"), &ONE, &now()).unwrap();
        assert_eq!(state(&m, 2), State::Building);
    }
}

#[test]
fn an_entry_without_a_branch_takes_no_place_until_it_gets_one() {
    let mut m = map(vec![
        entry(1, State::Next),
        entry(2, State::Next),
        entry(3, State::Next),
    ]);
    m.start(1, StartAs::default(), &ONE, &now()).unwrap();
    m.start(2, StartAs::default(), &ONE, &now()).unwrap();
    m.start(1, on("work/1"), &ONE, &now()).unwrap();
    assert!(
        m.start(2, on("work/2"), &ONE, &now()).is_err(),
        "the place is taken by 1 now"
    );
    let named = Fields {
        branch: Some(vec!["work/2".into()]),
        ..Fields::default()
    };
    assert!(
        m.edit(2, named, &ONE).is_err(),
        "an edit is no way around the limit"
    );
    m.start(1, on("work/1"), &ONE, &now()).unwrap();
    assert_eq!(
        m.get(1).unwrap().branch,
        ["work/1"],
        "starting again adds nothing"
    );
}

#[test]
fn a_start_whose_worktree_failed_is_taken_back() {
    let mut m = map(vec![entry(1, State::Next)]);
    let before = m.get(1).unwrap().clone();
    m.start(1, on("work/1"), &ONE, &now()).unwrap();
    m.put_back(before.clone());
    assert_eq!(m.get(1), Some(&before));
    assert!(m.put_back(entry(9, State::Next)).contains("no entry 9"));
}

/// A start is taken back a minute later, and others write in that minute: their words stay, and work that went on stays where it is.
#[test]
fn a_start_that_failed_takes_back_only_what_it_wrote() {
    let mut m = map(vec![entry(1, State::Next)]);
    let before = m.get(1).unwrap().clone();
    m.start(1, on("work/1"), &ONE, &now()).unwrap();
    let note = devkit_roadmap::Fields {
        note: Some("ask first".into()),
        ..Default::default()
    };
    m.edit(1, note, &ONE).unwrap();
    m.put_back(before.clone());
    let e = m.get(1).unwrap();
    assert_eq!(e.note.as_deref(), Some("ask first"));
    assert!(e.state == State::Next && e.branch.is_empty() && e.started.is_none());
    m.start(1, on("work/1"), &ONE, &now()).unwrap();
    m.hand_back(1, &ONE, &now()).unwrap();
    assert!(m.put_back(before).contains("stays there"));
    assert_eq!(state(&m, 1), State::Review);
}

#[test]
fn a_return_from_review_or_landing_is_never_refused() {
    for from in [State::Review, State::Landing] {
        let mut m = map(vec![
            with_branch(1, State::Building),
            with_branch(2, State::Review),
        ]);
        if from == State::Landing {
            m.cleared(2, clearance(), &now()).unwrap();
        }
        assert_eq!(state(&m, 2), from);
        let mut other = m.clone();
        m.back(2, &now()).unwrap();
        other.start(2, on("work/2"), &ONE, &now()).unwrap();
        for m in [m, other] {
            let e = m.get(2).unwrap();
            assert_eq!((e.state, &e.cleared), (State::Building, &None));
            assert_eq!(
                m.holding(State::Building).len(),
                2,
                "over the limit, and said so by the warning"
            );
        }
    }
}

#[test]
fn a_hand_back_while_review_is_taken_waits_and_still_counts_in_building() {
    let mut m = map(vec![
        with_branch(1, State::Review),
        with_branch(2, State::Building),
        entry(3, State::Next),
    ]);
    let said = m.hand_back(2, &ONE, &now()).unwrap();
    assert!(
        said.contains("ready for review") && said.contains('1'),
        "{said}"
    );
    assert_eq!(
        (state(&m, 2), m.get(2).unwrap().ready),
        (State::Building, true)
    );
    assert!(
        m.start(3, on("work/3"), &ONE, &now()).is_err(),
        "it still holds the place in building"
    );
    assert!(
        m.cleared(2, clearance(), &now())
            .unwrap_err()
            .why
            .contains("waits for the review place")
    );
    m.back(2, &now()).unwrap();
    assert!(!m.get(2).unwrap().ready, "taken back");
    // The control: with review free it goes there at once.
    m.cleared(1, clearance(), &now()).unwrap();
    m.hand_back(2, &ONE, &now()).unwrap();
    assert_eq!(state(&m, 2), State::Review);
}

#[test]
fn one_urgent_entry_passes_the_limits_and_there_is_only_one_in_all() {
    let mut m = map(vec![
        with_branch(1, State::Building),
        with_branch(2, State::Review),
        entry(3, State::Next),
        entry(4, State::Next),
    ]);
    m.start(3, urgent("work/3"), &ONE, &now()).unwrap();
    assert!(
        m.start(4, urgent("work/4"), &ONE, &now())
            .unwrap_err()
            .why
            .contains("3 is urgent")
    );
    let mut aside = m.clone();
    aside.put(3, State::Next, &now()).unwrap();
    aside.start(4, urgent("work/4"), &ONE, &now()).unwrap();
    m.hand_back(3, &ONE, &now()).unwrap();
    assert_eq!(
        state(&m, 3),
        State::Review,
        "review is taken, and it passes that limit too"
    );
    assert!(
        m.start(4, urgent("work/4"), &ONE, &now()).is_err(),
        "one in all states, not one in each"
    );
    m.done(3, "run 3", &now()).unwrap();
    m.start(4, urgent("work/4"), &ONE, &now()).unwrap();
}

#[test]
fn an_entry_with_open_needs_cannot_start_and_a_finished_one_never() {
    let mut m = map(vec![
        entry(1, State::Next),
        entry(2, State::Next),
        entry(3, State::Dropped),
    ]);
    let needs = Fields {
        needs: Some(vec![1, 3]),
        ..Fields::default()
    };
    m.edit(2, needs, &ONE).unwrap();
    let no = m.start(2, StartAs::default(), &ONE, &now()).unwrap_err();
    assert!(no.why.contains("needs 1,") && !no.why.contains('3'), "{no}");
    m.done(1, "run 1", &now()).unwrap();
    m.start(2, StartAs::default(), &ONE, &now()).unwrap();
    assert!(m.start(1, StartAs::default(), &ONE, &now()).is_err());
    assert!(
        m.start(99, StartAs::default(), &ONE, &now())
            .unwrap_err()
            .why
            .contains("no entry 99")
    );
}

#[test]
fn only_work_in_review_is_cleared_and_only_at_a_commit() {
    let mut m = map(vec![
        with_branch(1, State::Building),
        with_branch(2, State::Review),
    ]);
    assert!(m.cleared(1, clearance(), &now()).is_err());
    for head in ["98ecb7", "main", ""] {
        let bad = Clearance {
            head: head.into(),
            ..clearance()
        };
        assert!(m.cleared(2, bad, &now()).is_err(), "{head}");
    }
    m.cleared(2, clearance(), &now()).unwrap();
    assert_eq!(state(&m, 2), State::Landing);
    // A second look after a new push clears the new commit in place.
    let again = Clearance {
        head: "1234567".into(),
        ..clearance()
    };
    m.cleared(2, again, &now()).unwrap();
    assert_eq!(m.get(2).unwrap().cleared.as_ref().unwrap().head, "1234567");
}

#[test]
fn a_state_with_its_own_command_is_reached_by_that_command_only() {
    let mut m = map(vec![with_branch(1, State::Building)]);
    for (to, word) in [
        (State::Building, "start"),
        (State::Review, "hand-back"),
        (State::Landing, "cleared"),
        (State::Done, "done"),
    ] {
        assert!(m.put(1, to, &now()).unwrap_err().next.contains(word));
    }
    m.put(1, State::Parked, &now()).unwrap();
    assert_eq!(state(&m, 1), State::Parked);
    assert!(m.back(1, &now()).is_err() && m.hand_back(1, &ONE, &now()).is_err());
    assert!(m.done(1, " ", &now()).is_err(), "nothing proves it");
}

fn landing(branch: &str, at: i64) -> Landing {
    Landing {
        branch: branch.into(),
        commit: "abc1234".into(),
        run: Some("12".into()),
        at,
    }
}

#[test]
fn an_entry_is_done_when_all_its_branches_landed_after_it_began() {
    let began = i64::try_from(MONDAY).unwrap();
    let mut m = map(vec![two_branches()]);
    assert!(
        m.landed(&[landing("work/1", began - 1)], &now()).is_empty(),
        "that landing was of an earlier entry"
    );
    let first = [landing("work/1", began)];
    let said = m.landed(&first, &now());
    assert!(
        said[0].contains("still open: work/1b") && said[0].contains("`roadmap cleared 1 "),
        "{said:?}"
    );
    // The clearance was for the first branch: the second one needs its own, so the entry waits for review again.
    let e = m.get(1).unwrap();
    assert_eq!(
        (e.state, e.ready, &e.cleared),
        (State::Building, true, &None)
    );
    assert_eq!(e.branch, ["work/1b"]);
    assert!(m.landed(&first, &now()).is_empty(), "said once");
    let said = m.landed(
        &[landing("work/1b", began + 9), landing("work/1", began)],
        &now(),
    );
    assert!(said[0].contains("1 is done"), "{said:?}");
    let e = m.get(1).unwrap();
    assert_eq!(e.state, State::Done);
    assert_eq!(
        e.evidence.as_deref(),
        Some("work/1 landed as abc1234, run 12; work/1b landed as abc1234, run 12")
    );
}

/// Work that somebody set aside, or that has not begun, stays where a person put it, also when a branch of its name lands.
#[test]
fn a_landing_closes_only_work_that_is_going_on() {
    let began = i64::try_from(MONDAY).unwrap();
    for (from, closes) in [
        (State::Inbox, false),
        (State::Next, false),
        (State::Parked, false),
        (State::Dropped, false),
        (State::Building, true),
        (State::Review, true),
        (State::Landing, true),
    ] {
        let mut m = map(vec![with_branch(1, from)]);
        let said = m.landed(&[landing("work/1", began)], &now());
        assert_eq!(!said.is_empty(), closes, "{from:?}: {said:?}");
        let to = if closes { State::Done } else { from };
        assert_eq!(state(&m, 1), to, "{from:?}");
        assert_eq!(m.get(1).unwrap().evidence.is_some(), closes, "{from:?}");
    }
}

fn two_branches() -> devkit_roadmap::Entry {
    let mut two = with_branch(1, State::Review);
    two.branch.push("work/1b".into());
    let mut m = map(vec![two]);
    m.cleared(1, clearance(), &now()).unwrap();
    m.get(1).unwrap().clone()
}

/// The same branch is used again for more work after its landing: that landing does not count twice, and what the note said about a
/// failed landing goes when the branch lands.
#[test]
fn a_branch_that_is_used_again_waits_for_a_landing_of_its_own() {
    let began = i64::try_from(MONDAY).unwrap();
    let mut m = map(vec![two_branches()]);
    m.not_landed("work/1", "the run was red").unwrap();
    m.landed(&[landing("work/1", began)], &now());
    assert_eq!(m.get(1).unwrap().note, None, "it did land");
    m.start(1, on("work/1"), &ONE, &now()).unwrap();
    assert!(m.landed(&[landing("work/1", began)], &now()).is_empty());
    assert_eq!(m.get(1).unwrap().branch, ["work/1b", "work/1"]);
    // The control: a new landing of it counts.
    let again = Landing {
        commit: "def5678".into(),
        ..landing("work/1", began + 60)
    };
    m.landed(&[again], &now());
    assert_eq!(m.get(1).unwrap().branch, ["work/1b"]);
}

/// Only a person closes a decision: a landing of its last branch leaves it open, to be judged.
#[test]
fn a_landing_never_closes_a_decision() {
    let mut e = with_branch(1, State::Building);
    e.kind = devkit_roadmap::Kind::Decision;
    e.source = Some("said on Monday".into());
    e.evidence = Some("two of five parts".into());
    let mut m = map(vec![e.clone()]);
    let landed = [landing("work/1", i64::try_from(MONDAY).unwrap())];
    let said = m.landed(&landed, &now());
    assert!(
        said[0].contains("judge it: `roadmap done 1 --evidence <proof>`"),
        "{said:?}"
    );
    let after = m.get(1).unwrap();
    assert_eq!((after.state, after.branch.len()), (State::Landing, 0));
    assert_eq!(
        after.evidence.as_deref(),
        Some("two of five parts; work/1 landed as abc1234, run 12")
    );
    assert_eq!(m.to_judge().len(), 1);
    assert!(m.holding(State::Building).is_empty(), "its place is free");
    // The control: the same entry as work is done.
    e.kind = devkit_roadmap::Kind::Work;
    let mut m = map(vec![e]);
    m.landed(&landed, &now());
    assert_eq!(state(&m, 1), State::Done);
}

/// With a broken file only the limit is asked, of the last good version.
#[test]
fn the_limit_can_be_asked_alone() {
    let m = map(vec![with_branch(1, State::Building), entry(2, State::Next)]);
    assert!(
        m.may_build("work/9", &ONE)
            .unwrap_err()
            .why
            .contains("1 of 1")
    );
    m.may_build("work/1", &ONE).unwrap();
    map(vec![entry(2, State::Next)])
        .may_build("work/9", &ONE)
        .unwrap();
    map(vec![
        with_branch(1, State::Building),
        with_branch(2, State::Review),
    ])
    .may_build("work/2", &ONE)
    .expect("a return is never refused");
}

#[test]
fn a_landing_that_stopped_says_why_in_the_note_and_keeps_the_rest_of_it() {
    let mut e = with_branch(1, State::Landing);
    // The second line is a person's own.
    e.note = Some("ask about the name\nlanding: by hand".into());
    let mut m = map(vec![e]);
    assert!(
        m.not_landed("work/9", "red").is_none(),
        "no entry, nothing to say"
    );
    m.not_landed("work/1", "the run was red").unwrap();
    m.not_landed("work/1", &"long ".repeat(400)).unwrap();
    let note = m.get(1).unwrap().note.clone().unwrap();
    assert!(
        note.starts_with(
            "ask about the name\nlanding: by hand\n[last landing] work/1 did not land: long"
        ),
        "{note}"
    );
    assert!(
        note.chars().count() <= devkit_roadmap::NOTE_MAX && !note.contains("red"),
        "{note}"
    );
    m.landed(&[landing("work/1", now().secs + 60)], &now());
    assert_eq!(
        m.get(1).unwrap().note.as_deref(),
        Some("ask about the name\nlanding: by hand"),
        "only the tool's own line goes"
    );
}

#[test]
fn a_branch_finds_its_entry_and_two_that_wait_are_a_question() {
    let mut waiting = entry(2, State::Next);
    waiting.branch = vec!["work/1".into()];
    let mut m = map(vec![with_branch(1, State::Building), waiting]);
    assert_eq!(m.by_branch("work/1"), Ok(Some(1)), "the active one");
    assert_eq!(m.by_branch("work/3"), Ok(None));
    m.put(1, State::Next, &now()).unwrap();
    let no = m.by_branch("work/1").unwrap_err();
    assert!(
        no.why.contains("1, 2") && no.next.contains("`roadmap start <number>`"),
        "{no}"
    );
    // The command it names settles it.
    let mut started = m.clone();
    started.start(2, StartAs::default(), &ONE, &now()).unwrap();
    assert_eq!(started.by_branch("work/1"), Ok(Some(2)));
    m.done(1, "run 1", &now()).unwrap();
    assert_eq!(
        m.by_branch("work/1"),
        Ok(Some(2)),
        "a finished entry owns no branch"
    );
}

#[test]
fn new_entries_get_new_numbers_and_the_order_is_the_order_of_work() {
    let mut m = map(vec![entry(5, State::Next), entry(9, State::Dropped)]);
    assert_eq!(m.add(titled("new"), State::Inbox, &now()), Ok(10));
    assert!(m.add(titled("  "), State::Inbox, &now()).is_err());
    m.reorder(10, false, 5).unwrap();
    let order: Vec<u32> = m.open().iter().map(|e| e.id).collect();
    assert_eq!(order, [10, 5]);
    m.reorder(10, true, 5).unwrap();
    assert_eq!(m.open()[1].id, 10);
    m.reorder(5, true, 5).unwrap();
    assert_eq!(m.open().len(), 2, "beside itself is where it is");
    assert!(m.reorder(9, true, 5).is_err());
    assert!(
        m.edit(
            5,
            Fields {
                kind: Some("idea".into()),
                ..Fields::default()
            },
            &ONE
        )
        .is_err()
    );
    let clear = Fields {
        note: Some("  ".into()),
        ..titled("other")
    };
    assert_eq!(m.edit(5, clear, &ONE).unwrap(), "5 changed: title");
}

#[test]
fn a_time_is_written_in_the_zone_of_the_machine() {
    let late = at(MONDAY + 15 * 3600);
    assert_eq!(late.at.to_string(), "2026-03-03T00:00:00+08:00");
    assert_eq!(late.today.to_string(), "2026-03-03");
}

/// The branch stands in two entries that wait: none gets the note, and the landing says which ones are meant.
#[test]
fn a_landing_that_two_entries_wait_for_names_them() {
    let entry = |id| {
        let mut e = two_branches();
        e.id = id;
        e.state = State::Next;
        e.branch = vec!["work/1".into()];
        e
    };
    let mut m = map(vec![entry(1), entry(2)]);
    let said = m.not_landed("work/1", "the run was red").unwrap();
    assert!(
        said.contains("the run was red") && said.contains("entries 1, 2 all name work/1"),
        "{said}"
    );
    assert_eq!(m.get(1).unwrap().note, None);
}

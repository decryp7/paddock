//! The table of [`next`] and the texts, each written out.

use super::*;

fn look(registration: Registration, job: Job) -> Inspection {
    Inspection {
        registration,
        job,
        ..Inspection::absent()
    }
}

/// Each state with its name in the table.
fn stands() -> Vec<(&'static str, Stand)> {
    let read = || Box::new(look(Registration::Registered, Job::NotRunning));
    let held = |for_administrators| Stand::Held { for_administrators };
    let all = vec![
        ("?", Stand::NotLooked),
        ("nothing", Stand::Nothing),
        ("others", Stand::Others),
        ("ours", Stand::Ours),
        ("held!", held(true)),
        ("held", held(false)),
        ("gone", Stand::Gone),
        ("w-new", Stand::Written(Was::New, read())),
        ("w-ours", Stand::Written(Was::Ours, read())),
        ("w-gone", Stand::Written(Was::Gone, read())),
        ("u-new", Stand::Unclear(Was::New, "why".into())),
        ("u-ours", Stand::Unclear(Was::Ours, "why".into())),
        ("u-gone", Stand::Unclear(Was::Gone, "why".into())),
    ];
    // Whoever adds a state adds it above too.
    for (_, stand) in &all {
        match stand {
            Stand::NotLooked | Stand::Nothing | Stand::Others | Stand::Ours => {}
            Stand::Held { .. } | Stand::Gone | Stand::Written(..) | Stand::Unclear(..) => {}
        }
    }
    all
}

fn name(stand: &Stand) -> &'static str {
    let all = stands();
    let same = |s: &Stand| match (s, stand) {
        (Stand::Unclear(a, _), Stand::Unclear(b, _)) => a == b,
        (a, b) => a == b,
    };
    all.iter().find(|(_, s)| same(s)).unwrap().0
}

fn act_name(act: &Act) -> &'static str {
    match act {
        Act::GoOn => "go",
        Act::LookAtProtection => "look",
        Act::Remove(_) => "REMOVE",
        Act::Done => "done",
        Act::End(end) => match end {
            End::Unchanged => "unchanged",
            End::NotInstalled => "not-there",
            End::NothingThere => "none",
            End::OldDeleted => "deleted",
            End::MaybeDeleted => "maybe",
            End::AnotherWasFaster { old_deleted: false } => "faster",
            End::AnotherWasFaster { old_deleted: true } => "faster!",
            End::Kept {
                for_administrators: true,
            } => "kept!",
            End::Kept {
                for_administrators: false,
            } => "kept",
            End::Removed => "removed",
            End::NotRemoved(_) => "stuck",
            End::NotKnown(Was::New) => "nk-new",
            End::NotKnown(Was::Ours) => "nk-ours",
            End::NotKnown(Was::Gone) => "nk-gone",
        },
    }
}

type Make = fn() -> Event;

fn events() -> Vec<(&'static str, Make)> {
    let all: Vec<(&'static str, Make)> = vec![
        ("nothing-to-turn-on", || {
            Event::Saw(Found::Nothing, Switch::TurnOn)
        }),
        ("nothing-to-leave", || {
            Event::Saw(Found::Nothing, Switch::Leave)
        }),
        ("saw-others", || Event::Saw(Found::Others, Switch::Leave)),
        ("saw-ours", || Event::Saw(Found::Ours, Switch::Leave)),
        ("not-said", || Event::NotSaid),
        ("held-back!", || Event::HeldBack {
            for_administrators: true,
        }),
        ("held-back", || Event::HeldBack {
            for_administrators: false,
        }),
        ("must-go", || Event::MustGo),
        ("deleted", || Event::Deleted),
        ("maybe-deleted", || Event::MaybeDeleted),
        ("failed", || Event::Failed(None)),
        ("failed-idle", || Event::Failed(Some(NOT_IN_USE))),
        ("failed-wrong", || Event::Failed(Some(WRONG))),
        ("unwritten", || Event::NotWritten(None)),
        ("unwritten-idle", || Event::NotWritten(Some(NOT_IN_USE))),
        ("unwritten-wrong", || Event::NotWritten(Some(WRONG))),
        ("protected", || Event::Protection(None)),
        ("open", || Event::Protection(Some(WRONG))),
        ("by-another", || Event::MadeByAnother),
        ("taken-back", || Event::TakenBack),
        ("written", || {
            Event::Written(Box::new(look(Registration::Registered, Job::NotRunning)))
        }),
        ("no-answer", || Event::NoAnswer("why".into())),
        ("runs", || Event::Runs),
        ("stays-off", || Event::StaysOff),
        ("not-known", || Event::NotKnown),
        ("removed", || Event::Removed),
        ("not-removed", || Event::NotRemoved("why".into())),
    ];
    // Whoever adds an event adds it above too.
    for (_, make) in &all {
        match make() {
            Event::Saw(..) | Event::NotSaid | Event::HeldBack { .. } | Event::MustGo => {}
            Event::Deleted | Event::MaybeDeleted | Event::Failed(_) | Event::NotWritten(_) => {}
            Event::Protection(_) | Event::MadeByAnother | Event::TakenBack => {}
            Event::Written(_)
            | Event::NoAnswer(_)
            | Event::Runs
            | Event::NotKnown
            | Event::StaysOff => {}
            Event::Removed | Event::NotRemoved(_) => {}
        }
    }
    all
}

/// What becomes of each state (columns) with each event (rows): the act, and the new state before it when it is another one. `REMOVE` is the
/// only act that takes a service away. `-` can't happen: the install ends, says that it doesn't know, and nothing is removed.
#[rustfmt::skip]
const TABLE: &str = "\
|                    | ?                 | nothing  | others    | ours      | held!        | held         | gone      | w-new        | w-ours      | w-gone         | u-new  | u-ours  | u-gone  |
| nothing-to-turn-on | nothing:go        | -        | -         | -         | -            | -            | -         | -            | -           | -              | -      | -       | -       |
| nothing-to-leave   | nothing:not-there | -        | -         | -         | -            | -            | -         | -            | -           | -              | -      | -       | -       |
| saw-others         | others:go         | -        | -         | -         | -            | -            | -         | -            | -           | -              | -      | -       | -       |
| saw-ours           | ours:go           | -        | -         | -         | -            | -            | -         | -            | -           | -              | -      | -       | -       |
| not-said           | unchanged         | -        | -         | -         | -            | -            | -         | -            | -           | -              | -      | -       | -       |
| held-back!         | -                 | -        | -         | held!:go  | -            | -            | -         | -            | -           | -              | -      | -       | -       |
| held-back          | -                 | -        | -         | held:go   | -            | -            | -         | -            | -           | -              | -      | -       | -       |
| must-go            | -                 | -        | -         | others:go | -            | -            | -         | -            | -           | -              | -      | -       | -       |
| deleted            | -                 | -        | gone:go   | -         | gone:go      | gone:go      | -         | -            | -           | -              | -      | -       | -       |
| maybe-deleted      | -                 | -        | -         | -         | u-gone:maybe | u-gone:maybe | -         | -            | -           | -              | -      | -       | -       |
| failed             | unchanged         | none     | unchanged | look      | look         | look         | deleted   | nk-new       | look        | nk-gone        | nk-new | look    | nk-gone |
| failed-idle        | unchanged         | none     | unchanged | look      | look         | look         | deleted   | REMOVE       | look        | REMOVE         | nk-new | look    | nk-gone |
| failed-wrong       | unchanged         | none     | unchanged | REMOVE    | REMOVE       | REMOVE       | deleted   | REMOVE       | REMOVE      | REMOVE         | REMOVE | REMOVE  | REMOVE  |
| unwritten          | -                 | nk-new   | -         | -         | held:look    | look         | nk-gone   | -            | -           | -              | -      | -       | -       |
| unwritten-idle     | -                 | REMOVE   | -         | -         | held:look    | look         | REMOVE    | -            | -           | -              | -      | -       | -       |
| unwritten-wrong    | -                 | REMOVE   | -         | -         | held:REMOVE  | REMOVE       | REMOVE    | -            | -           | -              | -      | -       | -       |
| protected          | -                 | -        | -         | unchanged | kept!        | kept         | -         | -            | kept        | -              | -      | nk-ours | -       |
| open               | -                 | -        | -         | REMOVE    | REMOVE       | REMOVE       | -         | -            | REMOVE      | -              | -      | REMOVE  | -       |
| by-another         | -                 | faster   | -         | -         | -            | -            | faster!   | -            | -           | -              | -      | -       | -       |
| taken-back         | -                 | none     | -         | -         | -            | -            | deleted   | -            | -           | -              | -      | -       | -       |
| written            | -                 | w-new:go | -         | -         | w-ours:go    | w-ours:go    | w-gone:go | -            | -           | -              | -      | -       | -       |
| no-answer          | -                 | u-new:go | -         | -         | u-ours:go    | u-ours:go    | u-gone:go | -            | -           | -              | -      | -       | -       |
| runs               | -                 | -        | -         | -         | -            | -            | -         | done         | done        | done           | done   | done    | done    |
| stays-off          | -                 | -        | -         | -         | -            | -            | -         | done         | done        | done           | done   | done    | done    |
| not-known          | -                 | -        | -         | -         | -            | -            | -         | u-new:nk-new | u-ours:look | u-gone:nk-gone | nk-new | look    | nk-gone |
| removed            | -                 | none     | -         | removed   | removed      | removed      | deleted   | none         | removed     | deleted        | none   | removed | deleted |
| not-removed        | stuck             | stuck    | stuck     | stuck     | stuck        | stuck        | stuck     | stuck        | stuck       | stuck          | stuck  | stuck   | stuck   |";

#[test]
fn every_state_with_every_event() {
    let cells = |line: &'static str| line.trim_matches('|').split('|').map(str::trim);
    let mut lines = TABLE.lines();
    let head: Vec<&str> = cells(lines.next().unwrap()).skip(1).collect();
    assert_eq!(head, stands().iter().map(|(n, _)| *n).collect::<Vec<_>>());
    let rows: Vec<Vec<&str>> = lines.map(|l| cells(l).collect()).collect();
    assert_eq!(rows.len(), events().len());
    for (row, (event, make)) in rows.iter().zip(events()) {
        assert_eq!(row[0], event);
        assert_eq!(row.len(), stands().len() + 1, "{event}");
        for ((before, stand), planned) in stands().into_iter().zip(&row[1..]) {
            let (after, act) = next(stand, make());
            let same = name(&after) == before;
            let is = match name(&after) {
                _ if *planned == "-" && same && matches!(act, Act::End(End::NotKnown(_))) => {
                    "-".into()
                }
                after if !same => format!("{after}:{}", act_name(&act)),
                _ => act_name(&act).to_string(),
            };
            assert_eq!(is, *planned, "{before} with {event}");
        }
    }
}

/// Whatever happens to a service that was there before, only a program that is shown to be wrong takes it away.
#[test]
fn a_service_that_was_ours_goes_only_for_a_wrong_program() {
    let mut removed = 0;
    for (event, make) in events() {
        for (before, stand) in stands() {
            let ours = matches!(
                stand,
                Stand::Ours
                    | Stand::Held { .. }
                    | Stand::Written(Was::Ours, _)
                    | Stand::Unclear(Was::Ours, _)
            );
            if let (_, Act::Remove(bad)) = next(stand, make()) {
                assert!(!ours || bad == WRONG, "{before} with {event}");
                removed += usize::from(ours);
            }
        }
    }
    assert!(removed > 5, "{removed}");
}

/// What a look after the registration says, in this order: a wrong program, that it runs, and the rest only when the time is up.
#[test]
fn a_look_after_the_registration() {
    use Registration::{Absent, NeedsApproval, Registered, SwitchedOff};
    let unread = || Registration::Unavailable("busy".into());
    let failed = Job::Failed(crate::backend::LastExit::Code(1));
    let (wait, idle, not_known) = ("wait", "idle", "not known");
    // Registration, job; then what it says early and late, after a clear registration and after a step without an answer.
    let cases = [
        (Registered, Job::Running, ["runs"; 4]),
        (Registered, Job::NotRunning, [wait, idle, wait, not_known]),
        (Registered, Job::Absent, [wait, idle, wait, not_known]),
        (Registered, failed, [wait, idle, wait, not_known]),
        (Registered, Job::Refused, [idle, idle, wait, not_known]),
        (Registered, Job::Unknown, [wait, not_known, wait, not_known]),
        (NeedsApproval, Job::Absent, [idle, idle, wait, not_known]),
        (SwitchedOff, Job::Absent, [idle, idle, wait, not_known]),
        (Absent, Job::Absent, [idle, idle, wait, not_known]),
        (unread(), Job::Running, [wait, not_known, wait, not_known]),
        (unread(), Job::Unknown, [wait, not_known, wait, not_known]),
    ];
    let answer =
        |look: &Inspection, switch, unclear, late| match read_back(look, switch, unclear, late) {
            ReadBack::Wait => "wait",
            ReadBack::Says(Event::Runs) => "runs",
            ReadBack::Says(Event::StaysOff) => "stays off",
            ReadBack::Says(Event::NotKnown) => "not known",
            ReadBack::Says(Event::Failed(Some(NOT_IN_USE))) => "idle",
            ReadBack::Says(Event::Failed(Some(WRONG))) => "wrong",
            ReadBack::Says(other) => panic!("{other:?}"),
        };
    let ways = [(false, false), (false, true), (true, false), (true, true)];
    // An update that leaves the switch alone: off is right only when it was read that the right program is registered.
    let off = |points_here, definition_current| Inspection {
        points_here,
        definition_current,
        ..look(SwitchedOff, Job::Absent)
    };
    for (look, planned) in [
        (off(Some(true), Some(true)), ["stays off"; 4]),
        (off(Some(true), None), ["stays off"; 4]),
        (off(Some(true), Some(false)), ["wrong"; 4]),
        (off(Some(false), None), ["wrong"; 4]),
        (off(None, None), [idle, idle, wait, not_known]),
        (
            look(NeedsApproval, Job::Absent),
            [idle, idle, wait, not_known],
        ),
        (
            look(unread(), Job::Absent),
            [wait, not_known, wait, not_known],
        ),
        (
            look(Registered, Job::NotRunning),
            [wait, idle, wait, not_known],
        ),
        (look(Registered, Job::Running), ["runs"; 4]),
    ] {
        let got = ways.map(|(u, l)| answer(&look, Switch::Leave, u, l));
        assert_eq!(got, planned, "{look:?}");
    }
    let says = |look: &Inspection, unclear, late| answer(look, Switch::TurnOn, unclear, late);
    for (registration, job, planned) in cases {
        let right = look(registration, job);
        assert_eq!(ways.map(|(u, l)| says(&right, u, l)), planned, "{right:?}");
        // Another program or another text counts before everything else that was read.
        let read = matches!(right.registration, Registered | NeedsApproval | SwitchedOff);
        for (points_here, definition_current) in [(Some(false), None), (Some(true), Some(false))] {
            let wrong = Inspection {
                points_here,
                definition_current,
                ..right.clone()
            };
            let planned = if read { ["wrong"; 4] } else { planned };
            assert_eq!(ways.map(|(u, l)| says(&wrong, u, l)), planned, "{wrong:?}");
        }
    }
}

/// The texts say only what is true of the service, and each has a next step.
#[test]
fn what_a_person_reads() {
    let ends = [
        End::Unchanged,
        End::NotInstalled,
        End::NothingThere,
        End::OldDeleted,
        End::MaybeDeleted,
        End::AnotherWasFaster { old_deleted: false },
        End::AnotherWasFaster { old_deleted: true },
        End::Kept {
            for_administrators: false,
        },
        End::Kept {
            for_administrators: true,
        },
        End::Removed,
        End::NotRemoved("busy".into()),
        End::NotKnown(Was::New),
        End::NotKnown(Was::Ours),
        End::NotKnown(Was::Gone),
    ];
    let boots = [
        AtBoot::Starts,
        AtBoot::ByHand,
        AtBoot::Off,
        AtBoot::NotThere,
        AtBoot::NotKnown,
    ];
    let steps = [
        "gain",
        "nstall it",
        "Remove it",
        "Switch it on",
        "Look whether",
    ];
    for end in &ends {
        for at_boot in boots {
            for job in [Job::Absent, Job::Running, Job::Unknown] {
                for os in [Os::Windows, Os::MacOs, Os::Linux] {
                    for switch in [Switch::Leave, Switch::TurnOn] {
                        let says = end.words(at_boot, switch, job, os);
                        let case = format!("{end:?} {at_boot:?} {switch:?} {job:?} {os:?}: {says}");
                        assert!(
                            switch == Switch::TurnOn || !says.contains("Switch it on"),
                            "{case}"
                        );
                        assert!(steps.iter().any(|s| says.contains(s)), "{case}");
                        assert!(!says.contains("  ") && says.ends_with('.'), "{case}");
                        if at_boot != AtBoot::Starts {
                            assert!(!says.contains("starts with the computer"), "{case}");
                        }
                        let gone = at_boot == AtBoot::NotThere
                            && matches!(end, End::Kept { .. } | End::NotKnown(_));
                        let gone = gone
                            || matches!(
                                end,
                                End::Removed
                                    | End::NothingThere
                                    | End::OldDeleted
                                    | End::NotInstalled
                            );
                        assert!(!gone || !says.contains("stays"), "{case}");
                        assert_eq!(
                            gone && job != Job::Absent,
                            says.contains("old program still runs"),
                            "{case}"
                        );
                    }
                }
            }
        }
    }
    // It was removed, and its program goes on.
    assert_eq!(
        End::Removed.words(AtBoot::NotThere, Switch::Leave, Job::Running, Os::MacOs),
        "The service was removed. Its old program still runs: restart the computer, then turn it on to install it again."
    );
    assert_eq!(
        End::NotKnown(Was::Gone).words(AtBoot::Starts, Switch::TurnOn, Job::Unknown, Os::Windows),
        "The old service was deleted and a new one was made. It isn't known whether it runs. If it doesn't work, install it again."
    );
}

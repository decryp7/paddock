//! The table of [`next`] and the texts, each written out.

use super::*;

const OPEN: ProvenBad = ProvenBad(Proof::Open);
const ANOTHER: ProvenBad = ProvenBad(Proof::AnotherProgram);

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
    let all = vec![
        ("?", Stand::NotLooked),
        ("nothing", Stand::Nothing),
        ("others", Stand::Others),
        ("ours", Stand::Ours),
        ("held!", Stand::Held(CanStart::Administrators)),
        ("held?", Stand::Held(CanStart::NotKnown)),
        ("held", Stand::Held(CanStart::AsBefore)),
        ("gone", Stand::Gone { job_stays: false }),
        ("gone-j", Stand::Gone { job_stays: true }),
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
            Stand::Held(_) | Stand::Gone { .. } | Stand::Written(..) | Stand::Unclear(..) => {}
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
        Act::Remove(Ticket(Why::Proven(_))) => "REMOVE",
        Act::Remove(Ticket(Why::MadeNow)) => "undo",
        Act::Done => "done",
        Act::End(end) => match end {
            End::Unchanged => "unchanged",
            End::NotInstalled => "not-there",
            End::NothingMade { old_deleted: false } => "none-made",
            End::NothingMade { old_deleted: true } => "none-made!",
            End::OthersStay => "others",
            End::NothingThere => "none",
            End::OldDeleted => "deleted",
            End::OldJobStays => "old-stays",
            End::MaybeDeleted => "maybe",
            End::AnotherWasFaster { old_deleted: false } => "faster",
            End::AnotherWasFaster { old_deleted: true } => "faster!",
            End::Kept(CanStart::Administrators) => "kept!",
            End::Kept(CanStart::NotKnown) => "kept?",
            End::Kept(CanStart::AsBefore) => "kept",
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
        ("held-back!", || Event::HeldBack(CanStart::Administrators)),
        ("held-back?", || Event::HeldBack(CanStart::NotKnown)),
        ("held-back", || Event::HeldBack(CanStart::AsBefore)),
        ("must-go", || Event::MustGo),
        ("deleted", || Event::Deleted),
        ("job-stays", || Event::JobStays),
        ("maybe-deleted", || Event::MaybeDeleted),
        ("failed", || Event::Failed(Fault::NotKnown)),
        ("failed-idle", || Event::Failed(Fault::NotInUse)),
        ("failed-wrong", || Event::Failed(Fault::Proven(ANOTHER))),
        ("unwritten", || Event::NotWritten(Fault::NotKnown)),
        ("unwritten-idle", || Event::NotWritten(Fault::NotInUse)),
        ("unwritten-wrong", || {
            Event::NotWritten(Fault::Proven(ProvenBad(Proof::NotAsWritten)))
        }),
        ("protected", || Event::Protection(None)),
        ("open", || Event::Protection(Some(OPEN))),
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
            Event::Saw(..) | Event::NotSaid | Event::HeldBack(_) | Event::MustGo => {}
            Event::Deleted
            | Event::JobStays
            | Event::MaybeDeleted
            | Event::Failed(_)
            | Event::NotWritten(_) => {}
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

/// What becomes of each state (columns) with each event (rows): the act, and the new state before it when it is another one. `REMOVE` (with
/// a proof) and `undo` (what this install made itself) are the only acts that take a service away. `-` can't happen: the install ends, says that it doesn't know, and nothing is removed.
#[rustfmt::skip]
const TABLE: &str = "\
|                    | ?                 | nothing   | others  | ours      | held!        | held?        | held         | gone       | gone-j    | w-new        | w-ours      | w-gone         | u-new  | u-ours  | u-gone  |
| nothing-to-turn-on | nothing:go        | -         | -       | -         | -            | -            | -            | -          | -         | -            | -           | -              | -      | -       | -       |
| nothing-to-leave   | nothing:not-there | -         | -       | -         | -            | -            | -            | -          | -         | -            | -           | -              | -      | -       | -       |
| saw-others         | others:go         | -         | -       | -         | -            | -            | -            | -          | -         | -            | -           | -              | -      | -       | -       |
| saw-ours           | ours:go           | -         | -       | -         | -            | -            | -            | -          | -         | -            | -           | -              | -      | -       | -       |
| not-said           | unchanged         | -         | -       | -         | -            | -            | -            | -          | -         | -            | -           | -              | -      | -       | -       |
| held-back!         | -                 | -         | -       | held!:go  | -            | -            | -            | -          | -         | -            | -           | -              | -      | -       | -       |
| held-back?         | -                 | -         | -       | held?:go  | -            | -            | -            | -          | -         | -            | -           | -              | -      | -       | -       |
| held-back          | -                 | -         | -       | held:go   | -            | -            | -            | -          | -         | -            | -           | -              | -      | -       | -       |
| must-go            | -                 | -         | -       | others:go | -            | -            | -            | -          | -         | -            | -           | -              | -      | -       | -       |
| deleted            | -                 | -         | gone:go | -         | gone:go      | gone:go      | gone:go      | -          | -         | -            | -           | -              | -      | -       | -       |
| job-stays          | -                 | -         | -       | -         | -            | -            | -            | gone-j:go  | go        | -            | -           | -              | -      | -       | -       |
| maybe-deleted      | -                 | -         | -       | -         | u-gone:maybe | u-gone:maybe | u-gone:maybe | -          | -         | -            | -           | -              | -      | -       | -       |
| failed             | unchanged         | none-made | look    | look      | look         | look         | look         | none-made! | old-stays | nk-new       | look        | nk-gone        | nk-new | look    | nk-gone |
| failed-idle        | unchanged         | none-made | look    | look      | look         | look         | look         | none-made! | old-stays | undo         | look        | undo           | nk-new | look    | nk-gone |
| failed-wrong       | unchanged         | none-made | REMOVE  | REMOVE    | REMOVE       | REMOVE       | REMOVE       | none-made! | old-stays | REMOVE       | REMOVE      | REMOVE         | REMOVE | REMOVE  | REMOVE  |
| unwritten          | -                 | nk-new    | -       | -         | held:look    | held:look    | look         | nk-gone    | nk-gone   | -            | -           | -              | -      | -       | -       |
| unwritten-idle     | -                 | undo      | -       | -         | held:look    | held:look    | look         | undo       | undo      | -            | -           | -              | -      | -       | -       |
| unwritten-wrong    | -                 | REMOVE    | -       | -         | held:REMOVE  | held:REMOVE  | REMOVE       | REMOVE     | REMOVE    | -            | -           | -              | -      | -       | -       |
| protected          | -                 | -         | others  | unchanged | kept!        | kept?        | kept         | -          | -         | -            | kept        | -              | -      | nk-ours | -       |
| open               | -                 | -         | REMOVE  | REMOVE    | REMOVE       | REMOVE       | REMOVE       | -          | -         | -            | REMOVE      | -              | -      | REMOVE  | -       |
| by-another         | -                 | faster    | -       | -         | look         | look         | look         | faster!    | old-stays | -            | -           | -              | -      | -       | -       |
| taken-back         | -                 | none      | -       | -         | -            | -            | -            | deleted    | deleted   | -            | -           | -              | -      | -       | -       |
| written            | -                 | w-new:go  | -       | -         | w-ours:go    | w-ours:go    | w-ours:go    | w-gone:go  | w-gone:go | -            | -           | -              | -      | -       | -       |
| no-answer          | -                 | u-new:go  | -       | -         | u-ours:go    | u-ours:go    | u-ours:go    | u-gone:go  | u-gone:go | -            | -           | -              | -      | -       | -       |
| runs               | -                 | -         | -       | -         | -            | -            | -            | -          | -         | done         | done        | done           | done   | done    | done    |
| stays-off          | -                 | -         | -       | -         | -            | -            | -            | -          | -         | done         | done        | done           | done   | done    | done    |
| not-known          | -                 | -         | -       | -         | -            | -            | -            | -          | -         | u-new:nk-new | u-ours:look | u-gone:nk-gone | nk-new | look    | nk-gone |
| removed            | -                 | none      | removed | removed   | removed      | removed      | removed      | deleted    | deleted   | none         | removed     | deleted        | none   | removed | deleted |
| not-removed        | stuck             | stuck     | stuck   | stuck     | stuck        | stuck        | stuck        | stuck      | stuck     | stuck        | stuck       | stuck          | stuck  | stuck   | stuck   |";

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

/// Whatever happens to a service that was there before, only a proof takes it away. What this install made goes also when it isn't in use.
#[test]
fn a_service_that_was_there_before_goes_only_with_a_proof() {
    let (mut proven, mut undone) = (0, 0);
    for (event, make) in events() {
        for (before, stand) in stands() {
            let made_now = matches!(
                stand,
                Stand::Nothing | Stand::Gone { .. } | Stand::Written(Was::New | Was::Gone, _)
            );
            match next(stand, make()).1 {
                Act::Remove(Ticket(Why::Proven(_))) => proven += 1,
                Act::Remove(Ticket(Why::MadeNow)) => {
                    assert!(made_now, "{before} with {event}");
                    undone += 1;
                }
                _ => {}
            }
        }
    }
    assert_eq!((proven, undone), (24, 5));
}

/// What a registration that did not go through says of the service. Another text counts here and nowhere else.
#[test]
fn what_a_registration_that_did_not_go_through_says() {
    let read = |registration, points_here, definition_current| {
        RegisterError::NotAsWritten(Inspection {
            points_here,
            definition_current,
            ..look(registration, Job::NotRunning)
        })
    };
    let unread = || Registration::Unavailable("busy".into());
    let why = || "why".to_string();
    let idle = || Fault::NotInUse;
    let nothing = || Fault::NotKnown;
    let back = |left| RegisterError::TakenBack { why: why(), left };
    use Registration::{Absent, Registered, SwitchedOff};
    let cases = [
        (RegisterError::Refused(why()), idle()),
        (RegisterError::NeedsApproval, idle()),
        (RegisterError::NeedsElevation, idle()),
        (RegisterError::Declined, idle()),
        (back(Some(why())), idle()),
        (back(None), nothing()),
        (RegisterError::MadeByAnother(why()), nothing()),
        (RegisterError::NoAnswer(why()), nothing()),
        (
            RegisterError::NothingWritten(Box::new(RegisterError::Refused(why()))),
            nothing(),
        ),
        (RegisterError::StillRunning(why()), nothing()),
        (RegisterError::Unavailable(why()), nothing()),
        (read(Absent, None, None), idle()),
        (read(Absent, Some(false), Some(false)), idle()),
        (read(unread(), Some(false), Some(false)), nothing()),
        (read(Registered, Some(true), Some(true)), idle()),
        (
            read(Registered, Some(false), Some(false)),
            Fault::Proven(ANOTHER),
        ),
        (
            read(SwitchedOff, Some(true), Some(false)),
            Fault::Proven(ProvenBad(Proof::NotAsWritten)),
        ),
    ];
    for (error, says) in cases {
        assert_eq!(Fault::not_written(&error), says, "{error:?}");
    }
}

/// Only "others can change it" is a proof: neither a place that is missing nor one that nobody could look at.
#[test]
fn what_a_look_at_the_place_proves() {
    use super::super::files::FileKind;
    for (why, proven) in [
        (Violation::Missing, false),
        (Violation::WrongKind(FileKind::Symlink), true),
        (Violation::NotRoot(501), true),
        (Violation::Writable(0o777), true),
    ] {
        assert_eq!(ProvenBad::open(&why).is_some(), proven, "{why}");
    }
    for (reason, proven) in [
        (Reason::Missing, false),
        (Reason::Unreadable("busy".into()), false),
        (Reason::Link, true),
        (Reason::NullDacl, true),
        (Reason::AclWrite, true),
        (Reason::Writable(0o777), true),
        (Reason::UntrustedOwner("S-1-5-32-545".into()), true),
    ] {
        let why = Untrusted {
            path: "C:\\x".into(),
            reason,
        };
        assert_eq!(ProvenBad::untrusted(&why).is_some(), proven, "{why}");
    }
}

/// The rights on the service are a proof only when they were read and are other ones.
#[test]
fn what_the_rights_of_a_service_prove() {
    for (rights, proven) in [
        (Rights::Ours, false),
        (Rights::NotStated, false),
        (Rights::NotKnown("busy".into()), false),
        (Rights::Changed("D:(A;;GA;;;WD)".into()), true),
    ] {
        assert_eq!(ProvenBad::changed(&rights).is_some(), proven, "{rights:?}");
    }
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
            ReadBack::Says(Event::Failed(Fault::NotInUse)) => "idle",
            ReadBack::Says(Event::Failed(Fault::Proven(ANOTHER))) => "wrong",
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
        (off(Some(true), Some(false)), ["stays off"; 4]),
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
        let read = matches!(right.registration, Registered | NeedsApproval | SwitchedOff);
        let with = |points_here, definition_current| Inspection {
            points_here,
            definition_current,
            ..right.clone()
        };
        let says = |look: &Inspection| ways.map(|(u, l)| says(look, u, l));
        // Another program counts before everything else that was read.
        let wrong = with(Some(false), None);
        assert_eq!(
            says(&wrong),
            if read { ["wrong"; 4] } else { planned },
            "{wrong:?}"
        );
        // Another text is another version's: what isn't in use is not known then.
        let newer = with(Some(true), Some(false));
        let planned = planned.map(|p| if p == idle { not_known } else { p });
        assert_eq!(says(&newer), planned, "{newer:?}");
    }
}

/// The texts say only what is true of the service, and each has a next step.
#[test]
fn what_a_person_reads() {
    let ends = [
        End::Unchanged,
        End::NotInstalled,
        End::OthersStay,
        End::NothingMade { old_deleted: false },
        End::NothingMade { old_deleted: true },
        End::NothingThere,
        End::OldDeleted,
        End::OldJobStays,
        End::MaybeDeleted,
        End::AnotherWasFaster { old_deleted: false },
        End::AnotherWasFaster { old_deleted: true },
        End::Kept(CanStart::AsBefore),
        End::Kept(CanStart::Administrators),
        End::Kept(CanStart::NotKnown),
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
                            && matches!(end, End::Kept(_) | End::NotKnown(_));
                        let gone = gone
                            || matches!(
                                end,
                                End::Removed
                                    | End::NothingThere
                                    | End::OldDeleted
                                    | End::OldJobStays
                                    | End::NotInstalled
                            );
                        let none = matches!(at_boot, AtBoot::NotThere | AtBoot::NotKnown);
                        let gone = gone
                            || matches!(end, End::NothingMade { .. }) && (none || os == Os::Linux);
                        assert!(!gone || !says.contains("stays"), "{case}");
                        // Settings offers no removal then.
                        let off = at_boot == AtBoot::Off;
                        assert!(!off || !says.contains("remove the service"), "{case}");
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
    // Who can start it: the end says it only when it is known.
    let kept = |can_start| {
        End::Kept(can_start).words(AtBoot::Starts, Switch::Leave, Job::Unknown, Os::Windows)
    };
    let anew = "Install it again; if it says the same then, remove the service first.";
    for (can_start, who) in [
        (CanStart::AsBefore, "It may not run now. "),
        (
            CanStart::Administrators,
            "Until it is installed again, only an administrator can start it. ",
        ),
        (CanStart::NotKnown, ""),
    ] {
        assert_eq!(
            kept(can_start),
            format!("The service stays registered. It starts with the computer. {who}{anew}")
        );
    }
    // It was removed, and its program goes on.
    assert_eq!(
        End::Removed.words(AtBoot::NotThere, Switch::Leave, Job::Running, Os::MacOs),
        "The service was removed. Its old program still runs: restart the computer, then turn it on to install it again."
    );
    let old_stays = |job| End::OldJobStays.words(AtBoot::Starts, Switch::TurnOn, job, Os::MacOs);
    assert_eq!(
        old_stays(Job::Running),
        "The old service was deleted. Its old program still runs: restart the computer, then turn it on to install it again."
    );
    assert_eq!(
        old_stays(Job::NotRunning),
        "The old service was deleted. The system still holds it: restart the computer, then turn it on to install it again."
    );
    assert_eq!(
        End::NotKnown(Was::Gone).words(AtBoot::Starts, Switch::TurnOn, Job::Unknown, Os::Windows),
        "The old service was deleted and a new one was made. It isn't known whether it runs. If it doesn't work, install it again."
    );
}

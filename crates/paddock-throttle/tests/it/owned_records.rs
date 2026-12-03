//! A record names its writer by the OS start time of its pid (rule 53, NEW-owned-records 3; ER-21, ER-51), read from the process table
//! when the record is written and compared with the table again when it is judged, OS to OS. The record's epoch is the wall clock and
//! plays no part: a stepped clock (a VM resume, an NTP step) puts it before the very start the OS reports for the writer, and the old
//! rule (start against epoch plus 2 s) removed a live waiter's marker, ticket or drain marker. A pid handed on to another process has
//! another OS start, so its record is removed and cannot stall the queue. Fake process table, fixture folders only (ER-14).
use crate::helpers::*;
use paddock_throttle::lock::{Acquirer, Poll};
use std::fs;
use std::path::PathBuf;

/// How far the record's epoch lies before the start of the process that wrote it: a clock stepped back by more than the old
/// two-second slack between the start and the write.
const STEPPED_BACK_SECS: u64 = 30;

/// The three kinds of record, written by hand at `epoch` with the writer's start `start_micros` in line 2 (`None`: written when the
/// start could not be read, an empty line; `Some("text")` is the older formatted-text form).
#[derive(Clone, Copy, Debug)]
enum Kind {
    High,
    Ticket,
    Drain,
}

fn write(rig: &Rig, kind: Kind, pid: u32, start_line: &str, epoch: u64) -> PathBuf {
    let (name, body) = match kind {
        Kind::High => (
            format!("pitcrew-heavy.high.{pid}-m"),
            format!("{pid}\n{start_line}\n{epoch}\n"),
        ),
        Kind::Drain => (
            format!("pitcrew-heavy.drain.{pid}-m"),
            format!("{pid}\n{start_line}\n{epoch}\n"),
        ),
        Kind::Ticket => (
            format!("pitcrew-heavy.ticket.0000000000000001-{pid}"),
            format!("{pid}\n{start_line}\nahead\n{epoch}\n"),
        ),
    };
    let p = rig.root().join(name);
    fs::write(&p, body).unwrap();
    p
}

/// Whether the judge still counts the record of `kind` (and left its file), asked through the public sweep of that kind.
fn counted(rig: &Rig, kind: Kind, file: &std::path::Path) -> bool {
    let n = rig.agent(12);
    let counts = match kind {
        Kind::High => n.h.live_high_markers("N").len() == 1,
        Kind::Drain => n.h.live_drain_marker("N").is_some(),
        Kind::Ticket => n.h.queue(std::path::Path::new(""), "N").1 == 1,
    };
    assert_eq!(
        counts,
        file.exists(),
        "{kind:?}: a record is counted exactly while its file stays"
    );
    counts
}

/// One test per kind of record, so a broken judgement names the kind that lost or kept the wrong record.
macro_rules! per_kind {
    ($f:ident) => {
        mod $f {
            #[test]
            fn high_marker() {
                super::$f(super::Kind::High);
            }
            #[test]
            fn ticket() {
                super::$f(super::Kind::Ticket);
            }
            #[test]
            fn drain_marker() {
                super::$f(super::Kind::Drain);
            }
        }
    };
}

/// A clock step with the same OS start: the writer is alive and is the same process, whatever the epoch says.
fn a_live_writer_survives_a_clock_step(kind: Kind) {
    let rig = Rig::new();
    rig.procs.run(71, rig.now());
    let start = rig.now() * 1_000_000;
    let f = write(
        &rig,
        kind,
        71,
        &start.to_string(),
        rig.now() - STEPPED_BACK_SECS,
    );
    assert!(counted(&rig, kind, &f), "{kind:?}: kept");
}

per_kind!(a_live_writer_survives_a_clock_step);

/// A pid handed on to another process (another OS start): the record is removed, so it cannot stall the queue or the priority.
fn a_pid_handed_on_to_another_process_loses_its_record(kind: Kind) {
    let rig = Rig::new();
    rig.procs.run(71, rig.now());
    let older = (rig.now() - 50) * 1_000_000;
    let f = write(&rig, kind, 71, &older.to_string(), rig.now() - 20);
    assert!(!counted(&rig, kind, &f), "{kind:?}: removed");
}

per_kind!(a_pid_handed_on_to_another_process_loses_its_record);

/// The positive control: a pid that is gone loses its record, with or without a start.
fn the_records_of_a_gone_pid_are_removed(kind: Kind) {
    let rig = Rig::new();
    let f = write(
        &rig,
        kind,
        71,
        &(rig.now() * 1_000_000).to_string(),
        rig.now(),
    );
    assert!(!counted(&rig, kind, &f), "{kind:?}: removed");
}

per_kind!(the_records_of_a_gone_pid_are_removed);

/// What cannot be judged keeps (rule 53): an unreadable process, a record written when the start was unreadable, and a record in the
/// older formatted-text form are judged by the pid alone.
fn a_record_that_cannot_be_judged_by_start_keeps_while_the_pid_lives(kind: Kind) {
    let rig = Rig::new();
    rig.procs.run_opaque(71);
    let f = write(
        &rig,
        kind,
        71,
        &(rig.now() * 1_000_000).to_string(),
        rig.now(),
    );
    assert!(counted(&rig, kind, &f), "{kind:?}: unreadable process");
    let rig = Rig::new();
    rig.procs.run(71, rig.now());
    let f = write(&rig, kind, 71, "", rig.now() - STEPPED_BACK_SECS);
    assert!(counted(&rig, kind, &f), "{kind:?}: no start recorded");
    let rig = Rig::new();
    rig.procs.run(71, rig.now());
    let f = write(
        &rig,
        kind,
        71,
        "2026-01-01 00:00:00 UTC",
        rig.now() - STEPPED_BACK_SECS,
    );
    assert!(counted(&rig, kind, &f), "{kind:?}: older text form");
}

per_kind!(a_record_that_cannot_be_judged_by_start_keeps_while_the_pid_lives);

/// A live waiter's high marker still makes a normal run wait, after a clock step.
#[test]
fn a_kept_high_marker_still_makes_a_normal_run_yield() {
    let rig = Rig::new();
    let n = rig.agent(12);
    rig.procs.run(71, rig.now());
    let f = write(
        &rig,
        Kind::High,
        71,
        &(rig.now() * 1_000_000).to_string(),
        rig.now() - STEPPED_BACK_SECS,
    );
    let mut acq = Acquirer::new(&n.h, req("N")).unwrap();
    assert_eq!(acq.poll(), Poll::Waiting, "a normal run yields to it");
    assert!(f.exists());
}

/// A marker that cannot be judged by start is bounded: it stops counting at `priority_max` of its epoch, and is not removed.
#[test]
fn a_kept_high_marker_stops_counting_at_priority_max() {
    let rig = Rig::new();
    let n = rig.agent(12);
    rig.procs.run(71, rig.now());
    let max = n.h.marker_max("71-m").as_secs();
    let f = write(&rig, Kind::High, 71, "", rig.now() - max - 1);
    let (counts, ignored) = n.h.counting_high_marker("N", 0);
    assert_eq!((counts, ignored), (None, vec!["71-m".to_string()]));
    assert!(f.exists(), "ignored, not removed");
}

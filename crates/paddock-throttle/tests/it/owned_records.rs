//! A record is removed only when its pid is gone (rule NEW-owned-records, 3; ER-21, ER-51): a live pid keeps its marker, ticket
//! and drain marker, whatever the record's epoch says about the process's start. The wall clock is stepped (a VM resume, an NTP
//! step), so a record can carry an epoch earlier than the start the OS reports for its own writer; the old liveness rule read that
//! as "the pid was handed on" and removed a live waiter's state. Fake process table and fake clock, fixture folders only (ER-14).
use crate::helpers::*;
use paddock_throttle::lock::{Acquirer, Poll};
use std::fs;

/// How far the record's epoch lies before the start of the process that wrote it: a clock stepped back by more than the old
/// two-second slack between the start and the write.
const STEPPED_BACK_SECS: u64 = 30;

/// A process that started now, and the epoch a record it wrote after a step back carries.
fn live_after_a_step(rig: &Rig, pid: u32) -> u64 {
    rig.procs.run(pid, rig.now());
    rig.now() - STEPPED_BACK_SECS
}

#[test]
fn a_live_high_marker_survives_a_clock_step_and_still_counts() {
    let rig = Rig::new();
    let n = rig.agent(12);
    let epoch = live_after_a_step(&rig, 71);
    let m = rig.root().join("pitcrew-heavy.high.71-real");
    fs::write(&m, format!("71\nx\n{epoch}\n")).unwrap();
    let seen = n.h.live_high_markers("N");
    assert_eq!(
        seen.len(),
        1,
        "the live waiter's marker still counts: {seen:?}"
    );
    assert!(m.exists(), "and its file is not removed");
    let mut acq = Acquirer::new(&n.h, req("N")).unwrap();
    assert_eq!(acq.poll(), Poll::Waiting, "a normal run yields to it");
    assert!(m.exists());
}

#[test]
fn a_live_ticket_survives_a_clock_step_and_keeps_its_queue_place() {
    let rig = Rig::new();
    let n = rig.agent(12);
    let epoch = live_after_a_step(&rig, 81);
    let t = rig.root().join("pitcrew-heavy.ticket.0000000000000001-81");
    fs::write(&t, format!("81\nx\nahead\n{epoch}\n")).unwrap();
    let mine = rig.root().join("pitcrew-heavy.ticket.0000000000000002-12");
    fs::write(&mine, format!("12\nx\nN\n{}\n", rig.now())).unwrap();
    let (pos, len, head) = n.h.queue(&mine, "N");
    assert_eq!(
        (pos, len, head.as_str()),
        (2, 2, "ahead"),
        "the live waiter keeps its place"
    );
    assert!(t.exists(), "and its ticket is not removed");
    let mut acq = Acquirer::new(&n.h, req("N2")).unwrap();
    assert_eq!(acq.poll(), Poll::Waiting, "a later run waits behind it");
}

#[test]
fn a_live_drain_marker_survives_a_clock_step_and_the_drain_goes_on() {
    let rig = Rig::new();
    let n = rig.agent(12);
    let epoch = live_after_a_step(&rig, 91);
    let m = rig.root().join("pitcrew-heavy.drain.91-box");
    fs::write(&m, format!("91\nx\n{epoch}\n")).unwrap();
    assert_eq!(
        n.h.live_drain_marker("N").as_deref(),
        Some("91-box"),
        "the drain still counts"
    );
    assert!(m.exists(), "its file is not removed");
}

/// The positive control of the three above: the same records of a pid that is gone are removed, so the tests cannot pass
/// because removal never happens.
#[test]
fn the_same_records_of_a_gone_pid_are_removed() {
    let rig = Rig::new();
    let n = rig.agent(12);
    let epoch = rig.now() - STEPPED_BACK_SECS;
    let high = rig.root().join("pitcrew-heavy.high.71-real");
    let ticket = rig.root().join("pitcrew-heavy.ticket.0000000000000001-81");
    let drain = rig.root().join("pitcrew-heavy.drain.91-box");
    fs::write(&high, format!("71\nx\n{epoch}\n")).unwrap();
    fs::write(&ticket, format!("81\nx\nahead\n{epoch}\n")).unwrap();
    fs::write(&drain, format!("91\nx\n{epoch}\n")).unwrap();
    assert!(n.h.live_high_markers("N").is_empty());
    assert_eq!(n.h.queue(std::path::Path::new(""), "N").1, 0);
    assert_eq!(n.h.live_drain_marker("N"), None);
    assert!(!high.exists() && !ticket.exists() && !drain.exists());
}

/// A pid whose start time cannot be read (EPERM, hidepid) is present: unknown keeps (rule 53).
#[test]
fn a_pid_that_cannot_be_looked_at_keeps_its_records() {
    let rig = Rig::new();
    let n = rig.agent(12);
    rig.procs.run_opaque(71);
    let m = rig.root().join("pitcrew-heavy.high.71-real");
    fs::write(&m, format!("71\nx\n{}\n", rig.now() - STEPPED_BACK_SECS)).unwrap();
    assert_eq!(n.h.live_high_markers("N").len(), 1);
    assert!(m.exists());
}

/// What keeping costs, and its bound: a marker whose pid was handed on to a long-lived process is kept, but a high marker stops
/// counting at `priority_max` of its epoch, so it cannot hold priority for good.
#[test]
fn a_kept_high_marker_stops_counting_at_priority_max() {
    let rig = Rig::new();
    let n = rig.agent(12);
    rig.procs.run(71, rig.now());
    let max = n.h.marker_max("71-real").as_secs();
    let m = rig.root().join("pitcrew-heavy.high.71-real");
    fs::write(&m, format!("71\nx\n{}\n", rig.now() - max - 1)).unwrap();
    let (counts, ignored) = n.h.counting_high_marker("N", 0);
    assert_eq!((counts, ignored), (None, vec!["71-real".to_string()]));
    assert!(m.exists(), "ignored, not removed: only a gone pid removes");
}

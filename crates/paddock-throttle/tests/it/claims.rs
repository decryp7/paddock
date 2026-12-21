//! A run's claim on the lock (its ticket, its high marker, its drain marker) outlives everything but its own end: a slot given back, a
//! file that was removed or could not be written, a file that cannot be read. Otherwise a run behind it overtakes. In memory only.
use crate::helpers::*;
use paddock_throttle::lock::{Acquirer, Poll, Request};
use paddock_throttle::log::Logger;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TICKET: &str = "pitcrew-heavy.ticket.";
const HIGH: &str = "pitcrew-heavy.high.";
const DRAIN: &str = "pitcrew-heavy.drain.";

fn mem_rig() -> (Rig, Arc<MemStore>) {
    let mut rig = Rig::mem();
    let mem = Arc::new(MemStore::new(rig.clock.clone()));
    rig.store = mem.clone();
    (rig, mem)
}

fn files(rig: &Rig, prefix: &str) -> Vec<PathBuf> {
    let mut v = rig.store.list(rig.root());
    v.retain(|p| p.file_name().unwrap().to_string_lossy().starts_with(prefix));
    v
}

/// The one file of this kind and what it says.
fn only(rig: &Rig, prefix: &str) -> (PathBuf, Vec<u8>) {
    let v = files(rig, prefix);
    assert_eq!(v.len(), 1, "{v:?}");
    (v[0].clone(), rig.store.read_bounded(&v[0]).unwrap())
}

fn container(name: &str) -> Request {
    Request {
        cmdline: "bash tools/linux-container.sh x".into(),
        ..req(name)
    }
}

/// A slot somebody else holds, which every run of the test waits for.
fn held_by_another(rig: &Rig) -> Box<dyn paddock_throttle::store::SlotLock> {
    rig.procs.run(31, rig.now() - 50);
    rig.plant_holder(&format!("31\nx\nholder\n{}\n/work\nsleep 9\n", rig.now()))
}

#[test]
fn a_high_priority_run_that_gives_its_slot_back_has_its_marker_again_before_the_slot_is_free() {
    let (rig, mem) = mem_rig();
    let (t, n) = (rig.agent(12), rig.agent(13));
    let mut train = Acquirer::new(&t.h, req_high("T")).unwrap();
    let before = only(&rig, HIGH);
    assert_eq!(train.poll(), Poll::Held);
    assert_eq!(rig.count(HIGH), 0, "the take removed it");
    rig.clock.advance(Duration::from_secs(5));
    let seen = Arc::new(Mutex::new(None));
    let sink = seen.clone();
    *mem.before_claim_lands.lock().unwrap() = Some(Box::new(move || {
        let mut normal = Acquirer::new(&n.h, req("N")).unwrap();
        *sink.lock().unwrap() = Some(normal.poll());
    }));
    train.step_back();
    assert_eq!(
        *seen.lock().unwrap(),
        Some(Poll::Waiting),
        "the slot is still held while the marker comes back"
    );
    rig.await_slot_free(1, "T gave its slot back");
    assert_eq!(
        only(&rig, HIGH),
        before,
        "the same marker with the same age: the priority bound is not started again"
    );
    assert_eq!(mem.count("nonexistent", ""), 0, "no placeholder is written");
    assert_eq!(rig.count(TICKET), 0, "a high-priority run has no ticket");
    let n2 = rig.agent(14);
    let mut normal = Acquirer::new(&n2.h, req("N2")).unwrap();
    assert_eq!(normal.poll(), Poll::Waiting, "normal work yields to T");
    assert_eq!(train.poll(), Poll::Held);
}

#[test]
fn a_container_run_that_gives_its_slot_back_has_its_drain_marker_again_before_the_slot_is_free() {
    let (rig, mem) = mem_rig();
    let mut cfg = rig.cfg();
    cfg.drain_after = Duration::from_secs(300);
    let (o, c) = (
        rig.agent_with(12, cfg.clone()),
        rig.agent_with(13, cfg.clone()),
    );
    let holder = held_by_another(&rig);
    // O is the head of the queue; C, behind it, has asked for the machine to drain and so goes first.
    let mut older = Acquirer::new(&o.h, req("O")).unwrap();
    rig.clock.advance(Duration::from_secs(1));
    let mut cont = Acquirer::new(&c.h, container("C")).unwrap();
    rig.clock.advance(Duration::from_secs(301));
    assert_eq!(cont.poll(), Poll::Waiting);
    let before = only(&rig, DRAIN);
    drop(holder);
    assert_eq!(cont.poll(), Poll::Held);
    assert_eq!(rig.count(DRAIN), 0, "the take removed it");
    rig.clock.advance(Duration::from_secs(5));
    // The drain marker lands last or first, never after the slot went.
    let held = Arc::new(Mutex::new(None));
    let (sink, store, slot) = (
        held.clone(),
        rig.store.clone(),
        rig.root().join("throttle-slot1.lock"),
    );
    *mem.before_claim_lands.lock().unwrap() = Some(Box::new(move || {
        *sink.lock().unwrap() = Some(store.is_held(&slot).unwrap());
    }));
    cont.step_back();
    assert_eq!(*held.lock().unwrap(), Some(true), "claims first, slot last");
    rig.await_slot_free(1, "C gave its slot back");
    assert_eq!(only(&rig, DRAIN), before, "the same marker, the same age");
    assert_eq!(
        older.poll(),
        Poll::Waiting,
        "the head of the queue waits for the drain"
    );
    assert_eq!(cont.poll(), Poll::Held);
}

#[test]
fn a_ticket_that_is_gone_comes_back_under_its_own_name() {
    let (rig, _) = mem_rig();
    let (a, b) = (rig.agent(12), rig.agent(13));
    let holder = held_by_another(&rig);
    let mut first = Acquirer::new(&a.h, req("A")).unwrap();
    let (name, _) = only(&rig, TICKET);
    rig.clock.advance(Duration::from_secs(5));
    let mut second = Acquirer::new(&b.h, req("B")).unwrap();
    rig.store.remove_file(&name).unwrap();
    assert_eq!(first.poll(), Poll::Waiting);
    assert!(files(&rig, TICKET).contains(&name), "A keeps its age");
    drop(holder);
    assert_eq!(second.poll(), Poll::Waiting, "A is older");
    assert_eq!(first.poll(), Poll::Held);
}

/// A claim that could not be written back is said in the log, the slot goes all the same, and the next poll writes it under its own name.
#[test]
fn a_claim_that_cannot_be_written_back_is_logged_and_retried_under_its_own_name() {
    for (kind, prefix, request) in [("ticket", TICKET, req("A")), ("high", HIGH, req_high("A"))] {
        let (rig, mem) = mem_rig();
        let (mut a, b) = (rig.agent(12), rig.agent(13));
        let log = rig.root().join("a.clef");
        a.h.log = Arc::new(Logger::new(
            "run-a".into(),
            12,
            rig.clock.clone(),
            Some(log.clone()),
            false,
        ));
        let mut first = Acquirer::new(&a.h, request).unwrap();
        let before = only(&rig, prefix);
        assert_eq!(first.poll(), Poll::Held);
        rig.clock.advance(Duration::from_secs(5));
        *mem.refuse_claim.lock().unwrap() = Some(kind);
        first.step_back();
        rig.await_slot_free(1, "a claim that cannot be written never keeps the slot");
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(
            text.lines().any(|l| l.contains("throttle.claim")
                && l.contains("\"@l\":\"Warning\"")
                && l.contains(kind)),
            "{kind}: {text}"
        );
        if kind == "high" {
            let _ = (first.poll(), first.step_back());
        }
        let said = std::fs::read_to_string(&log).unwrap();
        assert_eq!(
            said.matches("throttle.claim").count(),
            1,
            "{kind}: said once, not at every poll: {said}"
        );
        *mem.refuse_claim.lock().unwrap() = None;
        let holder = held_by_another(&rig);
        let mut second = Acquirer::new(&b.h, req("B")).unwrap();
        assert_eq!(first.poll(), Poll::Waiting);
        assert!(
            files(&rig, prefix).contains(&before.0),
            "{kind}: its own name"
        );
        drop(holder);
        assert_eq!(second.poll(), Poll::Waiting, "{kind}: A goes first");
        assert_eq!(first.poll(), Poll::Held, "{kind}");
    }
}

/// Only "not there" means that a claim is gone. One that is there and cannot be read counts while the process its name gives is alive.
#[test]
fn a_claim_that_cannot_be_read_still_counts_while_its_process_lives() {
    for (prefix, request) in [(TICKET, req("A")), (HIGH, req_high("A"))] {
        let (rig, mem) = mem_rig();
        let (a, b) = (rig.agent(12), rig.agent(13));
        let _first = Acquirer::new(&a.h, request).unwrap();
        let (path, _) = only(&rig, prefix);
        rig.clock.advance(Duration::from_secs(5));
        let mut second = Acquirer::new(&b.h, req("B")).unwrap();
        mem.unreadable
            .lock()
            .unwrap()
            .insert(path.clone(), ErrorKind::PermissionDenied);
        assert_eq!(second.poll(), Poll::Waiting, "{prefix}: A is alive");
        assert!(
            b.h.waiters().iter().any(|w| w.pid == 12),
            "{prefix}: A is among the waiters: {:?}",
            b.h.waiters()
        );
        // Control: gone between the listing and the read.
        mem.unreadable
            .lock()
            .unwrap()
            .insert(path.clone(), ErrorKind::NotFound);
        assert!(b.h.waiters().iter().all(|w| w.pid != 12), "{prefix}");
        mem.unreadable
            .lock()
            .unwrap()
            .insert(path, ErrorKind::PermissionDenied);
        rig.procs.end(12);
        assert_eq!(second.poll(), Poll::Held, "{prefix}: A has ended");
    }
}

/// The pid in the name of an unreadable ticket was handed on: its process started after the ticket was made, so it did not make it.
#[test]
fn an_unreadable_ticket_of_a_handed_on_pid_holds_nobody() {
    let (rig, mem) = mem_rig();
    let (a, b) = (rig.agent(12), rig.agent(13));
    let _first = Acquirer::new(&a.h, req("A")).unwrap();
    let (path, _) = only(&rig, TICKET);
    rig.clock.advance(Duration::from_secs(60));
    let mut second = Acquirer::new(&b.h, req("B")).unwrap();
    mem.unreadable
        .lock()
        .unwrap()
        .insert(path, ErrorKind::PermissionDenied);
    assert_eq!(second.poll(), Poll::Waiting, "A itself is alive");
    rig.procs.run(12, rig.now());
    assert_eq!(second.poll(), Poll::Held, "another process has pid 12");
}

#[test]
fn an_unreadable_drain_marker_still_holds_the_machine() {
    let (rig, mem) = mem_rig();
    let mut cfg = rig.cfg();
    cfg.drain_after = Duration::from_secs(300);
    let (c, n) = (rig.agent_with(12, cfg.clone()), rig.agent_with(13, cfg));
    let holder = held_by_another(&rig);
    let mut normal = Acquirer::new(&n.h, req("N")).unwrap();
    rig.clock.advance(Duration::from_secs(1));
    let mut cont = Acquirer::new(&c.h, container("C")).unwrap();
    rig.clock.advance(Duration::from_secs(301));
    assert_eq!(cont.poll(), Poll::Waiting);
    let (path, _) = only(&rig, DRAIN);
    mem.unreadable
        .lock()
        .unwrap()
        .insert(path, ErrorKind::PermissionDenied);
    drop(holder);
    assert_eq!(normal.poll(), Poll::Waiting, "C asked for the drain");
    assert_eq!(cont.poll(), Poll::Held);
}

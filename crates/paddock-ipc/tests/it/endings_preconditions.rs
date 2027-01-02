//! Scenario preconditions (ADR 0122 WP-1): a scenario declares the state it depends on, the rig reports whether it held, and
//! a precondition that was missed or not measured is the rig's failure, never a finding about the endpoint (no ratchet entry
//! is new or stale for it).
//!
//! WP-2: the probe of an endpoint's unread input (`queued_bytes`, test 4) and the act gate that measures it before the endpoint
//! acts (test 2, the link server's busy client of CI run 8425).

use paddock_ipc::endpoint::Stream;
use paddock_ipc::frame::{self, Frame, FrameLimit, ProtocolVersion};
use paddock_ipc::testing::endings::applicability::Applicability;
use paddock_ipc::testing::endings::mini::{self, MiniFault};
use paddock_ipc::testing::endings::ratchet::Ratchet;
use paddock_ipc::testing::endings::raw::{READ_GUARD, read_to_end, write_junk};
use paddock_ipc::testing::endings::{
    self, Evidence, Expect, Fault, Observed, Outcome, Precondition, PreconditionVerdict,
    QueueHandle, RigFailure, Scenario, conclude, ipc, judge, log, probe, queued_bytes,
};
use paddock_ipc::{Host, Token, codes};
use std::time::Duration;

use paddock_testkit::HANG_GUARD;

fn raw_end(kind: endings::raw::RawEndKind) -> Option<endings::raw::RawEnd> {
    Some(endings::raw::RawEnd {
        bytes: Vec::new(),
        kind,
    })
}

/// A client that ended with a bare end and no reason: the judge finds `no-reason`.
fn bare_end() -> Observed {
    Observed {
        raw: raw_end(endings::raw::RawEndKind::Eof),
        ..Observed::default()
    }
}

fn no_end_line(expect: Expect) -> Expect {
    expect.without_end_line()
}

/// Test 1's rig (the positive control of "input queued when refused"): against `paddock-ipc`'s own host, a refused client
/// writes its hello alone and its junk only after the endpoint's end line, so nothing is unread when the host closes. The
/// rig sees its own order and records the precondition as missed.
fn junk_after_the_end_line() -> Result<(Observed, Expect), String> {
    ipc::logged(|| -> Result<(Observed, Expect), String> {
        let capture = log::process_capture()?;
        let from = capture.len();
        let limit = FrameLimit::default();
        let mut host = Host::listen(limit, ProtocolVersion::UNVERSIONED)
            .map_err(|e| format!("no endpoint: {e}"))?;
        let wrong = Token::from_bytes([0x11; paddock_ipc::token::TOKEN_BYTES]);
        let hello = frame::encode(
            &Frame::Hello {
                version: frame::VERSION,
                protocol: host.protocol(),
                token: *wrong.as_bytes(),
                pid: std::process::id(),
            },
            limit,
        )
        .map_err(|e| format!("encode: {e}"))?;
        let name = host.endpoint().to_string();
        let server = std::thread::spawn(move || drop(host.accept(HANG_GUARD)));
        let mut c = Stream::connect(&name, HANG_GUARD).map_err(|e| format!("connect: {e}"))?;
        std::io::Write::write_all(&mut c, &hello).map_err(|e| format!("write: {e}"))?;
        let ended = capture.wait_for_end_line_since(from, HANG_GUARD);
        write_junk(&mut c, endings::KEEP_WRITING_BYTES);
        let raw = read_to_end(&mut c, READ_GUARD);
        drop(server.join());
        let decoded = ipc::decode_frames(&raw.bytes, limit);
        let evidence = Evidence::Missed(format!(
            "the client wrote its junk only after the endpoint's end line (end line seen: {ended})"
        ));
        Ok((
            Observed {
                raw: Some(raw),
                decoded,
                evidence: vec![(Precondition::InputQueuedWhenRefused, evidence)],
                ..Observed::default()
            },
            Expect::reason(&[codes::AUTH]),
        ))
    })
}

/// Test 1. Run 9001: the junk went out after the host had closed, the stream ended in order, and the ratchet called I10
/// stale; the finding was the rig's. Such a run is `RIG FAILURE (precondition ... not met: ...)` and the ratchet says nothing
/// new or stale about the scenario; under the verdict that only reports it is a warning naming the precondition.
#[test]
fn a_rig_that_misses_input_queued_is_a_rig_failure_and_the_ratchet_names_nothing_stale_or_new() {
    let applicability =
        Applicability::load_from(env!("CARGO_MANIFEST_DIR")).expect("the register file");
    let ran = junk_after_the_end_line();
    let scenario = Scenario::ClientKeepsWriting;

    let report_only = conclude(
        "ipc-host",
        scenario,
        &applicability,
        PreconditionVerdict::ReportOnly,
        ran.clone(),
    );
    assert!(
        matches!(report_only.outcome, Outcome::Ran(_)),
        "{}",
        report_only.summary()
    );
    assert_eq!(report_only.warnings.len(), 1, "{:?}", report_only.warnings);
    assert!(
        report_only.warnings[0].contains("precondition input-queued-when-refused not met")
            && report_only.warnings[0].contains("test:endings-preconditions"),
        "{}",
        report_only.warnings[0]
    );

    let blocking = conclude(
        "ipc-host",
        scenario,
        &applicability,
        PreconditionVerdict::Blocking,
        ran,
    );
    assert!(
        matches!(
            &blocking.outcome,
            Outcome::RigFailure(RigFailure::Precondition {
                which: Precondition::InputQueuedWhenRefused,
                evidence: Evidence::Missed(_),
            })
        ),
        "{}",
        blocking.summary()
    );
    assert!(
        blocking
            .summary()
            .starts_with("ipc-host client-keeps-writing: RIG FAILURE (precondition input-queued-when-refused not met: "),
        "{}",
        blocking.summary()
    );
    // The scenario's own ratchet entries (I10 on Linux, the deferred drain everywhere) are neither stale nor matched.
    let mut ratchet = Ratchet::load_from(env!("CARGO_MANIFEST_DIR")).expect("the ratchet file");
    ratchet
        .entries
        .retain(|e| e.endpoint == "ipc-host" && e.scenario == scenario.name());
    assert!(
        !ratchet.entries.is_empty(),
        "the control needs the scenario's ratchet entries"
    );
    let verdict = ratchet
        .check("ipc-host", std::slice::from_ref(&blocking))
        .expect_err("a rig failure is red");
    assert!(
        verdict.contains("precondition input-queued-when-refused not met"),
        "{verdict}"
    );
    assert!(verdict.contains("no entry is new or stale"), "{verdict}");
    assert!(!verdict.contains("stale ratchet entry"), "{verdict}");
    assert!(!verdict.contains("new failure"), "{verdict}");
}

/// Test 5 (ER-33): a precondition the rig did not measure never counts as held: a rig failure, or a warning under the verdict
/// that only reports. A rig that recorded nothing for a declared precondition is the same as one whose probe
/// failed.
#[test]
fn a_precondition_that_was_not_measured_never_passes() {
    let none = Applicability::none();
    let scenario = Scenario::ClientKeepsWriting;
    let silent = Ok::<_, String>((bare_end(), no_end_line(Expect::reason(&["auth"]))));
    let mut probe_failed = bare_end();
    probe_failed.evidence = vec![(
        Precondition::InputQueuedWhenRefused,
        Evidence::NotMeasured("the queue could not be read".into()),
    )];
    let failed = Ok::<_, String>((probe_failed, no_end_line(Expect::reason(&["auth"]))));
    for ran in [silent, failed] {
        let warned = conclude(
            "rigged",
            scenario,
            &none,
            PreconditionVerdict::ReportOnly,
            ran.clone(),
        );
        assert!(
            matches!(warned.outcome, Outcome::Ran(_)),
            "{}",
            warned.summary()
        );
        assert!(
            warned.warnings.len() == 1
                && warned.warnings[0]
                    .contains("precondition input-queued-when-refused not measured"),
            "{:?}",
            warned.warnings
        );
        let red = conclude(
            "rigged",
            scenario,
            &none,
            PreconditionVerdict::Blocking,
            ran,
        );
        assert!(
            matches!(
                &red.outcome,
                Outcome::RigFailure(RigFailure::Precondition {
                    evidence: Evidence::NotMeasured(_),
                    ..
                })
            ),
            "{}",
            red.summary()
        );
        assert!(
            red.summary()
                .contains("RIG FAILURE (precondition input-queued-when-refused not measured: "),
            "{}",
            red.summary()
        );
        assert!(
            Ratchet::default()
                .check("rigged", std::slice::from_ref(&red))
                .is_err(),
            "not measured never passes"
        );
    }
    // The control: the same scenario with the precondition held runs, warns about nothing and is judged.
    let mut held = bare_end();
    held.evidence = vec![(
        Precondition::InputQueuedWhenRefused,
        Evidence::Held("os_queue=1030".into()),
    )];
    let ok = conclude(
        "rigged",
        scenario,
        &none,
        PreconditionVerdict::Blocking,
        Ok::<_, String>((held, no_end_line(Expect::reason(&["auth"])))),
    );
    assert!(ok.warnings.is_empty(), "{:?}", ok.warnings);
    assert_eq!(
        ok.faults().iter().map(Fault::kind).collect::<Vec<_>>(),
        vec!["reset"],
        "held input-queued folds the missing reason into the reset: {}",
        ok.summary()
    );
}

#[test]
fn each_scenario_declares_its_default_preconditions() {
    use Precondition::*;
    for s in Scenario::ALL {
        let want: &[Precondition] = match s {
            Scenario::WrongAccount | Scenario::Busy | Scenario::ClientKeepsWriting => {
                &[InputQueuedWhenRefused]
            }
            Scenario::OwnerCloseWhilePeerNotReading => &[PeerNotReadingAtClose],
            _ => &[],
        };
        assert_eq!(s.default_preconditions(), want, "{s}");
    }
    let names: Vec<&str> = Precondition::ALL.iter().map(|p| p.name()).collect();
    assert_eq!(
        names,
        [
            "input-queued-when-refused",
            "peer-not-reading-at-close",
            "peer-reads-before-reason-deadline"
        ]
    );
    for p in Precondition::ALL {
        assert_eq!(Precondition::from_name(p.name()), Some(p));
    }
    assert_eq!(Precondition::from_name("nonsense"), None);
}

/// The judge folds a missing reason into the reset only where input-queued is declared; an exempt scenario (dyno-helper's
/// busy client writes nothing) keeps its `no-reason`, and a scenario with no precondition is not warned about.
#[test]
fn an_exemption_narrows_the_default_and_keeps_the_missing_reason() {
    let declared = judge(
        &bare_end(),
        &no_end_line(Expect::reason(&["busy"]))
            .with_precondition(Precondition::InputQueuedWhenRefused),
    );
    assert_eq!(
        declared.iter().map(Fault::kind).collect::<Vec<_>>(),
        vec!["reset"]
    );
    let undeclared = judge(&bare_end(), &no_end_line(Expect::reason(&["busy"])));
    assert_eq!(
        undeclared.iter().map(Fault::kind).collect::<Vec<_>>(),
        vec!["no-reason"]
    );

    let exempt = Applicability::none().with_exempt(
        "rigged",
        Scenario::Busy,
        Precondition::InputQueuedWhenRefused,
        "writes nothing",
    );
    let report = conclude(
        "rigged",
        Scenario::Busy,
        &exempt,
        PreconditionVerdict::Blocking,
        Ok::<_, String>((bare_end(), no_end_line(Expect::reason(&["busy"])))),
    );
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(
        report.faults().iter().map(Fault::kind).collect::<Vec<_>>(),
        vec!["no-reason"],
        "{}",
        report.summary()
    );
    // Not exempt: declared by default, so the same run is the rig's failure once the verdict blocks.
    let other = conclude(
        "other",
        Scenario::Busy,
        &exempt,
        PreconditionVerdict::Blocking,
        Ok::<_, String>((bare_end(), no_end_line(Expect::reason(&["busy"])))),
    );
    assert!(
        matches!(
            other.outcome,
            Outcome::RigFailure(RigFailure::Precondition { .. })
        ),
        "{}",
        other.summary()
    );
    let plain = conclude(
        "rigged",
        Scenario::WrongToken,
        &exempt,
        PreconditionVerdict::Blocking,
        Ok::<_, String>((bare_end(), no_end_line(Expect::reason(&["auth"])))),
    );
    assert!(
        plain.warnings.is_empty() && matches!(plain.outcome, Outcome::Ran(_)),
        "{}",
        plain.summary()
    );
}

#[test]
fn the_register_reads_precondition_exemptions_and_refuses_bad_ones() {
    let ok = Applicability::parse(
        "[[precondition_exempt]]\nendpoint = \"e\"\nscenario = \"busy\"\nprecondition = \"input-queued-when-refused\"\nreason = \"r\"\n",
    )
    .expect("parses");
    assert_eq!(
        ok.exempt_reason("e", Scenario::Busy, Precondition::InputQueuedWhenRefused),
        Some("r")
    );
    assert_eq!(
        ok.exempt_reason(
            "e",
            Scenario::ClientKeepsWriting,
            Precondition::InputQueuedWhenRefused
        ),
        None
    );
    for (bad, why) in [
        (
            "scenario = \"busy\"\nprecondition = \"nonsense\"\nreason = \"r\"",
            "unknown precondition",
        ),
        (
            "scenario = \"nonsense\"\nprecondition = \"input-queued-when-refused\"\nreason = \"r\"",
            "unknown scenario",
        ),
        (
            "scenario = \"stall\"\nprecondition = \"input-queued-when-refused\"\nreason = \"r\"",
            "not a precondition of",
        ),
        (
            "scenario = \"busy\"\nprecondition = \"input-queued-when-refused\"",
            "no `reason`",
        ),
    ] {
        let text = format!("[[precondition_exempt]]\nendpoint = \"e\"\n{bad}\n");
        let err = Applicability::parse(&text).expect_err(why);
        assert!(err.contains(why), "{why}: {err}");
    }
}

/// The register's exemptions (ADR 0122 §1): the two busy scenarios that write nothing or are never refused, and the one scenario
/// of dyno-agent by decision 2155 of 2027-01-02. Nothing else.
#[test]
fn the_repository_register_exempts_exactly_three_scenarios() {
    let applicability =
        Applicability::load_from(env!("CARGO_MANIFEST_DIR")).expect("the register file");
    let mut got: Vec<(String, Scenario, Precondition)> = applicability
        .exempt
        .iter()
        .map(|e| (e.endpoint.clone(), e.scenario, e.precondition))
        .collect();
    got.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        got,
        vec![
            (
                "dyno-agent".to_string(),
                Scenario::ClientKeepsWriting,
                Precondition::InputQueuedWhenRefused
            ),
            (
                "dyno-helper".to_string(),
                Scenario::Busy,
                Precondition::InputQueuedWhenRefused
            ),
            (
                "pitcrew-service".to_string(),
                Scenario::Busy,
                Precondition::InputQueuedWhenRefused
            ),
        ]
    );
}

/// Reads `n` bytes from `reader` (the side whose queue is probed), in as many reads as it takes.
fn read_exactly(reader: &mut impl std::io::Read, n: usize) {
    let mut buf = vec![0u8; n];
    reader
        .read_exact(&mut buf)
        .expect("the bytes written are there to read");
}

/// The probe's checks on one connection: `handle` is `reader`'s side. Exact counts, or, for a lower-bound probe (Windows TCP),
/// more than zero while bytes remain.
fn check_probe(
    what: &str,
    handle: QueueHandle,
    writer: &mut impl std::io::Write,
    reader: &mut impl std::io::Read,
) {
    const N: usize = 1029;
    const K: usize = 5;
    let exact = !handle.lower_bound_only();
    assert_eq!(
        queued_bytes(handle),
        Some(0),
        "{what}: nothing is queued before the write"
    );
    writer.write_all(&[7u8; N]).expect("write");
    // Loopback delivery is not instant on every OS: wait (bounded) until all of it is there, then read the count.
    let arrived = probe::wait_queued(handle, N - 1, HANG_GUARD);
    assert!(arrived.is_held(), "{what}: {arrived}");
    let n = queued_bytes(handle).expect("measured");
    if exact {
        assert_eq!(n, N, "{what}: the count after one write of {N} bytes");
    } else {
        assert!(n > 0, "{what}: a lower bound above zero, got {n}");
    }
    read_exactly(reader, K);
    let n = queued_bytes(handle).expect("measured");
    if exact {
        assert_eq!(n, N - K, "{what}: the count after reading {K}");
    } else {
        assert!(n > 0, "{what}: bytes remain, got {n}");
    }
    read_exactly(reader, N - K);
    assert_eq!(
        queued_bytes(handle),
        Some(0),
        "{what}: nothing is left after reading it all"
    );
}

/// Test 4 (ADR 0122, the first step of WP-2): `queued_bytes` reads what one side has not read yet, on the endpoint's own
/// stream (a Unix socket; a named pipe on Windows), on loopback TCP (mcp; a lower bound on Windows) and on a plain Unix socket
/// pair, and an invalid handle is `None`: not measured, never zero (ER-33).
#[test]
fn the_queue_probe_reads_what_a_side_has_not_read_and_an_invalid_handle_is_not_measured() {
    let (mut server, mut client) = paddock_ipc::endpoint::pair().expect("an endpoint pair");
    check_probe(
        "endpoint stream",
        QueueHandle::of_stream(&server),
        &mut client,
        &mut server,
    );

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let mut tcp_client =
        std::net::TcpStream::connect(listener.local_addr().expect("an address")).expect("connect");
    let (mut tcp_server, _) = listener.accept().expect("accept");
    check_probe(
        "loopback tcp",
        QueueHandle::of_tcp(&tcp_server),
        &mut tcp_client,
        &mut tcp_server,
    );

    #[cfg(unix)]
    {
        let (mut a, mut b) = std::os::unix::net::UnixStream::pair().expect("a socket pair");
        check_probe("unix socket pair", QueueHandle::of_unix(&a), &mut b, &mut a);
    }

    assert_eq!(queued_bytes(QueueHandle::invalid()), None);
    let unmeasured = probe::wait_queued(QueueHandle::invalid(), 0, HANG_GUARD);
    assert!(
        matches!(unmeasured, Evidence::NotMeasured(_)),
        "{unmeasured}"
    );
}

/// How long the control's gate waits for a client that writes nothing before it gives up: the miss is certain (the client
/// writes only after the gate's evidence is in), so the bound only keeps the control short.
// clock: expires — the gate gives up on a client that writes only after it: the bound is the subject
const CONTROL_BOUND: Duration = Duration::from_millis(200);

/// Test 2 (ADR 0122; CI run 8425, Windows: "ipc-link-server busy: RIG FAILURE (write)"): a busy client that writes nothing
/// before the server's act gate gives up is a missed precondition, never a write failure or a ratchet line; with the hello
/// written, the gate sees it queued every time.
#[test]
fn a_busy_client_that_writes_after_the_gate_misses_its_precondition_and_one_that_writes_first_holds_it()
 {
    use crate::endings::link::{BusyClient, busy};
    let applicability =
        Applicability::load_from(env!("CARGO_MANIFEST_DIR")).expect("the register file");
    // clock: expires — the gate gives up on a client that writes only after it
    let missed = busy(BusyClient::WritesAfterTheGate, CONTROL_BOUND);
    let report = conclude(
        "ipc-link-server",
        Scenario::Busy,
        &applicability,
        PreconditionVerdict::Blocking,
        missed,
    );
    assert!(
        matches!(
            &report.outcome,
            Outcome::RigFailure(RigFailure::Precondition {
                which: Precondition::InputQueuedWhenRefused,
                evidence: Evidence::Missed(_),
            })
        ),
        "{}",
        report.summary()
    );
    assert!(
        !report.summary().contains("RIG FAILURE (write)"),
        "{}",
        report.summary()
    );
    let mut ratchet = Ratchet::load_from(env!("CARGO_MANIFEST_DIR")).expect("the ratchet file");
    ratchet
        .entries
        .retain(|e| e.endpoint == "ipc-link-server" && e.scenario == Scenario::Busy.name());
    let verdict = ratchet
        .check("ipc-link-server", std::slice::from_ref(&report))
        .expect_err("a rig failure is red");
    assert!(verdict.contains("no entry is new or stale"), "{verdict}");
    assert!(!verdict.contains("stale ratchet entry"), "{verdict}");
    assert!(!verdict.contains("new failure"), "{verdict}");

    for run in 0..100 {
        let (observed, _) = busy(BusyClient::WritesItsHello, READ_GUARD)
            .unwrap_or_else(|e| panic!("run {run}: RIG FAILURE ({e})"));
        let evidence = observed.evidence_of(Precondition::InputQueuedWhenRefused);
        assert!(evidence.is_held(), "run {run}: {evidence}");
    }
}

/// A rig that recorded nothing for `busy` is a rig failure in a run as the endpoints make it, not a warning.
#[test]
fn a_run_refuses_a_scenario_whose_state_nobody_looked_at() {
    let reports = endings::run_all("rigged", &Applicability::none(), |_| {
        Ok::<_, String>((bare_end(), no_end_line(Expect::optional_reason())))
    });
    for r in &reports {
        let refused = matches!(
            &r.outcome,
            Outcome::RigFailure(RigFailure::Precondition {
                evidence: Evidence::NotMeasured(_),
                ..
            })
        );
        let depends = !r.scenario.default_preconditions().is_empty();
        assert_eq!(refused, depends, "{}", r.summary());
    }
    assert_eq!(reports.len(), Scenario::ALL.len());
}

/// Test 6 (ADR 0122): a peer that reads each push before the next one is sent never makes a send wait, so the owner's close says
/// nothing about a peer that doesn't read.
#[test]
fn a_peer_that_reads_before_the_close_is_a_rig_failure() {
    // clock: expires — nothing is sent any more, so the wait for a send that waits runs out for certain
    let bound = Duration::from_millis(200);
    let report = conclude(
        "ipc-host",
        Scenario::OwnerCloseWhilePeerNotReading,
        &Applicability::none(),
        PreconditionVerdict::Blocking,
        ipc::logged(|| ipc::owner_close_unread(ipc::PeerReads::EachPush, bound, || ())),
    );
    assert!(
        matches!(
            &report.outcome,
            Outcome::RigFailure(RigFailure::Precondition {
                which: Precondition::PeerNotReadingAtClose,
                evidence: Evidence::Missed(_),
            })
        ),
        "{}",
        report.summary()
    );
}

/// Test 7 (ADR 0122): an endpoint whose flush has no cap is still found as `hang`. Its peer's state held, so it is the endpoint's
/// fault and not the rig's.
#[test]
fn an_endpoint_without_a_flush_cap_is_a_hang_and_no_rig_failure() {
    let scenario = Scenario::OwnerCloseWhilePeerNotReading;
    let ran = mini::run(Some(MiniFault::FlushWithoutCap), scenario);
    let seen = ran.as_ref().ok().map(|(o, _)| o.evidence.clone());
    let report = conclude(
        "mini",
        scenario,
        &Applicability::none(),
        PreconditionVerdict::Blocking,
        ran,
    );
    assert!(
        report.faults().contains(&Fault::Hang),
        "{} {seen:?}",
        report.summary()
    );
}

//! The ending harness (ADR 0072 §5, WP-0): drives an endpoint through every way a connection ends and judges what the peer
//! saw. It asserts on the **raw stream** (below `paddock-ipc`'s folding of resets into `Closed`), on the typed API and on
//! the endpoint's **own end line**, and it proves it can see each fault: [`mini`] has a correct reference endpoint and one
//! deliberately broken endpoint per fault, and a test asserts that the harness fails on each, naming the scenario.
//!
//! What fails today is recorded per instance in the ratchet ([`ratchet`]), which only shrinks. Before M1 the end line does
//! not exist, so the scenarios that need it are ratchet entries; the raw-stream assertions run from the start.

pub mod applicability;
pub mod ipc;
pub mod log;
pub mod mini;
pub mod probe;
pub mod ratchet;
pub mod raw;

pub use probe::{QueueGate, QueueHandle, queued_bytes};

use raw::{RawEnd, RawEndKind};
use std::fmt;

/// How much a refused client keeps writing in [`Scenario::ClientKeepsWriting`]: less than any drain's byte cap, so a right
/// endpoint reads it all and the drain ends at the client's end (`eof`).
pub const KEEP_WRITING_BYTES: usize = 48 << 10;

/// The ways a connection ends that every endpoint is driven through. An endpoint says which of them apply to it
/// ([`Outcome::NotApplicable`], with the reason).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scenario {
    /// A client presents a wrong token.
    WrongToken,
    /// A client speaks another frame or protocol version.
    WrongVersion,
    /// A client runs as another account (Unix); refused before anything is read.
    WrongAccount,
    /// The endpoint has no place left for the client.
    Busy,
    /// A client connects and says nothing until the handshake runs out (on a fake clock).
    SilentClient,
    /// The first frame is not a hello.
    MalformedFirstFrame,
    /// A client keeps writing after it was refused.
    ClientKeepsWriting,
    /// The owner closes with calls in flight whose handler answers its cancel at once.
    OwnerCloseWithCallsInFlight,
    /// The owner closes while the peer is not reading (the flush cap and the reason deadline).
    OwnerCloseWhilePeerNotReading,
    /// A send stalls because the peer stopped reading (the write-stall limit, on a fake clock).
    Stall,
    /// The listener stops with a client connected but not yet accepted.
    ListenerStopWithClientInBacklog,
    /// The endpoint stops with an open connection.
    StopWithOpenConnection,
    /// A peer of today's code, which ignores a `Fail { id: 0 }` after the handshake, sees an orderly end all the same.
    MixedVersionPeerIgnoresFail0,
}

impl Scenario {
    /// Every scenario, in the order of ADR 0072 §5.
    pub const ALL: [Scenario; 13] = [
        Scenario::WrongToken,
        Scenario::WrongVersion,
        Scenario::WrongAccount,
        Scenario::Busy,
        Scenario::SilentClient,
        Scenario::MalformedFirstFrame,
        Scenario::ClientKeepsWriting,
        Scenario::OwnerCloseWithCallsInFlight,
        Scenario::OwnerCloseWhilePeerNotReading,
        Scenario::Stall,
        Scenario::ListenerStopWithClientInBacklog,
        Scenario::StopWithOpenConnection,
        Scenario::MixedVersionPeerIgnoresFail0,
    ];

    /// The name the ratchet and the reports use.
    pub fn name(self) -> &'static str {
        match self {
            Scenario::WrongToken => "wrong-token",
            Scenario::WrongVersion => "wrong-version",
            Scenario::WrongAccount => "wrong-account",
            Scenario::Busy => "busy",
            Scenario::SilentClient => "silent-client",
            Scenario::MalformedFirstFrame => "malformed-first-frame",
            Scenario::ClientKeepsWriting => "client-keeps-writing",
            Scenario::OwnerCloseWithCallsInFlight => "owner-close-with-calls-in-flight",
            Scenario::OwnerCloseWhilePeerNotReading => "owner-close-while-peer-not-reading",
            Scenario::Stall => "stall",
            Scenario::ListenerStopWithClientInBacklog => "listener-stop-with-client-in-backlog",
            Scenario::StopWithOpenConnection => "stop-with-open-connection",
            Scenario::MixedVersionPeerIgnoresFail0 => "mixed-version-peer-ignores-fail0",
        }
    }
}

impl fmt::Display for Scenario {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl Scenario {
    /// The scenario named `name` ([`Scenario::name`]).
    pub fn from_name(name: &str) -> Option<Scenario> {
        Scenario::ALL.into_iter().find(|s| s.name() == name)
    }

    /// The preconditions every rig of this scenario depends on (ADR 0122 §1). A rig adds its own
    /// ([`Expect::with_precondition`]); it narrows these only through a `[[precondition_exempt]]` entry of the register
    /// ([`applicability::Applicability::exempt_reason`]), never in code.
    pub fn default_preconditions(self) -> &'static [Precondition] {
        match self {
            Scenario::WrongAccount | Scenario::Busy | Scenario::ClientKeepsWriting => {
                &[Precondition::InputQueuedWhenRefused]
            }
            Scenario::OwnerCloseWhilePeerNotReading => &[Precondition::PeerNotReadingAtClose],
            _ => &[],
        }
    }
}

/// A state a scenario depends on, which the harness must establish before the endpoint acts and show that it held (ADR 0122).
/// When it did not hold, what the client saw says nothing about the endpoint: the outcome is the rig's failure
/// ([`RigFailure::Precondition`]), never a ratchet entry that is new or stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Precondition {
    /// The client's bytes after its first frame (for busy: its first frame) are in the endpoint's receive queue before the
    /// endpoint reads or refuses. An endpoint that closes with input unread makes the OS send a reset, which may or may not
    /// reach the client before the reason does (a race: macOS delivers either), so a missing reason is then attributed to the
    /// reset and reported as [`Fault::Reset`]. That is not the only outcome on TCP: the reset is one unacknowledged segment,
    /// and when it does not reach the client (macOS, CI run 7868: a cut-off refusal, then nothing) the read waits out its
    /// guard and is reported as [`Fault::Unanswered`]. Only an endpoint that half-closes and drains (ADR 0072 §2) ends the
    /// same way every time.
    InputQueuedWhenRefused,
    /// The owner's send waits on the clock (the peer reads nothing) before the owner closes.
    PeerNotReadingAtClose,
    /// The peer reads again before the clock passes the reason deadline (the order of CI run 8174; the mini rig).
    PeerReadsBeforeReasonDeadline,
}

impl Precondition {
    /// Every precondition.
    pub const ALL: [Precondition; 3] = [
        Precondition::InputQueuedWhenRefused,
        Precondition::PeerNotReadingAtClose,
        Precondition::PeerReadsBeforeReasonDeadline,
    ];

    /// The name the register and the reports use.
    pub fn name(self) -> &'static str {
        match self {
            Precondition::InputQueuedWhenRefused => "input-queued-when-refused",
            Precondition::PeerNotReadingAtClose => "peer-not-reading-at-close",
            Precondition::PeerReadsBeforeReasonDeadline => "peer-reads-before-reason-deadline",
        }
    }

    /// The precondition named `name` ([`Precondition::name`]).
    pub fn from_name(name: &str) -> Option<Precondition> {
        Precondition::ALL.into_iter().find(|p| p.name() == name)
    }
}

impl fmt::Display for Precondition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What a rig saw of one precondition, with the measurement in words (`os_queue=1030`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Evidence {
    /// It held before the endpoint acted.
    Held(String),
    /// It did not hold: the bound passed, or the rig's own order broke it.
    Missed(String),
    /// The rig could not tell (a probe failed, or nothing was recorded). Never counts as held (ER-33).
    NotMeasured(String),
}

impl Evidence {
    /// Whether the precondition held.
    pub fn is_held(&self) -> bool {
        matches!(self, Evidence::Held(_))
    }
}

impl fmt::Display for Evidence {
    /// `not met: <detail>`, `not measured: <detail>` or `held: <detail>`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Evidence::Held(d) => write!(f, "held: {d}"),
            Evidence::Missed(d) => write!(f, "not met: {d}"),
            Evidence::NotMeasured(d) => write!(f, "not measured: {d}"),
        }
    }
}

/// How an unmet precondition counts (ADR 0122 §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreconditionVerdict {
    /// A miss or a precondition not measured is a warning; the scenario is judged and ratcheted as before.
    ReportOnly,
    /// A miss or a precondition not measured is [`RigFailure::Precondition`]; the scenario is not compared with the ratchet.
    Blocking,
}

/// The name the report-only warnings use for this phase (ADR 0122 §6); it has no docs/gates.toml entry (see below).
pub const PRECONDITION_GATE_ID: &str = "test:endings-preconditions";

/// The verdict [`run_all`] uses: report-only until the first complete green run on Linux, macOS and Windows in which every
/// declared precondition held (ADR 0122 WP-5 then flips it to [`PreconditionVerdict::Blocking`]). The verdict runs inside the
/// endings tests, not as a gate of its own, so docs/gates.toml has no entry for it; the user approved this report-only window on
/// 2026-11-25 with a review by 2026-12-09.
// report-only: since 2026-12-23 until 2027-01-06 -- due since 2026-12-09; flips to Blocking after one complete green run on Linux, macOS and Windows with every precondition held
pub const PRECONDITION_VERDICT: PreconditionVerdict = PreconditionVerdict::ReportOnly;

/// What can be wrong with an ending. The kind names ([`Fault::kind`]) are the ratchet's vocabulary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// The stream ended without the reason the scenario expects.
    NoReason,
    /// A reason arrived, but not the expected code.
    WrongReason {
        /// The codes expected.
        expected: Vec<String>,
        /// The last code received.
        got: String,
    },
    /// Something followed the reason on the stream: it must be the last thing written.
    ReasonNotLast,
    /// The raw read failed with a reset instead of ending in order.
    Reset(std::io::ErrorKind),
    /// The typed API reported a bare transport end where the scenario expects a said reason.
    TypedTransport,
    /// The typed API reported `Remote(cancelled)` after an owner close.
    CancelledAfterOwnerClose,
    /// The raw read waited its guard and nothing came: no answer and no end.
    Unanswered,
    /// The scenario did not finish (a flush or a release that never ends).
    Hang,
    /// The endpoint wrote no end line.
    NoEndLine,
    /// The scenario's connections wrote more or fewer end lines than they ended (each must end exactly once).
    EndLineCount {
        /// The end lines expected: [`Expect::ends`].
        expected: usize,
        /// The end lines found.
        got: usize,
    },
    /// Two end lines of the scenario carry the same `id=`: one connection ended twice (or two endpoints share a counter).
    DuplicateEndId(String),
    /// The end line says a stream was dropped without a verdict.
    DroppedWithoutVerdict,
    /// The end line's drain outcome is not `eof`.
    DrainNotEof(String),
}

impl Fault {
    /// The short name of the kind, as the ratchet writes it.
    pub fn kind(&self) -> &'static str {
        match self {
            Fault::NoReason => "no-reason",
            Fault::WrongReason { .. } => "wrong-reason",
            Fault::ReasonNotLast => "reason-not-last",
            Fault::Reset(_) => "reset",
            Fault::TypedTransport => "typed-transport",
            Fault::CancelledAfterOwnerClose => "cancelled-after-owner-close",
            Fault::Unanswered => "unanswered",
            Fault::Hang => "hang",
            Fault::NoEndLine => "no-end-line",
            Fault::EndLineCount { .. } => "end-line-count",
            Fault::DuplicateEndId(_) => "duplicate-end-id",
            Fault::DroppedWithoutVerdict => "dropped-without-verdict",
            Fault::DrainNotEof(_) => "drain-not-eof",
        }
    }
}

impl Fault {
    /// The ratchet's key for this fault: the kind, and for a drain that is not `eof` the outcome too (`drain-not-eof:none`),
    /// so a drain that later ends in `timeCap` or `failed` is a new failure, not a silent match of the listed `none`.
    pub fn key(&self) -> String {
        match self {
            Fault::DrainNotEof(v) if v.is_empty() => "drain-not-eof:missing".to_string(),
            Fault::DrainNotEof(v) => format!("drain-not-eof:{v}"),
            other => other.kind().to_string(),
        }
    }
}

/// The reason frames or lines found in a raw byte stream, decoded by the endpoint's own protocol.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Decoded {
    /// The codes of the reasons in order of arrival.
    pub reasons: Vec<String>,
    /// How many complete frames or lines followed the last reason.
    pub after_last_reason: usize,
    /// Bytes at the end that were not a complete frame or line.
    pub partial_tail: usize,
}

/// What the typed API of the side under test reported (when the scenario has a typed client).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Typed {
    /// The end carries no said reason (`Closure::Transport` once M1 lands; today every `IpcError::Closed`).
    pub transport_only: bool,
    /// The call ended as `Remote(cancelled)`.
    pub cancelled: bool,
}

/// What the harness saw in one scenario.
#[derive(Debug, Clone, Default)]
pub struct Observed {
    /// What the raw client read and how it ended.
    pub raw: Option<RawEnd>,
    /// The raw bytes decoded by the endpoint's protocol.
    pub decoded: Decoded,
    /// The typed client's result.
    pub typed: Option<Typed>,
    /// The lines the endpoint logged during the scenario (the product's log, printed when a rig fails).
    pub log: Vec<String>,
    /// The scenario did not finish within its guard.
    pub hung: bool,
    /// What the rig saw of each precondition (ADR 0122 §3). A declared precondition with no entry is not measured.
    pub evidence: Vec<(Precondition, Evidence)>,
}

impl Observed {
    /// The evidence for `p`: the rig's, or not measured when it recorded none.
    pub fn evidence_of(&self, p: Precondition) -> Evidence {
        self.evidence.iter().find(|(q, _)| *q == p).map_or_else(
            || Evidence::NotMeasured("the rig recorded no evidence".into()),
            |(_, e)| e.clone(),
        )
    }
}

/// How a reason is expected.
#[derive(Debug, Clone)]
pub enum ReasonRule {
    /// One of these codes must arrive, last.
    OneOf(Vec<String>),
    /// A reason may arrive (the peer may not be reading), but if the stream carries one it must be last.
    Optional,
}

/// What a scenario expects to have happened.
#[derive(Debug, Clone)]
pub struct Expect {
    /// The reason rule.
    pub reason: ReasonRule,
    /// The endpoint is expected to log an end line (ADR 0072 §6).
    pub end_line: bool,
    /// How many end lines the scenario's connections make: one per connection the rig opened and that ended in the window
    /// (default 1). More or fewer is [`Fault::EndLineCount`]: a connection must end exactly once.
    pub ends: usize,
    /// The preconditions the scenario depends on. A rig lists only its own additions ([`Expect::with_precondition`]);
    /// [`conclude`] adds the scenario's defaults ([`Scenario::default_preconditions`]) and removes what the register exempts,
    /// so [`judge`] sees the declared list.
    pub preconditions: Vec<Precondition>,
}

impl Expect {
    /// A reason with one of `codes` is expected, and the end line.
    pub fn reason(codes: &[&str]) -> Expect {
        Expect {
            reason: ReasonRule::OneOf(codes.iter().map(|c| (*c).to_string()).collect()),
            end_line: true,
            ends: 1,
            preconditions: Vec::new(),
        }
    }

    /// An optional reason, and the end line.
    pub fn optional_reason() -> Expect {
        Expect {
            reason: ReasonRule::Optional,
            end_line: true,
            ends: 1,
            preconditions: Vec::new(),
        }
    }

    /// The scenario opens more connections that end in its window (a held client, a second client): `n` end lines.
    pub fn with_ends(mut self, n: usize) -> Expect {
        self.ends = n;
        self
    }

    /// No end line is expected: a scenario with no connection to end (a client that was never accepted).
    pub fn without_end_line(mut self) -> Expect {
        self.end_line = false;
        self
    }

    /// The scenario also depends on `p` (a rig's own precondition beyond the scenario's defaults).
    pub fn with_precondition(mut self, p: Precondition) -> Expect {
        if !self.preconditions.contains(&p) {
            self.preconditions.push(p);
        }
        self
    }
}

/// Judges `observed` against `expect`: every fault found, in a fixed order.
pub fn judge(observed: &Observed, expect: &Expect) -> Vec<Fault> {
    let mut faults = Vec::new();
    if observed.hung {
        faults.push(Fault::Hang);
    }
    if let Some(raw) = &observed.raw {
        match raw.kind {
            kind if kind.is_reset() => {
                if let RawEndKind::Error(k) = kind {
                    faults.push(Fault::Reset(k));
                }
            }
            RawEndKind::TimedOut => faults.push(Fault::Unanswered),
            _ => {}
        }
        if let ReasonRule::OneOf(codes) = &expect.reason {
            match observed.decoded.reasons.last() {
                None if raw.kind != RawEndKind::TimedOut => faults.push(Fault::NoReason),
                None => {}
                Some(got) if !codes.iter().any(|c| c == got) => {
                    faults.push(Fault::WrongReason {
                        expected: codes.clone(),
                        got: got.clone(),
                    });
                }
                Some(_) => {}
            }
        }
        if !observed.decoded.reasons.is_empty() && observed.decoded.after_last_reason > 0 {
            faults.push(Fault::ReasonNotLast);
        }
    }
    if let Some(typed) = observed.typed {
        if typed.cancelled {
            faults.push(Fault::CancelledAfterOwnerClose);
        }
        if typed.transport_only {
            faults.push(Fault::TypedTransport);
        }
    }
    // Input queued when refused: the reset explains the missing reason (it may have discarded it), so only the reset is
    // reported. The judge folds wherever the precondition is declared; once the verdict blocks, [`conclude`] turns a
    // declared precondition without held evidence into a rig failure first, so the fold then applies exactly when it held.
    // An exempt scenario (its client writes nothing) keeps `no-reason`.
    if expect
        .preconditions
        .contains(&Precondition::InputQueuedWhenRefused)
        && faults.contains(&Fault::NoReason)
    {
        faults.retain(|f| *f != Fault::NoReason);
        if !faults.iter().any(|f| matches!(f, Fault::Reset(_))) {
            faults.push(Fault::Reset(std::io::ErrorKind::ConnectionReset));
        }
    }
    if expect.end_line {
        let lines = log::end_lines(&observed.log);
        if lines.is_empty() {
            faults.push(Fault::NoEndLine);
        } else if lines.len() != expect.ends {
            faults.push(Fault::EndLineCount {
                expected: expect.ends,
                got: lines.len(),
            });
        }
        let mut ids: Vec<&str> = Vec::new();
        for line in &lines {
            let id = log::field(line, "id").unwrap_or("");
            if ids.contains(&id) {
                faults.push(Fault::DuplicateEndId(id.to_string()));
            }
            ids.push(id);
        }
        for line in lines {
            if line.contains("DroppedWithoutVerdict") {
                faults.push(Fault::DroppedWithoutVerdict);
            }
            match log::field(line, "drain") {
                Some("eof") => {}
                Some(other) => faults.push(Fault::DrainNotEof(other.to_string())),
                None => faults.push(Fault::DrainNotEof(String::new())),
            }
        }
    }
    faults
}

/// The result of one scenario against one endpoint.
#[derive(Debug, Clone)]
pub enum Outcome {
    /// The scenario does not apply to this endpoint; the register (`[[not_applicable]]`) says why. It was not run.
    NotApplicable(String),
    /// The rig itself failed (an endpoint that did not start, a client that could not connect, a precondition that did not
    /// hold): the test is red, never a quiet "not applicable".
    RigFailure(RigFailure),
    /// It ran; these are the faults found (none: the ending is right).
    Ran(Vec<Fault>),
}

/// Why a rig failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RigFailure {
    /// The rig could not drive the scenario.
    Drive(String),
    /// A declared precondition did not hold or was not measured: the scenario's faults say nothing about the endpoint.
    Precondition {
        /// The precondition.
        which: Precondition,
        /// What the rig saw (never [`Evidence::Held`]).
        evidence: Evidence,
    },
}

impl fmt::Display for RigFailure {
    /// The drive error, or `precondition <name> not met: <detail>` (or `not measured: <detail>`).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RigFailure::Drive(why) => f.write_str(why),
            RigFailure::Precondition { which, evidence } => {
                write!(f, "precondition {which} {evidence}")
            }
        }
    }
}

/// One scenario's report.
#[derive(Debug, Clone)]
pub struct Report {
    /// The endpoint's id in `docs/ipc-endpoints.toml`.
    pub endpoint: String,
    /// The scenario.
    pub scenario: Scenario,
    /// What happened.
    pub outcome: Outcome,
    /// The endpoint's log of the scenario, printed when the rig fails.
    pub log: Vec<String>,
    /// The report-only precondition warnings of the scenario (ADR 0122 §6), one line each.
    pub warnings: Vec<String>,
}

impl Report {
    /// The faults of a scenario that ran (empty when it did not run).
    pub fn faults(&self) -> &[Fault] {
        match &self.outcome {
            Outcome::Ran(f) => f,
            Outcome::NotApplicable(_) | Outcome::RigFailure(_) => &[],
        }
    }

    /// A one-line summary: `endpoint scenario: ok | faults | n/a (why)`.
    pub fn summary(&self) -> String {
        match &self.outcome {
            Outcome::NotApplicable(why) => format!(
                "{} {}: not applicable ({why})",
                self.endpoint, self.scenario
            ),
            Outcome::RigFailure(why) => {
                format!("{} {}: RIG FAILURE ({why})", self.endpoint, self.scenario)
            }
            Outcome::Ran(f) if f.is_empty() => format!("{} {}: ok", self.endpoint, self.scenario),
            Outcome::Ran(f) => {
                format!(
                    "{} {}: {}",
                    self.endpoint,
                    self.scenario,
                    f.iter().map(Fault::kind).collect::<Vec<_>>().join(", ")
                )
            }
        }
    }
}

/// A failure of the rig, not a finding about the endpoint.
pub type RigError = String;

/// Runs `run` for every scenario of [`Scenario::ALL`] that the register does not declare not applicable to `endpoint`
/// (`applicability`), and collects the reports ([`conclude`], with [`PRECONDITION_VERDICT`]). A scenario the register declares
/// not applicable is not run; one that `run` cannot drive returns a [`RigError`], which becomes [`Outcome::RigFailure`] and
/// fails [`ratchet::Ratchet::check`].
pub fn run_all<E: std::fmt::Display>(
    endpoint: &str,
    applicability: &applicability::Applicability,
    mut run: impl FnMut(Scenario) -> Result<(Observed, Expect), E>,
) -> Vec<Report> {
    Scenario::ALL
        .iter()
        .map(|&scenario| {
            if let Some(why) = applicability.reason(endpoint, scenario) {
                return Report {
                    endpoint: endpoint.to_string(),
                    scenario,
                    outcome: Outcome::NotApplicable(why),
                    log: Vec::new(),
                    warnings: Vec::new(),
                };
            }
            conclude(
                endpoint,
                scenario,
                applicability,
                PRECONDITION_VERDICT,
                run(scenario),
            )
        })
        .collect()
}

/// The report of one scenario that ran (`ran`): its declared preconditions are the scenario's defaults plus the rig's own,
/// less the register's exemptions for `endpoint`. A declared precondition without held evidence is, under `verdict`, a
/// warning (the scenario is then judged as before) or the rig's failure (the scenario is then not judged).
pub fn conclude<E: std::fmt::Display>(
    endpoint: &str,
    scenario: Scenario,
    applicability: &applicability::Applicability,
    verdict: PreconditionVerdict,
    ran: Result<(Observed, Expect), E>,
) -> Report {
    let report = |outcome, log, warnings| Report {
        endpoint: endpoint.to_string(),
        scenario,
        outcome,
        log,
        warnings,
    };
    let (observed, mut expect) = match ran {
        Err(why) => {
            return report(
                Outcome::RigFailure(RigFailure::Drive(why.to_string())),
                Vec::new(),
                Vec::new(),
            );
        }
        Ok(r) => r,
    };
    let mut declared: Vec<Precondition> = scenario
        .default_preconditions()
        .iter()
        .copied()
        .filter(|p| {
            applicability
                .exempt_reason(endpoint, scenario, *p)
                .is_none()
        })
        .collect();
    for p in &expect.preconditions {
        if !declared.contains(p) {
            declared.push(*p);
        }
    }
    expect.preconditions = declared;
    let unmet: Vec<(Precondition, Evidence)> = expect
        .preconditions
        .iter()
        .map(|p| (*p, observed.evidence_of(*p)))
        .filter(|(_, e)| !e.is_held())
        .collect();
    if verdict == PreconditionVerdict::Blocking
        && let Some((which, evidence)) = unmet.first().cloned()
    {
        return report(
            Outcome::RigFailure(RigFailure::Precondition { which, evidence }),
            observed.log,
            Vec::new(),
        );
    }
    let warnings: Vec<String> = unmet
        .iter()
        .map(|(p, e)| {
            format!(
                "warning: {endpoint} {scenario}: precondition {p} {e} (report-only as {PRECONDITION_GATE_ID} until ADR 0122 WP-5; the scenario is judged and ratcheted as before)"
            )
        })
        .collect();
    for w in &warnings {
        eprintln!("{w}");
    }
    let faults = judge(&observed, &expect);
    report(Outcome::Ran(faults), observed.log, warnings)
}

/// The text a rig prints when a check fails: the summaries and, for every scenario with faults, the endpoint's log.
pub fn failure_text(reports: &[Report]) -> String {
    let mut out = String::new();
    for r in reports {
        out.push_str(&r.summary());
        out.push('\n');
        for w in &r.warnings {
            out.push_str("    ");
            out.push_str(w);
            out.push('\n');
        }
        if !r.faults().is_empty() {
            for l in &r.log {
                out.push_str("    | ");
                out.push_str(l);
                out.push('\n');
            }
        }
    }
    out
}

//! The firewall view (ADR 0031 section 4, read-only): the agent's own readers (Windows Defender Firewall through COM, the macOS
//! Application Firewall through `socketfilterfw`) and, for the sources only the helper can read (`pf`, `nft`), the helper's
//! answer through the seam ([`crate::helper_first`]; WP-FW-a), else a source that says why and what to do. Every source says who
//! read it (`via`), and the **agent** sets that, never the reader: a reply cannot claim to have been read by the helper. Rule
//! addresses are shown, never logged. A read is kept for a few seconds so a page refresh and the first open do not read twice.
#![cfg_attr(
    not(test),
    deny(clippy::let_underscore_must_use, clippy::let_underscore_future, clippy::let_underscore_untyped)
)]

use crate::helper_first::{HelperCalls, HelperFirst, HelperPort, HelperReading, OffPort, ReadClass};
use crate::helper_link::CallError;
use crate::keeps::{Keeps, Turn};
use dyno_core::firewall::{FirewallReader, FirewallSource, FirewallView, RuleSource};
use dyno_core::helper::HelperHost;
use dyno_core::helper_policy::RequestKind;
use dyno_core::metrics::Reading;
use dyno_core::ports::PlatformError;
use dyno_core::protocol::{AgentError, ErrorCode};
use dyno_core::read_at::{ReadAt, Wants};
use dyno_core::read_via::ReadVia;
use dyno_platform::runner::ToolRunner;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long a read is reused.
const REUSE: Duration = Duration::from_secs(5);
/// The longest a request waits for a read; a slower read goes on in the background and the next request gets its result.
const WAIT: Duration = Duration::from_secs(2);

/// A rule source only the helper can read (`pf` needs root, `nft` needs `CAP_NET_ADMIN`): the seam reading.
pub struct HelperFirewall {
    source: RuleSource,
}

impl HelperFirewall {
    /// The reading of `source`.
    pub fn new(source: RuleSource) -> HelperFirewall {
        HelperFirewall { source }
    }
}

impl HelperReading for HelperFirewall {
    type Value = FirewallSource;
    const KINDS: &'static [RequestKind] = &[RequestKind::Firewall];

    fn name(&self) -> &'static str {
        "firewall rules"
    }

    /// Reading a firewall is a slow kind with its own time limit, read on the firewall worker, not per tick.
    fn class(&self) -> ReadClass {
        ReadClass::Bulk
    }

    fn via_helper(&self, calls: &dyn HelperCalls) -> Result<FirewallSource, CallError> {
        calls.firewall()
    }

    fn local(&mut self) -> Reading<FirewallSource> {
        let which = match self.source {
            RuleSource::Pf => "the pf firewall",
            RuleSource::Nftables => "the nftables firewall",
            _ => "this firewall",
        };
        Reading::Unavailable(format!("the rules of {which} can be read only by an administrator"))
    }
}

/// A port that several sources share.
struct SharedHelper(Arc<dyn HelperPort>);

impl HelperPort for SharedHelper {
    fn availability(&self) -> crate::helper_first::Availability {
        self.0.availability()
    }
    fn epoch(&self) -> u64 {
        self.0.epoch()
    }
    fn now(&self) -> Duration {
        self.0.now()
    }
    fn calls(&self, class: ReadClass) -> Option<Arc<dyn HelperCalls>> {
        self.0.calls(class)
    }
}

/// The sources only the helper reads, each over the seam.
type HelperSources = Vec<(RuleSource, HelperFirst<HelperFirewall>)>;

fn helper_sources_over(sources: &[RuleSource], port: &Arc<dyn HelperPort>) -> HelperSources {
    sources
        .iter()
        .map(|s| (*s, HelperFirst::new(HelperFirewall::new(*s), Box::new(SharedHelper(port.clone())))))
        .collect()
}

/// The readers that run on this computer, for the `host` it is (none for a host that is not this computer: no real machine is read).
#[allow(unused_variables)]
fn local_readers(host: HelperHost, clock: Arc<dyn paddock_jobs::time::Clock>) -> Readers {
    #[cfg(windows)]
    if host == HelperHost::Windows {
        return vec![(
            RuleSource::WindowsFirewall,
            Box::new(dyno_platform::windows_firewall::WindowsFirewallReader::new(
                dyno_platform::windows::firewall_com::ComFirewall,
                Box::new(dyno_platform::windows::indirect::ShellIndirect),
                clock,
            )),
        )];
    }
    #[cfg(target_os = "macos")]
    if host == HelperHost::Macos {
        return vec![(
            RuleSource::ApplicationFirewall,
            Box::new(dyno_platform::firewall_readers::AlfReader::new(
                Box::new(dyno_platform::runner::SystemRunner),
                clock,
            )),
        )];
    }
    Vec::new()
}

/// What an agent has instead that works in a folder of its own, for a test or while Dyno is built: such an agent runs no program of this
/// computer and asks it nothing (ER-14). The page says so, and doesn't take it for a computer without a firewall.
struct NotAsked;

impl FirewallReader for NotAsked {
    fn read(&self) -> Result<FirewallSource, PlatformError> {
        Err(PlatformError::Unsupported(
            "This agent works in a folder of its own, so it doesn't read the firewall of this computer.".into(),
        ))
    }
}

fn not_asked(host: HelperHost) -> Readers {
    let source = match host {
        HelperHost::Windows => RuleSource::WindowsFirewall,
        HelperHost::Macos => RuleSource::ApplicationFirewall,
        HelperHost::Linux => return Vec::new(),
    };
    vec![(source, Box::new(NotAsked))]
}

/// A source as the agent presents it: **who read it is set here**, whatever the reader put in the field.
fn presented(mut source: FirewallSource, via: ReadVia) -> FirewallSource {
    source.via = via;
    source
}

impl crate::keeps::Readers for FirewallView {
    fn readers(&self) -> Vec<&ReadVia> {
        self.sources.iter().map(|source| &source.via).collect()
    }
}

/// What reads a firewall on this computer, each with the name of what it reads.
pub type Readers = Vec<(RuleSource, Box<dyn FirewallReader>)>;

struct Inner {
    os: HelperHost,
    /// Asks on Linux who writes the rules, also while the helper is off. `None`: this computer is not asked.
    tools: Option<Box<dyn ToolRunner>>,
    readers: Mutex<Readers>,
    helper_sources: Mutex<HelperSources>,
    /// Whether there are sources only the helper reads: set when they are made and by [`FirewallCentre::bind_helper`], so
    /// [`Inner::epoch`] never waits for `helper_sources`, which a running read holds for its whole length (Dyno ADR 0034).
    has_helper_sources: std::sync::atomic::AtomicBool,
    /// The helper the sources over the seam ask; [`FirewallCentre::bind_helper`] replaces the "no helper" one it starts with.
    helper_port: Mutex<Arc<dyn HelperPort>>,
    kept: Keeps<FirewallView>,
}

/// The agent's readers and the last view. The readers run through the one tool runner (a timeout and bounded output each) on a
/// worker thread, so a slow one (hundreds of Windows rules) never holds up a request for more than [`WAIT`].
pub struct FirewallCentre {
    inner: Arc<Inner>,
    wait: Mutex<Duration>,
}

impl Inner {
    /// The helper's epoch (it moves when the helper is turned on or off, repaired or updated, or readiness flips).
    fn epoch(&self) -> u64 {
        if !self.has_helper_sources.load(std::sync::atomic::Ordering::SeqCst) {
            return 0;
        }
        let port = self.helper_port.lock().unwrap_or_else(PoisonError::into_inner).clone();
        // The reading refreshes the port's epoch as a side effect; what it says is not needed here, only that it ran.
        let availability = port.availability();
        log::trace!(availability:? = availability; "firewall: availability read for the epoch");
        port.epoch()
    }

    /// Reads every reader. A reader that fails becomes a source that says why, so one broken reader never hides the others.
    fn read_all(&self, wants: Wants) -> Result<FirewallView, AgentError> {
        let mut sources = Vec::new();
        for (source, reader) in self.readers.lock().unwrap_or_else(PoisonError::into_inner).iter() {
            let started = Instant::now();
            match reader.read() {
                Ok(s) => sources.push(presented(s, ReadVia::Local)),
                Err(e) => {
                    log::warn!(target: "dyno::firewall", "reader failed: ms={}", started.elapsed().as_millis());
                    let why = e.to_string();
                    sources.push(presented(FirewallSource::not_read(*source, &why), ReadVia::unavailable(&why)));
                }
            }
        }
        for (source, first) in self.helper_sources.lock().unwrap_or_else(PoisonError::into_inner).iter_mut() {
            // A person wants to know it now, so a helper that was left alone after a failure is asked too.
            if wants == Wants::Anew {
                first.retry_now();
            }
            let got = first.read();
            match got.value {
                Reading::Available(s) => sources.push(presented(s, ReadVia::Helper)),
                Reading::Unavailable(why) => {
                    sources.push(presented(FirewallSource::not_read(*source, &why), got.via));
                }
            }
        }
        if let Some(tools) = &self.tools {
            for of in sources.iter_mut().filter(|s| s.source == RuleSource::Nftables) {
                of.note = dyno_platform::firewall_readers::who_runs(tools.as_ref());
            }
        }
        if sources.is_empty() {
            return Err(AgentError::new(
                ErrorCode::Unsupported,
                "There is no firewall to read on this system.",
            ));
        }
        Ok(FirewallView { os: self.os, sources })
    }
}

impl FirewallCentre {
    /// The readers for `host`. The helper's sources (`pf`, `nft`) are chosen by `host`, not by what this program was built for, so
    /// a test agent for another system wires what that system's agent would; the readers that run on this computer exist only
    /// for the host that is this computer's. The sources only the helper reads say it is off until
    /// [`bind_helper`](Self::bind_helper) gives them the helper (the platform is built before the agent's `Shared` exists).
    /// `own_folder`: this agent works in the real data folder. Only then is this computer asked.
    pub fn for_host(host: HelperHost, own_folder: bool, clock: Arc<dyn paddock_jobs::time::Clock>) -> FirewallCentre {
        let helper_sources = match host {
            HelperHost::Windows => vec![],
            HelperHost::Macos => vec![RuleSource::Pf],
            HelperHost::Linux => vec![RuleSource::Nftables],
        };
        let readers = if own_folder { local_readers(host, clock) } else { not_asked(host) };
        let asked = own_folder && cfg!(target_os = "linux") && host == HelperHost::Linux;
        let tools = asked.then(|| Box::new(dyno_platform::runner::SystemRunner) as Box<dyn ToolRunner>);
        FirewallCentre::with(host, readers, helper_sources, dyno_core::limits::at_most(WAIT), tools)
    }

    /// Readers given (tests); the helper is off until bound.
    pub fn new(os: HelperHost, readers: Readers, helper_sources: Vec<RuleSource>) -> FirewallCentre {
        FirewallCentre::with_wait(os, readers, helper_sources, dyno_core::limits::at_most(WAIT))
    }

    /// Gives the sources only the helper reads the helper to ask (composition, once the agent exists). The kept view is dropped.
    pub fn bind_helper(&self, port: Arc<dyn HelperPort>) {
        let sources: Vec<RuleSource> = self
            .inner
            .helper_sources
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(s, _)| *s)
            .collect();
        *self.inner.helper_sources.lock().unwrap_or_else(PoisonError::into_inner) = helper_sources_over(&sources, &port);
        self.inner
            .has_helper_sources
            .store(!sources.is_empty(), std::sync::atomic::Ordering::SeqCst);
        *self.inner.helper_port.lock().unwrap_or_else(PoisonError::into_inner) = port;
        self.inner.kept.forget();
    }

    /// Reads with these from now on, and drops the kept view: a test agent reads a firewall that isn't there (ER-14).
    pub fn use_readers(&self, readers: Readers) {
        *self.inner.readers.lock().unwrap_or_else(PoisonError::into_inner) = readers;
        self.inner.kept.forget();
    }

    /// Who asks from now on waits so long: for a test of what the page does when a read takes longer.
    #[cfg(any(test, feature = "test-support"))]
    pub fn wait_at_most(&self, longest: Duration) {
        *self.wait.lock().unwrap_or_else(PoisonError::into_inner) = longest;
    }

    /// As [`new`](Self::new) with a given longest wait (tests).
    pub fn with_wait(os: HelperHost, readers: Readers, helper_sources: Vec<RuleSource>, wait: Duration) -> FirewallCentre {
        FirewallCentre::with(os, readers, helper_sources, wait, None)
    }

    fn with(
        os: HelperHost,
        readers: Readers,
        helper_sources: Vec<RuleSource>,
        wait: Duration,
        tools: Option<Box<dyn ToolRunner>>,
    ) -> FirewallCentre {
        let off: Arc<dyn HelperPort> = Arc::new(OffPort);
        FirewallCentre {
            inner: Arc::new(Inner {
                os,
                tools,
                readers: Mutex::new(readers),
                has_helper_sources: std::sync::atomic::AtomicBool::new(!helper_sources.is_empty()),
                helper_sources: Mutex::new(helper_sources_over(&helper_sources, &off)),
                helper_port: Mutex::new(off),
                kept: Keeps::new(dyno_core::limits::at_most(REUSE)),
            }),
            wait: Mutex::new(wait),
        }
    }

    /// The view now, or the one read a moment ago. The read runs on its own thread; when it takes longer than the wait, the
    /// request answers `Busy` ("still reading") and the result is there for the next one.
    pub fn view(&self, wants: Wants) -> Result<ReadAt<FirewallView>, AgentError> {
        // The helper turned on, off or repaired since the kept view: it is read again (the epoch moves then).
        self.inner.kept.belongs_to(self.inner.epoch());
        let joined = match self.inner.kept.turn(wants) {
            Turn::Have(kept) => return kept,
            Turn::Join(joined) => joined,
            Turn::Read(mine) => {
                let (joined, inner) = (mine.joined(), self.inner.clone());
                std::thread::Builder::new()
                    .name("dyno-firewall".into())
                    .spawn(move || {
                        let started = Instant::now();
                        let read = inner.read_all(wants);
                        log::info!(target: "dyno::firewall", "read done: ms={} ok={}", started.elapsed().as_millis(), read.is_ok());
                        // Whoever waits for it gets it, also why there is none.
                        drop(mine.ends(read));
                    })
                    .map_err(|e| {
                        AgentError::new(
                            ErrorCode::Internal,
                            format!("The firewall could not be read: Dyno got no thread ({e})."),
                        )
                    })?;
                joined
            }
        };
        let longest = *self.wait.lock().unwrap_or_else(PoisonError::into_inner);
        joined.waits(longest).unwrap_or_else(|| {
            Err(AgentError::new(
                ErrorCode::Busy,
                "Still reading the firewall. Try again in a moment.",
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Wants::{Anew, WhatIsKept};

    use crate::helper_first::testkit::{centre, Mode, Net};
    use crate::helper_first::CentrePort;
    use crate::helper_link::TransportError;
    use dyno_core::helper_wire::HelperReply;
    use dyno_core::ports::PlatformError;

    struct Ok1;
    impl FirewallReader for Ok1 {
        fn read(&self) -> Result<FirewallSource, PlatformError> {
            Ok(FirewallSource::new(RuleSource::ApplicationFirewall))
        }
    }
    struct Bad;
    impl FirewallReader for Bad {
        fn read(&self) -> Result<FirewallSource, PlatformError> {
            Err(PlatformError::Failed("socketfilterfw failed (exit 1).".into()))
        }
    }

    #[test]
    fn a_failing_reader_does_not_hide_the_rest_and_a_helper_source_without_the_helper_says_what_to_do() {
        let c = FirewallCentre::new(
            HelperHost::Macos,
            vec![
                (RuleSource::ApplicationFirewall, Box::new(Ok1)),
                (RuleSource::WindowsFirewall, Box::new(Bad)),
            ],
            vec![RuleSource::Pf],
        );
        let v = c.view(WhatIsKept).unwrap().into_value();
        assert_eq!(v.sources.len(), 3);
        assert_eq!((v.sources[0].note.as_deref(), &v.sources[0].via), (None, &ReadVia::Local));
        assert!(v.sources[1].rules.unavailable_reason().unwrap().contains("failed"));
        assert!(matches!(v.sources[1].via, ReadVia::Unavailable { .. }));
        let pf = &v.sources[2];
        assert_eq!(pf.source, RuleSource::Pf);
        assert!(pf.rules.unavailable_reason().unwrap().contains("pf firewall"), "{:?}", pf.rules);
        assert!(
            matches!(&pf.via, ReadVia::NeedsHelper { reason, .. } if reason.contains("pf firewall")),
            "{:?}",
            pf.via
        );
    }

    fn bound(up: bool, script: Vec<Result<HelperReply, TransportError>>) -> (FirewallCentre, Arc<Net>, paddock_jobs::time::FakeClock) {
        let (net, clock) = (Net::new(up, script), paddock_jobs::time::FakeClock::new());
        let c = FirewallCentre::new(HelperHost::Linux, vec![], vec![RuleSource::Nftables]);
        c.bind_helper(Arc::new(CentrePort(centre(&net, &clock))));
        (c, net, clock)
    }

    fn nft(rules: usize) -> FirewallSource {
        FirewallSource::new(RuleSource::Nftables).with_rules(
            (0..rules)
                .map(|i| dyno_core::firewall::FirewallRule {
                    ports: Reading::Available(Some("22".into())),
                    ..dyno_core::firewall::FirewallRule::new(
                        RuleSource::Nftables,
                        format!("rule {i}"),
                        dyno_core::firewall::RuleDirection::In,
                        dyno_core::firewall::RuleAction::Allow,
                    )
                })
                .collect(),
        )
    }

    #[test]
    fn a_ready_helper_gives_the_rules_and_the_agent_says_so() {
        let (c, _, _) = bound(true, vec![Ok(HelperReply::Firewall(Box::new(nft(2))))]);
        let view = c.view(WhatIsKept).unwrap();
        let s = &view.value().sources[0];
        assert_eq!((s.rules.value().map(Vec::len), &s.via), (Some(2), &ReadVia::Helper));
    }

    #[test]
    fn the_agent_always_overwrites_via() {
        // The helper's reply claims it was not read by the helper; a local reader claims it was. Neither is believed.
        let lie = |via| HelperReply::Firewall(Box::new(nft(1).with_via(via)));
        let (c, _, _) = bound(true, vec![Ok(lie(ReadVia::Local))]);
        assert_eq!(
            c.view(WhatIsKept).unwrap().value().sources[0].via,
            ReadVia::Helper,
            "what the helper answered was read by the helper"
        );
        struct Claims;
        impl FirewallReader for Claims {
            fn read(&self) -> Result<FirewallSource, PlatformError> {
                Ok(FirewallSource::new(RuleSource::ApplicationFirewall).with_via(ReadVia::Helper))
            }
        }
        let c = FirewallCentre::new(HelperHost::Macos, vec![(RuleSource::ApplicationFirewall, Box::new(Claims))], vec![]);
        assert_eq!(
            c.view(WhatIsKept).unwrap().value().sources[0].via,
            ReadVia::Local,
            "a reader of this computer was read locally"
        );
    }

    #[test]
    fn a_caller_who_may_only_count_gets_the_counts_and_the_helper_is_still_the_reader() {
        let (c, _, _) = bound(true, vec![Ok(HelperReply::Firewall(Box::new(nft(12).counts_only())))]);
        let view = c.view(WhatIsKept).unwrap();
        let s = &view.value().sources[0];
        assert_eq!(
            (&s.rule_count, s.rules.value(), &s.via),
            (&Reading::Available(12), None, &ReadVia::Helper)
        );
    }

    #[test]
    fn a_helper_that_cannot_read_gives_the_reason_not_rules() {
        let refused = Err(TransportError::Remote {
            code: "unsupported".into(),
            message: "nftables is not installed".into(),
        });
        let (c, _, _) = bound(true, vec![refused]);
        let view = c.view(WhatIsKept).unwrap();
        let s = &view.value().sources[0];
        assert_ne!(s.via, ReadVia::Helper);
        for why in [s.rules.unavailable_reason(), s.rule_count.unavailable_reason()] {
            assert!(why.unwrap().contains("nftables is not installed"), "{why:?}");
        }
    }

    /// After a failure the helper is left alone for a while. A person who reads again doesn't wait for that.
    #[test]
    fn read_again_asks_a_helper_that_was_left_alone() {
        for (wants, wanted) in [(WhatIsKept, 0), (Anew, 3)] {
            let (c, _, _) = bound(
                true,
                vec![
                    Err(TransportError::Silent("late".into())),
                    Ok(HelperReply::Firewall(Box::new(nft(3)))),
                ],
            );
            let late = c.view(WhatIsKept).unwrap().into_value();
            assert!(late.sources[0].via.asks_to_retry(), "{:?}", late.sources[0].via);
            let view = c.view(wants).unwrap().into_value();
            assert_eq!(view.sources[0].rules.value().map_or(0, Vec::len), wanted, "{wants:?}");
        }
    }

    #[test]
    fn turning_the_helper_on_makes_the_next_view_read_again_inside_the_reuse_window() {
        let (c, net, clock) = bound(false, vec![Ok(HelperReply::Firewall(Box::new(nft(3))))]);
        assert!(
            matches!(c.view(WhatIsKept).unwrap().value().sources[0].via, ReadVia::NeedsHelper { .. }),
            "the helper is not there yet"
        );
        net.set(Mode::Up);
        // The kept view is younger than the reuse time, but the helper's standing changed: Ready now.
        clock.advance(Duration::from_secs(6));
        let v = c.view(WhatIsKept).unwrap().into_value();
        assert_eq!(
            (&v.sources[0].via, v.sources[0].rules.value().map(Vec::len)),
            (&ReadVia::Helper, Some(3))
        );
    }

    /// Dyno ADR 0034 (P2-7): a read holds the helper sources for its whole length; a second `view()` must still answer inside its wait
    /// (`Busy`), not wait for that read to end before it asks the helper's epoch.
    #[test]
    fn a_view_asked_while_a_read_holds_the_helper_sources_still_answers_within_its_bound() {
        // clock: expires — the read, which is held
        let c = FirewallCentre::with_wait(HelperHost::Linux, vec![], vec![RuleSource::Nftables], Duration::from_millis(100));
        let held = c.inner.helper_sources.lock().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| {
                let _ = tx.send(c.view(WhatIsKept));
            });
            // A view that waits for the held lock does not answer at all.
            let answered = rx.recv_timeout(paddock_testkit::HANG_GUARD);
            drop(held);
            let e = answered.expect("view() answered within its bound").unwrap_err();
            assert_eq!(e.code, ErrorCode::Busy);
        });
    }

    /// Also while the helper is off: then it is the only thing that is known.
    #[test]
    fn who_runs_the_firewall_of_linux_is_said_without_the_helper() {
        struct Runs;
        impl ToolRunner for Runs {
            fn run_tool(&self, _: &dyno_platform::runner::Tool, _: Duration) -> Result<dyno_platform::runner::ToolOutput, PlatformError> {
                Ok(dyno_platform::runner::ToolOutput {
                    ok: true,
                    stdout: "running".into(),
                    error: String::new(),
                })
            }
        }
        let said = |host, source, tools| {
            let v = FirewallCentre::with(host, vec![], vec![source], paddock_testkit::HANG_GUARD, tools)
                .view(WhatIsKept)
                .unwrap();
            v.into_value().sources[0].note.clone()
        };
        let runs = || Some(Box::new(Runs) as Box<dyn ToolRunner>);
        assert_eq!(
            said(HelperHost::Linux, RuleSource::Nftables, runs()).as_deref(),
            Some("firewalld runs this firewall.")
        );
        assert_eq!(said(HelperHost::Linux, RuleSource::Nftables, None), None);
        assert_eq!(said(HelperHost::Macos, RuleSource::Pf, runs()), None);
    }

    /// Otherwise every test that opens the page would start the system's tool.
    #[test]
    fn an_agent_in_a_folder_of_its_own_asks_no_real_firewall() {
        for (host, source) in [
            (HelperHost::Windows, RuleSource::WindowsFirewall),
            (HelperHost::Macos, RuleSource::ApplicationFirewall),
        ] {
            let view = FirewallCentre::for_host(host, false, Arc::new(paddock_jobs::time::SystemClock))
                .view(WhatIsKept)
                .unwrap()
                .into_value();
            let first = &view.sources[0];
            assert_eq!((first.source, first.states.len(), first.rules.value()), (source, 0, None));
            assert!(
                matches!(&first.via, ReadVia::Unavailable { reason, .. } if reason.contains("a folder of its own")),
                "{first:?}"
            );
        }
    }

    #[test]
    fn no_reader_and_no_helper_source_is_an_unsupported_system() {
        let e = FirewallCentre::new(HelperHost::Linux, vec![], vec![]).view(WhatIsKept).unwrap_err();
        assert_eq!(e.code, ErrorCode::Unsupported);
    }

    #[test]
    fn a_read_is_reused_for_a_moment() {
        use std::sync::atomic::{AtomicU32, Ordering};
        struct Count(Arc<AtomicU32>);
        impl FirewallReader for Count {
            fn read(&self) -> Result<FirewallSource, PlatformError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(FirewallSource::new(RuleSource::ApplicationFirewall))
            }
        }
        let n = Arc::new(AtomicU32::new(0));
        let c = FirewallCentre::new(
            HelperHost::Macos,
            vec![(RuleSource::ApplicationFirewall, Box::new(Count(n.clone())))],
            vec![],
        );
        c.view(WhatIsKept).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(6));
        c.view(WhatIsKept).unwrap();
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_slow_read_answers_busy_in_time_and_its_result_is_there_for_the_next_request() {
        struct Gate(std::sync::Mutex<std::sync::mpsc::Receiver<()>>);
        impl FirewallReader for Gate {
            fn read(&self) -> Result<FirewallSource, PlatformError> {
                let _ = self.0.lock().unwrap().recv();
                Ok(FirewallSource::new(RuleSource::WindowsFirewall))
            }
        }
        for first in [WhatIsKept, Anew] {
            let (go, wait_for) = std::sync::mpsc::channel();
            let c = FirewallCentre::with_wait(
                HelperHost::Windows,
                vec![(RuleSource::WindowsFirewall, Box::new(Gate(std::sync::Mutex::new(wait_for))))],
                vec![],
                // clock: expires — the read, which is held
                Duration::from_millis(30),
            );
            assert_eq!(c.view(first).unwrap_err().code, ErrorCode::Busy);
            assert_eq!(
                c.view(Anew).unwrap_err().code,
                ErrorCode::Busy,
                "a second request does not start a second read"
            );
            go.send(()).unwrap();
            // No second `go`: another read would never end.
            let got = paddock_testkit::wait_for("the finished read", || c.view(Anew).ok());
            assert_eq!(got.value().sources[0].source, RuleSource::WindowsFirewall);
        }
    }
}

//! Open ports and connections: reads the OS socket table (cached for a moment, so a polling page costs nothing extra),
//! names the owners from the process table and keeps a tracker that turns new listeners and new remote hosts into
//! activity entries. Observe-only: nothing here closes a connection or touches a firewall.

use crate::agent::{lock, now, Shared};
use crate::helper_readers::holders::SocketOwnerStep;
use crate::keeps::{Keeps, Readers};
use dyno_core::activity::ActivityKind;
use dyno_core::metrics::Reading;
use dyno_core::network::{NetEvent, NetworkQuery, NetworkSnapshot, SocketRow, Tracker, TRAFFIC_IS_READ};
use dyno_core::network_names::{clean_name, parse_addresses, HostName};
use dyno_core::network_traffic::{Traffic, TrafficTracker};
use dyno_core::ports::{NetworkSockets, PlatformError, ProcessTraffic, ReverseDns};
use dyno_core::process::ProcessSample;
use dyno_core::protocol::{AgentError, ErrorCode};
use dyno_core::read_at::{Newer, ReadAt, Wants};
use dyno_core::read_via::ReadVia;
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A read newer than this is reused by the next request.
const CACHE: Duration = Duration::from_millis(1500);
/// How often the background loop looks while nobody asks, so new listeners are noticed anyway.
pub const BACKGROUND_EVERY: Duration = Duration::from_secs(30);
/// Most events written to the activity log per look (a port scan from somewhere must not flood it).
const MAX_EVENTS_PER_LOOK: usize = 5;
/// How old the traffic rates may get before a background refresh (`nettop` itself takes about five seconds).
const TRAFFIC_EVERY: Duration = Duration::from_secs(8);
/// How long a name stays cached, and how long "no name" does (a failed lookup is retried sooner).
const NAME_TTL: Duration = Duration::from_secs(10 * 60);
const NO_NAME_TTL: Duration = Duration::from_secs(2 * 60);
const FAILED_TTL: Duration = Duration::from_secs(30);
/// Most names remembered.
const MAX_NAMES: usize = 2048;
/// Lookups in flight at once, and how long one request waits for them (slow ones finish into the cache for next time).
const RESOLVE_WORKERS: usize = 8;
const RESOLVE_DEADLINE: Duration = Duration::from_secs(3);

/// Everything that can own a socket: the programs, and what the system lists beside them.
fn owners(shared: &Shared) -> Vec<ProcessSample> {
    let core = lock(&shared.core);
    core.latest.processes.iter().chain(&core.latest.no_programs).cloned().collect()
}

/// The sockets as one reading found them.
#[derive(Clone)]
struct Sockets {
    rows: Arc<Vec<SocketRow>>,
    /// Who read the owners (Linux: the helper fills those the kernel hides).
    owners_via: ReadVia,
}

impl Readers for Sockets {
    fn readers(&self) -> Vec<&ReadVia> {
        vec![&self.owners_via]
    }
}

impl Readers for Traffic {
    fn readers(&self) -> Vec<&ReadVia> {
        vec![&self.via]
    }
}

/// The name of an address, that it has none, or why it is not known.
type Name = Reading<Option<String>>;
type Names = Arc<Mutex<HashMap<IpAddr, (Instant, Name, Duration)>>>;

/// The network view.
pub struct NetCentre {
    sockets: Box<dyn NetworkSockets>,
    dns: Arc<dyn ReverseDns>,
    traffic_source: Arc<dyn ProcessTraffic>,
    seen: Mutex<Tracker>,
    kept: Keeps<Sockets>,
    /// The helper's map of hidden socket owners (Linux); none where the OS names every owner itself.
    owners: Option<Mutex<SocketOwnerStep>>,
    rates: Arc<Mutex<TrafficTracker>>,
    /// One that failed is there too, with its reason, until the next one is read.
    traffic: Keeps<Traffic>,
    /// A person has asked for the traffic, and no reading has begun since.
    traffic_wanted: Arc<AtomicBool>,
    names: Names,
}

/// The error code a failed platform read is reported with: a refusal or an unsupported system is not a bug.
fn error_code(e: &PlatformError) -> ErrorCode {
    match e {
        PlatformError::NotFound(_) => ErrorCode::NotFound,
        PlatformError::AccessDenied(_) => ErrorCode::AccessDenied,
        PlatformError::Unsupported(_) => ErrorCode::Unsupported,
        PlatformError::Timeout(_) => ErrorCode::Timeout,
        PlatformError::Failed(_) => ErrorCode::Internal,
    }
}

impl NetCentre {
    /// A centre reading through `sockets`, resolving names through `dns` and reading traffic through `traffic`.
    pub fn new(sockets: Box<dyn NetworkSockets>, dns: Arc<dyn ReverseDns>, traffic: Box<dyn ProcessTraffic>) -> NetCentre {
        NetCentre {
            sockets,
            dns,
            traffic_source: Arc::from(traffic),
            seen: Mutex::new(Tracker::new()),
            kept: Keeps::new(CACHE),
            owners: None,
            rates: Arc::new(Mutex::new(TrafficTracker::new())),
            traffic: Keeps::new(TRAFFIC_EVERY),
            traffic_wanted: Arc::default(),
            names: Arc::default(),
        }
    }

    /// The same centre with the helper filling the owners the kernel hides from this account (Linux).
    pub fn with_owners(mut self, step: SocketOwnerStep) -> NetCentre {
        self.owners = Some(Mutex::new(step));
        self
    }

    /// The rows, learned when they were read just now, with the events they imply.
    fn look(&self, processes: &[ProcessSample], wants: Wants) -> Result<(ReadAt<Sockets>, Vec<NetEvent>), AgentError> {
        let mut events = Vec::new();
        let sockets = self.kept.get(wants, |_| {
            // A person wants to know it now, so a helper that was left alone after a failure is asked too.
            if let (Wants::Anew, Some(step)) = (wants, &self.owners) {
                lock(step).retry_now();
            }
            let rows = self.sockets.sockets().map_err(|e| AgentError::new(error_code(&e), e.to_string()))?;
            let (rows, owners_via) = match &self.owners {
                Some(step) => lock(step).fill(rows, Instant::now()),
                None => (rows, ReadVia::Local),
            };
            events = lock(&self.seen).update(now(), &rows, processes);
            Ok(Sockets {
                rows: Arc::new(rows),
                owners_via,
            })
        })?;
        Ok((sockets, events))
    }

    /// Established connections per process id, for the program baseline. A refused read (a cut-down list on macOS
    /// included) is "none": the baseline then simply has no connection counts this time, and the reason goes to the
    /// agent's log, so a list the OS cut down is not mistaken for programs that have no connections.
    pub fn connection_counts(&self) -> HashMap<u32, u32> {
        let rows = match self.sockets.sockets() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("dyno-agent: no connection counts for the program baseline: {e}");
                return HashMap::new();
            }
        };
        let mut out: HashMap<u32, u32> = HashMap::new();
        for r in rows
            .iter()
            .filter(|r| r.remote.is_some() && r.state == dyno_core::network::SocketState::Established)
        {
            if let Some(pid) = r.pid {
                *out.entry(pid).or_default() += 1;
            }
        }
        out
    }

    /// The OS's cumulative bytes per process right now (a read of the traffic port; the OS tool can take seconds), for the
    /// per-app totals.
    pub fn counters(&self) -> Result<Vec<dyno_core::network_traffic::TrafficCounter>, PlatformError> {
        self.traffic_source.counters()
    }

    /// Bytes per second per program, or why there are none. The OS tool can take seconds (macOS `nettop`), so this never waits for it: it
    /// gives the last reading with its time, and a stale one is read again meanwhile.
    fn traffic(&self, wants: Wants) -> Reading<ReadAt<Traffic>> {
        if wants == Wants::Anew {
            // When one is being read already, the next one takes it.
            self.traffic_wanted.store(true, Ordering::SeqCst);
        }
        let (source, rates, wanted) = (self.traffic_source.clone(), self.rates.clone(), self.traffic_wanted.clone());
        let read = self.traffic.meanwhile("dyno-traffic", move |_| {
            if wanted.swap(false, Ordering::SeqCst) {
                source.retry_now();
            }
            Ok(read_traffic(source.as_ref(), &rates))
        });
        read.map_or_else(
            |first| {
                Reading::unavailable(match first {
                    Newer::Failed(why) => why,
                    _ => TRAFFIC_IS_READ.into(),
                })
            },
            Reading::Available,
        )
    }

    /// The page's snapshot for `query`.
    pub fn snapshot(&self, shared: &Shared, query: NetworkQuery, wants: Wants) -> Result<NetworkSnapshot, AgentError> {
        let processes = owners(shared);
        let (sockets, events) = self.look(&processes, wants)?;
        record(shared, &events);
        let snapshot = {
            let seen = lock(&self.seen);
            let geo = shared.intel.geo();
            dyno_core::network::build_with_geo(
                sockets.at(),
                &sockets.value().rows,
                &processes,
                &query.normalised(),
                &seen,
                geo.is_on().then_some(&*geo as &dyn dyno_core::geo::GeoLookup),
                Some(&|ip: &IpAddr| shared.intel.flagged_by(ip)),
            )
        };
        Ok(NetworkSnapshot {
            owners_via: sockets.into_value().owners_via,
            traffic: self.traffic(wants),
            ..snapshot
        })
    }

    /// The remote address and program name of every connected socket now, for the map: every row, before any page cap.
    pub fn remote_rows(&self, shared: &Shared) -> Result<Vec<(IpAddr, String)>, AgentError> {
        let processes = owners(shared);
        let (sockets, _) = self.look(&processes, Wants::WhatIsKept)?;
        let names: HashMap<u32, &str> = processes.iter().map(|p| (p.pid, p.name.as_str())).collect();
        Ok(sockets
            .value()
            .rows
            .iter()
            .filter_map(|r| {
                let (ip, _) = r.remote?;
                let name = r.pid.and_then(|p| names.get(&p).copied()).unwrap_or("Unknown program");
                Some((ip, name.to_string()))
            })
            .collect())
    }

    /// One background look (for the slow loop).
    pub fn tick(&self, shared: &Shared) {
        let processes = owners(shared);
        if let Ok((_, events)) = self.look(&processes, Wants::WhatIsKept) {
            record(shared, &events);
        }
    }

    /// Reverse DNS names for `addresses`, from the cache or the OS resolver. Waits at most a few seconds: addresses
    /// that did not answer in time come back without a name and finish into the cache for the next request.
    pub fn resolve(&self, addresses: &[String]) -> Result<Vec<HostName>, AgentError> {
        let ips = parse_addresses(addresses).map_err(|m| AgentError::new(ErrorCode::BadRequest, m))?;
        let mut found: HashMap<IpAddr, Name> = HashMap::new();
        let mut pending: VecDeque<IpAddr> = VecDeque::new();
        {
            let cache = lock(&self.names);
            for ip in &ips {
                match cache.get(ip) {
                    Some((at, name, ttl)) if at.elapsed() < *ttl => {
                        found.insert(*ip, name.clone());
                    }
                    _ => pending.push_back(*ip),
                }
            }
        }
        if !pending.is_empty() {
            let total = pending.len();
            let queue = Arc::new(Mutex::new(pending));
            let (tx, rx) = mpsc::channel::<(IpAddr, Name)>();
            for _ in 0..RESOLVE_WORKERS.min(total) {
                let (queue, tx, dns, names) = (queue.clone(), tx.clone(), self.dns.clone(), self.names.clone());
                std::thread::spawn(move || {
                    // Look up names: the user waits for the answer (rule 52).
                    dyno_platform::priority::set_current_thread(dyno_platform::priority::ThreadRole::Live);
                    loop {
                        let Some(ip) = lock(&queue).pop_front() else { break };
                        let (name, ttl) = match dns.lookup(ip) {
                            Ok(Some(n)) => (Reading::Available(clean_name(&n)), NAME_TTL),
                            Ok(None) => (Reading::Available(None), NO_NAME_TTL),
                            Err(e) => (Reading::unavailable(format!("The name could not be looked up: {e}")), FAILED_TTL),
                        };
                        {
                            let mut cache = lock(&names);
                            if cache.len() >= MAX_NAMES {
                                cache.clear();
                            }
                            cache.insert(ip, (Instant::now(), name.clone(), ttl));
                        }
                        let _ = tx.send((ip, name));
                    }
                });
            }
            drop(tx);
            let deadline = Instant::now() + paddock_env::hang_guard::at_most(RESOLVE_DEADLINE);
            while found.len() < ips.len() {
                let left = deadline.saturating_duration_since(Instant::now());
                match rx.recv_timeout(left) {
                    Ok((ip, name)) => {
                        found.insert(ip, name);
                    }
                    Err(_) => break,
                }
            }
        }
        Ok(addresses
            .iter()
            .map(|a| HostName {
                address: a.clone(),
                name: a
                    .trim()
                    .parse::<IpAddr>()
                    .ok()
                    .and_then(|ip| found.get(&ip).cloned())
                    .unwrap_or_else(|| Reading::unavailable("The name server has not answered yet. Try again in a moment.")),
            })
            .collect())
    }
}

/// Reads the counters once and makes the rates of them, or says why there are none.
fn read_traffic(source: &dyn ProcessTraffic, rates: &Mutex<TrafficTracker>) -> Traffic {
    let read = source.read();
    let (rows, others) = match read.answer {
        Ok(a) => (lock(rates).update(now(), &a.counters), a.others),
        Err(PlatformError::Unsupported(why)) => (Reading::Unavailable(why), None),
        Err(e) => (Reading::Unavailable(format!("Traffic per program could not be read ({e}).")), None),
    };
    Traffic {
        rows,
        via: read.via,
        others,
    }
}

/// Writes the notable events to the activity log, a few at a time, and raises an alarm for the ones the user asked to
/// be told about.
fn record(shared: &Shared, events: &[NetEvent]) {
    let t = now();
    let notable: Vec<&NetEvent> = events.iter().filter(|e| e.notable()).collect();
    if notable.is_empty() {
        return;
    }
    let mut changes = Vec::new();
    {
        let mut core = lock(&shared.core);
        for e in notable.iter().take(MAX_EVENTS_PER_LOOK) {
            let title = match e {
                NetEvent::NewListener { .. } => "New listener",
                NetEvent::NewRemoteHost { .. } => "New remote host",
            };
            core.log(t, ActivityKind::System, title.into(), e.describe());
        }
        if notable.len() > MAX_EVENTS_PER_LOOK {
            core.log(
                t,
                ActivityKind::System,
                "More network changes".into(),
                format!(
                    "{} more new listeners or hosts appeared at the same time.",
                    notable.len() - MAX_EVENTS_PER_LOOK
                ),
            );
        }
        let rules = core.settings.network_alerts;
        let core = &mut *core;
        for e in notable.iter().take(MAX_EVENTS_PER_LOOK) {
            if let Some(o) = dyno_core::network_alerts::observation(e, rules) {
                changes.extend(core.alarms.apply(&core.store, o.into_event(t)));
            }
        }
    }
    crate::sampler::push_alarm_changes(shared, changes);
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::network::{Proto, SocketState};
    use dyno_core::network_traffic::{OthersTraffic, NO_RATES_YET};
    use dyno_core::ports::PlatformError;
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::{Arc, Mutex as StdMutex};

    struct Fake(Arc<StdMutex<Result<Vec<SocketRow>, String>>>);

    impl NetworkSockets for Fake {
        fn sockets(&self) -> Result<Vec<SocketRow>, PlatformError> {
            self.0.lock().unwrap().clone().map_err(PlatformError::Failed)
        }
    }

    /// A port that always refuses with one error.
    struct Refusing(PlatformError);

    impl NetworkSockets for Refusing {
        fn sockets(&self) -> Result<Vec<SocketRow>, PlatformError> {
            Err(self.0.clone())
        }
    }

    fn listener(port: u16) -> SocketRow {
        SocketRow {
            proto: Proto::Tcp,
            local: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            local_port: port,
            remote: None,
            state: SocketState::Listen,
            pid: Some(1),
            inode: None,
        }
    }

    struct Dns(Arc<StdMutex<Vec<IpAddr>>>);

    /// The thread roles the fakes were called at.
    static ROLES: StdMutex<Vec<(&str, Option<dyno_platform::priority::ThreadRole>)>> = StdMutex::new(Vec::new());

    impl ReverseDns for Dns {
        fn lookup(&self, ip: IpAddr) -> Result<Option<String>, PlatformError> {
            ROLES.lock().unwrap().push(("dns", dyno_platform::priority::current_role()));
            self.0.lock().unwrap().push(ip);
            match ip.to_string().as_str() {
                "10.0.0.1" => Ok(Some("router.lan.".into())),
                "10.0.0.2" => Ok(None),
                "10.0.0.3" => Err(PlatformError::Failed("resolver down".into())),
                "10.0.0.4" => Ok(Some("bad name".into())),
                _ => Ok(None),
            }
        }
    }

    struct NoTraffic(Result<Vec<dyno_core::network_traffic::TrafficCounter>, PlatformError>);

    impl ProcessTraffic for NoTraffic {
        fn counters(&self) -> Result<Vec<dyno_core::network_traffic::TrafficCounter>, PlatformError> {
            ROLES.lock().unwrap().push(("traffic", dyno_platform::priority::current_role()));
            match &self.0 {
                Ok(v) => Ok(v.clone()),
                Err(PlatformError::Unsupported(m)) => Err(PlatformError::Unsupported(m.clone())),
                Err(e) => Err(PlatformError::Failed(e.to_string())),
            }
        }
    }

    fn centre(
        calls: Arc<StdMutex<Vec<IpAddr>>>,
        traffic: Result<Vec<dyno_core::network_traffic::TrafficCounter>, PlatformError>,
    ) -> NetCentre {
        NetCentre::new(
            Box::new(Fake(Arc::new(StdMutex::new(Ok(vec![]))))),
            Arc::new(Dns(calls)),
            Box::new(NoTraffic(traffic)),
        )
    }

    #[test]
    fn names_are_resolved_cleaned_cached_and_failures_do_not_poison_the_rest() {
        let calls = Arc::new(StdMutex::new(Vec::new()));
        let c = centre(calls.clone(), Ok(vec![]));
        let asked: Vec<String> = ["10.0.0.1", "10.0.0.2", "10.0.0.3", "10.0.0.4", "10.0.0.1"]
            .map(String::from)
            .to_vec();
        let out = c.resolve(&asked).unwrap();
        let names: Vec<_> = out.iter().map(|h| h.name.value().map(Option::as_deref)).collect();
        let router = Some(Some("router.lan"));
        assert_eq!(names, [router, Some(None), None, Some(None), router], "{out:?}");
        assert_eq!(
            out[2].name.unavailable_reason(),
            Some("The name could not be looked up: resolver down"),
            "a server that doesn't answer is not an address without a name"
        );
        assert_eq!(calls.lock().unwrap().len(), 4, "a repeated address is looked up once");
        c.resolve(&asked).unwrap();
        assert_eq!(calls.lock().unwrap().len(), 4, "the second request is answered from the cache");
        assert_eq!(c.resolve(&[]).unwrap(), vec![]);
    }

    #[test]
    fn a_bad_address_or_too_many_are_refused() {
        let c = centre(Arc::default(), Ok(vec![]));
        assert_eq!(c.resolve(&["nope".into()]).unwrap_err().code, ErrorCode::BadRequest);
        let many: Vec<String> = (0..65).map(|i| format!("10.1.0.{i}")).collect();
        assert_eq!(c.resolve(&many).unwrap_err().code, ErrorCode::BadRequest);
    }

    fn settled(c: &NetCentre) -> Traffic {
        assert_eq!(
            c.traffic(Wants::WhatIsKept),
            Reading::unavailable(TRAFFIC_IS_READ),
            "the first call never waits for the OS"
        );
        assert!(c.traffic.is_quiet(paddock_testkit::HANG_GUARD), "the reading of the traffic ends");
        match c.traffic(Wants::WhatIsKept) {
            Reading::Available(read) => read.into_value(),
            Reading::Unavailable(why) => panic!("{why}"),
        }
    }

    /// A traffic port that says who read the counters and what the other accounts moved (the helper's scoped answer).
    struct Sourced;
    impl ProcessTraffic for Sourced {
        fn counters(&self) -> Result<Vec<dyno_core::network_traffic::TrafficCounter>, PlatformError> {
            Ok(Vec::new())
        }
        fn read(&self) -> dyno_core::network_traffic::TrafficRead {
            dyno_core::network_traffic::TrafficRead {
                answer: Ok(dyno_core::network_traffic::TrafficAnswer {
                    counters: Vec::new(),
                    others: Some(OthersTraffic {
                        programs: 3,
                        bytes_in: 7,
                        bytes_out: 8,
                    }),
                }),
                via: ReadVia::Helper,
            }
        }
    }

    #[test]
    fn the_snapshot_carries_who_read_the_traffic_and_the_total_of_the_others() {
        let c = read_traffic(&Sourced, &Mutex::default());
        assert_eq!(c.via, ReadVia::Helper);
        assert_eq!(
            c.others,
            Some(OthersTraffic {
                programs: 3,
                bytes_in: 7,
                bytes_out: 8
            })
        );
        assert_eq!(c.rows, Reading::unavailable(NO_RATES_YET));
    }

    #[test]
    fn a_refused_read_keeps_the_reason_and_what_to_do() {
        struct Refused;
        impl ProcessTraffic for Refused {
            fn counters(&self) -> Result<Vec<dyno_core::network_traffic::TrafficCounter>, PlatformError> {
                Err(PlatformError::Unsupported(
                    "Traffic per program needs administrator rights on Windows.".into(),
                ))
            }
            fn read(&self) -> dyno_core::network_traffic::TrafficRead {
                dyno_core::network_traffic::TrafficRead {
                    answer: self
                        .counters()
                        .map(|counters| dyno_core::network_traffic::TrafficAnswer { counters, others: None }),
                    via: ReadVia::needs_admin("Traffic per program needs administrator rights on Windows."),
                }
            }
        }
        let c = read_traffic(&Refused, &Mutex::default());
        assert!(c.rows.unavailable_reason().unwrap().contains("administrator rights"));
        assert!(matches!(c.via, ReadVia::NeedsHelper { .. }));
    }

    #[test]
    fn traffic_is_read_in_the_background_and_is_a_note_when_the_os_cannot_say() {
        let says = |answer| {
            settled(&centre(Arc::default(), answer))
                .rows
                .unavailable_reason()
                .unwrap()
                .to_owned()
        };
        assert_eq!(says(Err(PlatformError::Unsupported("only on macOS".into()))), "only on macOS");
        assert!(says(Err(PlatformError::Failed("boom".into()))).contains("boom"));
        assert_eq!(says(Ok(vec![])), NO_RATES_YET, "nothing to compare with is not nothing moved");
    }

    #[test]
    fn a_read_is_cached_briefly_and_a_refusal_is_an_error() {
        let src = Arc::new(StdMutex::new(Ok(vec![listener(80)])));
        let c = NetCentre::new(
            Box::new(Fake(src.clone())),
            Arc::new(Dns(Arc::default())),
            Box::new(NoTraffic(Ok(vec![]))),
        );
        let look = |wants| c.look(&[], wants).map(|(sockets, events)| (sockets.into_value().rows, events));
        let (rows, ev) = look(Wants::WhatIsKept).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(ev.is_empty(), "the first look only learns");
        *src.lock().unwrap() = Ok(vec![listener(80), listener(81)]);
        assert_eq!(look(Wants::WhatIsKept).unwrap().0.len(), 1, "served from the cache");
        let (rows, ev) = look(Wants::Anew).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(ev.len(), 1, "port 81 is new");
        *src.lock().unwrap() = Err("denied".into());
        let e = look(Wants::Anew).unwrap_err();
        assert_eq!(e.code, ErrorCode::Internal);
        assert!(e.to_string().contains("denied"));
    }

    #[test]
    fn a_refused_or_unsupported_socket_read_keeps_its_own_error_code() {
        for (err, code) in [
            (PlatformError::AccessDenied("cut down".into()), ErrorCode::AccessDenied),
            (PlatformError::Unsupported("new format".into()), ErrorCode::Unsupported),
            (PlatformError::Timeout("slow".into()), ErrorCode::Timeout),
            (PlatformError::NotFound("gone".into()), ErrorCode::NotFound),
            (PlatformError::Failed("boom".into()), ErrorCode::Internal),
        ] {
            let c = NetCentre::new(
                Box::new(Refusing(err)),
                Arc::new(Dns(Arc::default())),
                Box::new(NoTraffic(Ok(vec![]))),
            );
            let e = c.look(&[], Wants::WhatIsKept).map(|_| ()).unwrap_err();
            assert_eq!(e.code, code, "{e:?}");
        }
    }

    /// Rule 52 (coordinator review, 2026-10-30): the user waits for host names (Look up names) and for the traffic the
    /// Network page shows, so both run as live work, never stalled behind busy normal threads on Windows.
    #[test]
    fn name_lookups_and_the_traffic_refresh_run_as_live_work() {
        use dyno_platform::priority::ThreadRole;
        let c = centre(Arc::default(), Ok(vec![]));
        c.resolve(&["10.0.9.1".into()]).unwrap();
        settled(&c);
        let roles = ROLES.lock().unwrap().clone();
        for what in ["dns", "traffic"] {
            assert!(roles.iter().any(|(w, _)| *w == what), "{what} never ran: {roles:?}");
        }
        assert!(roles.iter().all(|(_, r)| *r == Some(ThreadRole::Live)), "{roles:?}");
    }

    /// The line of the traffic offers "Try again" when the helper was silent. A poll leaves the helper alone for a while then; a person's
    /// click doesn't.
    #[test]
    fn try_again_on_the_traffic_asks_the_helper_now() {
        use crate::helper_first::testkit::{centre as helper, port, Net};
        use crate::helper_link::TransportError;
        use dyno_core::helper_wire::HelperReply;
        use dyno_core::network_traffic::TrafficAnswer;
        let silent = Err(TransportError::Silent("no answer".into()));
        let answer = TrafficAnswer {
            counters: vec![],
            others: None,
        };
        let net = Net::new(true, vec![silent, Ok(HelperReply::Traffic(answer))]);
        let own = NoTraffic(Err(PlatformError::Unsupported("Traffic needs administrator rights".into())));
        let helper = helper(&net, &paddock_jobs::time::FakeClock::new());
        let traffic = crate::helper_readers::traffic::HelperTraffic::new(Box::new(own), port(&helper));
        let refused = Refusing(PlatformError::Failed("nobody asks".into()));
        let c = NetCentre::new(Box::new(refused), Arc::new(Dns(Arc::default())), Box::new(traffic));
        // What is there, once that question has brought a newer one.
        let asks = |wants| {
            let there = c.traffic(wants);
            assert!(c.traffic.is_quiet(paddock_testkit::HANG_GUARD), "that question ends");
            there.value().map(|read| read.value().via.clone())
        };
        assert_eq!(asks(Wants::WhatIsKept), None);
        let silent = asks(Wants::WhatIsKept).unwrap();
        assert!(silent.asks_to_retry(), "{silent:?}");
        assert_eq!(net.scripted_left(), 1, "the page's own question leaves it alone");
        asks(Wants::Anew);
        assert_eq!(net.scripted_left(), 0);
        assert_eq!(asks(Wants::WhatIsKept), Some(ReadVia::Helper));
    }
}

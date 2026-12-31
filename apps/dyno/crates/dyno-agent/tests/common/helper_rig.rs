//! The real-engine rig for the helper (helper-wiring plan section 4.2): the agent's side of the helper wire over a REAL
//! `dyno_helper::dispatch::Dispatcher` built from fake readers. Each request is postcard-encoded, handed to the dispatcher as the
//! caller `Caller` describes, and the reply is encoded and decoded again, so the wire encoding, the restriction table, the
//! scoping and the agent's merge are all the real ones. It does not cover the OS readers (the VM rows do). No production reader
//! is built here (ER-14; `no_real_machine.rs` checks it).

#![allow(dead_code)]

use dyno_agent::agent::HelperWiring;
use dyno_agent::helper_centre::{HelperCentre, HelperInstaller};
use dyno_agent::helper_link::{HelperLink, HelperTransport, TransportError};
use dyno_core::btm::{LoginItemsReader, LoginItemsReply};
use dyno_core::helper::HelperHost;
use dyno_core::helper_counters::{CounterAnswer, CounterReader, CounterValue};
use dyno_core::helper_extras::{ExtrasReader, WakeRequest};
use dyno_core::helper_memory::MemoryReader;
use dyno_core::helper_policy::Access;
use dyno_core::helper_requests::{CounterId, SmartQuery, ToolKind};
use dyno_core::helper_wire::{HelperAction, HelperInfo, HelperReply, HelperRequest, HelperUser, ToolStatus, HELPER_API};
use dyno_core::inventory::MemoryLayout;
use dyno_core::network_traffic::TrafficCounter;
use dyno_core::ports::{PlatformError, ProcessTraffic};
use dyno_core::smart::{SmartReader, SmartReply, ToolInstaller};
use dyno_core::wake::{IfName, WolReader, WolReply};
use dyno_helper::audit::AuditLog;
use dyno_helper::dispatch::{Ctx, Dispatcher, Parts};
use paddock_jobs::time::SystemClock;
use std::sync::{Arc, Mutex};

/// Who is asking, as the connection would have established it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    /// The account that turned the helper on.
    Owner,
    /// An administrator who is not the owner.
    Admin,
    /// Anyone else.
    Other,
}

impl Caller {
    /// The connection's caller as the helper's identity code decides it, from invented OS facts: the owner is uid 501, an
    /// administrator is in the admin group, anyone else is neither.
    pub fn peer(self) -> paddock_ipc::Caller {
        let (uid, groups) = match self {
            Caller::Owner => (501, vec![20]),
            Caller::Admin => (502, vec![20, 80]),
            Caller::Other => (503, vec![20]),
        };
        paddock_ipc::identity::identify(
            paddock_ipc::identity::RawPeer {
                account: paddock_ipc::AccountId::Uid(uid),
                admin: paddock_ipc::identity::AdminEvidence::Groups(groups),
                audit: paddock_ipc::AuditHint::new(Some(4242), Some("/x".into())),
            },
            &paddock_ipc::AdminRule::new([80]),
        )
    }

    /// What the helper's server decides for this caller and `request`: its own `auth::authorize`, not a copy of it (rule 55).
    ///
    /// # Errors
    /// The server's refusal.
    pub fn authorize(self, request: &HelperRequest) -> Result<Access, dyno_helper::auth::Refusal> {
        dyno_helper::auth::authorize(&self.peer(), &owner(), request)
    }

    /// The account the connection would have established (a Unix uid): the owner is uid 501, the others differ, so scoping by
    /// account has someone to compare with.
    pub fn uid(self) -> u32 {
        match self {
            Caller::Owner => 501,
            Caller::Admin => 502,
            Caller::Other => 503,
        }
    }

    fn ctx(self, request: &HelperRequest) -> Result<Ctx, dyno_helper::auth::Refusal> {
        let mut ctx = Ctx::anonymous(Some(4242));
        ctx.uid = Some(self.uid());
        ctx.access = self.authorize(request)?;
        ctx.view.scope = dyno_helper::auth::scope(&self.peer(), &owner(), &dyno_helper::policy::HelperPolicy::default());
        // The connection's account, which the scoped readings (processes, socket owners, file holders) answer for.
        ctx.account = Some(HelperUser::Uid(self.uid()));
        Ok(ctx)
    }
}

/// The fake readers a rig's dispatcher is built from. Everything not set answers like a system without that reading.
pub struct Readers {
    /// The memory layout the helper reads.
    pub memory: MemoryLayout,
    /// The per-program traffic counters.
    pub traffic: Vec<TrafficCounter>,
    /// Whether the counters grow by 1 000 received bytes with every read (rates need two reads that differ).
    pub traffic_grows: bool,
    /// The SMART reply.
    pub smart: SmartReply,
    /// The firewall as `pf` or `nft` reports it.
    pub firewall: dyno_core::firewall::FirewallSource,
    /// The machine's processes as the OS reads them (the helper scopes them to the caller).
    pub processes: Vec<dyno_core::helper_processes::RawProcess>,
    /// Who holds which socket or file (Linux); nothing by default.
    pub holders: Box<dyn dyno_core::helper_holders::HolderSource>,
    /// What each counter id answers (an `Unavailable` value answers as a refusal with its words; an id not listed is unsupported).
    pub counters: Vec<CounterAnswer>,
    /// When set, every counters read waits at this gate until it is opened (the real `powermetrics` read takes seconds and
    /// cannot be interrupted).
    pub counters_gate: Option<Arc<Gate>>,
    /// When set, the helper sets the scheduled wakes (the agent's own wake timer is taken away, as on macOS and Linux) and every
    /// wake call waits at this gate until it is opened (a real `pmset` call can take seconds under load and cannot be interrupted).
    pub wakes_gate: Option<Arc<Gate>>,
    /// Like `wakes_gate`, but only the call that sets a wake waits (listing and cancelling pass at once).
    pub wake_schedule_gate: Option<Arc<Gate>>,
    /// When set, the helper sets the wakes here.
    pub wake_timer: Option<Arc<dyno_platform::wol::FakeWakeTimer>>,
    /// Whether the helper answers. When it is asked to go, it no longer does.
    pub up: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// The helper's log, oldest first.
    pub log: Vec<String>,
    /// The Wake-on-LAN modes every interface answers; `None` answers like a system that reads none.
    pub wol: Option<WolReply>,
    /// What `powercfg /requests` lists on the helper's computer.
    pub wake_requests: Vec<WakeRequest>,
}

impl Default for Readers {
    fn default() -> Readers {
        Readers {
            memory: MemoryLayout::TotalOnly {
                total: 0,
                reason: dyno_core::inventory::Unavailable::failed("fake"),
            },
            traffic: Vec::new(),
            traffic_grows: false,
            smart: SmartReply {
                disks: vec![],
                skipped: vec![],
                not_visited: 0,
            },
            firewall: dyno_core::firewall::FirewallSource::new(dyno_core::firewall::RuleSource::Nftables),
            processes: Vec::new(),
            holders: Box::new(dyno_core::helper_holders::NoHolders),
            counters: Vec::new(),
            counters_gate: None,
            wakes_gate: None,
            wake_schedule_gate: None,
            wake_timer: None,
            up: None,
            log: Vec::new(),
            wol: None,
            wake_requests: Vec::new(),
        }
    }
}

struct Memory(MemoryLayout);
impl MemoryReader for Memory {
    fn read(&self) -> MemoryLayout {
        self.0.clone()
    }
}
/// The counters, which grow by 1 000 bytes per read when `grows` (so two reads give rates).
struct Traffic {
    counters: Vec<TrafficCounter>,
    grows: bool,
    reads: std::sync::atomic::AtomicU64,
}
impl ProcessTraffic for Traffic {
    fn counters(&self) -> Result<Vec<TrafficCounter>, PlatformError> {
        let n = if self.grows {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        } else {
            0
        };
        Ok(self
            .counters
            .iter()
            .map(|c| TrafficCounter {
                bytes_in: c.bytes_in + n * 1_000,
                ..c.clone()
            })
            .collect())
    }
}
struct Extras(Vec<WakeRequest>);
impl ExtrasReader for Extras {
    fn wake_requests(&self) -> Result<Vec<WakeRequest>, PlatformError> {
        Ok(self.0.clone())
    }
}
struct Items;
impl LoginItemsReader for Items {
    fn read(&self, _: u32) -> Result<LoginItemsReply, PlatformError> {
        Ok(LoginItemsReply {
            items: vec![],
            truncated: 0,
            other_accounts: 0,
        })
    }
}
struct Smart(SmartReply);
impl SmartReader for Smart {
    fn read(&self, _: SmartQuery) -> Result<SmartReply, PlatformError> {
        Ok(self.0.clone())
    }
}
struct Firewall(dyno_core::firewall::FirewallSource);
impl dyno_core::firewall::FirewallReader for Firewall {
    fn read(&self) -> Result<dyno_core::firewall::FirewallSource, PlatformError> {
        Ok(self.0.clone())
    }
}
struct Sweeps(Vec<dyno_core::helper_processes::RawProcess>);
impl dyno_core::helper_processes::ProcessSweeper for Sweeps {
    fn sweep(&self) -> Result<dyno_core::helper_processes::Sweep, PlatformError> {
        Ok(dyno_core::helper_processes::Sweep {
            processes: self.0.clone(),
            homes: Vec::new(),
            taken_at: 1_000,
        })
    }
}
/// A gate a reader waits at: it notes that a read has arrived, and holds it until [`Gate::open`].
#[derive(Default)]
pub struct Gate {
    arrived: std::sync::atomic::AtomicBool,
    open: Mutex<bool>,
    opened: std::sync::Condvar,
}

impl Gate {
    /// Whether a read has arrived at the gate.
    pub fn arrived(&self) -> bool {
        self.arrived.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Lets every waiting and later read through.
    pub fn open(&self) {
        *self.open.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        self.opened.notify_all();
    }

    fn pass(&self) {
        self.arrived.store(true, std::sync::atomic::Ordering::SeqCst);
        let mut open = self.open.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        while !*open {
            open = self.opened.wait(open).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }
}

/// The helper's scheduled wakes: none pending; every call waits at `all` and a call that sets a wake also at `schedule`.
struct GatedWakes {
    all: Option<Arc<Gate>>,
    schedule: Option<Arc<Gate>>,
}
impl GatedWakes {
    fn pass(&self, setting: bool) {
        if let Some(g) = &self.all {
            g.pass();
        }
        if let Some(g) = self.schedule.as_ref().filter(|_| setting) {
            g.pass();
        }
    }
}
impl dyno_core::wake::WakeScheduler for GatedWakes {
    fn schedule(&self, _: &dyno_core::wake::WakeTag, _: i64) -> Result<(), PlatformError> {
        self.pass(true);
        Ok(())
    }
    fn cancel(&self, _: &dyno_core::wake::WakeTag) -> Result<bool, PlatformError> {
        self.pass(false);
        Ok(false)
    }
    fn list(&self) -> Result<Vec<dyno_core::wake::WakeEntry>, PlatformError> {
        self.pass(false);
        Ok(Vec::new())
    }
}

/// The helper's scheduled wakes on a timer that only notes them.
struct OnTimer(Arc<dyno_platform::wol::FakeWakeTimer>);
impl dyno_core::wake::WakeScheduler for OnTimer {
    fn schedule(&self, tag: &dyno_core::wake::WakeTag, at_utc: i64) -> Result<(), PlatformError> {
        self.0.schedule(tag, at_utc)
    }
    fn cancel(&self, tag: &dyno_core::wake::WakeTag) -> Result<bool, PlatformError> {
        self.0.cancel(tag)
    }
    fn list(&self) -> Result<Vec<dyno_core::wake::WakeEntry>, PlatformError> {
        self.0.list()
    }
}

struct Counters(Vec<CounterAnswer>, Option<Arc<Gate>>);
impl CounterReader for Counters {
    fn read_many(&self, ids: &[CounterId]) -> Vec<Result<CounterValue, PlatformError>> {
        if let Some(gate) = &self.1 {
            gate.pass();
        }
        ids.iter()
            .map(|id| match self.0.iter().find(|a| a.id == *id).map(|a| &a.value) {
                Some(CounterValue::Unavailable(why)) => Err(PlatformError::Unsupported(why.clone())),
                Some(v) => Ok(v.clone()),
                None => Err(PlatformError::Unsupported("The rig has no such reading.".into())),
            })
            .collect()
    }
}
struct Wol(Option<WolReply>);
impl WolReader for Wol {
    fn read(&self, _: &IfName) -> Result<WolReply, PlatformError> {
        self.0
            .clone()
            .ok_or_else(|| PlatformError::Unsupported("The rig reads no Wake-on-LAN modes.".into()))
    }
}
struct Tools;
impl ToolInstaller for Tools {
    fn install(&self, tool: ToolKind, _: &[u8]) -> Result<ToolStatus, PlatformError> {
        Ok(ToolStatus {
            tool,
            installed: Some("7.5".into()),
        })
    }
    fn installed(&self) -> Vec<ToolStatus> {
        Vec::new()
    }
}

/// A real dispatcher over `readers`, with its audit log in `dir`.
pub fn dispatcher(host: HelperHost, readers: Readers, dir: &std::path::Path) -> Dispatcher {
    Dispatcher::new(Parts {
        info: HelperInfo {
            version: dyno_core::helper_wire::MIN_HELPER_VERSION.into(),
            api: HELPER_API,
            host,
            agent_exe: "/x/paddock-dyno-agent".into(),
        },
        traffic: Box::new(Traffic {
            counters: readers.traffic,
            grows: readers.traffic_grows,
            reads: std::sync::atomic::AtomicU64::new(0),
        }),
        audit: AuditLog::new(dir.join("audit.jsonl")),
        // A rig that sets wakes needs the real time: the helper refuses a wake more than 31 days ahead of its clock.
        clock: if readers.wake_schedule_gate.is_some() || readers.wake_timer.is_some() {
            Box::new(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(1_000, |d| i64::try_from(d.as_secs()).unwrap_or(1_000))
            })
        } else {
            Box::new(|| 1_000)
        },
        login_items: Box::new(Items),
        holders: readers.holders,
        extras: Box::new(Extras(readers.wake_requests)),
        counters: Box::new(Counters(readers.counters, readers.counters_gate)),
        memory: Box::new(Memory(readers.memory)),
        processes: Box::new(Sweeps(readers.processes)),
        smart: Box::new(Smart(readers.smart)),
        firewall: Box::new(Firewall(readers.firewall)),
        tools: Box::new(Tools),
        wakes: match (readers.wakes_gate, readers.wake_schedule_gate, readers.wake_timer) {
            (None, None, Some(timer)) => Box::new(OnTimer(timer)),
            (None, None, None) => Box::new(dyno_core::wake::NoWakes),
            (all, schedule, _) => Box::new(GatedWakes { all, schedule }),
        },
        wol: Box::new(Wol(readers.wol)),
        log_tail: Box::new(move |n| readers.log[readers.log.len().saturating_sub(n)..].to_vec()),
        on_uninstall: Box::new(move || {
            if let Some(up) = &readers.up {
                up.store(false, std::sync::atomic::Ordering::SeqCst);
            }
        }),
    })
}

/// The agent's transport over a dispatcher: postcard both ways, the caller's standing for the restriction table.
pub struct DispatcherTransport {
    dispatcher: Dispatcher,
    caller: Mutex<Caller>,
    /// Whether the helper answers at all (flip it to take the helper away and bring it back).
    pub up: Arc<std::sync::atomic::AtomicBool>,
    /// It doesn't go when it is asked to.
    pub stays: bool,
    /// Every request kind served, in order (the served-kinds line a VM run reads).
    pub served: Arc<Mutex<Vec<String>>>,
}

impl DispatcherTransport {
    /// A transport that is up, asking as `caller`.
    pub fn new(dispatcher: Dispatcher, caller: Caller) -> DispatcherTransport {
        DispatcherTransport {
            dispatcher,
            caller: Mutex::new(caller),
            up: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            stays: false,
            served: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl HelperTransport for DispatcherTransport {
    fn call(&self, request: HelperRequest) -> Result<HelperReply, TransportError> {
        if !self.up.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(TransportError::Absent);
        }
        if self.stays && matches!(request, HelperRequest::Uninstall) {
            return Err(TransportError::Silent("it is busy".into()));
        }
        let on_wire = postcard::to_stdvec(&request).expect("a request encodes");
        let request: HelperRequest = postcard::from_bytes(&on_wire).expect("a request decodes");
        self.served.lock().unwrap().push(format!("{:?}", request.kind()));
        // The server checks the restriction table before the dispatcher; the rig asks the same function.
        let ctx = match self.caller.lock().unwrap().ctx(&request) {
            Ok(ctx) => ctx,
            Err(refusal) => {
                return Err(TransportError::Remote {
                    code: dyno_core::helper_wire::codes::REFUSED.into(),
                    message: refusal.to_string(),
                })
            }
        };
        match self.dispatcher.handle_for(&ctx, request) {
            Ok(reply) => {
                let bytes = postcard::to_stdvec(&reply).expect("a reply encodes");
                Ok(postcard::from_bytes(&bytes).expect("a reply decodes"))
            }
            Err(e) => Err(TransportError::Remote {
                code: e.code,
                message: e.message,
            }),
        }
    }
}

struct NeverInstall;
impl HelperInstaller for NeverInstall {
    fn install(&mut self, _: HelperAction) -> Result<(), String> {
        Err("the rig installs nothing".into())
    }
    fn uninstall(&mut self) -> Result<(), String> {
        Err("the rig installs nothing".into())
    }
    fn may_be_registered(&self) -> bool {
        false
    }
}

/// A centre over `transport` (what `Shared.helper` is in the rig).
pub fn centre_over(transport: DispatcherTransport, host: HelperHost) -> HelperCentre<Box<dyn HelperTransport>> {
    HelperCentre::new(
        HelperLink::new(Box::new(transport) as Box<dyn HelperTransport>, Arc::new(SystemClock)),
        host,
        Ok(()),
        env!("CARGO_PKG_VERSION"),
        Box::new(NeverInstall),
    )
}

/// What `Running::start_with_helper` takes: the centre, and the local memory reader of a computer whose slot table only an
/// administrator reads (Linux without the helper).
pub fn wiring(transport: DispatcherTransport, host: HelperHost) -> HelperWiring {
    HelperWiring {
        centre: centre_over(transport, host),
        local_memory: Box::new(|total| MemoryLayout::TotalOnly {
            total,
            reason: dyno_core::inventory::Unavailable::linux_dmi_root_only(),
        }),
    }
}

/// An owner account for fixtures.
pub fn owner() -> HelperUser {
    HelperUser::parse("uid:501").unwrap()
}

//! In-memory implementations of every port for the agent's tests: scriptable samples and processes, recorded
//! actions and injectable failures. All handles of one [`Fake`] share its state.
//!
//! This module exists only for tests (`cfg(test)` or the `test-support` feature, enabled in `[dev-dependencies]` only: ADR 0033), so
//! a build that ships cannot name it. Its example is the unit test `the_documented_example_works` below: a doctest compiles against
//! the library without its own `test-support`.

use crate::counters::Entry;
use crate::{HardwareReaders, NetworkPorts, Platform};
use dyno_core::counters::{CounterKind, CounterUnit};
use dyno_core::facts::SystemFacts;
use dyno_core::metrics::{CpuSample, DiskIo, DiskRates, MemoryPressure, MemorySample, Reading, SystemSample};
use dyno_core::ports::{
    FactsSource, FileLocks, NetworkLinks, NetworkSockets, PlatformError, ProcessSource, ProcessTraffic, ReverseDns, StartupItems,
    SystemSensors, Unread, UserActivity,
};
use dyno_core::process::{
    ListOrReason, Locker, LockerList, Measured, Owner, Pid, ProcessDetails, ProcessRef, ProcessSample, RunState, SignatureInfo,
};
use dyno_core::startup::StartupEntry;
use dyno_core::time::Timestamp;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// A fallible fake operation, for [`Fake::fail`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FakeOp {
    /// [`ProcessSource::details`].
    Details,
    /// [`FileLocks::lockers`].
    Lockers,
    /// [`StartupItems::list`].
    StartupList,
    /// [`NetworkSockets::sockets`].
    Sockets,
}

/// Everything the fakes read and record. Tests reach it through [`Fake::with`].
#[derive(Debug, Default)]
pub struct FakeState {
    /// Samples returned in order; the last one repeats (with `at` set to the call's time).
    pub samples: VecDeque<SystemSample>,
    /// Why the system can't be measured (`None`: it can).
    pub no_sample: Option<String>,
    /// The last sample returned.
    pub last_sample: Option<SystemSample>,
    /// The process table.
    pub processes: Vec<ProcessSample>,
    /// Details by process; missing ones are built from the table.
    pub details: HashMap<ProcessRef, ProcessDetails>,
    /// Lockers by path.
    pub lockers: HashMap<PathBuf, Vec<Locker>>,
    /// How many processes the locker search could not look into.
    pub lockers_out_of_sight: u32,
    /// Startup entries (`set_state` changes them).
    pub startup: Vec<StartupEntry>,
    /// The coverage sentence the startup list gives (default: none).
    pub startup_coverage: Option<String>,
    /// The parts of the startup list that could not be read (default: none).
    pub startup_unread: Vec<Unread>,
    /// How often the startup list was to be read anew.
    pub startup_refreshes: usize,
    /// Facts (default: nothing known).
    pub facts: Option<SystemFacts>,
    /// Seconds since input.
    pub idle_secs: Option<u64>,
    /// The foreground process.
    pub foreground: Option<Pid>,
    /// What the network looks like now (default: nothing; `None` makes the read fail).
    pub net: Option<dyno_core::netchange::NetState>,
    /// The sockets the network port shows (default: none).
    pub sockets: Vec<dyno_core::network::SocketRow>,
    /// What the name server says of an address (default: it knows no name).
    pub names: HashMap<std::net::IpAddr, Result<Option<String>, String>>,
    /// The addresses that it was asked for, in that order.
    pub names_asked: Vec<std::net::IpAddr>,
    /// What each program sent and received (default: nobody can tell).
    pub traffic: Option<Vec<dyno_core::network_traffic::TrafficCounter>>,
    /// Injected failures and how many more calls they affect (`None`: every call).
    pub failures: HashMap<FakeOp, (PlatformError, Option<u32>)>,
    /// The thread role the last sample was taken at ([`crate::priority::current_role`]).
    pub sample_role: Option<crate::priority::ThreadRole>,
    /// Calls of the signature probe (each a batch).
    pub signature_calls: usize,
    /// Files the signature probe was asked about.
    pub signature_checks: usize,
}

impl FakeState {
    fn failure(&mut self, op: FakeOp) -> Result<(), PlatformError> {
        let Some((err, left)) = self.failures.get_mut(&op) else {
            return Ok(());
        };
        let err = err.clone();
        match left {
            Some(1) => {
                self.failures.remove(&op);
            }
            Some(n) => *n -= 1,
            None => {}
        }
        Err(err)
    }

    fn live(&self, target: ProcessRef) -> Result<usize, PlatformError> {
        self.processes
            .iter()
            .position(|p| p.reference() == target)
            .ok_or_else(|| PlatformError::NotFound(format!("Process {} has exited.", target.pid)))
    }
}

/// A set of fakes sharing one state.
#[derive(Debug, Clone)]
pub struct Fake {
    state: Arc<Mutex<FakeState>>,
    gate: Arc<Gate>,
    wakes: Arc<Gate>,
    /// Its counters: `set` changes them at any time.
    pub counters: Arc<crate::counters::FakeCounters>,
}

impl Default for Fake {
    fn default() -> Self {
        let of_memory = |name, value| Entry::new("Memory", None, name, CounterUnit::Bytes, CounterKind::Gauge, value);
        Self {
            state: Arc::default(),
            gate: Arc::default(),
            wakes: Arc::default(),
            counters: Arc::new(crate::counters::FakeCounters::new(vec![
                of_memory("Free", 5.0),
                of_memory("Used", 7.0),
            ])),
        }
    }
}

/// Whether something of the fake is held, and whether a caller waits at the hold.
#[derive(Debug, Default)]
struct Gate {
    state: Mutex<GateState>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct GateState {
    held: bool,
    parked: bool,
}

impl Gate {
    fn lock(&self) -> MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Waits while held (the agent's side).
    fn pass(&self) {
        let mut g = self.lock();
        while g.held {
            g.parked = true;
            self.changed.notify_all();
            g = self.changed.wait(g).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        g.parked = false;
    }
}

/// Holds what the fake would do at once (from [`Fake::hold_samples`] and [`Fake::hold_wakes`]) until this is dropped.
#[derive(Debug)]
pub struct SampleHold(Arc<Gate>);

impl SampleHold {
    /// Waits until the agent waits at the hold, so no sample is on its way any more; false if none came within `limit`
    /// (a hang guard).
    pub fn wait_parked(&self, limit: Duration) -> bool {
        let g = self.0.lock();
        let (g, _) = self
            .0
            .changed
            .wait_timeout_while(g, limit, |g| !g.parked)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        g.parked
    }
}

impl Drop for SampleHold {
    fn drop(&mut self) {
        self.0.lock().held = false;
        self.0.changed.notify_all();
    }
}

/// The clock of a wake: its pauses take no time, and with [`Fake::hold_wakes`] it stands still.
struct HeldClock {
    clock: dyno_core::wol::fake::FakeClock,
    gate: Arc<Gate>,
}

impl dyno_core::wol::WolClock for HeldClock {
    fn now(&self) -> Duration {
        self.clock.now()
    }

    fn sleep(&self, d: Duration) {
        if self.gate.lock().held {
            // The wake looks after each pause whether somebody cancelled it.
            std::thread::sleep(Duration::from_millis(1));
        } else {
            self.clock.sleep(d);
        }
    }
}

impl Fake {
    /// An empty fake machine.
    pub fn new() -> Self {
        Fake::default()
    }

    fn lock(&self) -> MutexGuard<'_, FakeState> {
        lock(&self.state)
    }

    /// Reads or changes the shared state.
    pub fn with<R>(&self, f: impl FnOnce(&mut FakeState) -> R) -> R {
        f(&mut self.lock())
    }

    /// Holds sampling until the returned guard is dropped: a test can then see the agent before its next sample, whenever
    /// its sampler thread happens to run.
    pub fn hold_samples(&self) -> SampleHold {
        self.gate.lock().held = true;
        SampleHold(self.gate.clone())
    }

    /// Until the returned guard is dropped, a wake of another computer goes on waiting for its answer. Without it a wake has ended
    /// before anybody can cancel it.
    pub fn hold_wakes(&self) -> SampleHold {
        self.wakes.lock().held = true;
        SampleHold(self.wakes.clone())
    }

    /// Queues a sample.
    pub fn push_sample(&self, s: SystemSample) {
        self.lock().samples.push_back(s);
    }

    /// Adds a process.
    pub fn add_process(&self, p: ProcessSample) {
        self.lock().processes.push(p);
    }

    /// Makes `op` fail with `err` on every call until [`Fake::clear_failures`].
    pub fn fail(&self, op: FakeOp, err: PlatformError) {
        self.lock().failures.insert(op, (err, None));
    }

    /// Makes `op` fail with `err` on the next `times` calls.
    pub fn fail_times(&self, op: FakeOp, err: PlatformError, times: u32) {
        if times > 0 {
            self.lock().failures.insert(op, (err, Some(times)));
        }
    }

    /// Removes every injected failure.
    pub fn clear_failures(&self) {
        self.lock().failures.clear();
    }

    /// How often the signature probe was called, and for how many files in all.
    pub fn signature_counts(&self) -> (usize, usize) {
        let st = self.lock();
        (st.signature_calls, st.signature_checks)
    }

    /// A [`Platform`] whose ports are these fakes, in UTC (a test that cares about local days sets `zone`).
    pub fn platform(&self) -> Platform {
        Platform {
            sensors: Box::new(self.clone()),
            processes: Box::new(self.clone()),
            signatures: Arc::new(self.clone()),
            locks: Box::new(self.clone()),
            startup: Box::new(self.clone()),
            facts: Box::new(self.clone()),
            activity: Box::new(self.clone()),
            issues: Vec::new(),
            links: Box::new(self.clone()),
            zone: dyno_core::time::FixedZone::shared(0),
            counters: self.counters.clone(),
            network: NetworkPorts {
                sockets: Box::new(self.clone()),
                dns: Arc::new(self.clone()),
                traffic: Box::new(self.clone()),
            },
            hardware: HardwareReaders {
                signals: Box::new(crate::hardware::NoThrottleSignals("The fake machine has no throttle signals.")),
                wear: Box::new(crate::hardware::FakeWear(Reading::unavailable("The fake machine has no SSD wear."))),
                battery: Box::new(crate::hardware::FakeBattery(Reading::unavailable(
                    "The fake machine has no battery.",
                ))),
            },
            power: crate::PowerPorts {
                os: std::sync::Arc::new(paddock_power::FakePower::new()),
                events: std::sync::Arc::new(paddock_power::FakeEvents::new()),
                actions: std::sync::Arc::new(FakePowerActions::default()),
                signals: std::sync::Arc::new(FakeIdleSignals::default()),
            },
            wol: crate::wol::WolPorts {
                clock: Arc::new(HeldClock {
                    clock: dyno_core::wol::fake::FakeClock::default(),
                    gate: self.wakes.clone(),
                }),
                ..crate::wol::WolPorts::fake()
            },
            memory: Box::new(FakeMemory),
        }
    }
}

/// Why the fake machine shows its memory total only.
pub const FAKE_MEMORY_REASON: &str = "The fake machine has no memory slot table.";

/// The fake's memory reader: the total only, with [`FAKE_MEMORY_REASON`]; starts no tool.
pub struct FakeMemory;

impl dyno_core::ports::MemoryLayoutSource for FakeMemory {
    fn layout(&self, total: u64) -> dyno_core::inventory::MemoryLayout {
        dyno_core::inventory::MemoryLayout::TotalOnly {
            total,
            reason: dyno_core::inventory::Unavailable::failed(FAKE_MEMORY_REASON),
        }
    }
}

impl NetworkSockets for Fake {
    fn sockets(&self) -> Result<Vec<dyno_core::network::SocketRow>, PlatformError> {
        let mut state = self.lock();
        state.failure(FakeOp::Sockets)?;
        Ok(state.sockets.clone())
    }
}

impl ReverseDns for Fake {
    fn lookup(&self, ip: std::net::IpAddr) -> Result<Option<String>, PlatformError> {
        let mut state = self.lock();
        state.names_asked.push(ip);
        let said = state.names.get(&ip).cloned();
        said.unwrap_or(Ok(None)).map_err(PlatformError::Failed)
    }
}

impl ProcessTraffic for Fake {
    fn counters(&self) -> Result<Vec<dyno_core::network_traffic::TrafficCounter>, PlatformError> {
        let none = || PlatformError::Unsupported("The fake machine has no per-process traffic.".into());
        self.lock().traffic.clone().ok_or_else(none)
    }
}

fn lock(m: &Mutex<FakeState>) -> MutexGuard<'_, FakeState> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl NetworkLinks for Fake {
    fn links(&self) -> Result<dyno_core::netchange::NetState, PlatformError> {
        self.lock()
            .net
            .clone()
            .ok_or_else(|| PlatformError::Unsupported("The fake machine has no network state.".into()))
    }
}

impl SystemSensors for Fake {
    fn sample(&mut self, now: Timestamp) -> Result<SystemSample, PlatformError> {
        self.gate.pass();
        let mut st = self.lock();
        if let Some(why) = &st.no_sample {
            return Err(PlatformError::Failed(why.clone()));
        }
        let mut s = match st.samples.pop_front() {
            Some(s) => s,
            None => st.last_sample.clone().unwrap_or_else(|| quiet_sample(now)),
        };
        s.at = now;
        st.sample_role = crate::priority::current_role();
        st.last_sample = Some(s.clone());
        Ok(s)
    }
}

/// The fake machine's programs carry no signature to check; each call and file is counted in [`FakeState`].
impl dyno_core::ports::SignatureProbe for Fake {
    fn signatures(&self, exes: &[&Path]) -> Vec<SignatureInfo> {
        let mut st = self.lock();
        st.signature_calls += 1;
        st.signature_checks += exes.len();
        exes.iter().map(|_| SignatureInfo::Unknown("Fake".into())).collect()
    }
}

impl ProcessSource for Fake {
    fn processes(&mut self) -> Vec<ProcessSample> {
        self.lock().processes.clone()
    }

    fn details(&mut self, target: ProcessRef) -> Result<ProcessDetails, PlatformError> {
        let mut st = self.lock();
        st.failure(FakeOp::Details)?;
        let idx = st.live(target)?;
        if let Some(d) = st.details.get(&target) {
            return Ok(d.clone());
        }
        Ok(details_of(st.processes[idx].clone()))
    }
}

impl FileLocks for Fake {
    fn lockers(&mut self, path: &Path) -> Result<Vec<Locker>, PlatformError> {
        self.lockers_with_more(path).map(|found| found.lockers)
    }

    fn lockers_with_more(&mut self, path: &Path) -> Result<LockerList, PlatformError> {
        let mut st = self.lock();
        st.failure(FakeOp::Lockers)?;
        LockerList::seen(st.lockers.get(path).cloned().unwrap_or_default(), st.lockers_out_of_sight)
    }
}

impl StartupItems for Fake {
    fn list(&mut self) -> Result<Vec<StartupEntry>, PlatformError> {
        let mut st = self.lock();
        st.failure(FakeOp::StartupList)?;
        Ok(st.startup.clone())
    }

    fn refresh(&mut self) {
        self.lock().startup_refreshes += 1;
    }

    fn unavailable(&self) -> Vec<Unread> {
        self.lock().startup_unread.clone()
    }

    fn coverage(&self) -> Option<String> {
        self.lock().startup_coverage.clone()
    }
}

impl FactsSource for Fake {
    fn facts(&mut self) -> SystemFacts {
        self.lock().facts.clone().unwrap_or_else(|| SystemFacts::unknown("Fake OS 1.0"))
    }
}

impl UserActivity for Fake {
    fn idle_secs(&mut self) -> Option<u64> {
        self.lock().idle_secs
    }

    fn foreground_pid(&mut self) -> Option<Pid> {
        self.lock().foreground
    }
}

/// A [`PowerActions`](dyno_core::ports::PowerActions) for tests: records every request and never calls the OS, so no test can put a
/// real machine to sleep or shut it down (ER-14).
#[derive(Default)]
pub struct FakePowerActions {
    requests: Mutex<Vec<dyno_core::power::idle::IdleAction>>,
    fail: Mutex<Option<PlatformError>>,
    unavailable: Mutex<Vec<(dyno_core::power::idle::IdleAction, String)>>,
}

impl FakePowerActions {
    /// Every action asked for, in order.
    pub fn requests(&self) -> Vec<dyno_core::power::idle::IdleAction> {
        self.requests.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Makes the next requests fail with `error` until [`succeed`](Self::succeed).
    pub fn fail_with(&self, error: PlatformError) {
        *self.fail.lock().unwrap_or_else(|p| p.into_inner()) = Some(error);
    }

    /// Makes requests succeed again.
    pub fn succeed(&self) {
        *self.fail.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    /// Makes `action` unavailable here, with `reason`.
    pub fn make_unavailable(&self, action: dyno_core::power::idle::IdleAction, reason: &str) {
        self.unavailable
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((action, reason.into()));
    }
}

impl dyno_core::ports::PowerActions for FakePowerActions {
    fn can(&self, action: dyno_core::power::idle::IdleAction) -> Reading<()> {
        match self
            .unavailable
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .find(|(a, _)| *a == action)
        {
            Some((_, why)) => Reading::Unavailable(why.clone()),
            None => Reading::Available(()),
        }
    }

    fn request(&self, action: dyno_core::power::idle::IdleAction) -> Result<(), PlatformError> {
        self.requests.lock().unwrap_or_else(|p| p.into_inner()).push(action);
        match self.fail.lock().unwrap_or_else(|p| p.into_inner()).clone() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

/// An [`IdleSignals`](dyno_core::ports::IdleSignals) for tests: a quiet machine until a test says otherwise.
pub struct FakeIdleSignals {
    reading: Mutex<dyno_core::ports::IdleSignalsReading>,
    reads: std::sync::atomic::AtomicUsize,
}

impl Default for FakeIdleSignals {
    fn default() -> Self {
        Self {
            reading: Mutex::new(dyno_core::ports::IdleSignalsReading {
                audio: Reading::Available(false),
                full_screen: Reading::Available(false),
                stay_awake: Reading::Available(Vec::new()),
            }),
            reads: Default::default(),
        }
    }
}

impl FakeIdleSignals {
    /// How often they were read. Each time runs a program of the system.
    pub fn reads(&self) -> usize {
        self.reads.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Changes what the signals read.
    pub fn set(&self, f: impl FnOnce(&mut dyno_core::ports::IdleSignalsReading)) {
        f(&mut self.reading.lock().unwrap_or_else(|p| p.into_inner()));
    }
}

impl dyno_core::ports::IdleSignals for FakeIdleSignals {
    fn read(&self) -> dyno_core::ports::IdleSignalsReading {
        self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.reading.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

/// A quiet 4-core machine with 8 GiB at `at`.
pub fn quiet_sample(at: Timestamp) -> SystemSample {
    SystemSample {
        at,
        cpu: CpuSample {
            total: 5.0,
            per_core: vec![5.0; 4],
            frequency_mhz: 2_400,
            base_frequency_mhz: 2_400,
            ..Default::default()
        },
        memory: MemorySample {
            total: 8 << 30,
            used: 4 << 30,
            available: 4 << 30,
            commit: Reading::unavailable("Fake"),
            swap_used: 0,
            swap_total: 2 << 30,
            pressure: Reading::Available(MemoryPressure::Normal),
        },
        disks: Vec::new(),
        disk_io: DiskIo {
            rates: Reading::Available(DiskRates::default()),
            queue: Reading::unavailable("Fake"),
            busy: Reading::unavailable("Fake"),
        },
        network: Reading::Available(Vec::new()),
        gpu: Reading::unavailable("Fake"),
        battery: Reading::Available(None),
        temperatures: Reading::unavailable("Fake"),
        fans: Reading::unavailable("Fake"),
        uptime_secs: Reading::Available(60),
    }
}

/// A running process with `pid`, `name` and `cpu` (percent of the machine), started at `pid` seconds.
pub fn process(pid: Pid, name: &str, cpu: f32) -> ProcessSample {
    ProcessSample {
        pid,
        parent: None,
        name: name.into(),
        exe: Some(format!("C:\\Fake\\{name}")),
        user: Measured::Value("tester".into()),
        cpu: Measured::Value(cpu),
        memory: Measured::Value(100 << 20),
        disk_read_bps: Measured::Value(0.0),
        disk_write_bps: Measured::Value(0.0),
        started: Measured::Value(Timestamp(i64::from(pid) * 1000)),
        owner: Owner::Own,
        state: RunState::Running,
    }
}

/// Minimal details for a process.
pub fn details_of(process: ProcessSample) -> ProcessDetails {
    let none = || "Fake".to_string();
    ProcessDetails {
        command_line: ListOrReason::capped(vec![process.exe.clone().unwrap_or_else(|| process.name.clone())]),
        process,
        cwd: Reading::unavailable(none()),
        priority: Reading::unavailable(none()),
        affinity: Reading::unavailable(none()),
        efficiency_mode: Reading::unavailable(none()),
        threads: Reading::unavailable(none()),
        handles: Reading::unavailable(none()),
        parents: ListOrReason::Unavailable(none()),
        signature: SignatureInfo::Unknown(none()),
        open_files: ListOrReason::Unavailable(none()),
        connections: ListOrReason::Unavailable(none()),
        modules: ListOrReason::Unavailable(none()),
        startup_source: Reading::unavailable(none()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::startup::StartupLocation;

    #[test]
    fn the_documented_example_works() {
        use super::{Fake, FakeOp};
        use dyno_core::ports::PlatformError;
        let fake = Fake::new();
        fake.add_process(super::process(42, "busy.exe", 80.0));
        fake.fail(FakeOp::Details, PlatformError::AccessDenied("no".into()));
        let mut p = fake.platform();
        assert_eq!(p.processes.processes().len(), 1);
    }

    fn entry(id: &str, location: StartupLocation) -> StartupEntry {
        StartupEntry {
            id: id.into(),
            name: id.into(),
            command: "x.exe".into(),
            exe: Some("x.exe".into()),
            location,
            state: dyno_core::startup::StartupState::Enabled,
        }
    }

    #[test]
    fn sensors_replay_and_repeat() {
        let fake = Fake::new();
        let mut p = fake.platform();
        assert_eq!(p.sensors.sample(Timestamp(5)).unwrap().at, Timestamp(5));
        let mut busy = quiet_sample(Timestamp(0));
        busy.cpu.total = 90.0;
        fake.push_sample(busy);
        assert_eq!(p.sensors.sample(Timestamp(6)).unwrap().cpu.total, 90.0);
        let again = p.sensors.sample(Timestamp(7)).unwrap();
        assert_eq!((again.cpu.total, again.at), (90.0, Timestamp(7)));
    }

    #[test]
    fn failures_are_injectable() {
        let fake = Fake::new();
        fake.add_process(process(1, "a.exe", 50.0));
        let mut p = fake.platform();
        let a = p.processes.processes()[0].reference();
        fake.fail_times(FakeOp::Details, PlatformError::AccessDenied("denied".into()), 2);
        assert!(p.processes.details(a).is_err());
        assert!(p.processes.details(a).is_err());
        assert!(p.processes.details(a).is_ok());
        fake.fail(FakeOp::Lockers, PlatformError::Failed("x".into()));
        assert!(p.locks.lockers(Path::new("a")).is_err());
        assert!(p.locks.lockers(Path::new("a")).is_err());
        fake.clear_failures();
        assert!(p.locks.lockers(Path::new("a")).unwrap().is_empty());
        assert!(p.processes.details(a).is_ok());
    }

    #[test]
    fn startup_facts_and_activity() {
        let fake = Fake::new();
        fake.with(|s| {
            s.startup = vec![entry("u", StartupLocation::UserRunKey), entry("m", StartupLocation::MachineRunKey)];
            s.idle_secs = Some(30);
            s.foreground = Some(7);
            s.lockers.insert(PathBuf::from("f"), Vec::new());
        });
        let mut p = fake.platform();
        assert_eq!(p.startup.list().unwrap().len(), 2);
        fake.fail(FakeOp::StartupList, PlatformError::Failed("x".into()));
        assert!(p.startup.list().is_err());
        assert_eq!(p.facts.facts().os, "Fake OS 1.0");
        assert_eq!(p.activity.idle_secs(), Some(30));
        assert_eq!(p.activity.foreground_pid(), Some(7));
    }

    #[test]
    fn a_poisoned_lock_recovers() {
        let fake = Fake::new();
        let f2 = fake.clone();
        let _ = std::thread::spawn(move || f2.with(|_| panic!("boom"))).join();
        fake.add_process(process(1, "a", 1.0));
        assert_eq!(fake.with(|s| s.processes.len()), 1);
    }
}

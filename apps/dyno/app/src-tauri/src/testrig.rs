//! What several modules' tests share: a link to an agent that runs in this process over the fake platform, a start-at-login that touches
//! nothing, and a scripted agent. Only test builds have it.

use crate::dto::{AgentStatus, CommandError, ErrorCode};
use crate::link::{AgentLink, Child, Launcher, ServiceProbe, ServiceState, Sink};
use crate::login::{AgentService, Autostart, LoginSystem};
use crate::service_ops::OpCancel;
use dyno_agent::agent::HelperWiring;
use dyno_agent::bench::BenchLauncher;
use dyno_agent::bench_child::{ChildEvents, ChildRequest};
use dyno_agent::disk::volumes::{ListedVolume, VolumeLister};
use dyno_agent::helper_centre::{HelperCentre, HelperInstaller};
use dyno_agent::helper_link::{HelperLink, HelperTransport, TransportError};
use dyno_agent::paths::Dirs;
use dyno_agent::Running;
use dyno_core::activity::ActivityEntry;
use dyno_core::alerts::Alert;
use dyno_core::bench::gpu::GpuAdapter;
use dyno_core::bench::{BenchMetric, BenchStatus};
use dyno_core::disk::volume::Volume;
use dyno_core::helper::HelperHost;
use dyno_core::helper_policy::Visibility;
use dyno_core::helper_wire::{CallerView, HelperAction, HelperInfo, HelperReply, HelperRequest, HELPER_API, MIN_HELPER_VERSION};
use dyno_core::inventory::{MemoryLayout, Unavailable};
use dyno_core::ports::PlatformError;
use dyno_core::process::Measured;
use dyno_core::protocol::{LiveUpdate, Reply, Request};
use dyno_core::read_at::Wants;
use dyno_platform::fake::{process, Fake};
use dyno_platform::runner::{Tool, ToolOutput, ToolRunner};
use paddock_proc::Leftover;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(crate) type Log = Arc<Mutex<Vec<String>>>;

pub(crate) fn note(log: &Log, what: impl Into<String>) {
    log.lock().unwrap().push(what.into());
}

/// What `log` holds.
pub(crate) fn noted(log: &Log) -> Vec<String> {
    log.lock().unwrap().clone()
}

/// Starts an agent in this process over the fake platform.
#[derive(Clone)]
pub(crate) struct InProcess {
    dirs: Dirs,
    running: Arc<Mutex<Option<Running>>>,
    /// It was started at least once. One that ended then has an end, as a process has.
    launched: Arc<AtomicBool>,
    /// It can't be started for now.
    pub refuses: Arc<AtomicBool>,
    pub log: Log,
    /// The computer that it measures.
    pub fake: Fake,
    /// What measures in the place of the benchmark programs.
    bench: Arc<Mutex<Option<Arc<dyn BenchLauncher>>>>,
    /// The helper that each new agent finds. Without one it finds what the computer has, and a test build has none.
    helper: Arc<Mutex<Option<Arc<MadeUpHelper>>>>,
}

impl InProcess {
    pub(crate) fn new(dirs: Dirs, log: Log) -> InProcess {
        let fake = Fake::new();
        fake.add_process(process(100, "busy", 60.0));
        InProcess {
            dirs,
            running: Arc::default(),
            launched: Arc::default(),
            refuses: Arc::default(),
            log,
            fake,
            bench: Arc::default(),
            helper: Arc::default(),
        }
    }

    /// The next agent finds this helper.
    pub(crate) fn helper_is(&self, helper: Arc<MadeUpHelper>) {
        *self.helper.lock().unwrap() = Some(helper);
    }

    /// Benchmarks run in `launcher` from now on, also after the agent was started again.
    pub(crate) fn bench_with(&self, launcher: Arc<dyn BenchLauncher>) {
        if let Some(running) = self.running.lock().unwrap().as_ref() {
            running.shared.bench.measure_with(launcher.clone());
        }
        *self.bench.lock().unwrap() = Some(launcher);
    }

    /// The running agent has these drives, and none of the real computer.
    pub(crate) fn drives_with(&self, volumes: Vec<Volume>) {
        self.shared().disk.list_with(Arc::new(Drives { volumes, held: None }));
    }

    /// The system gives the running agent no list of its drives.
    pub(crate) fn drives_unread(&self, why: &'static str) {
        self.shared().disk.list_anew_with(Arc::new(NoDrives(why)));
    }

    /// Whoever asks the running agent for the drives next is told these, but only once the sender is dropped. The flag: somebody waits.
    pub(crate) fn drives_held(&self, volumes: Vec<Volume>) -> (Arc<AtomicBool>, Sender<()>) {
        let (goes_on, waits) = channel();
        let begun = Arc::<AtomicBool>::default();
        let held = Some((begun.clone(), Mutex::new(waits)));
        self.shared().disk.list_anew_with(Arc::new(Drives { volumes, held }));
        (begun, goes_on)
    }

    /// What the running agent works with.
    pub(crate) fn shared(&self) -> Arc<dyno_agent::agent::Shared> {
        self.running.lock().unwrap().as_ref().expect("the agent runs").shared.clone()
    }

    /// The running agent takes this system for its own, and asks these tools instead of the computer's.
    pub(crate) fn tools(&self, os: &'static str, tools: Arc<Tools>) {
        let extras = &self.shared().extras;
        extras.use_os(os);
        extras.use_tools(tools);
    }

    /// Whether it runs, for a report: it never waits, because the start itself may be what hangs.
    pub(crate) fn running_now(&self) -> &'static str {
        match self.running.try_lock() {
            Ok(running) if running.as_ref().is_some_and(|r| !r.stopped()) => "yes",
            Ok(_) if self.launched.load(Ordering::SeqCst) => "no, it has ended",
            Ok(_) => "no, its start has not come to an end",
            Err(_) => "not known, somebody holds it",
        }
    }

    pub(crate) fn runs(&self) -> bool {
        self.running.lock().unwrap().as_ref().is_some_and(|r| !r.stopped())
    }
}

impl Launcher for InProcess {
    fn launch(&self) -> Result<(), String> {
        if self.runs() {
            return Ok(());
        }
        if self.refuses.load(Ordering::SeqCst) {
            return Err("The test keeps the agent away.".into());
        }
        note(&self.log, "agent launched");
        let log = self.log.clone();
        let shows = Box::new(move |path: &std::path::Path| {
            // The system's own window opens for nothing that isn't there.
            if !path.exists() {
                return Err(PlatformError::Failed("It is not there any more.".into()));
            }
            note(&log, format!("shows {}", path.display()));
            Ok(())
        });
        let helper = self.helper.lock().unwrap().clone();
        let (dirs, platform, details) = (self.dirs.clone(), self.fake.platform(), Box::new(self.fake.clone()));
        // The windows show the times of this computer, so the agent's days are of the same zone, as in the program.
        let platform = dyno_platform::Platform {
            zone: Arc::new(dyno_platform::zone::SystemZone),
            ..platform
        };
        let running = match helper {
            Some(helper) => Running::start_with_helper(dirs, platform, details, shows, helper.wiring())?,
            None => Running::start(dirs, platform, details, shows)?,
        };
        if let Some(launcher) = self.bench.lock().unwrap().clone() {
            running.shared.bench.measure_with(launcher);
        }
        *self.running.lock().unwrap() = Some(running);
        self.launched.store(true, Ordering::SeqCst);
        Ok(())
    }
    fn child(&self) -> Child {
        if self.runs() {
            Child::Running { pid: std::process::id() }
        } else if self.launched.load(Ordering::SeqCst) {
            Child::Exited { code: Some(0) }
        } else {
            Child::None
        }
    }
    fn finish(&self, _: Duration) {
        if let Some(r) = self.running.lock().unwrap().take() {
            r.stop();
        }
    }
}

/// How a made-up helper stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Is {
    Off,
    Starting,
    On,
}

/// A helper that isn't there. When somebody installs or removes it, the system's question is open until the test answers it.
pub(crate) struct MadeUpHelper {
    is: Mutex<Is>,
    /// How often the system asked the person.
    pub prompts: AtomicU32,
    answers: Mutex<Receiver<Result<(), String>>>,
    /// Once it is installed it never gets further than its start.
    pub hangs: AtomicBool,
}

impl MadeUpHelper {
    /// With the way to answer the system's question.
    pub(crate) fn new(is: Is) -> (Arc<Self>, Sender<Result<(), String>>) {
        let (answer, answers) = channel();
        let this = Self {
            is: Mutex::new(is),
            prompts: AtomicU32::new(0),
            answers: Mutex::new(answers),
            hangs: AtomicBool::new(false),
        };
        (Arc::new(this), answer)
    }

    pub(crate) fn now(&self, is: Is) {
        *self.is.lock().unwrap() = is;
    }

    fn wiring(self: &Arc<Self>) -> HelperWiring {
        let link = HelperLink::new(
            Box::new(Reached(self.clone())) as Box<dyn HelperTransport>,
            Arc::new(paddock_jobs::time::SystemClock),
        );
        let installer = Box::new(Reached(self.clone()));
        HelperWiring {
            centre: HelperCentre::new(link, HelperHost::Linux, Ok(()), MIN_HELPER_VERSION, installer),
            local_memory: Box::new(|total| MemoryLayout::TotalOnly {
                total,
                reason: Unavailable::linux_dmi_root_only(),
            }),
        }
    }

    fn asks(&self, then: Is) -> Result<(), String> {
        self.prompts.fetch_add(1, Ordering::SeqCst);
        let answer = self.answers.lock().unwrap().recv();
        answer.unwrap_or_else(|_| Err("The test is over.".into()))?;
        self.now(then);
        Ok(())
    }
}

struct Reached(Arc<MadeUpHelper>);

impl HelperTransport for Reached {
    fn call(&self, request: HelperRequest) -> Result<HelperReply, TransportError> {
        let is = *self.0.is.lock().unwrap();
        match (is, request) {
            (Is::Off, _) => Err(TransportError::Absent),
            (Is::Starting, _) => Err(TransportError::Starting("It is not up yet.".into())),
            (Is::On, HelperRequest::Info) => {
                let info = HelperInfo {
                    version: MIN_HELPER_VERSION.into(),
                    api: HELPER_API,
                    host: HelperHost::Linux,
                    agent_exe: "made-up".into(),
                };
                let caller = CallerView {
                    scope: Visibility::Full,
                    tools: vec![],
                };
                Ok(HelperReply::About(info, caller))
            }
            (Is::On, HelperRequest::Audit(_)) => Ok(HelperReply::Entries(vec![])),
            (Is::On, _) => Err(TransportError::Silent("The made-up helper reads nothing.".into())),
        }
    }
}

impl HelperInstaller for Reached {
    fn install(&mut self, _: HelperAction) -> Result<(), String> {
        let hangs = self.0.hangs.load(Ordering::SeqCst);
        self.0.asks(if hangs { Is::Starting } else { Is::On })
    }
    fn uninstall(&mut self) -> Result<(), String> {
        self.0.asks(Is::Off)
    }
    fn may_be_registered(&self) -> bool {
        *self.0.is.lock().unwrap() != Is::Off
    }
}

/// Programs of a system that aren't there. One that nobody named is not available.
pub(crate) struct Tools {
    says: Mutex<Vec<(&'static str, String)>>,
    /// They answer when the other end is dropped.
    waits: Mutex<Option<Receiver<()>>>,
    begun: AtomicBool,
}

impl Tools {
    pub(crate) fn new<const N: usize>(says: [(&'static str, &str); N]) -> Arc<Tools> {
        Arc::new(Tools {
            says: Mutex::new(says.map(|(program, words)| (program, words.to_string())).into()),
            waits: Mutex::new(None),
            begun: AtomicBool::new(false),
        })
    }

    /// From now on this one says something else.
    pub(crate) fn says_now(&self, program: &'static str, words: &str) {
        let mut says = self.says.lock().unwrap();
        says.retain(|(name, _)| *name != program);
        says.push((program, words.to_owned()));
    }

    /// Somebody runs one of them, or has.
    pub(crate) fn have_begun(&self) -> bool {
        self.begun.load(Ordering::SeqCst)
    }

    /// These answer only once the sender is dropped.
    pub(crate) fn held<const N: usize>(says: [(&'static str, &str); N]) -> (Arc<Tools>, Sender<()>) {
        let (goes_on, waits) = channel();
        let tools = Tools::new(says);
        *tools.waits.lock().unwrap() = Some(waits);
        (tools, goes_on)
    }
}

impl ToolRunner for Tools {
    fn run_tool(&self, tool: &Tool, _: Duration) -> Result<ToolOutput, PlatformError> {
        self.begun.store(true, Ordering::SeqCst);
        if let Some(waits) = &*self.waits.lock().unwrap() {
            // An error is that the other end went, and that is what it waits for.
            let _ = waits.recv();
        }
        let program = tool.program.rsplit(['/', '\\']).next().unwrap_or_default();
        let known = self.says.lock().unwrap().iter().find(|(name, _)| *name == program).cloned();
        let (_, words) = known.ok_or_else(|| PlatformError::Unsupported(format!("{program} is not available on this computer.")))?;
        Ok(ToolOutput {
            ok: true,
            stdout: words,
            error: String::new(),
        })
    }
}

struct NoDrives(&'static str);

impl VolumeLister for NoDrives {
    fn list(&self) -> Result<Vec<ListedVolume>, String> {
        Err(self.0.into())
    }
}

struct Drives {
    volumes: Vec<Volume>,
    held: Option<(Arc<AtomicBool>, Mutex<Receiver<()>>)>,
}

impl VolumeLister for Drives {
    /// Of the drive whose folder it is in.
    fn identity_of(&self, folder: &Path) -> std::io::Result<String> {
        // A folder that was opened has its whole path, and Windows writes that in a way of its own.
        let is_on = |v: &&Volume| {
            let mount = Path::new(&v.mount);
            folder.starts_with(mount) || mount.canonicalize().is_ok_and(|mount| folder.starts_with(mount))
        };
        let on = self.volumes.iter().filter(is_on);
        let drive = on.max_by_key(|v| v.mount.len()).and_then(|v| v.identity.clone());
        drive.ok_or_else(|| std::io::Error::other("no drive of these"))
    }

    fn list(&self) -> Result<Vec<ListedVolume>, String> {
        let listed = |volume: &Volume| ListedVolume {
            volume: volume.clone(),
            root: PathBuf::from(&volume.mount),
            folder: None,
        };
        if let Some((begun, waits)) = &self.held {
            begun.store(true, Ordering::SeqCst);
            // An error is that the other end went, and that is what it waits for.
            let _ = waits.lock().unwrap().recv();
        }
        Ok(self.volumes.iter().map(listed).collect())
    }
}

/// Measures nothing. It gives a number at once, or runs until somebody ends it.
pub(crate) struct Measures {
    until_stopped: bool,
    /// None: it fails.
    value: Mutex<Option<f64>>,
    /// The graphics adapters that it lists, or why it can't.
    pub adapters: Mutex<Result<Vec<GpuAdapter>, String>>,
    /// What it was asked to measure.
    pub asked: Mutex<Vec<ChildRequest>>,
}

impl Measures {
    pub(crate) fn at_once(value: f64) -> Arc<Self> {
        Arc::new(Self {
            until_stopped: false,
            value: Mutex::new(Some(value)),
            adapters: Mutex::new(Ok(Vec::new())),
            asked: Mutex::default(),
        })
    }

    pub(crate) fn until_stopped() -> Arc<Self> {
        Arc::new(Self {
            until_stopped: true,
            value: Mutex::default(),
            adapters: Mutex::new(Ok(Vec::new())),
            asked: Mutex::default(),
        })
    }

    /// The next run finds this.
    pub(crate) fn finds(&self, value: f64) {
        *self.value.lock().unwrap() = Some(value);
    }

    /// The next run fails.
    pub(crate) fn fails(&self) {
        *self.value.lock().unwrap() = None;
    }
}

impl BenchLauncher for Measures {
    fn gpu_adapters(&self) -> Result<Vec<GpuAdapter>, String> {
        self.adapters.lock().unwrap().clone()
    }

    fn run(&self, request: &ChildRequest, events: &dyn ChildEvents) -> (BenchStatus, Leftover) {
        self.asked.lock().unwrap().push(request.clone());
        if self.until_stopped {
            while events.stop().is_none() {
                // clock: data — how often the made-up program looks for its stop
                std::thread::sleep(Duration::from_millis(5));
            }
            let reason = "Cancelled.".into();
            return (BenchStatus::Stopped { reason }, Leftover::Nobody);
        }
        let Some(value) = *self.value.lock().unwrap() else {
            let reason = "The made-up program ended.".into();
            return (BenchStatus::Failed { reason }, Leftover::Nobody);
        };
        let mut metric = BenchMetric::higher("cpu-int-single", "Integer, one core", value, "MB/s");
        (metric.samples, metric.min, metric.max) = (vec![value; 3], value, value);
        (BenchStatus::Done { metrics: vec![metric] }, Leftover::Nobody)
    }
}

/// Hears everything and keeps nothing.
struct Deaf;

impl Sink for Deaf {
    fn live(&self, _: LiveUpdate) {}
    fn alert(&self, _: Alert) {}
    fn activity(&self, _: ActivityEntry) {}
    fn agent(&self, _: AgentStatus) {}
}

/// A link and its agent.
pub(crate) struct Rig {
    pub link: Arc<AgentLink>,
    pub agent: InProcess,
    tmp: paddock_testkit::PrivateTemp,
}

impl Rig {
    pub(crate) fn dir(&self) -> &Path {
        self.tmp.path()
    }
    pub(crate) fn agent_runs(&self) -> bool {
        self.agent.runs()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.link.quit();
    }
}

/// A link that nobody listens to, connected to its agent.
pub(crate) fn connected() -> Rig {
    connected_to(Arc::new(Deaf))
}

/// A link that tells `sink`, connected to its agent.
pub(crate) fn connected_to(sink: Arc<dyn Sink>) -> Rig {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = Dirs::at(tmp.path().join("data"));
    let agent = InProcess::new(dirs.clone(), Log::default());
    let link = AgentLink::new(dirs, env!("CARGO_PKG_VERSION"), sink, Box::new(agent.clone()));
    link.spawn().unwrap();
    paddock_testkit::wait::wait_until("the link is connected", || link.connected());
    Rig { link, agent, tmp }
}

/// A link that was never started: it has the folders and answers no request.
pub(crate) fn idle_link(dir: &Path) -> Arc<AgentLink> {
    let dirs = Dirs::at(dir.join("data"));
    let agent = InProcess::new(dirs.clone(), Log::default());
    AgentLink::new(dirs, env!("CARGO_PKG_VERSION"), Arc::new(Deaf), Box::new(agent))
}

/// The settings in the folder `data` say that Dyno starts at login.
pub(crate) fn at_login(data: &Path) {
    paddock_env::create_private_dir_all(data).unwrap();
    std::fs::write(Dirs::at(data).settings(), r#"{"launchAtLogin":true}"#).unwrap();
}

/// What happens once.
type Once = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;

/// A start-at-login that writes down what it was asked and touches no real registration.
#[derive(Clone)]
pub(crate) struct FakeLogin {
    pub log: Log,
    pub state: Arc<Mutex<Result<ServiceState, String>>>,
    /// Why nothing may be registered from here, if so.
    pub refused: Option<String>,
    pub in_appimage: bool,
    /// Taking the service away ends its agent, as macOS does.
    pub ends: Once,
    /// The next registration fails with this.
    pub fails: Arc<Mutex<Option<String>>>,
    /// A registration waits until it is cancelled.
    pub waits: bool,
    /// A registration is in a step of the system that no cancel ends: it goes on until this is true.
    pub step: Option<Arc<AtomicBool>>,
    pub marker: Option<PathBuf>,
    /// What the system says about the app's own item.
    pub item: paddock_desktop::login::Memory,
    pub files: paddock_service::testing::FakeSystem,
    /// The agent that the service runs: only the system's command ends it, and a resume starts it again.
    pub service: Arc<Mutex<Option<InProcess>>>,
    /// The system answers nothing about the service's job, as a `launchctl` that is stuck: its state says only that it is installed.
    pub silent: Arc<AtomicBool>,
}

impl FakeLogin {
    pub(crate) fn new(dir: &Path) -> FakeLogin {
        FakeLogin {
            log: Log::default(),
            state: Arc::new(Mutex::new(Ok(ServiceState::default()))),
            refused: None,
            in_appimage: false,
            ends: Arc::default(),
            fails: Arc::default(),
            waits: false,
            step: None,
            marker: Some(dir.join("first-run")),
            item: paddock_desktop::login::Memory::default(),
            files: paddock_service::testing::FakeSystem::default(),
            service: Arc::default(),
            silent: Arc::default(),
        }
    }

    /// The service is `installed` and runs the agent, or not.
    pub(crate) fn with_state(self, installed: bool, supervises: bool) -> FakeLogin {
        *self.state.lock().unwrap() = Ok(ServiceState {
            installed,
            supervises,
            pending: false,
        });
        self
    }

    /// Whether the system runs the agent.
    pub(crate) fn supervises(&self) -> bool {
        self.state.lock().unwrap().as_ref().is_ok_and(|s| s.supervises)
    }

    fn supervise(&self, on: bool) {
        if let Ok(state) = self.state.lock().unwrap().as_mut() {
            state.supervises = on;
        }
    }

    /// The service runs `agent` from now on, as systemd does it: on every system the test asks the stand-in, never the computer.
    pub(crate) fn runs(&self, agent: InProcess) {
        use paddock_service::port::Output;
        agent.launch().unwrap();
        *self.service.lock().unwrap() = Some(agent.clone());
        let (asked, stopped) = (self.clone(), self.clone());
        self.files.on("systemctl --user is-active", move |_, _| {
            Ok(Output::ok(if asked.supervises() { "active\n" } else { "inactive\n" }))
        });
        self.files.on("systemctl --user stop", move |_, _| {
            agent.finish(Duration::ZERO);
            stopped.supervise(false);
            Ok(Output::code(0))
        });
    }

    fn one(&self, kind: &'static str, cancel: Option<OpCancel>) -> Item {
        Item {
            login: self.clone(),
            kind,
            cancel,
        }
    }
}

/// One registration of a [`FakeLogin`].
struct Item {
    login: FakeLogin,
    kind: &'static str,
    cancel: Option<OpCancel>,
}

impl Item {
    fn did(&self, what: &str) {
        note(&self.login.log, format!("{} {what}", self.kind));
    }
}

impl paddock_service::login::LoginService for Item {
    fn install(&mut self) -> Result<(), String> {
        self.did("install");
        if self.login.waits {
            let cancel = self.cancel.clone().unwrap();
            paddock_testkit::wait::wait_until("the registration is cancelled", || cancel.is_cancelled());
            return Err("cancelled".into());
        }
        if let Some(over) = &self.login.step {
            paddock_testkit::wait::wait_until("the system's step is over", || over.load(Ordering::SeqCst));
        }
        self.login.fails.lock().unwrap().take().map_or(Ok(()), Err)
    }
    fn uninstall(&mut self) -> Result<(), String> {
        self.did("uninstall");
        if let Some(ends) = self.login.ends.lock().unwrap().take() {
            ends();
        }
        self.login.fails.lock().unwrap().take().map_or(Ok(()), Err)
    }
}

impl AgentService for Item {
    fn state(&mut self) -> Result<ServiceState, String> {
        self.did("asked whether it runs");
        let mut state = self.login.state.lock().unwrap().clone()?;
        state.supervises &= !self.login.silent.load(Ordering::SeqCst);
        Ok(state)
    }
    fn repair(&mut self, _: crate::login::AnswerFn) -> Result<bool, String> {
        self.did("repair");
        Ok(true)
    }
    fn stop_mechanism(&mut self) -> Result<Option<paddock_service::stop::StopMechanism>, String> {
        self.did("asked how to stop it");
        if self.login.silent.load(Ordering::SeqCst) {
            return Err("launchctl print: no answer".into());
        }
        let state = self.login.state.lock().unwrap().clone()?;
        let runs = state.supervises && self.login.service.lock().unwrap().is_some();
        Ok(runs.then(|| paddock_service::stop::StopMechanism::SystemdUser {
            unit: "paddock-dyno-agent.service".into(),
        }))
    }
    fn resume(&mut self) -> Result<bool, String> {
        self.did("resume");
        if self.login.silent.load(Ordering::SeqCst) {
            return Err("The service could not be started again.".into());
        }
        if let Some(agent) = self.login.service.lock().unwrap().as_ref() {
            agent.launch()?;
            self.login.supervise(true);
        }
        Ok(true)
    }
    fn resume_replaced(&mut self) -> Result<bool, String> {
        self.did("replaced files");
        self.login.fails.lock().unwrap().take().map_or(Ok(()), Err)?;
        self.resume()
    }
}

impl Autostart for Item {
    fn set(&mut self, on: bool) -> Result<(), String> {
        self.did(&format!("{on}"));
        paddock_desktop::login::Item::set(&mut self.login.item, on)
    }
    fn follow(&mut self) -> Result<bool, String> {
        self.did("follow");
        Ok(true)
    }
}

impl LoginSystem for FakeLogin {
    fn service(&self, cancel: OpCancel) -> Box<dyn AgentService> {
        Box::new(self.one("service", Some(cancel)))
    }
    fn first_run_service(&self, cancel: OpCancel) -> Box<dyn AgentService> {
        Box::new(self.one("first-run service", Some(cancel)))
    }
    fn autostart(&self) -> Box<dyn Autostart> {
        Box::new(self.one("app item", None))
    }
    fn location(&self) -> Result<(), String> {
        self.refused.clone().map_or(Ok(()), Err)
    }
    fn in_appimage(&self) -> bool {
        self.in_appimage
    }
    fn app_item(&self) -> Box<dyn paddock_desktop::login::Item> {
        Box::new(self.item.clone())
    }
    fn first_run_marker(&self) -> Option<PathBuf> {
        self.marker.clone()
    }
    fn system(&self, _: Option<Duration>) -> Box<dyn paddock_service::System> {
        Box::new(self.files.clone())
    }
    fn probe(&self) -> ServiceProbe {
        let me = self.clone();
        Arc::new(move || {
            note(&me.log, "probe");
            me.state.lock().unwrap().clone().map_err(|_| crate::link::ServiceNotKnown)
        })
    }
}

/// What a [`Scripted`] agent answers; `None` is no answer.
type Answer = Box<dyn Fn(&Request) -> Option<Reply> + Send + Sync>;

/// An agent whose answers a test names. It writes down every request.
pub(crate) struct Scripted {
    pub connected: bool,
    pub asked: Mutex<Vec<Request>>,
    answer: Answer,
}

impl Scripted {
    pub(crate) fn new(answer: impl Fn(&Request) -> Option<Reply> + Send + Sync + 'static) -> Arc<Scripted> {
        Arc::new(Scripted {
            connected: true,
            asked: Mutex::default(),
            answer: Box::new(answer),
        })
    }

    pub(crate) fn asked(&self) -> Vec<Request> {
        self.asked.lock().unwrap().clone()
    }
}

impl crate::link::Agent for Scripted {
    fn call(&self, request: Request) -> Result<Reply, CommandError> {
        let answer = (self.answer)(&request);
        self.asked.lock().unwrap().push(request);
        answer.ok_or_else(|| CommandError::new(ErrorCode::Timeout, "The script has no answer."))
    }
    fn call_as(&self, request: Request, _: Wants, _: Option<&crate::link::AgentRun>) -> Result<Reply, CommandError> {
        self.call(request)
    }
    fn call_within(&self, request: Request, _: Duration) -> Result<Reply, CommandError> {
        self.call(request)
    }
    fn connected(&self) -> bool {
        self.connected
    }
}

/// A reading whose agent used this much of the processor.
pub(crate) fn live(agent_cpu: f32) -> LiveUpdate {
    // Each is of a moment of its own, as real ones are.
    static AT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1);
    let at = AT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    LiveUpdate {
        system: dyno_platform::fake::quiet_sample(dyno_core::time::Timestamp(at)),
        pressure: dyno_core::metrics::MemoryPressure::Normal,
        top_cpu: Vec::new(),
        top_memory: Vec::new(),
        overhead: dyno_core::protocol::Overhead {
            agent: Some(dyno_core::protocol::OwnCost {
                cpu: Measured::Value(agent_cpu),
                memory: Measured::Value(45 << 20),
            }),
            sampling_interval_ms: 1_000,
            ..Default::default()
        },
        processes: None,
        groups: None,
        other_users: None,
        via: Default::default(),
    }
}

/// An alert with this id.
pub(crate) fn alert(id: &str) -> Alert {
    Alert {
        id: id.into(),
        at: dyno_core::time::Timestamp(1),
        kind: dyno_core::alerts::AlertKind::LowDisk,
        severity: dyno_core::health::Severity::Warning,
        title: String::new(),
        detail: String::new(),
    }
}

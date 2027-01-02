//! The start of Dyno's own part: the shell, the link to the agent and the work that goes on beside them. [`start`] is the one way there;
//! the window layer hands in its [`Parts`] and keeps [`Started`].

use crate::background;
use crate::front::Front;
use crate::gate::StartGate;
use crate::health::Hub;
use crate::link::{self, AgentLink, Launcher, WantedKey};
use crate::login::{self, LoginSystem};
use crate::service_ops::{OpCancel, ServiceOps};
use crate::shell::{self, Shell, TrayPixels};
use crate::{logging, quit, VERSION};
use dyno_agent::paths::Dirs;
use std::sync::Arc;
use std::time::Duration;

/// When the work beside the link happens.
#[derive(Debug, Clone, Copy)]
pub struct Paces {
    /// Between two looks at whether a service keeps measuring after Quit (the first is at once).
    pub words: Duration,
    /// Between two repeats of the agent's state for a window that opened late.
    pub status: Duration,
    /// Before the service's registration is looked at once.
    pub repair: Duration,
}

impl Default for Paces {
    fn default() -> Self {
        Paces {
            words: Duration::from_secs(60),
            status: Duration::from_secs(3),
            repair: Duration::from_secs(5),
        }
    }
}

/// Dyno's own part of a problem report, for the agent's folders and what the agent says.
pub type ReportSections = fn(&Dirs, Arc<dyn crate::report::AgentPort>) -> Vec<Arc<dyn paddock_diag::Section>>;

/// What the start works with. [`Parts::installed`] fills in what belongs to the installed app.
pub struct Parts {
    /// Dyno's data folder.
    pub dirs: Dirs,
    /// Starts the app's own agent.
    pub launcher: Box<dyn Launcher>,
    /// Which build of the agent this app wants.
    pub wanted: WantedKey,
    /// Start at login, as this system does it.
    pub login: Arc<dyn LoginSystem>,
    /// The windows.
    pub front: Arc<dyn Front>,
    /// Draws the tray.
    pub pixels: Arc<dyn TrayPixels>,
    /// The rows on the status bar.
    pub hub: Hub,
    /// The app's own jobs.
    pub jobs: Arc<paddock_jobs::JobRegistry>,
    /// The time.
    pub clock: Arc<dyn paddock_jobs::Clock>,
    /// When the work beside the link happens.
    pub paces: Paces,
    /// What Dyno adds to a problem report.
    pub report: ReportSections,
    /// Looks for the program that others start to ask Dyno.
    pub mcp_program: fn() -> Result<crate::ai_access::Program, String>,
    /// The folder with `paddock-setup.exe` (Windows, when Dyno is installed).
    #[cfg(windows)]
    pub setup_dir: Option<std::path::PathBuf>,
}

impl Parts {
    /// The parts of the installed app: the agent beside the program, this system's start at login and the real clock.
    pub fn installed(
        dirs: Dirs,
        front: Arc<dyn Front>,
        pixels: Arc<dyn TrayPixels>,
        hub: Hub,
        jobs: Arc<paddock_jobs::JobRegistry>,
    ) -> Parts {
        Parts {
            launcher: app_launcher(&dirs),
            dirs,
            // The version and the build id of the agent file that would be started, read again when that file changes: a rebuild of the
            // same version is another build, and an app that was updated while it runs uses the new build's agent. It is read on the
            // link's threads, so it never delays a window.
            wanted: link::ports::wanted_key_source(VERSION, login::agent_program),
            login: Arc::new(login::ThisSystem),
            front,
            pixels,
            hub,
            jobs,
            clock: Arc::new(paddock_jobs::SystemClock),
            paces: Paces::default(),
            report: crate::report::sections,
            mcp_program: crate::ai_access::Program::find,
            #[cfg(windows)]
            setup_dir: crate::per_machine::install_dir(),
        }
    }
}

/// What runs after [`start`].
pub struct Started {
    /// The shell between the agent, the windows and the tray.
    pub shell: Arc<Shell>,
    /// The link to the agent.
    pub link: Arc<AgentLink>,
    /// The service operations that Quit ends.
    pub ops: Arc<ServiceOps>,
    /// Start at login, as this system does it.
    pub login: Arc<dyn LoginSystem>,
}

impl Started {
    /// What "Quit and stop measuring" works on ([`quit::stop_all`]).
    pub fn stop_steps(&self) -> quit::ThisDyno {
        quit::ThisDyno {
            link: self.link.clone(),
            ops: self.ops.clone(),
            login: self.login.clone(),
        }
    }
}

/// How the app starts its own agent ([`link::launch_route`]): as a launchd job on macOS, as its child elsewhere.
pub fn app_launcher(dirs: &Dirs) -> Box<dyn Launcher> {
    let route = link::launch_route(std::env::consts::OS);
    logging::info(&format!(
        "the app starts its own agent {}",
        match route {
            link::LaunchRoute::Launchd => "as a launchd job",
            link::LaunchRoute::Child => "as its child process",
        }
    ));
    match route {
        #[cfg(target_os = "macos")]
        link::LaunchRoute::Launchd => Box::new(link::LaunchdLauncher::new(
            login::agent_program,
            link::launchd::Setup {
                dirs: dirs.clone(),
                uid: paddock_service::native::current_uid(),
                grace: link::driver::END_GRACE,
                sys: Box::new(paddock_service::system::RealSystem::new().with_timeout(Duration::from_secs(5))),
                clock: Arc::new(paddock_jobs::SystemClock),
            },
        )),
        _ => {
            let _ = dirs;
            Box::new(link::ProcessLauncher::new(login::agent_program))
        }
    }
}

/// Starts Dyno's own part and returns at once: the shell, the first tray icons, the link (which finds the agent or starts one), and
/// beside them the words of Quit, the repeated status and one look at the service's registration.
///
/// # Errors
/// The data folder is refused ([`StartGate::open`]; then nothing was read, written or started), or the link's thread could not start.
pub fn start(parts: Parts) -> std::io::Result<Started> {
    // The app's start asks the same before it builds anything (`gate::start`). Asked here again, no caller can go around it.
    if let Err(text) = StartGate::open(&parts.dirs) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, text));
    }
    logging::info(&format!(
        "Dyno {VERSION} starting (OS {}, {}; UptimeMs {})",
        dyno_agent::logging::os_version(),
        dyno_agent::logging::arch(),
        logging::uptime_ms()
    ));
    let ops = Arc::new(ServiceOps::default());
    let shell = Shell::new(shell::Parts {
        front: parts.front,
        pixels: parts.pixels,
        hub: parts.hub.clone(),
        jobs: parts.jobs,
        ops: ops.clone(),
        login: parts.login.clone(),
        items: shell::saved_items(&parts.dirs.settings()),
        clock: parts.clock,
    });
    let link = AgentLink::new(parts.dirs, VERSION, shell.clone(), parts.launcher);
    link.set_wanted_source(parts.wanted);
    #[cfg(windows)]
    if let Some(dir) = &parts.setup_dir {
        crate::health::check_setup_version(&parts.hub, dir);
    }
    parts.hub.attach_link(link.clone());
    // The first run's registration comes before the link starts an agent, on a thread that the link waits for (it may open System
    // Settings or wait for systemctl, ER-17). So the link finds a service that runs the agent, and starts none of its own beside it.
    let (first_ops, first_link, first_login) = (ops.clone(), link.clone(), parts.login.clone());
    link.before_first_launch(Box::new(move || {
        before_the_first_agent(&first_ops, &first_link, first_login.as_ref())
    }));
    link.set_service_probe(parts.login.probe());
    // Before the link runs, so that no picture comes for an icon that is not there.
    shell.make_first_icons();
    link.spawn()?;
    beside_the_link(&shell, &link, &ops, &parts.login, parts.paces);
    Ok(Started {
        shell,
        link,
        ops,
        login: parts.login,
    })
}

/// Brings back an agent that was stopped on request ("Quit and stop measuring"), then registers the start at login on a first run.
pub(crate) fn before_the_first_agent(ops: &ServiceOps, link: &AgentLink, login: &dyn LoginSystem) {
    // An operation of its own: Quit cancels it and waits for it, and after Quit it does not run. It would register the service again
    // behind "Quit and stop measuring".
    let ran = ops.run(|cancel| {
        quit::resume_at_start(
            link.dirs.root(),
            &|| login.service(OpCancel::only_to_look()).state(),
            login.location(),
            login.service(cancel).as_mut(),
        );
    });
    if ran.is_none() {
        logging::info("resume at start: the app is quitting, the stopped service stays stopped");
    }
    login::run_first_run(login, ops, link, false);
}

/// The work beside the link, each part on a thread of its own.
fn beside_the_link(shell: &Arc<Shell>, link: &Arc<AgentLink>, ops: &Arc<ServiceOps>, login: &Arc<dyn LoginSystem>, paces: Paces) {
    // Quit says "keeps measuring" while a service runs the agent. The system can take seconds to answer.
    let (words, probe) = (shell.clone(), login.probe());
    let look = move || {
        // Not known: the last words stay, and the probe has logged why.
        if let Ok(service) = probe() {
            words.set_keeps_measuring(quit::keeps_measuring(service));
        }
    };
    // thread: it only changes the words of the tray menu.
    background::run("dyno-quit-words", move || {
        look();
        // thread: as above, again and again.
        background::every("dyno-quit-words", paces.words, look);
    });
    let status = shell.clone();
    // thread: it runs for as long as the program, and what it tells goes through the bridge.
    background::every("dyno-status-beat", paces.status, move || status.replay_status());
    // Windows has no service: the app's own logon entry starts it, and `Shell::settings_changed` writes that one again.
    if !cfg!(windows) {
        repair_the_service(link.clone(), ops.clone(), login.clone(), paces.repair);
    }
}

/// After an update launchd may refuse the registered agent (a rebuilt app has a new code identity on macOS) or keep the old job. The
/// registration is replaced once per version and whenever launchd says it is stale (`paddock_service::Manager::on_start`), so measuring
/// goes on without the user's help.
fn repair_the_service(link: Arc<AgentLink>, ops: Arc<ServiceOps>, login: Arc<dyn LoginSystem>, after: Duration) {
    // thread: nobody waits for it, and Quit knows of it through `ops`.
    background::run("dyno-service-repair", move || {
        std::thread::sleep(after);
        // Quit waits for it from here on, and not for the pause before.
        let looked = ops.run(|cancel| login.service(cancel).repair(Arc::new(move || link.connected())));
        match looked {
            Some(Ok(true)) => logging::warn("registered the agent service again (a new version, or launchd refused the old registration)"),
            Some(Ok(false)) => {}
            Some(Err(e)) => logging::warn(&format!("the agent service could not be registered again: {e}")),
            None => logging::info("the service's registration is not looked at: the app is quitting"),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::AgentState;
    use crate::front::fake::FakeFront;
    use crate::front::Push;
    use crate::link::machine::Phase;
    use crate::testrig::{at_login, noted, FakeLogin, InProcess};
    use paddock_testkit::wait::wait_until;

    /// Soon enough for a test, and never while something else is still being looked at.
    const SOON: Paces = Paces {
        words: Duration::from_millis(5),
        status: Duration::from_millis(5),
        repair: Duration::ZERO,
    };

    struct Rig {
        started: Started,
        front: Arc<FakeFront>,
        login: FakeLogin,
        agent: InProcess,
        pixels: Arc<Words>,
        _tmp: paddock_testkit::PrivateTemp,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.started.link.quit();
        }
    }

    /// A tray that remembers what Quit said, and in which order icons were made and drawn.
    #[derive(Default)]
    struct Words(std::sync::Mutex<Vec<bool>>, crate::testrig::Log);

    impl TrayPixels for Words {
        fn sync_items(&self, specs: &[crate::tray_model::ItemSpec], initial: &[(String, crate::tray_model::Frame)]) {
            let ids: Vec<_> = specs.iter().map(|s| s.id.as_str()).collect();
            assert_eq!(
                ids,
                initial.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
                "a first picture for each"
            );
            crate::testrig::note(&self.1, format!("make {}", ids.join(" ")));
        }
        fn paint(&self, item: &str, _: &crate::tray_model::Frame) {
            crate::testrig::note(&self.1, format!("paint {item}"));
        }
        fn show_disconnected(&self, _: &[(String, crate::tray_model::Frame)]) {}
        fn set_power_menu(&self, _: Option<&crate::power_menu::Menu>) {}
        fn set_wol_menu(&self, _: Option<&crate::wol_menu::Menu>) {}
        fn set_keeps_measuring(&self, keeps: bool) {
            self.0.lock().unwrap().push(keeps);
        }
    }

    fn jobs() -> Arc<paddock_jobs::JobRegistry> {
        struct Nobody;
        impl paddock_jobs::EventSink for Nobody {
            fn emit(&self, _: &paddock_jobs::JobSnapshot) {}
        }
        Arc::new(paddock_jobs::JobRegistry::with_clock(
            Arc::new(Nobody),
            Arc::new(paddock_jobs::SystemClock),
            0,
        ))
    }

    /// The parts of a start in `dir`: the agent runs in this process, the login writes down what it was asked.
    fn parts(dir: &std::path::Path, login: &FakeLogin, front: &Arc<FakeFront>, pixels: &Arc<Words>) -> (Parts, InProcess) {
        let dirs = Dirs::at(dir.join("data"));
        let agent = InProcess::new(dirs.clone(), login.log.clone());
        let parts = Parts {
            dirs,
            launcher: Box::new(agent.clone()),
            wanted: Arc::new(|| VERSION.to_string()),
            login: Arc::new(login.clone()),
            front: front.clone(),
            pixels: pixels.clone(),
            hub: Hub::default(),
            jobs: jobs(),
            clock: Arc::new(paddock_jobs::SystemClock),
            paces: SOON,
            report: |_, _| Vec::new(),
            mcp_program: || Err("no test asks for it".into()),
            #[cfg(windows)]
            setup_dir: None,
        };
        (parts, agent)
    }

    fn started_with(prepare: impl FnOnce(&std::path::Path), login: impl FnOnce(FakeLogin) -> FakeLogin) -> Rig {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        prepare(&tmp.path().join("data"));
        let login = login(FakeLogin::new(tmp.path()));
        let (front, pixels) = (Arc::new(FakeFront::default()), Arc::new(Words::default()));
        let (parts, agent) = parts(tmp.path(), &login, &front, &pixels);
        let started = start(parts).unwrap();
        Rig {
            started,
            front,
            login,
            agent,
            pixels,
            _tmp: tmp,
        }
    }

    /// Where `what` stands in the log; the test fails with the whole log when it isn't there.
    fn at(log: &[String], what: &str) -> usize {
        log.iter()
            .position(|l| l == what)
            .unwrap_or_else(|| panic!("no {what:?} in {log:?}"))
    }

    #[test]
    fn a_first_run_registers_the_start_at_login_before_the_app_starts_an_agent_of_its_own() {
        let rig = started_with(at_login, |l| l);
        wait_until("the link is connected", || rig.started.link.connected());
        let log = noted(&rig.login.log);
        assert!(at(&log, "first-run service install") < at(&log, "agent launched"), "{log:?}");
        assert!(rig.agent.runs());
    }

    /// The saved items are what the settings hold already, so no change makes their icons: the start does, before any picture comes.
    #[test]
    fn the_start_makes_the_icons_of_the_saved_items_once_before_the_first_picture() {
        let rig = started_with(|_| (), |l| l);
        let saved: Vec<String> = shell::saved_items(&rig.started.link.dirs.settings())
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert!(!saved.is_empty());
        wait_until("the first picture", || noted(&rig.pixels.1).iter().any(|l| l.starts_with("paint ")));
        let log = noted(&rig.pixels.1);
        assert_eq!(log[0], format!("make {}", saved.join(" ")), "{log:?}");
        assert_eq!(log.iter().filter(|l| l.starts_with("make ")).count(), 1, "{log:?}");
    }

    /// Quit works on the link, the operations and the login of this start.
    #[test]
    fn quit_gets_the_parts_of_this_start() {
        let rig = started_with(|_| (), |l| l);
        let steps = rig.started.stop_steps();
        assert!(Arc::ptr_eq(&steps.link, &rig.started.link) && Arc::ptr_eq(&steps.ops, &rig.started.ops));
        assert!(Arc::ptr_eq(&steps.login, &rig.started.login));
    }

    /// The probe is there from the start: an agent that a service runs is waited for, and no second one is started.
    #[test]
    fn no_agent_is_started_beside_one_that_a_service_runs() {
        let rig = started_with(|_| (), |l| l.with_state(true, true));
        let phase = || rig.started.link.transitions().current().phase.clone();
        wait_until("the link waits for the service, or has an agent of its own", || {
            matches!(phase(), Phase::WaitingForService | Phase::Connected { .. })
        });
        let log = noted(&rig.login.log);
        assert_eq!(phase(), Phase::WaitingForService, "{log:?}");
        assert!(!log.iter().any(|l| l == "agent launched"), "{log:?}");
    }

    #[test]
    fn an_agent_that_was_stopped_on_request_comes_back_through_its_service_at_the_next_start() {
        let rig = started_with(|data| quit::write_marker(data, 5).unwrap(), |l| l.with_state(true, false));
        wait_until("the service was started again", || {
            noted(&rig.login.log).iter().any(|l| l == "service resume")
        });
        wait_until("the marker is gone", || quit::peek_marker(rig.started.link.dirs.root()).is_none());
    }

    /// After Quit neither the resume nor the first run registers anything.
    #[test]
    fn after_quit_nothing_registers_the_service_again() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let link = crate::testrig::idle_link(tmp.path());
        quit::write_marker(link.dirs.root(), 5).unwrap();
        let login = FakeLogin::new(tmp.path()).with_state(true, false);
        let ops = ServiceOps::default();
        ops.quit();
        before_the_first_agent(&ops, &link, &login);
        assert!(noted(&login.log).is_empty(), "{:?}", noted(&login.log));
        assert_eq!(
            quit::peek_marker(link.dirs.root()),
            Some(5),
            "the next start brings the service back"
        );
    }

    #[test]
    fn the_words_of_quit_follow_the_service_again_and_again() {
        let rig = started_with(|_| (), |l| l);
        let said = |what: bool| move |rig: &Rig| rig.pixels.0.lock().unwrap().last() == Some(&what);
        wait_until("Quit ends the measuring", || said(false)(&rig));
        *rig.login.state.lock().unwrap() = Ok(link::ServiceState {
            installed: true,
            supervises: true,
            pending: false,
        });
        wait_until("Quit keeps measuring", || said(true)(&rig));
        *rig.login.state.lock().unwrap() = Err("no answer".into());
        let before = rig.pixels.0.lock().unwrap().len();
        let probes = |rig: &Rig| noted(&rig.login.log).iter().filter(|l| *l == "probe").count();
        let seen = probes(&rig);
        wait_until("the service was asked a few more times", || probes(&rig) > seen + 3);
        let said = rig.pixels.0.lock().unwrap().clone();
        assert!(
            said[before..].iter().all(|keeps| *keeps),
            "not known keeps the last words: {said:?}"
        );
    }

    /// The first look does not wait for the first beat, which comes after a minute.
    #[test]
    fn the_words_of_quit_are_right_from_the_start() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let login = FakeLogin::new(tmp.path()).with_state(true, true);
        let pixels = Arc::new(Words::default());
        let (parts, _agent) = parts(tmp.path(), &login, &Arc::default(), &pixels);
        // clock: data — later than anything in this test, so the words never change
        let words = Duration::from_secs(3600);
        let paces = Paces { words, ..SOON };
        let started = start(Parts { paces, ..parts }).unwrap();
        wait_until("Quit keeps measuring", || *pixels.0.lock().unwrap() == [true]);
        started.link.quit();
    }

    /// The link compares an agent with the build that this start names, not with the version it was compiled with.
    #[test]
    fn the_link_is_given_the_build_that_an_agent_is_compared_with() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let login = FakeLogin::new(tmp.path());
        let (parts, _agent) = parts(tmp.path(), &login, &Arc::default(), &Arc::default());
        let wanted: crate::link::WantedKey = Arc::new(|| "9.9.9".to_string());
        let started = start(Parts { wanted, ..parts }).unwrap();
        started.link.quit();
        assert_eq!(started.link.wanted_key(), "9.9.9");
    }

    #[test]
    fn a_window_that_opens_late_is_told_how_the_agent_is() {
        let rig = started_with(|_| (), |l| l);
        let running = |p: &Push| matches!(p, Push::Agent(a) if a.state == AgentState::Running);
        // The news itself comes a moment after the link is connected. From here on only a repeat can tell the window.
        wait_until("the news that the agent runs is over", || rig.front.take().iter().any(running));
        rig.front.show_window(true);
        wait_until("the window hears of the agent", || rig.front.take().iter().any(running));
    }

    /// Once per start where a service runs the agent. Windows has none; there the app's own entry is written by the first run and again when
    /// the first settings come.
    #[test]
    fn the_services_registration_is_looked_at_once() {
        let rig = started_with(at_login, |l| l);
        let count = |what: &str| noted(&rig.login.log).iter().filter(|l| *l == what).count();
        let (last, times, repairs) = if cfg!(windows) {
            ("app item true", 2, 0)
        } else {
            ("service repair", 1, 1)
        };
        // conformance: ordered — ServiceOps::wait is a wait of its own, with its own end
        wait_until("the registration was looked at", || count(last) == times);
        assert!(
            rig.started.ops.wait(paddock_testkit::HANG_GUARD),
            "and Quit has nothing to wait for"
        );
        assert_eq!(count("service repair"), repairs, "{:?}", noted(&rig.login.log));
    }

    #[test]
    fn a_repair_that_comes_after_quit_does_nothing_and_quit_does_not_wait_for_it() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let (login, ops) = (FakeLogin::new(tmp.path()), Arc::new(ServiceOps::default()));
        let repair = |after| repair_the_service(crate::testrig::idle_link(tmp.path()), ops.clone(), Arc::new(login.clone()), after);
        // It still pauses, for longer than this test takes.
        // clock: data — a pause that Quit has to end; nobody waits for it
        repair(Duration::from_secs(3_600));
        ops.quit();
        assert_eq!(ops.known(), 0, "Quit would wait for the pause");
        repair(Duration::ZERO);
        wait_until("the second one has ended", || Arc::strong_count(&ops) == 2);
        assert!(noted(&login.log).is_empty());
    }

    /// Retry on the status bar reaches this start's link. On Windows the bar also says that `paddock-setup.exe` is missing.
    #[test]
    fn the_status_bar_is_given_the_link() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let login = FakeLogin::new(tmp.path());
        let (parts, _agent) = parts(tmp.path(), &login, &Arc::default(), &Arc::default());
        #[cfg(windows)]
        let parts = Parts {
            setup_dir: Some(tmp.path().to_path_buf()),
            ..parts
        };
        let hub = parts.hub.clone();
        let health = paddock_health::Health::new(hub.services(), Box::new(|_, _| ())).unwrap();
        hub.attach_health(health.clone());
        let started = start(parts).unwrap();
        assert_eq!(health.is_in_outage(crate::health::SETUP), cfg!(windows));
        // Named itself: the repeated status ends the outage below too.
        assert!(hub.link().is_some_and(|l| Arc::ptr_eq(&l, &started.link)));
        wait_until("the link is connected", || started.link.connected());
        health.down(
            crate::health::AGENT,
            paddock_health::Cause::new("x"),
            Some(paddock_health::RepairAction::Retry),
        );
        health.repair(crate::health::AGENT).unwrap();
        wait_until("the retry ends the outage", || !health.is_in_outage(crate::health::AGENT));
        started.link.quit();
    }

    /// Nothing is built for a refused folder: no settings are read, nothing is written, registered or started.
    #[cfg(unix)]
    #[test]
    fn a_refused_data_folder_starts_no_link_and_writes_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let open = tmp.path().join("data");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
        std::fs::write(open.join("settings.json"), b"{}").unwrap();
        let before = std::fs::read_dir(&open).unwrap().count();
        let login = FakeLogin::new(tmp.path());
        let (parts, _agent) = parts(tmp.path(), &login, &Arc::default(), &Arc::default());
        let e = start(parts).err().expect("refused");
        assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(e.to_string().contains("did not start"), "{e}");
        assert_eq!(std::fs::read_dir(&open).unwrap().count(), before, "nothing was written");
        assert!(noted(&login.log).is_empty(), "nothing was asked, registered or started");
    }

    #[test]
    fn the_paces_are_the_ones_dyno_always_had() {
        let p = Paces::default();
        assert_eq!((p.words, p.status, p.repair).0, Duration::from_secs(60));
        assert_eq!((p.status, p.repair), (Duration::from_secs(3), Duration::from_secs(5)));
    }
}

//! Coming back after "Quit and stop measuring" over a macOS simulation (Dyno blocker B4 and the 2026-11-05 Quit rules):
//! `SMAppService` and launchd are fakes behind the ports, so the calls the OS would see are the calls recorded here.
//! Nothing touches the real launchd or Login Items.

use crate::ServiceError;
use crate::backend::{DisabledMark, LaunchdBundled};
use crate::manager::{LIGHT_LOOKS, Manager};
use crate::plan::{Hold, Reason};
use crate::port::{AppService, AppServiceStatus, Output, RegisterError, RunError};
use crate::record::RecordFile;
use crate::repair::Timings;
use crate::spec::ServiceSpec;
use crate::stop::{StopMechanism, StopTimings, Stopped, stop};
use crate::testing::{Call, FakeSystem};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const LABEL: &str = "net.decryptology.dyno.agent";
const TARGET: &str = "gui/501/net.decryptology.dyno.agent";
const SPAWN_FAILED: &str = "gui/501/net.decryptology.dyno.agent = {\n\tstate = spawn scheduled\n\tlast exit code = 78: EX_CONFIG\n\tjob state = spawn failed\n\tproperties = partial import | keepalive | runatload | has LWCR\n}\n";
const RUNNING: &str = "gui/501/net.decryptology.dyno.agent = {\n\tstate = running\n\tresource coalition = {\n\t\tstate = active\n\t}\n\tjob state = running\n\tproperties = keepalive | runatload | has LWCR\n}\n";

#[derive(Clone, Copy, PartialEq, Debug)]
enum Held {
    Nothing,
    Running,
    Refused,
}

struct World {
    status: AppServiceStatus,
    mark: DisabledMark,
    job: Held,
    /// A `register` brings the job after this many `launchctl print` asks (`None`: it never comes).
    job_after_asks: Option<u32>,
    asks_since_register: u32,
    /// Without a job, launchd refuses it after this many `print` asks (`None`: it does not).
    refuse_after_asks: Option<u32>,
    register_error: Option<RegisterError>,
    /// `bootout` leaves the job in place this many `print` asks.
    lingers: u32,
    /// launchd refuses the job whatever is registered (the stale constraint survives).
    refuses_always: bool,
    booted_out: bool,
    /// The pid `launchctl print` names for a running job (`None`: it names none).
    pid: Option<u32>,
    calls: Vec<String>,
}

type Sim = Arc<Mutex<World>>;

fn world(status: AppServiceStatus, mark: DisabledMark, job: Held) -> Sim {
    Arc::new(Mutex::new(World {
        status,
        mark,
        job,
        job_after_asks: Some(0),
        asks_since_register: 0,
        refuse_after_asks: None,
        register_error: None,
        lingers: 0,
        refuses_always: false,
        booted_out: false,
        pid: None,
        calls: Vec::new(),
    }))
}

struct SimApp(Sim);

impl AppService for SimApp {
    fn status(&mut self) -> AppServiceStatus {
        self.0.lock().unwrap().status
    }
    fn register(&mut self) -> Result<(), RegisterError> {
        let mut w = self.0.lock().unwrap();
        w.calls.push("register".into());
        if let Some(e) = w.register_error.clone() {
            if e == RegisterError::NeedsApproval {
                w.status = AppServiceStatus::RequiresApproval;
            }
            return Err(e);
        }
        w.status = AppServiceStatus::Enabled;
        w.asks_since_register = 0;
        // A refused job (stale constraint) stays refused until it was booted out and registered again.
        if w.job != Held::Refused || w.booted_out {
            w.job = Held::Nothing;
            w.booted_out = false;
        }
        Ok(())
    }
    fn unregister(&mut self) -> Result<(), String> {
        let mut w = self.0.lock().unwrap();
        w.calls.push("unregister".into());
        w.status = AppServiceStatus::NotRegistered;
        Ok(())
    }
    fn open_login_items(&mut self) {
        self.0.lock().unwrap().calls.push("openLoginItems".into());
    }
}

fn wire(sim: &Sim, sys: &FakeSystem) {
    let s = sim.clone();
    sys.on("/bin/launchctl print gui", move |_, _| {
        let mut w = s.lock().unwrap();
        w.asks_since_register += 1;
        if w.job == Held::Nothing
            && w.status == AppServiceStatus::Enabled
            && w.job_after_asks.is_some_and(|n| w.asks_since_register > n)
        {
            w.job = Held::Running;
        }
        if w.job == Held::Nothing
            && w.refuse_after_asks
                .is_some_and(|n| w.asks_since_register > n)
        {
            w.job = Held::Refused;
        }
        if w.refuses_always {
            return Ok(Output::ok(SPAWN_FAILED));
        }
        if w.booted_out && w.lingers > 0 {
            w.lingers -= 1;
            return Ok(Output::ok(RUNNING));
        }
        Ok(match w.job {
            Held::Nothing => Output {
                code: Some(113),
                stdout: String::new(),
                stderr: "Could not find service".into(),
            },
            Held::Running => Output::ok(&match w.pid {
                Some(p) => RUNNING.replace(
                    "\tjob state = running",
                    &format!("\tpid = {p}\n\tjob state = running"),
                ),
                None => RUNNING.to_string(),
            }),
            Held::Refused => Output::ok(SPAWN_FAILED),
        })
    });
    let s = sim.clone();
    sys.on("/bin/launchctl print-disabled", move |_, _| {
        let w = s.lock().unwrap();
        match w.mark {
            DisabledMark::Disabled => Ok(Output::ok(&format!(
                "disabled services = {{\n\t\"{LABEL}\" => disabled\n}}\n"
            ))),
            DisabledMark::Enabled => Ok(Output::ok(&format!(
                "disabled services = {{\n\t\"{LABEL}\" => enabled\n}}\n"
            ))),
            DisabledMark::NotListed => Ok(Output::ok(
                "disabled services = {\n\t\"other\" => enabled\n}\n",
            )),
            DisabledMark::Unreadable => Err(RunError::TimedOut("/bin/launchctl".into())),
        }
    });
    let s = sim.clone();
    sys.on("/bin/launchctl bootout", move |_, _| {
        let mut w = s.lock().unwrap();
        w.calls.push("bootout".into());
        w.booted_out = true;
        if w.lingers == 0 {
            w.job = Held::Nothing;
        }
        Ok(Output::code(0))
    });
}

fn spec() -> ServiceSpec {
    ServiceSpec::builder(LABEL, "Dyno", "dyno-agent")
        .build()
        .unwrap()
}

fn manager(sim: &Sim, sys: &FakeSystem, dir: &Path, version: &str) -> Manager {
    wire(sim, sys);
    let backend = LaunchdBundled::new(
        spec(),
        501,
        Box::new(SimApp(sim.clone())),
        Box::new(sys.clone()),
    );
    // Like Dyno's: the service answers when launchd runs the job.
    let running = sim.clone();
    Manager::new("Dyno", Box::new(backend), dir, LABEL, version, move || {
        running.lock().unwrap().job == Held::Running
    })
    .with_timings(Timings {
        start_wait: Duration::from_secs(6),
        ..Timings::default()
    })
}

fn recorded(dir: &Path, version: &str) {
    RecordFile::new(dir, LABEL).save(version, None).unwrap();
}

fn never() -> AtomicBool {
    AtomicBool::new(false)
}

fn resume(m: &mut Manager) -> (Result<bool, ServiceError>, Vec<String>) {
    let mut said = Vec::new();
    let r = m.resume(&never(), &mut |s| said.push(s.to_string()));
    (r, said)
}

fn calls(sim: &Sim) -> Vec<String> {
    sim.lock().unwrap().calls.clone()
}

fn no_changes(sys: &FakeSystem) -> bool {
    sys.calls().iter().all(|c| match c {
        Call::Run(s) => !s.contains("bootout") && !s.contains("bootstrap"),
        _ => true,
    })
}

#[test]
fn a_resume_calls_nothing_for_an_item_switched_off_unreadable_or_missing() {
    use AppServiceStatus as S;
    use DisabledMark as D;
    for (status, mark) in [
        (S::Enabled, D::Disabled),
        (S::Enabled, D::Unreadable),
        (S::NotRegistered, D::Disabled),
        (S::RequiresApproval, D::NotListed),
        (S::NotFound, D::Enabled),
    ] {
        let dir = tempfile::tempdir().unwrap();
        recorded(dir.path(), "1.0.0");
        let sim = world(status, mark, Held::Nothing);
        let sys = FakeSystem::new();
        let mut m = manager(&sim, &sys, dir.path(), "1.0.0");
        let (r, said) = resume(&mut m);
        assert!(!r.unwrap(), "{status:?} {mark:?}");
        assert!(
            calls(&sim).is_empty(),
            "{status:?} {mark:?}: {:?}",
            calls(&sim)
        );
        assert!(no_changes(&sys));
        assert!(
            said.iter().any(|s| s.contains("stays as it is")),
            "{said:?}"
        );
    }
}

#[test]
fn the_light_path_registers_the_enabled_item_once_and_waits_for_the_job_without_removing_anything()
{
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    sim.lock().unwrap().job_after_asks = Some(4);
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.0.0");
    let (r, said) = resume(&mut m);
    assert!(r.unwrap());
    // Registering an already registered item is what brings the job back; unregister or bootout would make macOS
    // announce a new background item ("Background Items Added") again.
    assert_eq!(calls(&sim), ["register"]);
    assert!(
        said.iter().any(|s| s.contains("holds the job again")),
        "{said:?}"
    );
    assert!(sys.now() > Duration::ZERO, "it waited between looks");
}

#[test]
fn a_version_change_goes_to_the_full_repair_and_never_the_light_path() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "0.9.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::Enabled,
        Held::Nothing,
    );
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.0.0");
    let (r, _) = resume(&mut m);
    assert!(r.unwrap());
    assert_eq!(
        calls(&sim),
        ["unregister", "bootout", "register"],
        "the first change is the removal, not a light register"
    );
    assert_eq!(
        m.recorded().unwrap().registered_version.as_deref(),
        Some("1.0.0")
    );
}

/// The files were replaced and the program of before asks: launchd refuses a job that is registered again over the old one.
#[test]
fn after_the_files_were_replaced_the_registration_is_replaced_and_only_a_running_job_counts() {
    for (refuses_always, comes_back) in [(false, true), (true, false)] {
        let dir = tempfile::tempdir().unwrap();
        recorded(dir.path(), "1.0.0");
        let sim = world(
            AppServiceStatus::Enabled,
            DisabledMark::Enabled,
            Held::Refused,
        );
        sim.lock().unwrap().refuses_always = refuses_always;
        let sys = FakeSystem::new();
        let mut m = manager(&sim, &sys, dir.path(), "1.0.0");
        let record = RecordFile::new(dir.path(), LABEL);
        record.set_resume_pending(Some(1)).unwrap();
        let mut said = Vec::new();
        let r = m.resume_replaced(&never(), &mut |s| said.push(s.to_string()));
        assert_eq!(r.is_ok_and(|back| back), comes_back, "{said:?}");
        assert_eq!(
            calls(&sim)[..3],
            ["unregister", "bootout", "register"],
            "never registered over the old one"
        );
        assert_eq!(record.resume_pending().is_none(), comes_back);
    }
}

/// What the person switched off stays off, also then.
#[test]
fn replaced_files_bring_back_nothing_that_is_switched_off() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::Disabled,
        Held::Nothing,
    );
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.0.0");
    assert!(!m.resume_replaced(&never(), &mut |_| {}).unwrap());
    assert!(calls(&sim).is_empty() && no_changes(&sys));
}

#[test]
fn a_failed_light_path_falls_back_to_the_repair_and_says_why() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    {
        let mut w = sim.lock().unwrap();
        w.register_error = Some(RegisterError::Refused("denied".into()));
        w.job_after_asks = None;
    }
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.0.0");
    let (r, said) = resume(&mut m);
    // Every register fails, so the repair cannot bring it back either: the error is the repair's.
    assert!(matches!(r, Err(ServiceError::Failed(_))), "{r:?} {said:?}");
    assert_eq!(calls(&sim)[0], "register");
    assert!(
        calls(&sim).contains(&"unregister".to_string()),
        "{:?}",
        calls(&sim)
    );
    assert!(
        said.iter()
            .any(|s| s.contains("denied") && s.contains("full repair")),
        "{said:?}"
    );
}

#[test]
fn a_light_path_that_loads_no_job_is_bounded_and_falls_back_to_the_repair() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    sim.lock().unwrap().job_after_asks = None;
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.0.0");
    let (_, said) = resume(&mut m);
    assert!(said.iter().any(|s| s.contains("loaded no job")), "{said:?}");
    let c = calls(&sim);
    assert_eq!(c[0], "register");
    assert_eq!(&c[1..4], ["unregister", "bootout", "register"], "{c:?}");
    let prints = sys
        .commands()
        .iter()
        .filter(|c| c.contains("launchctl print gui"))
        .count();
    assert!(
        prints >= LIGHT_LOOKS as usize,
        "the light path looked {LIGHT_LOOKS} times first: {prints}"
    );
}

#[test]
fn the_background_resume_never_opens_login_items_even_when_the_repair_meets_an_approval() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    sim.lock().unwrap().register_error = Some(RegisterError::NeedsApproval);
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.0.0");
    let (r, _) = resume(&mut m);
    assert!(
        !r.unwrap(),
        "waiting for the user's approval is theirs to give"
    );
    assert!(
        !calls(&sim).contains(&"openLoginItems".to_string()),
        "{:?}",
        calls(&sim)
    );
}

#[test]
fn only_a_job_the_os_holds_can_be_stopped_and_a_stop_is_judged_by_reading_the_os_back() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    sim.lock().unwrap().job_after_asks = None;
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.0.0");
    assert_eq!(
        m.stop_mechanism(),
        Ok(None),
        "nothing to stop when launchd holds no job"
    );
    sim.lock().unwrap().job = Held::Running;
    let mechanism = m.stop_mechanism().unwrap().unwrap();
    assert_eq!(
        mechanism,
        StopMechanism::Launchd {
            target: TARGET.into()
        }
    );
    // bootout reports success but launchd keeps the job: not stopped.
    sim.lock().unwrap().lingers = u32::MAX;
    let mut s = sys.clone();
    let timings = StopTimings {
        gone_wait: Duration::from_secs(2),
        poll: Duration::from_millis(500),
    };
    assert!(stop(&mut s, &mechanism, timings).is_err());
    // launchd drops it: stopped, and the registration was never touched.
    sim.lock().unwrap().lingers = 0;
    assert_eq!(stop(&mut s, &mechanism, timings).unwrap(), Stopped::Stopped);
    assert!(!calls(&sim).iter().any(|c| c == "unregister"));
    // And coming back is the light path: one register, nothing removed.
    sim.lock().unwrap().job_after_asks = Some(0);
    let before = calls(&sim).len();
    let (r, _) = resume(&mut m);
    assert!(r.unwrap());
    assert_eq!(&calls(&sim)[before..], ["register"]);
}

#[test]
fn supervision_needs_an_enabled_item_that_is_not_switched_off_and_a_job_launchd_holds() {
    let dir = tempfile::tempdir().unwrap();
    let cases = [
        (
            AppServiceStatus::Enabled,
            DisabledMark::NotListed,
            Held::Running,
            true,
        ),
        (
            AppServiceStatus::Enabled,
            DisabledMark::Disabled,
            Held::Running,
            false,
        ),
        (
            AppServiceStatus::RequiresApproval,
            DisabledMark::NotListed,
            Held::Running,
            false,
        ),
        (
            AppServiceStatus::Enabled,
            DisabledMark::NotListed,
            Held::Nothing,
            false,
        ),
    ];
    for (status, mark, job, want) in cases {
        let sim = world(status, mark, job);
        sim.lock().unwrap().job_after_asks = None;
        let sys = FakeSystem::new();
        let mut m = manager(&sim, &sys, dir.path(), "1.0.0");
        assert_eq!(m.supervises(), Ok(want), "{status:?} {mark:?} {job:?}");
    }
}

#[test]
fn an_update_replaces_the_registration_once_and_a_bundled_downgrade_takes_it_over() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "0.9.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Running,
    );
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.0.0");
    let started = m.on_start(&never());
    assert!(
        matches!(
            started,
            crate::manager::Started::Repaired(Reason::VersionChanged, _)
        ),
        "{started:?}"
    );
    sim.lock().unwrap().calls.clear();
    assert_eq!(
        m.on_start(&never()),
        crate::manager::Started::Left(Hold::Healthy)
    );
    assert!(calls(&sim).is_empty());
    // A newer record with no other copy's program known (the bundled registration belongs to whichever copy runs) does not pin it.
    recorded(dir.path(), "2.0.0");
    assert!(matches!(
        m.on_start(&never()),
        crate::manager::Started::Repaired(Reason::VersionChanged, _)
    ));
}

#[test]
fn a_registration_launchd_keeps_refusing_fails_with_what_launchd_said_not_a_guess() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "0.9.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::Enabled,
        Held::Refused,
    );
    // The refusal survives every bootout (the job lingers) and every register.
    {
        let mut w = sim.lock().unwrap();
        w.refuses_always = true;
        w.job_after_asks = None;
    }
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.0.0");
    let (r, _) = resume(&mut m);
    let Err(ServiceError::Failed(why)) = r else {
        panic!("{r:?}")
    };
    assert!(
        why.contains("observed:") && why.contains("refuses to start it"),
        "{why}"
    );
    assert!(why.contains("Login Items"), "the next step is named: {why}");
    assert_eq!(
        m.recorded().unwrap().registered_version.as_deref(),
        Some("0.9.0"),
        "a failed repair keeps the old version"
    );
}

// ---- review round: scenarios the first tests did not contain

use crate::manager::Started;

fn timed_out_prints(sys: &FakeSystem) {
    sys.on("/bin/launchctl print gui", |_, _| {
        Err(RunError::TimedOut("/bin/launchctl".into()))
    });
}

#[test]
fn an_unreadable_job_never_installs_unasked_or_re_enables_a_switched_off_item() {
    // (a) not registered, `launchctl print` times out, no record; (b) the switch list and the job both time out, older record.
    for (mark, record) in [
        (DisabledMark::NotListed, None),
        (DisabledMark::Unreadable, Some("1.0.0")),
    ] {
        let dir = tempfile::tempdir().unwrap();
        if let Some(v) = record {
            recorded(dir.path(), v);
        }
        let sim = world(AppServiceStatus::NotRegistered, mark, Held::Nothing);
        let sys = FakeSystem::new();
        let mut m = manager(&sim, &sys, dir.path(), "1.1.0");
        timed_out_prints(&sys);
        assert_eq!(
            m.on_start(&never()),
            Started::Left(Hold::NotInstalled),
            "{mark:?}"
        );
        assert!(calls(&sim).is_empty(), "{mark:?}: {:?}", calls(&sim));
        assert!(no_changes(&sys));
    }
}

#[test]
fn a_job_with_no_record_is_left_alone_not_removed_and_not_registered_again() {
    // (c) macOS has no record (the app runs from a disk image), a job runs, an older version registered it.
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    let sim = world(
        AppServiceStatus::NotFound,
        DisabledMark::NotListed,
        Held::Running,
    );
    sim.lock().unwrap().register_error =
        Some(RegisterError::Unavailable("open from Applications".into()));
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0");
    assert!(matches!(
        m.on_start(&never()),
        Started::Left(Hold::Unavailable(_))
    ));
    assert!(calls(&sim).is_empty(), "{:?}", calls(&sim));
    assert!(no_changes(&sys));
    assert_eq!(
        sim.lock().unwrap().job,
        Held::Running,
        "the running agent is still there"
    );
}

#[test]
fn a_refused_job_is_repaired_after_a_downgrade_or_an_unverifiable_record() {
    for recorded_version in ["1.2.0", "999.0.0"] {
        let dir = tempfile::tempdir().unwrap();
        recorded(dir.path(), recorded_version);
        let sim = world(
            AppServiceStatus::Enabled,
            DisabledMark::NotListed,
            Held::Refused,
        );
        let sys = FakeSystem::new();
        let mut m = manager(&sim, &sys, dir.path(), "1.1.0");
        let started = m.on_start(&never());
        assert!(
            matches!(started, Started::Repaired(Reason::Refused, _)),
            "{recorded_version}: {started:?}"
        );
        assert_eq!(
            &calls(&sim)[..2],
            ["unregister", "bootout"],
            "{recorded_version}"
        );
    }
}

#[test]
fn a_registration_that_never_answers_is_not_remembered_so_the_next_start_looks_again() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Running,
    );
    sim.lock().unwrap().job_after_asks = None;
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0");
    let first = m.on_start(&never());
    assert!(
        matches!(
            first,
            Started::Repaired(Reason::VersionChanged, RepairOutcome::Registered)
        ),
        "{first:?}"
    );
    assert_eq!(
        m.recorded().unwrap().registered_version.as_deref(),
        Some("1.0.0"),
        "a dead agent is not remembered as done"
    );
    sim.lock().unwrap().calls.clear();
    let second = m.on_start(&never());
    assert!(
        matches!(second, Started::Repaired(Reason::VersionChanged, _)),
        "{second:?}"
    );
    assert!(!calls(&sim).is_empty(), "the second start repairs again");
    // Once it answers (the job runs), the version is remembered and the third start leaves it alone.
    sim.lock().unwrap().job_after_asks = Some(0);
    assert_eq!(
        m.on_start(&never()),
        Started::Marked,
        "up now: settled without a removal"
    );
    assert_eq!(
        m.recorded().unwrap().registered_version.as_deref(),
        Some("1.1.0")
    );
    assert_eq!(m.on_start(&never()), Started::Left(Hold::Healthy));
}

use crate::repair::RepairOutcome;

#[test]
fn a_resume_whose_repair_registers_but_never_starts_is_an_error_not_a_job() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "0.9.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::Enabled,
        Held::Nothing,
    );
    sim.lock().unwrap().job_after_asks = None;
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.0.0");
    let (r, said) = resume(&mut m);
    assert!(
        matches!(r, Err(ServiceError::Failed(ref why)) if why.contains("did not start")),
        "{r:?}"
    );
    assert!(
        said.iter().any(|s| s.contains("did not start in time")),
        "{said:?}"
    );
}

#[test]
fn registering_from_the_settings_switch_does_not_wait_for_the_service_to_answer() {
    let elapsed = |without: bool| {
        let dir = tempfile::tempdir().unwrap();
        let sim = world(
            AppServiceStatus::NotRegistered,
            DisabledMark::NotListed,
            Held::Nothing,
        );
        sim.lock().unwrap().job_after_asks = None;
        let sys = FakeSystem::new();
        let timings = Timings {
            start_wait: Duration::from_secs(120),
            ..Timings::default()
        };
        let timings = if without {
            timings.without_start_wait()
        } else {
            timings
        };
        wire(&sim, &sys);
        let backend = LaunchdBundled::new(
            spec(),
            501,
            Box::new(SimApp(sim.clone())),
            Box::new(sys.clone()),
        );
        let mut m = Manager::new(
            "Dyno",
            Box::new(backend),
            dir.path(),
            LABEL,
            "1.0.0",
            || false,
        )
        .with_timings(timings);
        assert!(m.install(&never()).is_ok());
        sys.now()
    };
    assert!(elapsed(false) >= Duration::from_secs(120));
    assert!(
        elapsed(true) < Duration::from_secs(10),
        "{:?}",
        elapsed(true)
    );
}

#[test]
fn a_busy_start_looks_again_a_bounded_number_of_times() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Running,
    );
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0");
    let held = RecordFile::new(dir.path(), LABEL).lock().unwrap();
    let started = m.on_start_patient(&never(), 3, Duration::from_secs(5));
    assert_eq!(started, Started::Busy);
    assert!(sys.now() >= Duration::from_secs(15), "{:?}", sys.now());
    drop(held);
    assert!(matches!(
        m.on_start_patient(&never(), 3, Duration::from_secs(5)),
        Started::Repaired(..)
    ));
}

struct LagApp(Sim);

impl AppService for LagApp {
    fn status(&mut self) -> AppServiceStatus {
        self.0.lock().unwrap().status
    }
    fn register(&mut self) -> Result<(), RegisterError> {
        // Succeeds and loads the job, but the status read right after still says what it said a moment ago.
        let mut w = self.0.lock().unwrap();
        w.calls.push("register".into());
        w.job = Held::Running;
        w.status = if w.calls.iter().filter(|c| *c == "register").count() == 1 {
            AppServiceStatus::NotRegistered
        } else {
            AppServiceStatus::Enabled
        };
        Ok(())
    }
    fn unregister(&mut self) -> Result<(), String> {
        self.0.lock().unwrap().calls.push("unregister".into());
        Ok(())
    }
    fn open_login_items(&mut self) {}
}

#[test]
fn a_status_that_lags_behind_the_register_looks_for_the_job_before_replacing_anything() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.1.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    let sys = FakeSystem::new();
    wire(&sim, &sys);
    let backend = LaunchdBundled::new(
        spec(),
        501,
        Box::new(LagApp(sim.clone())),
        Box::new(sys.clone()),
    );
    let mut m = Manager::new(
        "Dyno",
        Box::new(backend),
        dir.path(),
        LABEL,
        "1.1.0",
        || false,
    );
    let (r, _) = resume(&mut m);
    assert!(r.unwrap());
    assert_eq!(
        calls(&sim),
        ["register"],
        "one register, nothing removed, no second banner"
    );
}

#[test]
fn an_unattended_install_never_opens_login_items_and_the_asked_one_does() {
    let make = |dir: &Path| {
        let sim = world(
            AppServiceStatus::NotRegistered,
            DisabledMark::Disabled,
            Held::Nothing,
        );
        let sys = FakeSystem::new();
        let m = manager(&sim, &sys, dir, "1.0.0");
        (sim, m)
    };
    let dir = tempfile::tempdir().unwrap();
    let (sim, mut m) = make(dir.path());
    assert!(matches!(
        m.install_unattended(&never()),
        Err(ServiceError::SwitchedOff)
    ));
    assert!(calls(&sim).is_empty(), "{:?}", calls(&sim));
    let (sim, mut m) = make(dir.path());
    assert!(matches!(
        m.install(&never()),
        Err(ServiceError::SwitchedOff)
    ));
    assert_eq!(calls(&sim), ["openLoginItems"]);
}

// ---- second review round: a registration the OS accepted is not replaced again while it is only slow

fn count(sim: &Sim, what: &str) -> usize {
    calls(sim).iter().filter(|c| *c == what).count()
}

fn unanswered(dir: &Path, version: &str) -> (Sim, FakeSystem, Manager) {
    let sim = world(
        AppServiceStatus::NotRegistered,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    let sys = FakeSystem::new();
    let m = manager(&sim, &sys, dir, version);
    (sim, sys, m)
}

#[test]
fn the_settings_switch_then_the_next_start_registers_once() {
    let dir = tempfile::tempdir().unwrap();
    let sim = world(
        AppServiceStatus::NotRegistered,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    sim.lock().unwrap().job_after_asks = Some(2);
    let sys = FakeSystem::new();
    // The switch: returns at once (nothing answers yet) ...
    wire(&sim, &sys);
    let backend = LaunchdBundled::new(
        spec(),
        501,
        Box::new(SimApp(sim.clone())),
        Box::new(sys.clone()),
    );
    let running = sim.clone();
    let mut m = Manager::new(
        "Dyno",
        Box::new(backend),
        dir.path(),
        LABEL,
        "1.1.0",
        move || running.lock().unwrap().job == Held::Running,
    )
    .with_timings(Timings::default().without_start_wait());
    assert!(m.install(&never()).is_ok());
    assert_eq!(
        calls(&sim),
        ["register"],
        "nothing was registered, so nothing is removed first"
    );
    // ... and the next start, with launchd's agent running, removes nothing and records the version.
    let mut next = manager(&sim, &sys, dir.path(), "1.1.0");
    assert_eq!(next.on_start(&never()), Started::Marked);
    assert_eq!(count(&sim, "register"), 1, "{:?}", calls(&sim));
    assert_eq!(count(&sim, "unregister"), 0);
    assert_eq!(
        next.recorded().unwrap().registered_version.as_deref(),
        Some("1.1.0")
    );
}

#[test]
fn a_first_run_then_the_start_repair_waits_for_a_slow_job_and_registers_once() {
    let dir = tempfile::tempdir().unwrap();
    let (sim, _sys, mut m) = unanswered(dir.path(), "1.1.0");
    sim.lock().unwrap().job_after_asks = Some(2);
    let first = m.install_unattended(&never());
    assert!(
        matches!(
            first,
            Ok(RepairOutcome::Recovered | RepairOutcome::Registered)
        ),
        "{first:?}"
    );
    let before = count(&sim, "register");
    assert_eq!(before, 1);
    let next = m.on_start_patient(&never(), 3, Duration::from_secs(5));
    assert!(
        matches!(next, Started::Marked | Started::Left(Hold::Healthy)),
        "settled without a second registration: {next:?}"
    );
    assert_eq!(
        count(&sim, "register"),
        1,
        "no second register: {:?}",
        calls(&sim)
    );
    assert_eq!(count(&sim, "unregister"), 0);
}

#[test]
fn a_registration_that_is_slow_but_healthy_settles_without_any_removal() {
    let dir = tempfile::tempdir().unwrap();
    let (sim, sys, mut m) = unanswered(dir.path(), "1.1.0");
    RecordFile::new(dir.path(), LABEL)
        .set_state(crate::record::State::Attempting {
            version: "1.1.0".into(),
            attempts: 1,
            phase: crate::record::Phase::Awaiting,
        })
        .unwrap();
    {
        let mut w = sim.lock().unwrap();
        w.status = AppServiceStatus::Enabled;
        w.job_after_asks = Some(2);
        w.asks_since_register = 0;
    }
    assert_eq!(m.on_start(&never()), Started::Marked);
    assert!(calls(&sim).is_empty(), "{:?}", calls(&sim));
    assert!(no_changes(&sys));
    assert!(sys.now() > Duration::ZERO, "it waited, it did not replace");
}

#[test]
fn a_registration_that_never_comes_up_is_tried_a_few_times_per_version_and_then_held() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    sim.lock().unwrap().job_after_asks = None;
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0");
    for start in 1..=3 {
        let started = m.on_start(&never());
        assert!(
            matches!(
                started,
                Started::Repaired(Reason::VersionChanged, RepairOutcome::Registered)
            ),
            "{start}: {started:?}"
        );
    }
    assert_eq!(count(&sim, "register"), 3);
    assert_eq!(m.on_start(&never()), Started::Left(Hold::Unanswered(3)));
    assert_eq!(m.on_start(&never()), Started::Left(Hold::Unanswered(3)));
    assert_eq!(
        count(&sim, "register"),
        3,
        "held: nothing more is registered"
    );
    // A newer version starts again.
    let mut next = manager(&sim, &sys, dir.path(), "1.2.0");
    assert!(matches!(
        next.on_start(&never()),
        Started::Repaired(Reason::VersionChanged, _)
    ));
}

#[test]
fn a_refused_job_is_still_replaced_when_this_version_already_tried() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    RecordFile::new(dir.path(), LABEL)
        .set_state(crate::record::State::Attempting {
            version: "1.1.0".into(),
            attempts: 1,
            phase: crate::record::Phase::Awaiting,
        })
        .unwrap();
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Refused,
    );
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0");
    assert!(matches!(
        m.on_start(&never()),
        Started::Repaired(Reason::Refused, _)
    ));
}

#[test]
fn a_first_run_that_loses_the_lock_waits_and_then_registers() {
    let dir = tempfile::tempdir().unwrap();
    let (sim, sys, mut m) = unanswered(dir.path(), "1.1.0");
    let held = RecordFile::new(dir.path(), LABEL).lock().unwrap();
    let r = m.install_patient(&never(), true, 3, Duration::from_secs(5));
    assert!(matches!(r, Err(ServiceError::Busy)));
    assert!(sys.now() >= Duration::from_secs(15), "{:?}", sys.now());
    assert!(calls(&sim).is_empty());
    drop(held);
    assert!(
        m.install_patient(&never(), true, 3, Duration::from_secs(5))
            .is_ok()
    );
}

// ---- the model's findings: a first run removes nothing and is bounded; a held service is not supervised; no OS change
// without a durable write; a resume that is done clears its marker

#[test]
fn a_first_run_removes_nothing_that_is_registered_and_registers_what_is_not_once_within_the_attempts()
 {
    // Something is registered (any version's, up or not): a first run leaves it to the start's plan.
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Running,
    );
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0");
    assert!(matches!(
        m.install_unattended(&never()),
        Ok(RepairOutcome::Recovered)
    ));
    assert!(calls(&sim).is_empty(), "{:?}", calls(&sim));
    assert_eq!(
        m.recorded().unwrap().registered_version.as_deref(),
        Some("1.0.0"),
        "another version's service is not claimed"
    );
    // Nothing registered: registered once, with nothing removed first.
    let dir = tempfile::tempdir().unwrap();
    let (sim, _sys, mut m) = unanswered(dir.path(), "1.1.0");
    assert!(m.install_unattended(&never()).is_ok());
    assert_eq!(calls(&sim), ["register"], "no removal first");
    // Past the attempts it does not register again at every start.
    let dir = tempfile::tempdir().unwrap();
    let (sim, _sys, mut m) = unanswered(dir.path(), "1.1.0");
    sim.lock().unwrap().register_error = Some(RegisterError::Refused("denied".into()));
    for _ in 0..4 {
        let _ = m.install_unattended(&never());
    }
    assert_eq!(
        count(&sim, "register"),
        crate::plan::MAX_ATTEMPTS as usize,
        "{:?}",
        calls(&sim)
    );
}

#[test]
fn a_first_run_that_cannot_record_or_needs_a_prompt_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (sim, sys, m) = unanswered(dir.path(), "1.1.0");
    let record = RecordFile::memory();
    record.memory_handle().unwrap().fail_writes(true);
    let mut m = m.with_record(record);
    assert!(matches!(
        m.install_unattended(&never()),
        Err(ServiceError::Failed(_))
    ));
    assert!(
        calls(&sim).is_empty() && no_changes(&sys),
        "no OS call without a durable write"
    );
}

#[test]
fn a_write_that_fails_part_way_stops_the_replace_before_the_next_os_call() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Refused,
    );
    let sys = FakeSystem::new();
    let record = RecordFile::memory();
    record.save("1.0.0", None).unwrap();
    record.memory_handle().unwrap().fail_writes_after(1);
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0").with_record(record);
    let started = m.on_start(&never());
    assert!(
        matches!(started, Started::Repaired(_, RepairOutcome::Failed(_))),
        "{started:?}"
    );
    assert!(
        calls(&sim).is_empty(),
        "nothing was removed or registered: {:?}",
        calls(&sim)
    );
}

#[test]
fn a_held_service_is_not_supervised_and_a_completed_resume_clears_its_marker() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    sim.lock().unwrap().job_after_asks = None;
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0");
    let mut last = Started::Busy;
    for _ in 0..4 {
        last = m.on_start(&never());
    }
    assert_eq!(
        last,
        Started::Left(Hold::Unanswered(crate::plan::MAX_ATTEMPTS))
    );
    assert_eq!(
        m.pending(),
        Ok(false),
        "no way forward: the link must not wait"
    );
    assert_eq!(
        m.supervises(),
        Ok(false),
        "nothing will start it, so the app must not wait for it"
    );
    // The same record with the OS now running the job: a held service that is up is supervised, whoever answers.
    sim.lock().unwrap().job = Held::Running;
    let backend = LaunchdBundled::new(
        spec(),
        501,
        Box::new(SimApp(sim.clone())),
        Box::new(sys.clone()),
    );
    let mut silent = Manager::new(
        "Dyno",
        Box::new(backend),
        dir.path(),
        LABEL,
        "1.1.0",
        || false,
    );
    assert_eq!(
        silent.supervises(),
        Ok(true),
        "the OS runs the job, so it is up even if the service itself has not answered"
    );
    sim.lock().unwrap().job = Held::Nothing;
    // The marker of a stop on request: a resume that is done clears it, in the record.
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.1.0");
    RecordFile::new(dir.path(), LABEL)
        .set_resume_pending(Some(5))
        .unwrap();
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::Enabled,
        Held::Nothing,
    );
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0");
    assert!(resume(&mut m).0.is_ok());
    assert_eq!(RecordFile::new(dir.path(), LABEL).resume_pending(), None);
    // An unreadable switch registers nothing on a resume and still clears nothing it did not do... it is left alone on purpose.
    RecordFile::new(dir.path(), LABEL)
        .set_resume_pending(Some(6))
        .unwrap();
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0").with_app_state(|| None, || true, || true);
    sim.lock().unwrap().calls.clear();
    assert!(!resume(&mut m).0.unwrap());
    assert!(calls(&sim).is_empty(), "{:?}", calls(&sim));
}

// ---- the uncovered paths of the new entry points

#[test]
fn the_apps_own_agent_covers_a_refused_job_and_a_removal_nobody_took_back_is_finished() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.1.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Refused,
    );
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0").with_cover(|| true);
    assert_eq!(m.on_start(&never()), Started::Left(Hold::Healthy));
    assert!(calls(&sim).is_empty());
    // An app that does not say what its switch is finishes a removal that was begun.
    RecordFile::new(dir.path(), LABEL)
        .set_state(crate::record::State::Removing)
        .unwrap();
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0");
    assert_eq!(m.on_start(&never()), Started::Removed);
}

#[test]
fn a_request_that_cannot_record_or_finds_the_tracker_busy_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (sim, sys, m) = unanswered(dir.path(), "1.1.0");
    let record = RecordFile::memory();
    record.memory_handle().unwrap().fail_writes(true);
    let mut m = m.with_record(record);
    let repaired = m.repair(&never());
    assert!(
        matches!(&repaired, Err(ServiceError::Failed(w)) if w.contains("cannot be saved")),
        "{repaired:?}"
    );
    assert!(matches!(m.uninstall(), Err(ServiceError::Failed(_))));
    assert!(calls(&sim).is_empty() && no_changes(&sys));
    let dir = tempfile::tempdir().unwrap();
    let (_sim, _sys, mut m) = unanswered(dir.path(), "1.1.0");
    assert!(m.tracker().start(std::time::Duration::ZERO));
    assert!(matches!(m.repair(&never()), Err(ServiceError::Busy)));
    assert!(matches!(
        m.install_unattended(&never()),
        Err(ServiceError::Busy)
    ));
}

#[test]
fn a_removal_and_an_install_wait_for_the_lock_like_a_start_does() {
    let dir = tempfile::tempdir().unwrap();
    let (_sim, sys, mut m) = unanswered(dir.path(), "1.1.0");
    let held = RecordFile::new(dir.path(), LABEL).lock().unwrap();
    assert!(matches!(
        m.uninstall_patient(2, Duration::from_secs(5)),
        Err(ServiceError::Busy)
    ));
    assert!(sys.now() >= Duration::from_secs(10), "{:?}", sys.now());
    assert!(matches!(
        m.install_patient(&never(), false, 1, Duration::from_secs(5)),
        Err(ServiceError::Busy)
    ));
    drop(held);
    assert!(m.uninstall_patient(2, Duration::from_secs(5)).is_ok());
    assert!(
        m.install_patient(&never(), false, 1, Duration::from_secs(5))
            .is_ok()
    );
}

#[test]
fn a_resume_that_the_plan_offers_or_that_finishes_a_removal_leaves_the_service_alone() {
    let dir = tempfile::tempdir().unwrap();
    RecordFile::new(dir.path(), LABEL)
        .set_state(crate::record::State::Removing)
        .unwrap();
    let sim = world(
        AppServiceStatus::NotRegistered,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    let sys = FakeSystem::new();
    let mut m =
        manager(&sim, &sys, dir.path(), "1.1.0").with_app_state(|| Some(true), || false, || true);
    assert!(resume(&mut m).0.is_ok());
}

#[test]
fn a_resume_that_failed_keeps_the_marker_of_the_stop_so_the_next_start_tries_again() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    RecordFile::new(dir.path(), LABEL)
        .set_resume_pending(Some(5))
        .unwrap();
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    {
        let mut w = sim.lock().unwrap();
        w.register_error = Some(RegisterError::Refused("denied".into()));
        w.job_after_asks = None;
    }
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.0.0");
    assert!(resume(&mut m).0.is_err());
    assert_eq!(
        RecordFile::new(dir.path(), LABEL).resume_pending(),
        Some(5),
        "an Err resume keeps the marker"
    );
}

/// A resume that cannot write the record (a disk that fills up part-way, at every write of the resume) is never reported as done
/// while the marker of the stop is still in the record: the marker is what says it is not (ADR 0056 section 2). The model found it
/// at `Linux/Fast/Healthy|StopRequested;Resume@WritesFail(3)`: the job came back, the clearing of the marker failed, and the
/// resume said `Ok(true)` with the marker pending.
#[test]
fn a_resume_that_cannot_clear_the_marker_of_the_stop_does_not_say_it_is_done() {
    // One resume per write budget: (the result as text or "ok", whether the marker is still pending).
    let runs: Vec<(Result<bool, String>, bool)> = (0..12)
        .map(|writes| {
            let dir = tempfile::tempdir().unwrap();
            let record = RecordFile::memory();
            record.save("1.1.0", None).unwrap();
            record.set_resume_pending(Some(5)).unwrap();
            record.memory_handle().unwrap().fail_writes_after(writes);
            let sim = world(
                AppServiceStatus::Enabled,
                DisabledMark::NotListed,
                Held::Nothing,
            );
            let sys = FakeSystem::new();
            let mut m = manager(&sim, &sys, dir.path(), "1.1.0").with_record(record.reopen());
            let (result, _) = resume(&mut m);
            (
                result.map_err(|e| e.to_string()),
                record.resume_pending().is_some(),
            )
        })
        .collect();
    // The first budget that lets every write through: the marker's clearing is the last write of a resume.
    let all = runs
        .iter()
        .position(|(r, _)| r.is_ok())
        .expect("a resume finishes once every write goes through");
    assert!(all >= 1, "a resume writes the record");
    const SAVED: &str = "The service state could not be saved: the disk refused";
    const CLEARED: &str = "The background service is back, but the stop marker could not be cleared: The service state could not be saved: the disk refused. It is resumed again at the next start.";
    fn said(r: &Result<bool, String>) -> Option<&str> {
        r.as_ref().err().map(String::as_str)
    }
    for (writes, (result, pending)) in runs.iter().enumerate() {
        let at = format!("{writes} writes allowed, {result:?}, marker pending {pending}");
        match writes {
            // Not even the first write of the resume goes through: nothing was registered, the record cannot be saved.
            0 => assert_eq!((said(result), *pending), (Some(SAVED), true), "{at}"),
            // The service came back and only the marker's clearing fails: the error names the marker and the next step.
            w if w < all => assert_eq!((said(result), *pending), (Some(CLEARED), true), "{at}"),
            _ => assert_eq!(
                (result.as_ref().ok(), *pending),
                (Some(&true), false),
                "{at}"
            ),
        }
    }
}

/// A replace that crashed after the removal leaves no registration and the old job still running. A first run that finds the job
/// answering must not write the new version as the registered one: the OS holds no registration, and the next start's plan
/// (`Replace(Interrupted)`) is what puts it back. The model found it at
/// `Mac/Slow/Fresh|Repair;Update+RemovalTimeout@CrashBefore(6);FirstRun`.
#[test]
fn a_first_run_over_a_job_without_a_registration_does_not_record_the_version_as_registered() {
    use crate::record::{Phase, State};
    let dir = tempfile::tempdir().unwrap();
    let record = RecordFile::new(dir.path(), LABEL);
    record.save("1.1.0", None).unwrap();
    record
        .set_state(State::Attempting {
            version: "1.2.0".into(),
            attempts: 1,
            phase: Phase::Registering,
        })
        .unwrap();
    let sim = world(
        AppServiceStatus::NotRegistered,
        DisabledMark::NotListed,
        Held::Running,
    );
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.2.0");
    assert!(m.install_unattended(&never()).is_ok());
    assert_eq!(
        RecordFile::new(dir.path(), LABEL)
            .peek()
            .unwrap()
            .registered_version
            .as_deref(),
        Some("1.1.0"),
        "the OS holds no registration, so the record does not say the new version is registered"
    );
}

#[test]
fn the_lock_is_let_go_while_the_replace_waits_for_the_service_so_a_removal_never_waits_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let record = RecordFile::memory();
    let probe = record.reopen();
    let free_during_wait = Arc::new(AtomicBool::new(false));
    let seen = free_during_wait.clone();
    let sim = world(
        AppServiceStatus::NotRegistered,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    sim.lock().unwrap().job_after_asks = None;
    let sys = FakeSystem::new();
    wire(&sim, &sys);
    let backend = LaunchdBundled::new(
        spec(),
        501,
        Box::new(SimApp(sim.clone())),
        Box::new(sys.clone()),
    );
    let mut m = Manager::new(
        "Dyno",
        Box::new(backend),
        dir.path(),
        LABEL,
        "1.1.0",
        move || {
            // Asked at every look of the wait: a lock another request can take is a lock that is not held.
            if probe.lock().is_some() {
                seen.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            false
        },
    )
    .with_record(record)
    .with_timings(Timings {
        start_wait: Duration::from_secs(6),
        ..Timings::default()
    });
    assert!(m.install(&never()).is_ok());
    assert!(
        free_during_wait.load(std::sync::atomic::Ordering::SeqCst),
        "the wait held the repair lock"
    );
}

#[test]
fn a_request_on_a_working_service_leaves_it_alone_and_one_on_a_refused_service_replaces_it() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.1.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Running,
    );
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0");
    assert!(matches!(m.repair(&never()), Ok(RepairOutcome::Recovered)));
    assert!(matches!(m.install(&never()), Ok(RepairOutcome::Recovered)));
    assert!(
        calls(&sim).is_empty(),
        "nothing is removed or registered: {:?}",
        calls(&sim)
    );
    // Refused (launchd keeps the old build's constraint): replaced, as before.
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.1.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Refused,
    );
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0");
    assert!(m.repair(&never()).is_ok());
    assert!(calls(&sim).contains(&"register".to_string()));
}

#[test]
fn an_uninstall_that_runs_during_the_wait_is_not_overwritten_by_the_next_cycle() {
    use crate::record::State;
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let record = RecordFile::memory();
    let probe = record.reopen();
    let check = record.reopen();
    let sim = world(
        AppServiceStatus::NotRegistered,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    sim.lock().unwrap().job_after_asks = None;
    let sys = FakeSystem::new();
    wire(&sim, &sys);
    let backend = LaunchdBundled::new(
        spec(),
        501,
        Box::new(SimApp(sim.clone())),
        Box::new(sys.clone()),
    );
    let looks = Arc::new(AtomicBool::new(false));
    let (s, l) = (sim.clone(), looks.clone());
    let mut m = Manager::new(
        "Dyno",
        Box::new(backend),
        dir.path(),
        LABEL,
        "1.1.0",
        move || {
            // The first look of the wait (after the register): the user's uninstall runs now (it can take the lock the wait let go of) and the OS
            // then refuses what it had accepted, which starts the next cycle.
            // (`answers` is also asked while the plan is made, before anything is registered: not then.)
            if s.lock().unwrap().calls.contains(&"register".to_string())
                && !l.swap(true, Ordering::SeqCst)
            {
                let guard = probe.lock().expect("the wait let the lock go");
                let mut w = s.lock().unwrap();
                w.calls.push("user uninstall".into());
                w.status = AppServiceStatus::NotRegistered;
                w.job = Held::Refused;
                drop(w);
                probe.set_state(State::Idle).unwrap();
                drop(guard);
            }
            false
        },
    )
    .with_record(record)
    .with_timings(Timings {
        start_wait: Duration::from_secs(6),
        ..Timings::default()
    });
    let _ = m.install(&never());
    let c = calls(&sim);
    let at = c
        .iter()
        .position(|x| x == "user uninstall")
        .expect("the uninstall ran");
    assert_eq!(
        c[at + 1..],
        Vec::<String>::new(),
        "a second cycle changed the OS after the uninstall: {c:?}"
    );
    // The record is the uninstall's, not this replace's, and the lock is free again.
    assert_eq!(
        check.load().state,
        State::Idle,
        "the stopped replace wrote over the uninstall's record"
    );
    assert!(check.lock().is_some(), "the stopped replace kept the lock");
}

#[test]
fn a_second_cycle_does_not_start_while_another_request_holds_the_lock() {
    use crate::record::State;
    let dir = tempfile::tempdir().unwrap();
    let record = RecordFile::memory();
    let probe = record.reopen();
    let sim = world(
        AppServiceStatus::NotRegistered,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    sim.lock().unwrap().job_after_asks = None;
    let sys = FakeSystem::new();
    wire(&sim, &sys);
    let backend = LaunchdBundled::new(
        spec(),
        501,
        Box::new(SimApp(sim.clone())),
        Box::new(sys.clone()),
    );
    let taken = Arc::new(Mutex::new(None));
    let (s, t) = (sim.clone(), taken.clone());
    let mut m = Manager::new(
        "Dyno",
        Box::new(backend),
        dir.path(),
        LABEL,
        "1.1.0",
        move || {
            // Another request takes the lock during the wait (the record still says this replace waits) and the OS refuses the job.
            let mut w = s.lock().unwrap();
            if w.calls.contains(&"register".to_string()) && t.lock().unwrap().is_none() {
                *t.lock().unwrap() = probe.lock();
                w.job = Held::Refused;
            }
            false
        },
    )
    .with_record(record.reopen())
    .with_timings(Timings {
        start_wait: Duration::from_secs(6),
        ..Timings::default()
    });
    let _ = m.install(&never());
    let c = calls(&sim);
    assert_eq!(
        c,
        ["register"],
        "a second cycle ran without the lock: {c:?}"
    );
    assert!(
        taken.lock().unwrap().is_some(),
        "the other request got the lock during the wait"
    );
    assert!(
        matches!(record.load().state, State::Attempting { .. }),
        "the record is left as it was"
    );
}

#[test]
fn a_second_cycle_after_a_wait_runs_under_the_lock_and_settles_the_record() {
    let dir = tempfile::tempdir().unwrap();
    let record = RecordFile::memory();
    let probe = record.reopen();
    let sim = world(
        AppServiceStatus::NotRegistered,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    let sys = FakeSystem::new();
    wire(&sim, &sys);
    let backend = LaunchdBundled::new(
        spec(),
        501,
        Box::new(SimApp(sim.clone())),
        Box::new(sys.clone()),
    );
    let free_at_cycle_two = Arc::new(Mutex::new(Vec::new()));
    let (s, f) = (sim.clone(), free_at_cycle_two.clone());
    let mut m = Manager::new(
        "Dyno",
        Box::new(backend),
        dir.path(),
        LABEL,
        "1.1.0",
        move || {
            let mut w = s.lock().unwrap();
            let registers = w.calls.iter().filter(|c| *c == "register").count();
            if registers == 1 && w.job != Held::Refused && w.calls.iter().all(|c| c != "unregister")
            {
                // The first wait: the OS refuses what it accepted; the service comes up in the next cycle.
                w.job = Held::Refused;
                w.job_after_asks = Some(0);
            }
            if registers >= 2 {
                // Asked in the second cycle's wait: the lock is let go again, and the service answers.
                f.lock().unwrap().push(probe.lock().is_some());
                return true;
            }
            false
        },
    )
    .with_record(record.reopen())
    .with_timings(Timings {
        start_wait: Duration::from_secs(6),
        ..Timings::default()
    });
    assert!(m.install(&never()).is_ok());
    assert_eq!(
        count(&sim, "register"),
        2,
        "the refused job was registered again"
    );
    assert!(
        free_at_cycle_two.lock().unwrap().iter().all(|free| *free),
        "the second wait held the lock"
    );
    assert_eq!(
        record.load().registered_version.as_deref(),
        Some("1.1.0"),
        "the replace settled the record"
    );
}

#[test]
fn a_running_job_named_by_two_looks_of_the_wait_settles_it_without_waiting_out_the_time() {
    use crate::manager::Started;
    let dir = tempfile::tempdir().unwrap();
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Running,
    );
    sim.lock().unwrap().pid = Some(SERVICE_PID);
    let sys = FakeSystem::new();
    put_job_processes(&sys);
    let mut m = awaiting_unanswered(dir.path(), &sim, &sys, || false).with_timings(Timings {
        start_wait: Duration::from_secs(60),
        ..Timings::default()
    });
    let started = m.on_start(&never());
    assert!(matches!(started, Started::Marked), "{started:?}");
    assert!(
        sys.now() < Duration::from_secs(60),
        "it waited out the time instead of settling on the second look"
    );
    assert_eq!(
        m.recorded().unwrap().registered_version.as_deref(),
        Some("1.1.0")
    );
}

// ---- rule R2: a job is the service's only when two looks name the same process

/// A manager whose service never answers by itself, over a registration this version made at time 1 and waits for.
fn awaiting_unanswered(
    dir: &Path,
    sim: &Sim,
    sys: &FakeSystem,
    answers: impl FnMut() -> bool + Send + 'static,
) -> Manager {
    use crate::record::{Phase, State};
    let record = RecordFile::new(dir, LABEL);
    record
        .set_state(State::Attempting {
            version: "1.1.0".into(),
            attempts: 1,
            phase: Phase::Awaiting,
        })
        .unwrap();
    record.set_registered_at(Some(1)).unwrap();
    wire(sim, sys);
    let backend = LaunchdBundled::new(
        spec(),
        501,
        Box::new(SimApp(sim.clone())),
        Box::new(sys.clone()),
    );
    Manager::new("Dyno", Box::new(backend), dir, LABEL, "1.1.0", answers)
}

/// Two processes of the fake machine (the `System::process` seam: what the tests see never depends on the real processes, ER-14).
const SERVICE_PID: u32 = 4_000_001;
const OTHER_PID: u32 = 4_000_002;

fn put_job_processes(sys: &FakeSystem) {
    for (pid, started) in [(SERVICE_PID, 1_000), (OTHER_PID, 2_000)] {
        sys.put_process(paddock_proc::ProcessId::new(
            pid,
            paddock_proc::StartTime::from_micros(started),
        ));
    }
}

#[test]
fn a_job_that_runs_proves_the_service_only_when_two_looks_name_the_same_process() {
    use crate::backend::{Inspection, Job};
    let dir = tempfile::tempdir().unwrap();
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Running,
    );
    sim.lock().unwrap().pid = Some(SERVICE_PID);
    let sys = FakeSystem::new();
    put_job_processes(&sys);
    let mut m = awaiting_unanswered(dir.path(), &sim, &sys, || false);
    let running = Inspection {
        job: Job::Running,
        ..Inspection::absent()
    };
    assert!(
        !m.proves_ours(&running, false),
        "one look of a running job is a crash loop's first start as much as a service"
    );
    assert!(
        m.proves_ours(&running, false),
        "the second look names the same process"
    );
    // A different process on the next look starts the count again.
    sim.lock().unwrap().pid = Some(OTHER_PID);
    assert!(
        !m.proves_ours(&running, false),
        "another process is a first look"
    );
    assert!(m.proves_ours(&running, false));
    // A service that answers needs no second look.
    sim.lock().unwrap().pid = Some(SERVICE_PID);
    assert!(m.proves_ours(&running, true));
}

#[test]
fn a_job_seen_running_once_and_then_gone_neither_resets_the_attempts_nor_counts_as_healthy() {
    use crate::manager::Started;
    let dir = tempfile::tempdir().unwrap();
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Running,
    );
    sim.lock().unwrap().pid = Some(SERVICE_PID);
    let sys = FakeSystem::new();
    put_job_processes(&sys);
    // The job is there at the start's first look and gone before the wait can look again (a crash loop's first start).
    let (world_of, asked) = (sim.clone(), Arc::new(std::sync::atomic::AtomicU32::new(0)));
    let mut m = awaiting_unanswered(dir.path(), &sim, &sys, move || {
        if asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= 1 {
            let mut w = world_of.lock().unwrap();
            w.job = Held::Nothing;
            w.job_after_asks = None;
        }
        false
    });
    let started = m.on_start(&AtomicBool::new(true));
    assert!(
        !matches!(started, Started::Marked),
        "settled on one look: {started:?}"
    );
    let record = RecordFile::new(dir.path(), LABEL);
    assert_eq!(
        record.load().attempts_of("1.1.0"),
        1,
        "the attempts were given back on one look"
    );
    assert_eq!(
        m.recorded().unwrap().registered_version,
        None,
        "the version was remembered on one look"
    );
}

#[test]
fn a_first_run_leaves_a_lingering_job_alone_and_remembers_what_this_version_was_waiting_for() {
    // A job with no registration (a removal that was interrupted): nothing is registered over it, nothing is removed.
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.1.0");
    let sim = world(
        AppServiceStatus::NotRegistered,
        DisabledMark::NotListed,
        Held::Running,
    );
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0");
    assert!(m.install_unattended(&never()).is_ok());
    assert!(calls(&sim).is_empty(), "{:?}", calls(&sim));
    // This version registered it and waits (the record names no registered version yet): once it is up it is remembered.
    let dir = tempfile::tempdir().unwrap();
    let file = RecordFile::new(dir.path(), LABEL);
    file.set_state(crate::record::State::Attempting {
        version: "1.1.0".into(),
        attempts: 1,
        phase: crate::record::Phase::Awaiting,
    })
    .unwrap();
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Running,
    );
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0");
    assert!(matches!(
        m.install_unattended(&never()),
        Ok(RepairOutcome::Recovered)
    ));
    assert_eq!(
        m.recorded().unwrap().registered_version.as_deref(),
        Some("1.1.0")
    );
}

#[test]
fn a_wait_ends_when_the_os_runs_the_job_even_if_the_service_has_not_answered_yet() {
    let dir = tempfile::tempdir().unwrap();
    RecordFile::new(dir.path(), LABEL)
        .save("1.0.0", None)
        .unwrap();
    RecordFile::new(dir.path(), LABEL)
        .set_state(crate::record::State::Attempting {
            version: "1.1.0".into(),
            attempts: 1,
            phase: crate::record::Phase::Awaiting,
        })
        .unwrap();
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Running,
    );
    let sys = FakeSystem::new();
    wire(&sim, &sys);
    let backend = LaunchdBundled::new(
        spec(),
        501,
        Box::new(SimApp(sim.clone())),
        Box::new(sys.clone()),
    );
    let mut m = Manager::new(
        "Dyno",
        Box::new(backend),
        dir.path(),
        LABEL,
        "1.1.0",
        || false,
    );
    let started = m.on_start(&never());
    assert!(
        calls(&sim).is_empty(),
        "nothing is registered or removed: {:?} {started:?}",
        calls(&sim)
    );
    assert!(
        sys.now() < Duration::from_secs(6),
        "it did not wait out the time: {:?}",
        sys.now()
    );
}

#[test]
fn a_wait_ends_at_once_when_the_os_refuses_the_job() {
    let dir = tempfile::tempdir().unwrap();
    RecordFile::new(dir.path(), LABEL)
        .save("1.0.0", None)
        .unwrap();
    RecordFile::new(dir.path(), LABEL)
        .set_state(crate::record::State::Attempting {
            version: "1.1.0".into(),
            attempts: 1,
            phase: crate::record::Phase::Awaiting,
        })
        .unwrap();
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Refused,
    );
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0");
    let _ = m.on_start(&never());
    assert!(
        sys.now() < Duration::from_secs(6),
        "a refusal is not waited out: {:?}",
        sys.now()
    );
}

/// A manager whose service never answers on its own, so only what the OS shows can settle a wait.
fn silent_manager(sim: &Sim, sys: &FakeSystem, dir: &Path) -> Manager {
    wire(sim, sys);
    let backend = LaunchdBundled::new(
        spec(),
        501,
        Box::new(SimApp(sim.clone())),
        Box::new(sys.clone()),
    );
    Manager::new("Dyno", Box::new(backend), dir, LABEL, "1.1.0", || false).with_timings(Timings {
        start_wait: Duration::from_secs(6),
        ..Timings::default()
    })
}

#[test]
fn a_wait_ends_as_soon_as_the_os_runs_the_job_even_when_the_service_has_not_answered() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    sim.lock().unwrap().job_after_asks = Some(1);
    let sys = FakeSystem::new();
    let mut m = silent_manager(&sim, &sys, dir.path());
    assert!(m.await_start(&never()));
    assert!(
        sys.now() < Duration::from_secs(6),
        "it did not wait out the start time: {:?}",
        sys.now()
    );
    assert!(calls(&sim).is_empty(), "the wait registers nothing");
}

#[test]
fn a_wait_ends_as_soon_as_the_os_refuses_the_job() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    sim.lock().unwrap().job_after_asks = None;
    sim.lock().unwrap().refuse_after_asks = Some(1);
    let sys = FakeSystem::new();
    let mut m = silent_manager(&sim, &sys, dir.path());
    assert!(!m.await_start(&never()));
    assert!(
        sys.now() < Duration::from_secs(6),
        "a refusal is not waited out: {:?}",
        sys.now()
    );
}

#[test]
fn the_link_waits_for_a_service_that_is_coming_and_for_a_replace_that_is_about_to_run() {
    // A registration this version made that has not come up yet: the app waits and starts no agent of its own.
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    RecordFile::new(dir.path(), LABEL)
        .set_state(crate::record::State::Attempting {
            version: "1.1.0".into(),
            attempts: 1,
            phase: crate::record::Phase::Awaiting,
        })
        .unwrap();
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Nothing,
    );
    sim.lock().unwrap().job_after_asks = None;
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.1.0");
    assert_eq!(m.pending(), Ok(true), "registered and not up yet");
    // The OS refuses the job: a replace is about to run, which is pending too.
    sim.lock().unwrap().job = Held::Refused;
    assert_eq!(m.pending(), Ok(true), "the replace the start will make");
}

#[test]
fn a_job_launchd_cannot_be_asked_about_is_never_nothing_to_stop() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Running,
    );
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.0.0");
    sys.on("/bin/launchctl print ", |_, _| {
        Err(RunError::TimedOut("launchctl".into()))
    });
    let e = m.stop_mechanism().unwrap_err();
    assert!(
        e.0.contains("did not finish in time") && e.0.contains(&format!("bootout {TARGET}")),
        "why, and what to do: {e}"
    );
}

/// A caller takes "no" as leave to end the agent or to start its own.
#[test]
fn a_launchctl_that_gives_no_answer_is_not_known_and_never_no() {
    let dir = tempfile::tempdir().unwrap();
    recorded(dir.path(), "1.0.0");
    let sim = world(
        AppServiceStatus::Enabled,
        DisabledMark::NotListed,
        Held::Running,
    );
    let sys = FakeSystem::new();
    let mut m = manager(&sim, &sys, dir.path(), "1.0.0");
    assert_eq!(m.supervises(), Ok(true), "control");
    sys.on("/bin/launchctl print ", |_, _| {
        Err(RunError::TimedOut("launchctl".into()))
    });
    assert!(m.supervises().is_err());
    assert_eq!(
        m.pending(),
        Ok(false),
        "the service answers, so nothing is coming"
    );
    sim.lock().unwrap().job = Held::Nothing;
    assert!(m.pending().is_err(), "nor does the service answer");
}

/// The ways a state file is there and can't be used: damaged, and one that nobody can read (a folder in its place).
fn break_record(dir: &Path, damaged: bool) {
    let path = dir.join(format!("service-{LABEL}.json"));
    if damaged {
        std::fs::write(&path, "{ not json").unwrap();
    } else {
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
    }
}

/// When the register call was made is then not known, so the job may be the old build's that outlived the removal.
#[test]
fn a_record_that_cannot_be_used_proves_no_service() {
    use crate::backend::{Inspection, Job};
    let running = Inspection {
        job: Job::Running,
        ..Inspection::absent()
    };
    let broken = [None, Some(true), Some(false)];
    for (broken, answers) in broken.into_iter().flat_map(|b| [(b, false), (b, true)]) {
        let dir = tempfile::tempdir().unwrap();
        let sim = world(
            AppServiceStatus::Enabled,
            DisabledMark::NotListed,
            Held::Running,
        );
        sim.lock().unwrap().pid = Some(SERVICE_PID);
        let sys = FakeSystem::new();
        put_job_processes(&sys);
        let mut m =
            awaiting_unanswered(dir.path(), &sim, &sys, move || answers).with_timings(Timings {
                start_wait: Duration::from_secs(6),
                ..Timings::default()
            });
        if let Some(damaged) = broken {
            break_record(dir.path(), damaged);
        }
        let at = format!("damaged: {broken:?}, answers: {answers}");
        assert_eq!(m.await_start(&never()), broken.is_none(), "the wait, {at}");
        // Two looks, so only the record can say no.
        m.proves_ours(&running, answers);
        assert_eq!(
            m.proves_ours(&running, answers),
            broken.is_none(),
            "the proof, {at}"
        );
    }
}

/// It answers, and whether this version registered it is not known: a first run says "registered", not "it came up".
#[test]
fn a_first_run_over_a_record_that_cannot_be_used_does_not_say_that_its_service_came_up() {
    use crate::repair::RepairOutcome;
    for (broken, want) in [
        (None, RepairOutcome::Recovered),
        (Some(true), RepairOutcome::Registered),
        (Some(false), RepairOutcome::Registered),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let sim = world(
            AppServiceStatus::Enabled,
            DisabledMark::NotListed,
            Held::Running,
        );
        let sys = FakeSystem::new();
        let mut m = awaiting_unanswered(dir.path(), &sim, &sys, || true);
        if let Some(damaged) = broken {
            break_record(dir.path(), damaged);
        }
        assert_eq!(m.install_unattended(&never()).unwrap(), want, "{broken:?}");
        assert!(calls(&sim).is_empty(), "nothing is registered or removed");
    }
}

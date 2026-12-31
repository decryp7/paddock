//! Tests of the install plan and the installer over a scripted backend and an in-memory disk, then over the real
//! backends of each OS on the recording fake (`launchctl`, `sc`, `systemctl` are never run).

use super::*;
use crate::backend::{
    Backend, Capabilities, Inspection, Job, Mechanism, Registration, UnregisterError,
};
use crate::port::{Output, RegisterError, RunError};
use crate::privileged::layout::tests::helper_spec;
use crate::privileged::stand::{CanStart, Was};
use crate::privileged::start_kind;
use crate::testing::{FakeFiles, FakeSystem};
use paddock_env::Os;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[test]
fn a_service_removing_itself_confirms_the_registration_is_gone_and_says_so_when_it_is_not() {
    // ADR 0054 RC-2: the unregister call reported success but the OS still holds the registration (the Linux packaged unit
    // stayed enabled). The removal must not end as done.
    let backend = Scripted::with(|s| {
        s.registered = true;
        s.registration_override = Some(Registration::Registered);
    });
    let layout = layout_for(Os::Linux);
    let (mut f, mut b, mut s) = (FakeFiles::new(), backend.clone(), FakeSystem::new());
    let err = Installer::new(&layout, &mut f, &mut b, &mut s)
        .uninstall_self()
        .unwrap_err();
    assert!(
        matches!(
            err.cause,
            Cause::Failed {
                phase: Step::ConfirmGone,
                ..
            }
        ),
        "{err:?}"
    );
}

#[test]
fn a_service_removing_itself_may_still_be_running_because_this_process_is_the_job() {
    let backend = Scripted::with(|s| {
        s.registered = true;
        s.running = true;
        s.job_override = Some(Job::Running);
    });
    let layout = layout_for(Os::Linux);
    let (mut f, mut b, mut s) = (FakeFiles::new(), backend.clone(), FakeSystem::new());
    Installer::new(&layout, &mut f, &mut b, &mut s)
        .with_waits(Waits {
            gone: Duration::from_secs(1),
            ..Waits::default()
        })
        .uninstall_self()
        .unwrap();
}

const MAC_PROGRAM: &str = "/Library/PrivilegedHelperTools/net.decryptology.dyno.helper";
const SOURCE: &str = "/Applications/Dyno.app/Contents/MacOS/dyno-helper";
const LINUX_PROGRAM: &str = "/usr/bin/dyno-helper";
const WIN_FOLDER: &str = "C:\\Program Files\\Dyno Helper";
const WIN_PROGRAM: &str = "C:\\Program Files\\Dyno Helper\\dyno-helper.exe";
/// The bundled helper of a per-machine Dyno (Program Files: only administrators can change it).
const WIN_SOURCE: &str = "C:\\Program Files\\Dyno\\dyno-helper.exe";
/// The bundled helper of a per-user Dyno (a folder its user can change).
const WIN_USER_SOURCE: &str = "C:\\Users\\Ana\\AppData\\Local\\Dyno\\dyno-helper.exe";

fn layout_for(os: Os) -> Layout {
    let roots = crate::privileged::Roots {
        program_files: PathBuf::from("C:\\Program Files"),
    };
    let folders = crate::privileged::ProgramFolders {
        windows: "Dyno Helper",
        linux: "/usr/bin",
    };
    crate::privileged::layout(os, &helper_spec(), folders, &roots).unwrap()
}

/// What the scripted backend does, shared with the test.
#[derive(Default)]
struct State {
    registered: bool,
    running: bool,
    job_held_polls: u32,
    starts_after_polls: Option<u32>,
    polls_since_register: u32,
    log: Vec<String>,
    register_error: Option<RegisterError>,
    evict_error: Option<String>,
    unregister_error: Option<String>,
    registration_override: Option<Registration>,
    /// What is registered once a registration was refused.
    after_a_refusal: Option<Registration>,
    job_override: Option<Job>,
    points_here: Option<bool>,
    /// What is registered first is another program's.
    others: bool,
    /// The running job's process, and how many asks it stays alive for.
    process: Option<paddock_proc::ProcessId>,
    alive_polls: u32,
    /// The time of the machine, and how long each question to the service manager takes on it.
    clock: paddock_health::FakeClock,
    question_takes: Duration,
    /// How many asks for the job's process the OS does not answer.
    process_not_told: u32,
    /// The process table cannot be read: every look at the process is `Unknown`.
    process_unreadable: bool,
}

/// One look at the scripted OS: it counts as a poll for a job that starts after some.
fn look(s: &mut State) -> Inspection {
    if s.registered {
        s.polls_since_register += 1;
        if s.starts_after_polls
            .is_some_and(|n| s.polls_since_register > n)
        {
            s.running = true;
        }
    }
    view(s)
}

/// What the scripted OS holds now, without logging or advancing anything.
fn view(s: &State) -> Inspection {
    // What a test says about the outcome holds once something was registered or removed.
    let begun = s.registered || s.log.iter().any(|l| l == "register" || l == "unregister");
    let said = |now: Registration| match &s.registration_override {
        Some(said) if begun => said.clone(),
        _ => now,
    };
    Inspection {
        registration: said(if s.registered {
            Registration::Registered
        } else {
            Registration::Absent
        }),
        job: s.job_override.filter(|_| begun).unwrap_or(if s.running {
            Job::Running
        } else if s.registered {
            Job::NotRunning
        } else {
            Job::Absent
        }),
        points_here: s.points_here.or(s.registered.then_some(!s.others)),
        ..Inspection::absent()
    }
}

#[derive(Clone, Default)]
struct Scripted(Arc<Mutex<State>>);

impl Scripted {
    fn with(f: impl FnOnce(&mut State)) -> Self {
        let s = Self::default();
        f(&mut s.0.lock().unwrap());
        s
    }
    fn log(&self) -> Vec<String> {
        self.0.lock().unwrap().log.clone()
    }
}

impl Backend for Scripted {
    fn mechanism(&self) -> Mechanism {
        Mechanism::LaunchdFile
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            automatic: false,
            pinned_identity: false,
            login_items: false,
        }
    }
    fn inspect(&mut self) -> Inspection {
        let mut s = self.0.lock().unwrap();
        s.log.push("inspect".into());
        s.clock.advance(s.question_takes);
        look(&mut s)
    }
    fn register(&mut self) -> Result<Inspection, RegisterError> {
        let mut s = self.0.lock().unwrap();
        s.log.push("register".into());
        if let Some(e) = s.register_error.clone() {
            if let Some(now) = s.after_a_refusal.clone() {
                s.registration_override = Some(now);
            }
            return Err(e);
        }
        s.registered = true;
        s.others = false;
        s.polls_since_register = 0;
        Ok(look(&mut s))
    }
    fn unregister(&mut self) -> Result<Inspection, UnregisterError> {
        let mut s = self.0.lock().unwrap();
        s.log.push("unregister".into());
        if let Some(e) = s.unregister_error.clone() {
            return Err(UnregisterError::Failed(e));
        }
        s.registered = false;
        Ok(Inspection::absent())
    }
    fn evict(&mut self) -> Result<(), String> {
        let mut s = self.0.lock().unwrap();
        s.log.push("evict".into());
        if let Some(e) = s.evict_error.clone() {
            return Err(e);
        }
        s.running = false;
        Ok(())
    }
    fn job_gone(&mut self) -> bool {
        let mut s = self.0.lock().unwrap();
        s.log.push("job_gone".into());
        s.clock.advance(s.question_takes);
        if s.job_held_polls > 0 {
            s.job_held_polls -= 1;
            return false;
        }
        true
    }
    fn pause(&mut self, how_long: Duration) {
        let mut s = self.0.lock().unwrap();
        s.clock.advance(how_long);
        s.log.push("pause".into());
    }
    fn job_process(&mut self) -> Result<Option<paddock_proc::ProcessId>, String> {
        let mut s = self.0.lock().unwrap();
        s.log.push("process".into());
        s.clock.advance(s.question_takes);
        if s.process_not_told > 0 {
            s.process_not_told -= 1;
            return Err("sc queryex: busy".into());
        }
        Ok(s.process)
    }
    fn process_presence(&mut self, process: paddock_proc::ProcessId) -> paddock_proc::Presence {
        use paddock_proc::Presence;
        let mut s = self.0.lock().unwrap();
        s.log.push(format!("alive {}", process.pid()));
        s.clock.advance(s.question_takes);
        if s.process_unreadable {
            return Presence::Unknown;
        }
        if s.alive_polls > 0 {
            s.alive_polls -= 1;
            return Presence::Running;
        }
        Presence::Gone
    }
}

fn mac_disk() -> FakeFiles {
    let files = FakeFiles::new();
    files
        .put_file(SOURCE, b"helper build 1", 501, 0o755)
        .put_dir("/Library/PrivilegedHelperTools", 0, 0o755);
    files
}

/// A Windows machine as the install sees it: stock `C:\`, stock Program Files with the per-machine Dyno folder in it, the
/// helper's folder the way the ACL step leaves it (an `icacls` run is faked, so the folder is put here) and a per-user
/// profile whose folders the user can change.
fn win_trust() -> crate::privileged::trust_fake::FakePort {
    use crate::privileged::trust::{Ace, SID_ADMINISTRATORS, SID_SYSTEM};
    use crate::privileged::trust_fake::*;
    let mut p = windows_machine(|_| locked());
    p.put(
        "C:\\Program Files",
        from_sddl(FileKind::Dir, SDDL_PROGRAM_FILES),
    )
    .put(
        "C:\\Program Files\\Dyno",
        from_sddl(FileKind::Dir, SDDL_PROGRAM_FILES_DYNO),
    )
    .put(
        WIN_SOURCE,
        file(from_sddl(FileKind::Dir, SDDL_PROGRAM_FILES_DYNO)),
    )
    .put(
        WIN_FOLDER,
        from_sddl(FileKind::Dir, SDDL_PROGRAM_FILES_DYNO),
    )
    .put(
        WIN_PROGRAM,
        file(from_sddl(FileKind::Dir, SDDL_PROGRAM_FILES_DYNO)),
    );
    let user = "S-1-5-21-1-2-3-1001";
    let mine = || {
        win(
            user,
            vec![
                Ace::allow(SID_SYSTEM, FULL),
                Ace::allow(SID_ADMINISTRATORS, FULL),
                Ace::allow(user, FULL),
            ],
        )
    };
    for dir in [
        "C:\\Users",
        "C:\\Users\\Ana",
        "C:\\Users\\Ana\\AppData",
        "C:\\Users\\Ana\\AppData\\Local",
        "C:\\Users\\Ana\\AppData\\Local\\Dyno",
    ] {
        p.put(dir, mine());
    }
    p.put(WIN_USER_SOURCE, file(mine()));
    p
}

fn run_install(
    layout: &Layout,
    files: &FakeFiles,
    backend: &Scripted,
    sys: &FakeSystem,
    source: &str,
) -> Result<Report, InstallError> {
    let (mut f, mut b, mut s) = (files.clone(), backend.clone(), sys.clone());
    let mut trust = win_trust();
    let installer = Installer::new(layout, &mut f, &mut b, &mut s);
    if layout.os == Os::Windows {
        installer
            .with_trust(&mut trust)
            .install(Path::new(source), Switch::TurnOn)
    } else {
        installer.install(Path::new(source), Switch::TurnOn)
    }
}

fn run_uninstall(
    layout: &Layout,
    files: &FakeFiles,
    backend: &Scripted,
) -> Result<Report, InstallError> {
    let (mut f, mut b, mut s) = (files.clone(), backend.clone(), FakeSystem::new());
    Installer::new(layout, &mut f, &mut b, &mut s).uninstall()
}

fn phases(r: &Report) -> Vec<Step> {
    r.phases.iter().map(|p| p.phase).collect()
}

#[test]
fn the_plans_are_pure_and_differ_per_os() {
    let (mac, win, lin) = (
        layout_for(Os::MacOs),
        layout_for(Os::Windows),
        layout_for(Os::Linux),
    );
    use Step::*;
    assert_eq!(
        plan_install(&mac, false),
        [EnsureFolder, CopyProgram, VerifyProgram, Register, Confirm]
    );
    assert_eq!(
        plan_install(&mac, true),
        [
            StopExisting,
            EnsureFolder,
            CopyProgram,
            VerifyProgram,
            Register,
            Confirm
        ]
    );
    assert_eq!(
        plan_install(&win, false),
        [
            EnsureFolder,
            ApplyAcl,
            CopyProgram,
            VerifyProgram,
            Register,
            Confirm
        ]
    );
    assert_eq!(
        plan_install(&lin, false),
        [VerifyProgram, Register, Confirm]
    );
    assert_eq!(
        plan_uninstall(&mac),
        [StopExisting, RemoveProgram, RemoveFolder, ConfirmGone]
    );
    assert_eq!(plan_uninstall(&lin), [StopExisting, ConfirmGone]);
}

#[test]
fn a_fresh_macos_install_copies_checks_registers_and_confirms() {
    let (files, backend) = (
        mac_disk(),
        Scripted::with(|s| s.starts_after_polls = Some(0)),
    );
    let report = run_install(
        &layout_for(Os::MacOs),
        &files,
        &backend,
        &FakeSystem::new(),
        SOURCE,
    )
    .unwrap();
    assert_eq!(
        phases(&report),
        [
            Step::EnsureFolder,
            Step::CopyProgram,
            Step::VerifyProgram,
            Step::Register,
            Step::Confirm
        ]
    );
    assert!(!report.replaced_existing);
    assert_eq!(report.sha256.as_deref().map(str::len), Some(64));
    let copy = files.facts_of(Path::new(MAC_PROGRAM)).unwrap();
    assert_eq!((copy.owner, copy.mode), (Some(0), Some(0o755)));
    assert!(report.phases.iter().all(|p| !p.detail.is_empty()));
    // The copy is made before anything is registered.
    let calls = files.calls();
    let copy_at = calls.iter().position(|c| c.starts_with("write ")).unwrap();
    assert!(calls[..copy_at].iter().all(|c| !c.starts_with("remove")));
    assert_eq!(backend.log().iter().filter(|l| *l == "register").count(), 1);
}

#[test]
fn an_update_keeps_the_registration_and_waits_for_the_old_job() {
    let files = mac_disk();
    files.put_file(MAC_PROGRAM, b"helper build 0", 0, 0o755);
    let backend = Scripted::with(|s| {
        s.registered = true;
        s.running = true;
        s.job_held_polls = 2;
        s.starts_after_polls = Some(1);
    });
    let report = run_install(
        &layout_for(Os::MacOs),
        &files,
        &backend,
        &FakeSystem::new(),
        SOURCE,
    )
    .unwrap();
    assert!(report.replaced_existing);
    assert_eq!(report.phases[0].phase, Step::StopExisting);
    let log = backend.log();
    let evict = log.iter().position(|l| l == "evict").unwrap();
    let register = log.iter().position(|l| l == "register").unwrap();
    assert!(evict < register && !log.iter().any(|l| l == "unregister"));
    assert_eq!(
        log.iter().filter(|l| *l == "pause").count(),
        3,
        "two waits for the old job, one for the new one"
    );
    assert_eq!(
        files
            .calls()
            .iter()
            .filter(|c| c.starts_with("write "))
            .count(),
        1
    );
}

#[test]
fn a_missing_system_folder_is_created_with_its_mode_and_checked() {
    let files = FakeFiles::new();
    files.put_file(SOURCE, b"x", 501, 0o755);
    let backend = Scripted::with(|s| s.starts_after_polls = Some(0));
    let report = run_install(
        &layout_for(Os::MacOs),
        &files,
        &backend,
        &FakeSystem::new(),
        SOURCE,
    )
    .unwrap();
    assert_eq!(report.phases[0].detail, "created");
    assert!(
        files
            .calls()
            .contains(&"create_dir /Library/PrivilegedHelperTools 1755".to_string())
    );
}

#[test]
fn nothing_is_copied_into_a_folder_anyone_can_change_or_from_an_unsafe_source() {
    let layout = layout_for(Os::MacOs);
    let go = |files: &FakeFiles, source: &str| {
        run_install(
            &layout,
            files,
            &Scripted::default(),
            &FakeSystem::new(),
            source,
        )
    };
    let refused = |r: Result<Report, InstallError>, needle: &str| match r.map_err(|e| e.cause) {
        Err(Cause::Refused(why)) => assert!(why.contains(needle), "{why}"),
        other => panic!("{other:?}"),
    };
    let files = mac_disk();
    files.put_dir("/Library/PrivilegedHelperTools", 0, 0o777);
    refused(go(&files, SOURCE), "lets the group or others change it");
    assert!(
        !files.calls().iter().any(|c| c.starts_with("write ")),
        "refused before copying"
    );
    let files = mac_disk();
    files.put_dir("/Library/PrivilegedHelperTools", 501, 0o755);
    refused(go(&files, SOURCE), "not root");
    let files = mac_disk();
    files.put_symlink("/Library/PrivilegedHelperTools");
    refused(go(&files, SOURCE), "not what the install expects");
    let files = mac_disk();
    refused(go(&files, "/nowhere/dyno-helper"), "is not there");
    files.put_symlink("/Applications/link");
    refused(go(&files, "/Applications/link"), "not a file");
    files.put_dir("/Applications/dir", 501, 0o755);
    refused(go(&files, "/Applications/dir"), "not a file");
    files.put_file(MAC_PROGRAM, b"x", 0, 0o755);
    refused(go(&files, MAC_PROGRAM), "already inside");
}

#[test]
fn a_copy_that_is_not_roots_or_changed_underneath_is_refused_and_unregistered() {
    let layout = layout_for(Os::MacOs);
    // Run without administrator rights: the copy belongs to the user, not to root.
    let files = mac_disk();
    files.new_files_belong_to(501);
    let backend = Scripted::default();
    let err = run_install(&layout, &files, &backend, &FakeSystem::new(), SOURCE).unwrap_err();
    assert!(
        matches!(&err.cause, Cause::Refused(w) if w.contains("user id 501")),
        "{err}"
    );
    assert!(!backend.log().contains(&"register".to_string()));
    let files = mac_disk();
    files.tamper(true);
    let err = run_install(
        &layout,
        &files,
        &Scripted::default(),
        &FakeSystem::new(),
        SOURCE,
    )
    .unwrap_err();
    assert!(
        matches!(
            err.cause,
            Cause::Failed {
                phase: Step::VerifyProgram,
                ..
            }
        ),
        "{err}"
    );
    assert!(
        err.to_string()
            .contains("another version was probably installed")
    );
    let files = mac_disk();
    files.fail_with(Some(std::io::ErrorKind::PermissionDenied));
    let err = run_install(
        &layout,
        &files,
        &Scripted::default(),
        &FakeSystem::new(),
        SOURCE,
    )
    .unwrap_err();
    assert!(
        matches!(
            err.cause,
            Cause::Failed {
                phase: Step::CopyProgram,
                ..
            }
        ),
        "{err}"
    );
}

#[test]
fn a_refused_registration_leaves_nothing_registered() {
    let layout = layout_for(Os::MacOs);
    for (error, expect) in [
        (RegisterError::NeedsElevation, Cause::NeedsElevation),
        (RegisterError::Declined, Cause::Declined),
        (
            RegisterError::Refused("busy".into()),
            Cause::Failed {
                phase: Step::Register,
                why: "busy".into(),
            },
        ),
    ] {
        let backend = Scripted::with(|s| s.register_error = Some(error));
        let err =
            run_install(&layout, &mac_disk(), &backend, &FakeSystem::new(), SOURCE).unwrap_err();
        assert_eq!(err.cause, expect);
        assert_eq!(err.end, Some(End::NothingThere));
        assert!(!err.to_string().is_empty());
        let log = backend.log();
        assert_eq!(&log[log.len() - 2..], ["evict", "unregister"]);
    }
}

#[test]
fn a_clean_up_that_fails_after_a_refused_registration_is_logged_and_the_install_error_stays() {
    let layout = layout_for(Os::MacOs);
    let backend = Scripted::with(|s| {
        s.register_error = Some(RegisterError::Refused("busy".into()));
        s.evict_error = Some("no such job".into());
        s.unregister_error = Some("plist locked".into());
    });
    let err = run_install(&layout, &mac_disk(), &backend, &FakeSystem::new(), SOURCE).unwrap_err();
    assert!(
        matches!(
            err.cause,
            Cause::Failed {
                phase: Step::Register,
                ..
            }
        ),
        "{err:?}"
    );
    let log = backend.log();
    assert_eq!(
        &log[log.len() - 2..],
        ["evict", "unregister"],
        "both clean-up steps were tried"
    );
}

#[test]
fn a_registration_goes_only_when_something_shows_that_it_is_bad() {
    let layout = layout_for(Os::MacOs);
    let unavailable = || Registration::Unavailable("no answer".into());
    type Case = (&'static str, bool, Box<dyn Fn(&mut State)>);
    let cases: Vec<Case> = vec![
        (
            "the registration is never known",
            false,
            Box::new(move |s| s.registration_override = Some(unavailable())),
        ),
        (
            "the job is never known",
            false,
            Box::new(|s| s.job_override = Some(Job::Unknown)),
        ),
        (
            "the step that writes may still finish",
            false,
            Box::new(|s| s.register_error = Some(RegisterError::StillRunning("it works".into()))),
        ),
        (
            "the write failed",
            true,
            Box::new(|s| s.register_error = Some(RegisterError::Refused("busy".into()))),
        ),
        (
            "nothing is registered",
            true,
            Box::new(|s| s.registration_override = Some(Registration::Absent)),
        ),
        (
            "switched off",
            true,
            Box::new(|s| s.registration_override = Some(Registration::SwitchedOff)),
        ),
        (
            "refused",
            true,
            Box::new(|s| s.job_override = Some(Job::Refused)),
        ),
        ("it never starts", true, Box::new(|_| {})),
        (
            "another program, whose job is not known",
            true,
            Box::new(|s| {
                s.points_here = Some(false);
                s.job_override = Some(Job::Unknown);
            }),
        ),
    ];
    for (what, removed, set) in cases {
        let backend = Scripted::with(|s| set(s));
        let err =
            run_install(&layout, &mac_disk(), &backend, &FakeSystem::new(), SOURCE).unwrap_err();
        let log = backend.log();
        let after = log.iter().rposition(|l| l == "register").unwrap();
        let went = log[after..]
            .iter()
            .any(|l| l == "unregister" || l == "evict");
        assert_eq!(went, removed, "{what}: {log:?}");
        assert!(removed || !err.to_string().is_empty());
    }
}

#[test]
fn what_the_os_says_after_registering_decides_the_outcome() {
    let layout = layout_for(Os::MacOs);
    let outcome = |f: fn(&mut State)| {
        let backend = Scripted::with(f);
        let r = run_install(&layout, &mac_disk(), &backend, &FakeSystem::new(), SOURCE);
        (r, backend)
    };
    let why = |r: Result<Report, InstallError>| match r.map_err(|e| e.cause) {
        Err(Cause::Failed {
            phase: Step::Confirm,
            why,
        }) => why,
        other => panic!("{other:?}"),
    };
    let (r, b) = outcome(|_| {});
    assert!(why(r).contains("did not start in time"));
    assert!(
        b.log().iter().filter(|l| *l == "pause").count() >= 30,
        "bounded, virtual waits"
    );
    assert!(
        why(outcome(|s| s.registration_override = Some(Registration::NeedsApproval)).0)
            .contains("Login Items")
    );
    assert!(
        why(outcome(|s| s.registration_override = Some(Registration::SwitchedOff)).0)
            .contains("switched off")
    );
    assert!(
        why(outcome(|s| s.registration_override = Some(Registration::Absent)).0)
            .contains("no registration")
    );
    assert!(
        why(outcome(
            |s| s.registration_override = Some(Registration::Unavailable("no systemd".into()))
        )
        .0)
        .contains("no systemd")
    );
    assert!(why(outcome(|s| s.points_here = Some(false)).0).contains("another program"));
    assert!(why(outcome(|s| s.job_override = Some(Job::Refused)).0).contains("refuses"));
    let (r, b) = outcome(|s| s.starts_after_polls = Some(5));
    assert!(r.is_ok());
    assert!(b.log().contains(&"pause".to_string()));
}

#[test]
fn a_service_that_stops_with_an_error_says_how_it_ended() {
    let layout = layout_for(Os::MacOs);
    let backend = Scripted::with(|s| {
        s.job_override = Some(Job::Failed(crate::backend::LastExit::ServiceSpecific(3)));
    });
    let r = run_install(&layout, &mac_disk(), &backend, &FakeSystem::new(), SOURCE);
    match r.map_err(|e| e.cause) {
        Err(Cause::Failed {
            phase: Step::Confirm,
            why,
        }) => assert!(
            why.contains("service-specific exit code 3"),
            "the cause reaches the user: {why}"
        ),
        other => panic!("{other:?}"),
    }
}

#[test]
fn confirm_judges_the_inspection_register_returned_and_asks_the_os_again_only_to_wait() {
    let layout = layout_for(Os::MacOs);
    let backend = Scripted::with(|s| s.job_override = Some(Job::Running));
    run_install(&layout, &mac_disk(), &backend, &FakeSystem::new(), SOURCE).unwrap();
    assert_eq!(
        backend.log().iter().filter(|l| *l == "inspect").count(),
        1,
        "one look before (is anything registered?); the read-back after registering is not repeated"
    );
}

#[test]
fn stopping_an_older_registration_reports_what_it_could_not_do() {
    let layout = layout_for(Os::MacOs);
    let held = |others| {
        Scripted::with(|s| {
            s.registered = true;
            s.others = others;
            s.evict_error = Some("bootout: no such process".into());
            s.job_held_polls = 21;
            s.starts_after_polls = Some(0);
        })
    };
    // The service of this program stays, and nothing is replaced under it.
    let (files, backend) = (mac_disk(), held(false));
    files.put_file(MAC_PROGRAM, b"helper build 0", 0, 0o755);
    let err = run_install(&layout, &files, &backend, &FakeSystem::new(), SOURCE).unwrap_err();
    assert!(
        err.to_string().contains("bootout: no such process")
            && err.to_string().contains("nothing was replaced"),
        "{err}"
    );
    let program = files.content_of(Path::new(MAC_PROGRAM));
    assert_eq!(program.as_deref(), Some(b"helper build 0".as_slice()));
    assert!(
        !backend
            .log()
            .iter()
            .any(|l| l == "unregister" || l == "register")
    );
    let backend = held(true);
    let report = run_install(&layout, &mac_disk(), &backend, &FakeSystem::new(), SOURCE).unwrap();
    let detail = &report.phases[0].detail;
    assert!(
        detail.contains("bootout") && detail.contains("still holds the job"),
        "{detail}"
    );
    let backend = Scripted::with(|s| {
        s.registered = true;
        s.others = true;
        s.unregister_error = Some("plist locked".into());
    });
    let err = run_install(&layout, &mac_disk(), &backend, &FakeSystem::new(), SOURCE).unwrap_err();
    assert_eq!(err.end, Some(End::NotRemoved("plist locked".into())));
}

const ICACLS_GOOD: &str = "C:\\Program Files\\Dyno Helper NT AUTHORITY\\SYSTEM:(OI)(CI)(F)\n BUILTIN\\Administrators:(OI)(CI)(F)\n BUILTIN\\Users:(OI)(CI)(RX)\n";

fn windows_disk() -> FakeFiles {
    let files = FakeFiles::windows();
    files.put_file(WIN_SOURCE, b"helper.exe", 0, 0);
    files.put_dir("C:\\Program Files", 0, 0);
    files
}

#[test]
fn windows_sets_and_checks_the_acl_before_the_copy() {
    let (files, sys) = (windows_disk(), FakeSystem::new());
    sys.answer(
        "icacls C:\\Program Files\\Dyno Helper /inheritance:r",
        Output::ok("Successfully processed 1 files"),
    );
    sys.answer(
        "icacls C:\\Program Files\\Dyno Helper",
        Output::ok(ICACLS_GOOD),
    );
    let backend = Scripted::with(|s| s.starts_after_polls = Some(0));
    let report = run_install(&layout_for(Os::Windows), &files, &backend, &sys, WIN_SOURCE).unwrap();
    assert_eq!(
        phases(&report),
        [
            Step::EnsureFolder,
            Step::ApplyAcl,
            Step::CopyProgram,
            Step::VerifyProgram,
            Step::Register,
            Step::Confirm
        ]
    );
    assert!(sys.commands()[0].contains("/grant:r *S-1-5-32-545:(OI)(CI)RX"));
    assert_eq!(files.facts_of(Path::new(WIN_PROGRAM)).unwrap().owner, None);
    assert!(files.facts_of(Path::new(WIN_FOLDER)).is_some());
}

#[test]
fn a_windows_acl_that_cannot_be_set_or_does_not_read_back_stops_before_the_copy() {
    let layout = layout_for(Os::Windows);
    let try_with = |setup: fn(&FakeSystem)| {
        let (files, sys) = (windows_disk(), FakeSystem::new());
        setup(&sys);
        let err = run_install(&layout, &files, &Scripted::default(), &sys, WIN_SOURCE).unwrap_err();
        assert!(!files.calls().iter().any(|c| c.starts_with("write ")));
        match err.cause {
            Cause::Failed {
                phase: Step::ApplyAcl,
                why,
            } => why,
            other => panic!("{other:?}"),
        }
    };
    assert!(
        try_with(|s| {
            s.answer(
                "icacls",
                Output {
                    code: Some(5),
                    stderr: "Access is denied.".into(),
                    ..Output::default()
                },
            );
        })
        .contains("Access is denied")
    );
    assert!(
        try_with(|s| {
            s.on("icacls", |_, _| {
                Err(RunError::NotStarted("icacls: not found".into()))
            });
        })
        .contains("not found")
    );
    assert!(
        try_with(|s| {
            s.answer(
                "icacls C:\\Program Files\\Dyno Helper /inheritance:r",
                Output::code(0),
            );
            s.answer(
                "icacls C:\\Program Files\\Dyno Helper",
                Output::ok("Everyone:(F)\n"),
            );
        })
        .contains("access entries")
    );
    assert!(
        try_with(|s| {
            s.on("icacls", |w, _| {
                if w.len() > 2 {
                    Ok(Output::code(0))
                } else {
                    Err(RunError::TimedOut("icacls".into()))
                }
            });
        })
        .contains("in time")
    );
}

#[test]
fn linux_enables_the_packaged_unit_and_never_copies() {
    let layout = layout_for(Os::Linux);
    let files = FakeFiles::new();
    let backend = Scripted::with(|s| s.starts_after_polls = Some(0));
    let missing = run_install(
        &layout,
        &files,
        &backend,
        &FakeSystem::new(),
        "/usr/bin/dyno-helper",
    )
    .unwrap_err();
    assert!(
        matches!(
            &missing.cause,
            Cause::Failed {
                phase: Step::VerifyProgram,
                ..
            }
        ) || matches!(&missing.cause, Cause::Refused(_))
    );
    files.put_file("/usr/bin/dyno-helper", b"deb", 0, 0o755);
    let report = run_install(
        &layout,
        &files,
        &backend,
        &FakeSystem::new(),
        "/usr/bin/dyno-helper",
    )
    .unwrap();
    assert_eq!(
        phases(&report),
        [Step::VerifyProgram, Step::Register, Step::Confirm]
    );
    assert!(report.sha256.is_none());
    assert!(files.calls().iter().all(|c| !c.starts_with("write ")));
    files.put_file("/usr/bin/dyno-helper", b"deb", 501, 0o755);
    let err = run_install(
        &layout,
        &files,
        &Scripted::default(),
        &FakeSystem::new(),
        "/usr/bin/dyno-helper",
    )
    .unwrap_err();
    assert!(matches!(err.cause, Cause::Refused(_)));
}

#[test]
fn uninstall_removes_the_registration_the_copy_and_only_its_own_folder() {
    let files = mac_disk();
    files.put_file(MAC_PROGRAM, b"x", 0, 0o755);
    let backend = Scripted::with(|s| {
        s.registered = true;
        s.running = true;
    });
    let report = run_uninstall(&layout_for(Os::MacOs), &files, &backend).unwrap();
    assert_eq!(
        phases(&report),
        [
            Step::StopExisting,
            Step::RemoveProgram,
            Step::RemoveFolder,
            Step::ConfirmGone
        ]
    );
    assert!(files.facts_of(Path::new(MAC_PROGRAM)).is_none());
    assert!(
        files
            .facts_of(Path::new("/Library/PrivilegedHelperTools"))
            .is_some(),
        "the OS's folder stays"
    );
    // Again: everything is already gone, which is the goal.
    let again = run_uninstall(&layout_for(Os::MacOs), &files, &backend).unwrap();
    assert!(again.phases.iter().any(|p| p.detail == "was not there"));

    let win = windows_disk();
    win.put_dir(WIN_FOLDER, 0, 0)
        .put_file(WIN_PROGRAM, b"x", 0, 0);
    let report = run_uninstall(&layout_for(Os::Windows), &win, &Scripted::default()).unwrap();
    assert!(win.facts_of(Path::new(WIN_FOLDER)).is_none() && report.phases[2].detail == "removed");
    let win = windows_disk();
    win.put_dir(WIN_FOLDER, 0, 0)
        .put_file(format!("{WIN_FOLDER}\\other.dll"), b"x", 0, 0);
    let report = run_uninstall(&layout_for(Os::Windows), &win, &Scripted::default()).unwrap();
    assert!(report.phases[2].detail.starts_with("left in place"));
    let win = windows_disk();
    let report = run_uninstall(&layout_for(Os::Windows), &win, &Scripted::default()).unwrap();
    assert_eq!(report.phases[2].detail, "was not there");
}

#[test]
fn uninstall_fails_loudly_when_the_os_keeps_the_job() {
    let backend = Scripted::with(|s| {
        s.registered = true;
        s.unregister_error = Some("denied".into());
    });
    let err = run_uninstall(&layout_for(Os::MacOs), &mac_disk(), &backend).unwrap_err();
    assert!(matches!(
        err.cause,
        Cause::Failed {
            phase: Step::StopExisting,
            ..
        }
    ));
    let backend = Scripted::with(|s| {
        s.registered = true;
        s.running = true;
        s.job_override = Some(Job::Running);
        s.registration_override = Some(Registration::Registered);
    });
    let err = run_uninstall(&layout_for(Os::MacOs), &mac_disk(), &backend).unwrap_err();
    assert!(matches!(
        err.cause,
        Cause::Failed {
            phase: Step::ConfirmGone,
            ..
        }
    ));
    // A packaged unit that is switched off counts as gone.
    let backend = Scripted::with(|s| s.registration_override = Some(Registration::SwitchedOff));
    assert!(run_uninstall(&layout_for(Os::Linux), &FakeFiles::new(), &backend).is_ok());
    // A copy that cannot be removed is an error, not a silent leftover.
    let files = mac_disk();
    files.put_file(MAC_PROGRAM, b"x", 0, 0o755);
    struct Locked(FakeFiles);
    impl ProtectedFiles for Locked {
        fn facts(&mut self, p: &Path) -> std::io::Result<Option<crate::privileged::FileFacts>> {
            self.0.clone().facts(p)
        }
        fn create_dir(&mut self, p: &Path, m: u32) -> std::io::Result<()> {
            self.0.create_dir(p, m)
        }
        fn open_source(
            &mut self,
            p: &Path,
            m: u64,
        ) -> std::io::Result<Option<crate::privileged::HeldSource>> {
            self.0.open_source(p, m)
        }
        fn write_program(&mut self, b: &[u8], to: &Path, m: u32) -> std::io::Result<String> {
            self.0.write_program(b, to, m)
        }
        fn sha256(&mut self, p: &Path) -> std::io::Result<String> {
            self.0.sha256(p)
        }
        fn read_checked(
            &mut self,
            p: &Path,
            m: u64,
        ) -> std::io::Result<Option<(crate::privileged::FileFacts, String)>> {
            self.0.read_checked(p, m)
        }
        fn remove_file(&mut self, _: &Path) -> std::io::Result<()> {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        }
        fn remove_dir(&mut self, p: &Path) -> std::io::Result<()> {
            self.0.remove_dir(p)
        }
    }
    let layout = layout_for(Os::MacOs);
    let (mut locked, mut b, mut s) = (Locked(files), Scripted::default(), FakeSystem::new());
    let err = Installer::new(&layout, &mut locked, &mut b, &mut s)
        .uninstall()
        .unwrap_err();
    assert!(matches!(
        err.cause,
        Cause::Failed {
            phase: Step::RemoveProgram,
            ..
        }
    ));
}

#[test]
fn errors_read_as_sentences_and_a_layout_without_a_copy_refuses_copy_steps() {
    for e in [
        Cause::Refused("x".into()),
        Cause::NeedsElevation,
        Cause::Declined,
        Cause::Failed {
            phase: Step::Register,
            why: "x".into(),
        },
    ] {
        assert!(
            e.to_string().ends_with('.') || e.to_string().contains("log"),
            "{e}"
        );
    }
    let layout = layout_for(Os::Linux);
    let (mut f, mut b, mut s) = (FakeFiles::new(), Scripted::default(), FakeSystem::new());
    let mut installer =
        Installer::new(&layout, &mut f, &mut b, &mut s).with_waits(Waits::default());
    assert!(matches!(
        installer
            .run_step(Step::CopyProgram, None)
            .map_err(|s| s.cause),
        Err(Cause::Refused(_))
    ));
    assert!(matches!(
        installer
            .run_step(Step::RemoveProgram, None)
            .map_err(|s| s.cause),
        Err(Cause::Refused(_))
    ));
    let layout = layout_for(Os::MacOs);
    let mut installer = Installer::new(&layout, &mut f, &mut b, &mut s);
    assert!(matches!(
        installer
            .run_step(Step::CopyProgram, None)
            .map_err(|s| s.cause),
        Err(Cause::Refused(_))
    ));
}

// The real backends of each OS over the recording fake: the commands the install would run.

#[test]
fn macos_registers_a_daemon_plist_that_runs_the_protected_copy() {
    let layout = layout_for(Os::MacOs);
    let sys = FakeSystem::new();
    sys.answer(
        "/bin/launchctl print system/net.decryptology.dyno.helper",
        Output::code(113),
    );
    let mut backend =
        crate::privileged::backend_for(&layout, &helper_spec(), Box::new(sys.clone())).unwrap();
    let (mut files, mut os) = (mac_disk(), FakeSystem::new());
    let err = Installer::new(&layout, &mut files, backend.as_mut(), &mut os)
        .with_waits(Waits {
            gone: Duration::ZERO,
            // conformance: expiry-under-test — the fake backend pauses without sleeping: the install counts its polls of the fake launchd and fails
            start: Duration::from_secs(2),
            poll: Duration::from_secs(1),
            ..Waits::default()
        })
        .install(Path::new(SOURCE), Switch::TurnOn)
        .unwrap_err();
    // The fake launchd reports no job, so the confirm step fails after the registration was made and undone.
    assert!(
        matches!(
            err.cause,
            Cause::Failed {
                phase: Step::Confirm,
                ..
            }
        ),
        "{err}"
    );
    let plist = PathBuf::from("/Library/LaunchDaemons").join("net.decryptology.dyno.helper.plist");
    let commands = sys.commands();
    assert!(
        commands.contains(&format!(
            "/bin/launchctl bootstrap system {}",
            plist.display()
        )),
        "{commands:?}"
    );
    assert!(
        commands
            .iter()
            .any(|c| c.starts_with("/bin/launchctl bootout system/"))
    );
}

#[test]
fn windows_creates_the_service_with_one_privilege_and_a_start_dacl() {
    let sys = FakeSystem::new();
    let report = install_on(Os::Windows, &sys, 0);
    assert!(report.is_ok(), "{report:?}");
    let commands = sys.commands();
    let at = |prefix: &str| {
        commands
            .iter()
            .position(|c| c.starts_with(prefix))
            .unwrap_or_else(|| panic!("{prefix}: {commands:?}"))
    };
    assert!(at("sc create DynoHelper") < at("sc privs DynoHelper SeChangeNotifyPrivilege"));
    assert!(at("sc privs") < at("sc sdset DynoHelper D:("));
    assert!(at("sc sdset") < at("sc failure") && at("sc qprivs") < at("sc start DynoHelper"));
    assert!(commands.iter().any(|c| c.contains("(A;;LCRPLORC;;;IU)")));
}

/// A machine whose service manager remembers what was done to it, with the disk that the helper's program is on.
struct Machine {
    os: Os,
    layout: Layout,
    sys: FakeSystem,
    files: FakeFiles,
    /// Windows' services.
    scm: crate::testing::FakeScm,
    /// Whether launchd has the job, or systemd starts the unit with the computer.
    on: Flag,
    /// Whether it runs (macOS, Linux).
    runs: Flag,
    /// Whether launchd has it switched off, which it keeps apart from the job and the plist.
    disabled: Flag,
    /// What a look at the folder and the program shows on Windows.
    look: Look,
    gone: Gone,
}

/// Who can change the folder and the program of the service, and what of them can't be looked at.
#[derive(Debug, Clone, Default, PartialEq)]
struct Look {
    open: Option<PathBuf>,
    hidden: Vec<PathBuf>,
}

/// Places that are not there, for both looks.
type Gone = Arc<Mutex<Vec<PathBuf>>>;

/// The trust rule's machine of [`win_trust`] with places that others can change or that can't be looked at. An install asks it nothing else.
struct Seen(crate::privileged::trust_fake::FakePort, Look, Gone);

impl TrustPort for Seen {
    fn style(&self) -> Style {
        Style::Windows
    }
    fn node(&mut self, path: &str) -> std::io::Result<Option<crate::privileged::trust::Node>> {
        use crate::privileged::trust::{Ace, SID_USERS, Security};
        use crate::privileged::trust_fake::FULL;
        if self.1.hidden.iter().any(|p| p == Path::new(path)) {
            return Err(std::io::Error::other("the disk did not answer"));
        }
        if self.2.lock().unwrap().iter().any(|p| p == Path::new(path)) {
            return Ok(None);
        }
        let mut node = self.0.node(path)?;
        if self.1.open.as_deref() == Some(Path::new(path))
            && let Some(Security::Windows(rights)) = node.as_mut().map(|n| &mut n.security)
            && let Some(dacl) = &mut rights.dacl
        {
            dacl.push(Ace::allow(SID_USERS, FULL));
        }
        Ok(node)
    }
    fn canonical(&mut self, _: &str) -> std::io::Result<String> {
        unreachable!()
    }
    fn walk(
        &mut self,
        _: &str,
        _: usize,
    ) -> std::io::Result<Vec<(String, crate::privileged::trust::Node)>> {
        unreachable!()
    }
    fn create_dir(&mut self, _: &str) -> std::io::Result<()> {
        unreachable!()
    }
    fn lock_dir(&mut self, _: &str) -> std::io::Result<()> {
        unreachable!()
    }
    fn rename_aside(&mut self, _: &str) -> std::io::Result<String> {
        unreachable!()
    }
    fn sweep_aside(&mut self, _: &str, _: &str, _: usize) -> std::io::Result<Vec<String>> {
        unreachable!()
    }
    fn remove_tree(&mut self, _: &str) -> std::io::Result<()> {
        unreachable!()
    }
}

type Flag = Arc<std::sync::atomic::AtomicBool>;

fn is(flag: &Flag) -> bool {
    flag.load(std::sync::atomic::Ordering::Relaxed)
}

/// What a machine holds about the helper: Windows' service, the plist, whether it is switched on, whether it runs, and its program.
type Held = (
    Option<crate::testing::HeldService>,
    Option<String>,
    bool,
    bool,
    Option<Vec<u8>>,
);

const OLD: &[u8] = b"helper build 1";
const NEW: &[u8] = b"helper build 2";

impl Machine {
    /// The first `slow` looks at a service that was started still show what stood there before.
    fn new(os: Os, sys: &FakeSystem, slow: u32) -> Self {
        let files = match os {
            Os::MacOs => mac_disk(),
            Os::Windows => windows_disk(),
            Os::Linux => FakeFiles::new(),
        };
        let machine = Self {
            os,
            layout: layout_for(os),
            sys: sys.clone(),
            files,
            scm: crate::testing::FakeScm::default(),
            on: Flag::default(),
            runs: Flag::default(),
            disabled: Flag::default(),
            look: Look::default(),
            gone: Gone::default(),
        };
        machine.ships(OLD);
        let (on, runs, scm) = (
            machine.on.clone(),
            machine.runs.clone(),
            machine.scm.clone(),
        );
        let slow = std::sync::atomic::AtomicU32::new(slow);
        // The state that a look shows.
        let shown = move || {
            use std::sync::atomic::Ordering::Relaxed;
            let now = match os {
                Os::Windows => scm.service("DynoHelper").is_some_and(|s| s.runs),
                _ => is(&runs),
            };
            now && slow
                .try_update(Relaxed, Relaxed, |n| n.checked_sub(1))
                .is_err()
        };
        let set = |line: &str, on: Option<bool>, runs: Option<bool>| {
            let flags = [(machine.on.clone(), on), (machine.runs.clone(), runs)];
            sys.on(line, move |_, _| {
                for (flag, to) in &flags {
                    if let Some(to) = to {
                        flag.store(*to, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                Ok(Output::code(0))
            });
        };
        match os {
            Os::Windows => {
                machine.scm.answer_on(sys);
                let scm = machine.scm.clone();
                sys.on("sc query", move |_, _| {
                    Ok(if scm.service("DynoHelper").is_none() {
                        Output::code(1060)
                    } else if shown() {
                        Output::ok("STATE : 4  RUNNING\nPID : 0\n")
                    } else {
                        Output::ok("STATE : 1  STOPPED\nPID : 0\n")
                    })
                });
                sys.answer(
                    "icacls C:\\Program Files\\Dyno Helper",
                    Output::ok(ICACLS_GOOD),
                );
            }
            Os::MacOs => {
                use std::sync::atomic::Ordering::Relaxed;
                let (has, starts) = (machine.on.clone(), machine.runs.clone());
                let off = machine.disabled.clone();
                sys.on("/bin/launchctl bootstrap", move |_, _| {
                    if is(&has) {
                        return Ok(Output {
                            stderr: "Bootstrap failed: 5: Input/output error".into(),
                            ..Output::code(5)
                        });
                    }
                    if is(&off) {
                        return Ok(Output {
                            stderr: "Bootstrap failed: 119: Service is disabled".into(),
                            ..Output::code(119)
                        });
                    }
                    has.store(true, Relaxed);
                    starts.store(true, Relaxed);
                    Ok(Output::code(0))
                });
                let off = machine.disabled.clone();
                sys.on("/bin/launchctl enable", move |_, _| {
                    off.store(false, Relaxed);
                    Ok(Output::code(0))
                });
                let off = machine.disabled.clone();
                sys.on("/bin/launchctl print-disabled", move |_, _| {
                    let state = if is(&off) { "disabled" } else { "enabled" };
                    let label = "net.decryptology.dyno.helper";
                    let list =
                        format!("\tdisabled services = {{\n\t\t\"{label}\" => {state}\n\t}}\n");
                    Ok(Output::ok(&list))
                });
                set("/bin/launchctl bootout", Some(false), Some(false));
                sys.put_process_that_ends(42);
                sys.on("/bin/launchctl print system", move |_, _| {
                    Ok(if is(&on) && shown() {
                        Output::ok("\tstate = running\n\tpid = 42\n")
                    } else {
                        Output::code(113)
                    })
                });
            }
            Os::Linux => {
                let unit = machine.layout.registration.clone().unwrap();
                sys.put_file(
                    &unit,
                    &format!(
                        "[Service]\nExecStart={} serve\n",
                        machine.layout.program.display()
                    ),
                );
                sys.answer("systemctl show -p MainPID", Output::ok("MainPID=0\n"));
                set("systemctl enable", Some(true), Some(true));
                set("systemctl disable", Some(false), Some(false));
                set("systemctl stop", None, Some(false));
                set("systemctl restart", None, Some(true));
                sys.on("systemctl is-enabled", move |_, _| {
                    Ok(if is(&on) {
                        Output::ok("enabled\n")
                    } else {
                        off("disabled\n")
                    })
                });
                sys.on("systemctl is-active", move |_, _| {
                    Ok(if shown() {
                        Output::ok("active\n")
                    } else {
                        off("inactive\n")
                    })
                });
            }
        }
        machine
    }

    /// One on which the old version runs, and the new one is there to be installed.
    fn with_the_old_version(os: Os) -> Self {
        let machine = Self::new(os, &FakeSystem::new(), 0);
        machine.install().unwrap();
        assert_eq!(machine.at_boot().as_deref(), Some(OLD), "{os:?}");
        machine.ships(NEW);
        machine.sys.clear_calls();
        machine
    }

    fn source(&self) -> &'static str {
        match self.os {
            Os::MacOs => SOURCE,
            Os::Windows => WIN_SOURCE,
            Os::Linux => LINUX_PROGRAM,
        }
    }

    /// Dyno's installer (Linux: the package) puts this version there.
    fn ships(&self, program: &[u8]) {
        let owner = if self.os == Os::MacOs { 501 } else { 0 };
        self.files.put_file(self.source(), program, owner, 0o755);
    }

    fn work<T>(&self, work: impl FnOnce(Installer<'_>) -> T) -> T {
        self.work_after(&mut || Ok(()), work)
    }

    fn work_after<T>(&self, prepare: Prepare<'_>, work: impl FnOnce(Installer<'_>) -> T) -> T {
        let mut backend = crate::privileged::backend_for(
            &self.layout,
            &helper_spec(),
            Box::new(self.sys.clone()),
        )
        .unwrap();
        let (mut f, mut o) = (self.files.clone(), self.sys.clone());
        let mut trust = Seen(win_trust(), self.look.clone(), self.gone.clone());
        let installer = Installer::new(&self.layout, &mut f, backend.as_mut(), &mut o)
            .with_preparation(prepare);
        work(if self.os == Os::Windows {
            installer.with_trust(&mut trust)
        } else {
            installer
        })
    }

    /// The folder of the install; `None` for the package's program of Linux.
    fn folder(&self) -> Option<PathBuf> {
        self.layout.copy.as_ref().map(|c| c.folder.clone())
    }

    /// Somebody deleted these places.
    fn missing(&self, places: &[PathBuf]) {
        use crate::privileged::ProtectedFiles;
        for place in places {
            self.files.clone().remove_file(place).unwrap();
        }
        *self.gone.lock().unwrap() = places.to_vec();
    }

    /// From now on a look at the folder and the program shows this.
    fn shows(&mut self, look: Look) {
        let hidden: Vec<&Path> = look.hidden.iter().map(PathBuf::as_path).collect();
        if self.os != Os::Windows {
            self.files.hide(&hidden);
        }
        match &look.open {
            Some(open) if self.files.content_of(open).is_none() => {
                self.files.put_dir(open, 501, 0o777);
            }
            Some(open) => {
                let program = self.files.content_of(open).unwrap();
                self.files.put_file(open, &program, 501, 0o777);
            }
            None => {}
        }
        self.look = look;
    }

    fn install(&self) -> Result<Report, InstallError> {
        self.install_with(Switch::TurnOn)
    }

    fn install_with(&self, switch: Switch) -> Result<Report, InstallError> {
        self.work(|i| i.install(Path::new(self.source()), switch))
    }

    /// The person switches it off and stops it.
    fn switch_off(&self) {
        use std::sync::atomic::Ordering::Relaxed;
        match self.os {
            Os::Windows => {
                self.scm.change("DynoHelper", |s| {
                    s.values.insert("Start".into(), "REG_DWORD    0x4".into());
                    s.runs = false;
                });
            }
            Os::MacOs => {
                self.disabled.store(true, Relaxed);
                self.on.store(false, Relaxed);
            }
            Os::Linux => self.on.store(false, Relaxed),
        }
        self.runs.store(false, Relaxed);
    }

    /// Switched off and not running, or not there at all.
    fn is_off(&self) -> bool {
        match self.os {
            Os::Windows => self
                .scm
                .service("DynoHelper")
                .is_none_or(|s| !s.runs && s.values["Start"] == "REG_DWORD    0x4"),
            Os::MacOs => is(&self.disabled) && !is(&self.runs),
            Os::Linux => !is(&self.on) && !is(&self.runs),
        }
    }

    /// Whether the system has a registration for it.
    fn registered(&self) -> bool {
        match self.os {
            Os::Windows => self.scm.service("DynoHelper").is_some(),
            Os::MacOs => self.plist().is_some(),
            // The unit is the package's.
            Os::Linux => true,
        }
    }

    fn uninstall(&self) -> Result<Report, InstallError> {
        self.work(|i| i.uninstall())
    }

    fn cut(&self, step: Option<usize>) {
        let cut = step.map(crate::testing::Cut::at);
        self.sys.cut(cut.clone());
        self.files.cut(cut);
    }

    /// The program that the system starts with the computer.
    fn at_boot(&self) -> Option<Vec<u8>> {
        let program = match self.os {
            Os::Windows => {
                let held = self.scm.service("DynoHelper")?;
                assert_eq!(held.values["ObjectName"], "REG_SZ    LocalSystem");
                (held.values["Start"] == "REG_DWORD    0x2").then_some(())?;
                let line = held.values["ImagePath"].strip_prefix("REG_EXPAND_SZ    ")?;
                crate::render::windows_program_of(line)?
            }
            Os::MacOs if is(&self.disabled) => return None,
            Os::MacOs => crate::parse::plist_program(&self.plist()?)?,
            Os::Linux => is(&self.on).then(|| LINUX_PROGRAM.to_string())?,
        };
        self.files.content_of(Path::new(&program))
    }

    fn plist(&self) -> Option<String> {
        let plist = (self.os == Os::MacOs).then_some(self.layout.registration.as_deref()?)?;
        self.sys.file(plist)
    }

    fn held(&self) -> Held {
        let mut service = self.scm.service("DynoHelper");
        if let Some(held) = &mut service {
            // Windows reads "not there" as 0: `sc sidtype none` writes the 0 that a new service doesn't have.
            let none = "REG_DWORD    0x0".to_string();
            held.values.entry("ServiceSidType".into()).or_insert(none);
        }
        (
            service,
            self.plist(),
            is(&self.on),
            is(&self.runs),
            self.files.content_of(&self.layout.program),
        )
    }

    fn ran(&self, command: &str) -> bool {
        self.sys.commands().iter().any(|c| c.starts_with(command))
    }
}

const SYSTEMS: [Os; 3] = [Os::Windows, Os::MacOs, Os::Linux];

/// An install on a new machine.
fn install_on(os: Os, sys: &FakeSystem, slow: u32) -> Result<Report, InstallError> {
    Machine::new(os, sys, slow).install()
}

/// Power is lost, or somebody ends the update, before each of its steps in turn: the system starts the old or the new program with the
/// computer, never none. A second run then ends as one full run does.
#[test]
fn an_update_that_is_cut_off_at_any_step_leaves_a_service_that_starts() {
    use crate::testing::Cut;
    for (os, switch) in SYSTEMS.into_iter().flat_map(|os| SWITCHES.map(|s| (os, s))) {
        let full = Machine::with_the_old_version(os);
        full.install_with(switch).unwrap();
        assert_eq!(full.at_boot().as_deref(), Some(NEW));
        let mut steps = 0;
        loop {
            let machine = Machine::with_the_old_version(os);
            machine.cut(Some(steps));
            let done = Cut::run(|| machine.install_with(switch));
            machine.cut(None);
            if let Some(done) = done {
                done.unwrap();
                break;
            }
            let case = format!(
                "{os:?}, cut off at step {steps}: {:#?}",
                machine.sys.commands()
            );
            let starts = machine.at_boot();
            assert!(
                starts.as_deref() == Some(OLD) || starts.as_deref() == Some(NEW),
                "{case}"
            );
            machine
                .install_with(switch)
                .unwrap_or_else(|e| panic!("{e}: {case}"));
            assert_eq!(machine.held(), full.held(), "{case}");
            steps += 1;
        }
        assert!(steps >= 8, "{os:?}: {steps}");
    }
}

/// Every command of an update loses its answer in turn, once or for good: the service is never removed for it, and the system starts it with
/// the computer. An update that says "done" is done.
#[test]
fn an_update_without_an_answer_leaves_a_service_that_starts() {
    for (os, switch) in SYSTEMS.into_iter().flat_map(|os| SWITCHES.map(|s| (os, s))) {
        let good = Machine::with_the_old_version(os);
        good.install_with(switch).unwrap();
        let steps = good.sys.commands();
        for (n, step) in steps.iter().enumerate() {
            let skip = steps[..n].iter().filter(|c| *c == step).count();
            for (times, works) in [(1, false), (1, true), (u32::MAX, false), (u32::MAX, true)] {
                for how in no_answers() {
                    let machine = Machine::with_the_old_version(os);
                    machine
                        .sys
                        .lose_answer(step, skip, times, works, how.clone());
                    let done = machine.install_with(switch);
                    let case = format!(
                        "{os:?}, {switch:?}, step {n} `{step}`, {how:?} {times} times, done {works}: {done:?} {:#?}",
                        machine.sys.commands()
                    );
                    assert!(machine.at_boot().is_some(), "{case}");
                    let removes = ["sc delete", "systemctl disable"];
                    assert!(!removes.iter().any(|r| machine.ran(r)), "{case}");
                    // One lost answer of a step that did its work costs nothing.
                    assert!(done.is_ok() || times > 1 || !works, "{case}");
                    // A step that writes and did not is run again.
                    let writes = ["icacls", "sc config", "sc privs", "sc sdset", "sc failure"];
                    let again = times == 1 && writes.iter().any(|w| step.starts_with(w));
                    assert!(done.is_ok() || !again, "{case}");
                    if done.is_ok() {
                        assert_eq!(machine.held(), good.held(), "{case}");
                    }
                }
            }
        }
    }
}

/// The same for an uninstall: it says "gone" only when the service and its program are gone, and one lost answer doesn't keep it from that.
#[test]
fn an_uninstall_without_an_answer_never_says_gone() {
    for os in SYSTEMS {
        let good = Machine::with_the_old_version(os);
        good.uninstall().unwrap();
        let steps = good.sys.commands();
        for (n, step) in steps.iter().enumerate() {
            let skip = steps[..n].iter().filter(|c| *c == step).count();
            for (times, works) in [(1, false), (1, true), (u32::MAX, false), (u32::MAX, true)] {
                let machine = Machine::with_the_old_version(os);
                let how = no_answers()[0].clone();
                machine.sys.lose_answer(step, skip, times, works, how);
                let done = machine.uninstall();
                let case = format!(
                    "{os:?}, step {n} `{step}`, {times} times, done {works}: {done:?} {:#?}",
                    machine.sys.commands()
                );
                let gone = machine.held() == good.held();
                assert!(gone || done.is_err(), "{case}");
                let again = ["sc delete", "systemctl disable"]
                    .iter()
                    .any(|w| step.starts_with(w));
                if times == 1 && (works || again) {
                    assert!(done.is_ok(), "{case}");
                }
            }
        }
    }
}

/// `sc config` changes only what it is given. Whatever somebody changed at the service, an update leaves the same as a new install. What can
/// be set back is set back in place; for the rest the service is made again.
#[test]
fn an_update_over_a_changed_service_ends_like_a_new_install() {
    use crate::testing::HeldService;
    type Change = fn(&mut HeldService);
    fn set(s: &mut HeldService, name: &str, value: &str) {
        s.values.insert(name.into(), value.into());
    }
    let fresh = Machine::new(Os::Windows, &FakeSystem::new(), 0);
    fresh.ships(NEW);
    fresh.install().unwrap();
    let like_new = fresh.held();
    let in_place: [(&str, Change); 15] = [
        ("nothing", |_| {}),
        ("other arguments", |s| {
            let other = format!("REG_EXPAND_SZ    \"{WIN_PROGRAM}\" --other");
            set(s, "ImagePath", &other);
        }),
        ("another name", |s| {
            set(s, "DisplayName", "REG_SZ    Something else")
        }),
        ("account", |s| set(s, "ObjectName", "REG_SZ    .\\ana")),
        ("start by hand", |s| set(s, "Start", "REG_DWORD    0x3")),
        ("switched off", |s| set(s, "Start", "REG_DWORD    0x4")),
        ("late start", |s| {
            set(s, "DelayedAutostart", "REG_DWORD    0x1")
        }),
        ("shared process", |s| set(s, "Type", "REG_DWORD    0x20")),
        ("error control", |s| {
            set(s, "ErrorControl", "REG_DWORD    0x3")
        }),
        ("a dependency", |s| {
            set(s, "DependOnService", "REG_MULTI_SZ    RpcSs\\0http")
        }),
        ("an account of its own", |s| {
            set(s, "ServiceSidType", "REG_DWORD    0x1")
        }),
        ("more rights", |s| {
            set(s, "RequiredPrivileges", "REG_MULTI_SZ    SeDebugPrivilege")
        }),
        ("no list of rights", |s| {
            s.values.remove("RequiredPrivileges");
        }),
        ("a program after a failure", |s| {
            set(s, "FailureCommand", "REG_SZ    x.exe")
        }),
        ("no restart", |s| {
            s.values.remove("FailureActions");
            s.values.remove("FailureActionsOnNonCrashFailures");
        }),
    ];
    let made_again: [(&str, Change); 5] = [
        // A handle that was opened with these rights outlives them.
        ("everybody may change it", |s| {
            s.rights = "D:(A;;GA;;;WD)".into()
        }),
        // Windows would start `C:\\Program` first.
        ("a path without its quotes", |s| {
            set(
                s,
                "ImagePath",
                &format!("REG_EXPAND_SZ    {WIN_PROGRAM} --service"),
            );
        }),
        ("a value that a new one doesn't have", |s| {
            set(s, "Environment", "REG_MULTI_SZ    A=b");
        }),
        ("a start by an event", |s| s.keys.push("TriggerInfo".into())),
        ("a group", |s| set(s, "Group", "REG_SZ    Base")),
    ];
    let cases = in_place
        .iter()
        .map(|c| (c, false))
        .chain(made_again.iter().map(|c| (c, true)));
    for ((what, change), again) in cases {
        let machine = Machine::with_the_old_version(Os::Windows);
        machine.scm.change("DynoHelper", change);
        machine.install().unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(machine.held(), like_new, "{what}");
        assert_eq!(machine.ran("sc delete"), again, "{what}");
        assert_eq!(machine.ran("sc create"), again, "{what}");
    }
}

/// A step of the update fails for a reason that has nothing to do with the service (Windows is short of something, shuts down, or refuses):
/// that alone never deletes it.
#[test]
fn a_step_that_fails_deletes_no_service() {
    let says = |words: &str| Output {
        stderr: words.into(),
        ..Output::code(1)
    };
    let mut ends = [1, 5, 1055, 1115, 1722, 1727].map(Output::code).to_vec();
    ends.push(says("Boot-out failed: 1: Operation not permitted"));
    ends.push(says("Failed to enable unit: Access denied"));
    for (os, switch) in SYSTEMS.into_iter().flat_map(|os| SWITCHES.map(|s| (os, s))) {
        let good = Machine::with_the_old_version(os);
        good.install_with(switch).unwrap();
        let steps = good.sys.commands();
        assert!(steps.len() >= 6, "{steps:?}");
        for step in &steps {
            for end in &ends {
                let machine = Machine::with_the_old_version(os);
                machine.sys.answer(step, end.clone());
                let done = machine.install_with(switch);
                let case = format!("{os:?}, {switch:?}, `{step}` ends with {end:?}: {done:?}");
                assert!(!machine.ran("sc delete"), "{case}");
                assert!(!machine.ran("systemctl disable"), "{case}");
                let starts = machine.at_boot();
                assert!(
                    starts.as_deref() == Some(OLD) || starts.as_deref() == Some(NEW),
                    "{case}"
                );
                match done {
                    Ok(_) if os == Os::Windows => {
                        assert_eq!(machine.held(), good.held(), "{case}");
                    }
                    Ok(_) => {}
                    Err(why) => {
                        let why = why.to_string();
                        let next = ["again", "administrator rights", "stays"];
                        assert!(next.iter().any(|n| why.contains(n)), "{case}");
                    }
                }
            }
        }
    }
    // The plist can't be written: the old one is still there, whole, and names the program that was copied. Linux' unit is the package's.
    use std::io::ErrorKind::{PermissionDenied, StorageFull};
    for kind in [PermissionDenied, StorageFull] {
        let machine = Machine::with_the_old_version(Os::MacOs);
        let plist = machine.plist();
        machine.sys.fail_writes(Some(kind));
        let done = machine.install();
        assert!(done.is_err(), "{kind:?}");
        assert_eq!(machine.plist(), plist, "{kind:?}: {done:?}");
        assert_eq!(machine.at_boot().as_deref(), Some(NEW), "{kind:?}");
        machine.sys.fail_writes(None);
        machine.install().unwrap();
        assert!(is(&machine.runs), "{kind:?}");
    }
    // Nobody could be kept from starting the old program: it isn't stopped.
    let machine = Machine::with_the_old_version(Os::Windows);
    machine.sys.answer("sc sdset", Output::code(5));
    let why = machine.install().unwrap_err().to_string();
    assert!(why.contains("Nothing was changed"), "{why}");
    assert!(!machine.ran("sc stop"));
    // Windows is asked how the service is set up now, and says no: nobody knows whether it is right, so it isn't started.
    let asked = "reg query HKLM";
    let unreadable = Machine::with_the_old_version(Os::Windows);
    // It fails and prints something all the same: that is no answer.
    let text = "HKEY_LOCAL_MACHINE\\X\\DynoHelper\r\n    Group    REG_SZ    Base\r\n";
    unreadable.sys.answer(
        asked,
        Output {
            stdout: text.into(),
            ..Output::code(1)
        },
    );
    // The access list is read twice: before the stop, and here.
    let rights = Machine::with_the_old_version(Os::Windows);
    let (scm, asked) = (rights.scm.clone(), std::sync::atomic::AtomicU32::new(0));
    rights.sys.on("sc sdshow", move |_, _| {
        let first = asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0;
        let held = scm.service("DynoHelper").unwrap().rights;
        Ok(if first {
            Output::ok(&held)
        } else {
            Output::code(5)
        })
    });
    for machine in [unreadable, rights] {
        let why = machine.install().unwrap_err().to_string();
        assert!(why.contains("stays registered"), "{why}");
        assert!(!machine.ran("sc start") && !machine.ran("sc delete"));
    }
}

const SWITCHES: [Switch; 2] = [Switch::Leave, Switch::TurnOn];

/// The person switched the service off: an update puts the new version there and leaves it off. "Turn on" switches it on.
#[test]
fn an_update_of_a_service_that_is_switched_off_keeps_it() {
    for os in SYSTEMS {
        let machine = Machine::with_the_old_version(os);
        machine.switch_off();
        let report = machine.install_with(Switch::Leave).unwrap();
        assert!(report.stays_off, "{os:?}");
        assert!(machine.is_off() && machine.registered(), "{os:?}");
        let now = machine.files.content_of(&machine.layout.program);
        assert_eq!(now.as_deref(), Some(NEW), "{os:?}");
        let commands = machine.sys.commands();
        let switches = [
            "start=",
            "enable ",
            "bootstrap",
            "sc start",
            "systemctl restart",
            "sc delete",
        ];
        assert!(
            !commands
                .iter()
                .any(|c| switches.iter().any(|s| c.contains(s))),
            "{commands:?}"
        );
        // It was read back all the same.
        assert_eq!(report.phases.last().unwrap().phase, Step::Confirm);

        let report = machine.install_with(Switch::TurnOn).unwrap();
        assert!(!report.stays_off, "{os:?}");
        assert_eq!(machine.at_boot().as_deref(), Some(NEW), "{os:?}");
        assert!(!machine.is_off(), "{os:?}");
    }
    // One that is on is never switched on again: the person may switch it off at that moment.
    for os in SYSTEMS {
        let machine = Machine::with_the_old_version(os);
        machine.install_with(Switch::Leave).unwrap();
        assert_eq!(machine.at_boot().as_deref(), Some(NEW), "{os:?}");
        let commands = machine.sys.commands();
        let on = |c: &String| c.contains("enable ") || c.contains("start=");
        assert!(!commands.iter().any(on), "{commands:?}");
    }
    // An app that was removed while it was switched off: launchd still has the switch.
    let machine = Machine::new(Os::MacOs, &FakeSystem::new(), 0);
    machine.switch_off();
    machine.install_with(Switch::TurnOn).unwrap();
    assert!(is(&machine.runs));
}

/// "Manual" in Windows' Services window is no "off": an update leaves it and starts the service. The window changes the delay too.
#[test]
fn an_update_keeps_the_start_kind_that_the_person_chose() {
    for (made_again, delay) in [(false, None), (false, Some("0x1")), (true, None)] {
        let machine = Machine::with_the_old_version(Os::Windows);
        machine.scm.change("DynoHelper", |s| {
            s.values.insert("Start".into(), "REG_DWORD    0x3".into());
            match delay {
                Some(delay) => s
                    .values
                    .insert("DelayedAutostart".into(), format!("REG_DWORD    {delay}")),
                None => s.values.remove("DelayedAutostart"),
            };
            if made_again {
                s.keys.push("TriggerInfo".into());
            }
        });
        let report = machine.install_with(Switch::Leave).unwrap();
        let held = machine.scm.service("DynoHelper").unwrap();
        assert_eq!(held.values["Start"], "REG_DWORD    0x3");
        assert!(held.runs && !report.stays_off);
        assert_eq!(machine.ran("sc delete"), made_again);
        machine.install_with(Switch::TurnOn).unwrap();
        assert_eq!(
            machine.scm.service("DynoHelper").unwrap().values["Start"],
            "REG_DWORD    0x2"
        );
    }
}

/// The ways an update can find a service that is switched off. All but the first one are deleted and made anew.
fn switched_off(os: Os, how: &str) -> Machine {
    let machine = Machine::with_the_old_version(os);
    machine.switch_off();
    match (how, os) {
        ("ours", _) => {}
        ("changed rights", _) => {
            machine
                .scm
                .change("DynoHelper", |s| s.rights = "D:(A;;GA;;;WD)".into());
        }
        ("not like a new one", _) => {
            machine
                .scm
                .change("DynoHelper", |s| s.keys.push("TriggerInfo".into()));
        }
        ("another's", Os::Windows) => {
            machine.scm.change("DynoHelper", |s| {
                s.values.insert(
                    "ImagePath".into(),
                    r"REG_EXPAND_SZ    C:\Old\helper.exe serve".into(),
                );
            });
        }
        ("another's", _) => {
            let old = machine.plist().unwrap();
            let program = crate::parse::plist_program(&old).unwrap();
            let plist = machine.layout.registration.clone().unwrap();
            machine
                .sys
                .put_file(&plist, &old.replace(&program, "/opt/old/helper"));
        }
        _ => unreachable!(),
    }
    machine
}

const OFF: [(Os, &str); 7] = [
    (Os::Windows, "ours"),
    (Os::Windows, "changed rights"),
    (Os::Windows, "not like a new one"),
    (Os::Windows, "another's"),
    (Os::MacOs, "ours"),
    (Os::MacOs, "another's"),
    (Os::Linux, "ours"),
];

/// Power is lost before each step in turn: the service is never on and never started. The next update ends well, or says that nothing is
/// installed where the old one was deleted already; then only "turn on" installs it.
#[test]
fn an_update_that_is_cut_off_never_switches_a_service_on() {
    use crate::testing::Cut;
    let mut deleted = 0;
    for (os, how) in OFF {
        let mut steps = 0;
        loop {
            let machine = switched_off(os, how);
            machine.cut(Some(steps));
            let done = Cut::run(|| machine.install_with(Switch::Leave));
            machine.cut(None);
            let case = format!(
                "{os:?}, {how}, cut off at step {steps}: {:#?}",
                machine.sys.commands()
            );
            assert!(machine.is_off(), "{case}");
            if let Some(done) = done {
                assert!(done.unwrap().stays_off && machine.registered(), "{case}");
                break;
            }
            let there = machine.registered();
            match machine.install_with(Switch::Leave) {
                Ok(report) => assert!(there && report.stays_off, "{case}"),
                Err(why) => {
                    assert_eq!(why.end, Some(End::NotInstalled), "{case}");
                    assert!(!there && !machine.registered(), "{case}");
                    deleted += 1;
                }
            }
            assert!(machine.is_off(), "{case}");
            machine.install_with(Switch::TurnOn).unwrap();
            assert_eq!(machine.at_boot().as_deref(), Some(NEW), "{case}");
            steps += 1;
        }
        assert!(steps >= 8, "{os:?}: {steps}");
    }
    assert!(deleted >= 4, "{deleted}");
}

/// Every command fails or loses its answer in turn: the service is never on and never started, and "done" is only said of one that is right.
#[test]
fn an_update_with_a_step_that_fails_never_switches_a_service_on() {
    let lost = no_answers()[0].clone();
    let ends = [Ok(1), Ok(5), Ok(1722), Err(false), Err(true)];
    for (os, how) in OFF {
        let good = switched_off(os, how);
        good.install_with(Switch::Leave).unwrap();
        let steps = good.sys.commands();
        for (n, step) in steps.iter().enumerate() {
            let skip = steps[..n].iter().filter(|c| *c == step).count();
            for end in &ends {
                for times in [1, u32::MAX] {
                    let machine = switched_off(os, how);
                    match end {
                        Ok(code) if times == 1 => machine.sys.answer(step, Output::code(*code)),
                        Ok(_) => continue,
                        Err(works) => {
                            machine
                                .sys
                                .lose_answer(step, skip, times, *works, lost.clone());
                            &machine.sys
                        }
                    };
                    let done = machine.install_with(Switch::Leave);
                    let case =
                        format!("{os:?}, {how}, step {n} `{step}` {end:?} {times}: {done:?}");
                    assert!(machine.is_off(), "{case}");
                    if let Ok(report) = &done {
                        assert!(report.stays_off, "{case}");
                        assert_eq!(machine.held(), good.held(), "{case}");
                    }
                }
            }
        }
    }
}

/// Another program is registered right before the look at the end: a service that is off isn't "done" for being off.
#[test]
fn a_service_that_is_off_and_starts_another_program_is_removed() {
    for os in SYSTEMS {
        let machine = switched_off(os, "ours");
        let (sys, scm) = (machine.sys.clone(), machine.scm.clone());
        let file = machine.layout.registration.clone();
        let last = match os {
            Os::Windows => format!(
                "sc sdset DynoHelper {}",
                crate::hardening::SDDL_USERS_MAY_START
            ),
            Os::MacOs => "/bin/launchctl print-disabled".to_string(),
            Os::Linux => "systemctl is-enabled".to_string(),
        };
        let looks = std::sync::atomic::AtomicU32::new(0);
        machine.sys.before_each(move |line| {
            if !line.starts_with(&last) {
                return;
            }
            let n = looks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            match (os, &file) {
                (Os::Windows, _) => {
                    scm.change("DynoHelper", |s| {
                        s.values
                            .insert("ImagePath".into(), r"REG_EXPAND_SZ    C:\other.exe".into());
                    });
                }
                // The first one is the look before the update.
                (_, Some(file)) if n > 0 => {
                    let old = sys.file(file).unwrap();
                    let ours = match os {
                        Os::MacOs => crate::parse::plist_program(&old),
                        _ => crate::parse::unit_program(&old),
                    };
                    sys.put_file(file, &old.replace(&ours.unwrap(), "/tmp/other"));
                }
                _ => {}
            }
        });
        let done = machine.install_with(Switch::Leave);
        let case = format!("{os:?}: {done:?}");
        let why = done.unwrap_err();
        assert_eq!(why.end, Some(End::Removed), "{case}");
        assert!(
            machine.is_off() && (os == Os::Linux || !machine.registered()),
            "{case}"
        );
    }
}

/// The system doesn't say whether the service is switched off: nothing is stopped, whatever the caller asked for.
#[test]
fn a_switch_that_cannot_be_read_stops_nothing() {
    let qc = "[SC] QueryServiceConfig SUCCESS\r\n\r\nSERVICE_NAME: DynoHelper\r\n        TYPE               : 10  WIN32_OWN_PROCESS\r\n        START_TYPE         : \r\n        ERROR_CONTROL      : 1   NORMAL\r\n        BINARY_PATH_NAME   : C:\\Program Files\\Dyno Helper\\dyno-helper.exe --service\r\n";
    for (os, asked, says) in [
        (Os::Windows, "sc qc", Output::ok(qc)),
        (Os::MacOs, "/bin/launchctl print-disabled", Output::code(1)),
        (Os::Linux, "systemctl is-enabled", Output::code(1)),
    ] {
        for switch in SWITCHES {
            let machine = Machine::with_the_old_version(os);
            let before = machine.held();
            machine.sys.answer(asked, says.clone());
            let why = machine.install_with(switch).unwrap_err();
            assert_eq!(why.end, Some(End::Unchanged), "{os:?}: {why}");
            assert_eq!(machine.held(), before, "{os:?}: {why}");
            let stops = [
                "sc stop",
                "sc sdset",
                "/bin/launchctl bootout",
                "systemctl stop",
            ];
            assert!(!stops.iter().any(|s| machine.ran(s)), "{os:?}: {why}");
        }
    }
}

/// An update where nothing is registered installs nothing and writes nothing, also when a program of the old service still runs.
#[test]
fn an_update_installs_nothing_where_nothing_is_registered() {
    for os in [Os::Windows, Os::MacOs] {
        for runs in [false, true] {
            if os == Os::Windows && runs {
                continue;
            }
            let machine = Machine::new(os, &FakeSystem::new(), 0);
            machine.on.store(runs, std::sync::atomic::Ordering::Relaxed);
            machine
                .runs
                .store(runs, std::sync::atomic::Ordering::Relaxed);
            let before = machine.held();
            let why = machine.install_with(Switch::Leave).unwrap_err();
            assert_eq!(why.end, Some(End::NotInstalled), "{os:?}");
            assert_eq!(machine.held(), before, "{os:?}");
            let says = why.to_string();
            assert!(
                says.contains("isn't installed") && says.contains("urn it on"),
                "{says}"
            );
            assert_eq!(says.contains("old program still runs"), runs, "{says}");
        }
    }
}

/// The person switches it off, or somebody else does, between the first look and the delete: the new service is made as it was read last. If
/// that look gives no answer, the first one holds.
#[test]
fn the_switch_is_read_again_right_before_the_delete() {
    for how in ["changed rights", "not like a new one", "another's"] {
        let on = switched_off(Os::Windows, how);
        on.scm.change("DynoHelper", |s| {
            s.values.insert("Start".into(), "REG_DWORD    0x2".into());
        });
        let scm = on.scm.clone();
        on.sys.before_each(move |line| {
            if line.starts_with("sc stop") && scm.service("DynoHelper").is_some() {
                scm.change("DynoHelper", |s| {
                    s.values.insert("Start".into(), "REG_DWORD    0x4".into());
                });
            }
        });
        assert!(on.install_with(Switch::Leave).unwrap().stays_off, "{how}");
        assert!(on.ran("sc delete") && on.is_off(), "{how}");
    }
    let machine = switched_off(Os::Windows, "changed rights");
    let (scm, asked) = (machine.scm.clone(), Flag::default());
    machine.sys.on("sc qc", move |args, _| {
        // Only the look between the stop and the delete fails.
        let first = scm
            .service("DynoHelper")
            .is_some_and(|s| s.rights.contains("GA;;;WD"));
        let again = first && asked.swap(true, std::sync::atomic::Ordering::Relaxed);
        Ok(if again {
            Output::code(5)
        } else {
            scm.answer(args)
        })
    });
    assert!(machine.install_with(Switch::Leave).unwrap().stays_off);
    assert!(machine.is_off() && machine.ran("sc create"));
}

/// A step is refused before the update comes to the folder and the program. A service that others can change doesn't stay for it: it would
/// start with the computer. What could not be looked at is no proof, and a refusal alone isn't either.
#[test]
fn a_step_that_is_refused_keeps_no_service_that_others_can_change() {
    let (mut removed, mut kept) = (0, 0);
    for (os, switch) in SYSTEMS.into_iter().flat_map(|os| SWITCHES.map(|s| (os, s))) {
        let good = Machine::with_the_old_version(os);
        good.install_with(switch).unwrap();
        let mut steps = good.sys.commands();
        steps.dedup();
        // No command, but the disk refuses the copy.
        steps.push("copy".into());
        let program = good.layout.program.clone();
        let folder = good.folder();
        let mut looks = vec![Look::default()];
        let look = |open: Option<&PathBuf>, hidden: &[&PathBuf]| Look {
            open: open.cloned(),
            hidden: hidden.iter().map(|p| (*p).clone()).collect(),
        };
        looks.push(look(Some(&program), &[]));
        looks.push(look(None, &[&program]));
        if let Some(folder) = &folder {
            looks.push(look(Some(folder), &[]));
            looks.push(look(None, &[folder, &program]));
            looks.push(look(Some(folder), &[&program]));
            looks.push(look(Some(&program), &[folder]));
        }
        for step in &steps {
            for look in &looks {
                let mut machine = Machine::with_the_old_version(os);
                machine.shows(look.clone());
                if step == "copy" {
                    machine.files.refuse_the_copy();
                } else {
                    machine.sys.answer(step, Output::code(5));
                }
                let done = machine.install_with(switch);
                let case = format!("{os:?}, {switch:?}, `{step}` is refused, {look:?}: {done:?}");
                let stays = machine.at_boot().is_some();
                // On Windows the program can't be judged without its folder.
                let mut open = look.open.as_ref().is_some_and(|p| {
                    os != Os::Windows
                        || !look.hidden.contains(&folder.clone().unwrap())
                        || p != &program
                });
                // The update put a right program in the place of the open one.
                if os == Os::MacOs && look.open.as_ref() == Some(&program) {
                    open = machine.files.facts_of(&program).unwrap().owner != Some(0);
                }
                let nothing_done = done
                    .as_ref()
                    .is_err_and(|why| why.end == Some(End::Unchanged));
                assert_eq!(stays, !open || nothing_done, "{case}");
                if open && !nothing_done {
                    removed += 1;
                    let why = done.unwrap_err();
                    let says = why.to_string();
                    assert!(
                        (says.contains("The service was removed. ") && says.contains("nstall it again"))
                            // The refused step is asked by the removal too.
                            || says.contains("The service could not be removed (")
                            || why.cause == Cause::NeedsElevation,
                        "{case}"
                    );
                    assert!(!says.contains("stays"), "{case}");
                } else {
                    kept += 1;
                    let deletes = ["sc delete", "systemctl disable"];
                    assert!(!deletes.iter().any(|d| machine.ran(d)), "{case}");
                }
            }
        }
    }
    assert!(removed > 30 && kept > 60, "{removed} removed, {kept} kept");
}

/// The copy was made, and nobody can say whether others can change it: it isn't started, and what was there before stays.
#[test]
fn a_program_that_cannot_be_looked_at_is_not_started() {
    for os in SYSTEMS {
        for ours in [false, true] {
            let mut machine = if ours {
                Machine::with_the_old_version(os)
            } else {
                Machine::new(os, &FakeSystem::new(), 0)
            };
            let program = machine.layout.program.clone();
            machine.shows(Look {
                open: None,
                hidden: vec![program],
            });
            let done = machine.install();
            assert!(done.is_err(), "{os:?}, ours {ours}: {done:?}");
            assert_eq!(machine.at_boot().is_some(), ours, "{os:?}: {done:?}");
            let starts = ["sc start", "/bin/launchctl bootstrap", "systemctl enable"];
            assert!(!starts.iter().any(|s| machine.ran(s)), "{os:?}: {done:?}");
        }
    }
}

/// What a person reads about a service that was there before says what is true of it now, and says it once.
#[test]
fn the_text_about_a_service_that_was_there_before_fits_what_is_registered() {
    let update = |registration: Registration| {
        let backend = Scripted::with(|s| {
            s.registered = true;
            s.register_error = Some(RegisterError::Refused("busy".into()));
            s.after_a_refusal = Some(registration);
        });
        let files = mac_disk();
        files.put_file(MAC_PROGRAM, b"helper build 0", 0, 0o755);
        let layout = layout_for(Os::MacOs);
        run_install(&layout, &files, &backend, &FakeSystem::new(), SOURCE)
            .unwrap_err()
            .to_string()
    };
    let gone = update(Registration::Absent);
    assert!(
        gone.contains("no longer registered. Turn it on to install it again"),
        "{gone}"
    );
    assert!(!gone.contains("stays"), "{gone}");
    for off in [Registration::SwitchedOff, Registration::NeedsApproval] {
        let why = update(off);
        assert!(
            why.contains("Switch it on in System Settings > General > Login Items"),
            "{why}"
        );
        assert!(
            why.contains("stays registered") && !why.contains("Install it again"),
            "{why}"
        );
    }
    let why = update(Registration::Registered);
    assert!(
        why.contains("stays registered") && why.contains("Install it again"),
        "{why}"
    );

    // The service had rights that aren't ours, so it was deleted first; then Windows refuses the new one.
    for step in ["sc create", "sc start"] {
        let machine = Machine::with_the_old_version(Os::Windows);
        machine.scm.change("DynoHelper", |s| {
            s.rights = "D:(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BU)".into();
        });
        machine.sys.answer(
            step,
            Output {
                stderr: "no".into(),
                ..Output::code(1)
            },
        );
        let why = machine.install().unwrap_err().to_string();
        assert!(machine.scm.service("DynoHelper").is_none(), "{step}: {why}");
        let says = "The old service was deleted. Turn it on to install it again.";
        assert_eq!(why.matches(says).count(), 1, "{step}: {why}");
        assert_eq!(why.matches("nstall it again").count(), 1, "{step}: {why}");
    }
}

/// Three texts that were wrong (review of 1793): each now says what is there.
#[test]
fn an_error_says_what_became_of_the_service() {
    // Its program was open to others, so it was removed, but launchd didn't end the job.
    let mut machine = Machine::with_the_old_version(Os::MacOs);
    let program = machine.layout.program.clone();
    machine.shows(Look {
        open: Some(program),
        hidden: Vec::new(),
    });
    let refuses = Output {
        stderr: "Boot-out failed: 1: Operation not permitted".into(),
        ..Output::code(1)
    };
    machine.sys.answer("/bin/launchctl bootout", refuses);
    let why = machine.install().unwrap_err();
    assert_eq!(why.end, Some(End::Removed), "{why}");
    let says = "The service was removed. Its old program still runs: restart the computer";
    assert!(why.to_string().contains(says), "{why}");

    // Somebody had changed its rights, so it was deleted, and then Windows doesn't let us make a new one.
    let changed = || {
        let machine = Machine::with_the_old_version(Os::Windows);
        machine.scm.change("DynoHelper", |s| {
            s.rights = "D:(A;;GA;;;WD)".into();
        });
        machine
    };
    let machine = changed();
    machine.sys.answer("sc create", Output::code(5));
    let why = machine.install().unwrap_err().to_string();
    assert!(why.contains("needs administrator rights"), "{why}");
    assert!(why.contains("The old service was deleted."), "{why}");

    // It was made anew, and its start gives no answer.
    let machine = changed();
    let lost = no_answers()[0].clone();
    machine
        .sys
        .lose_answer("sc start DynoHelper", 0, u32::MAX, false, lost);
    let why = machine.install().unwrap_err();
    assert_eq!(why.end, Some(End::NotKnown(Was::Gone)), "{why}");
    let says =
        "The old service was deleted and a new one was made. It isn't known whether it runs.";
    assert!(why.to_string().contains(says), "{why}");
    assert!(machine.scm.service("DynoHelper").is_some());
}

/// Windows makes the service and refuses a later step of the set-up: nothing half made is left, on a new computer and after a delete.
#[test]
fn a_service_that_was_made_half_way_is_removed() {
    for step in [
        "sc privs",
        "sc sdset",
        "sc failure ",
        "sc failureflag",
        "sc qprivs",
        "sc start",
    ] {
        for old in [false, true] {
            let machine = if old {
                that_must_be_made_again()
            } else {
                Machine::new(Os::Windows, &FakeSystem::new(), 0)
            };
            let (scm, made) = (machine.scm.clone(), Flag::default());
            let seen = made.clone();
            machine.sys.before_each(move |line| {
                if line.starts_with("sc create") {
                    seen.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            });
            machine.sys.on(step, move |args, _| {
                Ok(if is(&made) {
                    Output::code(1)
                } else {
                    scm.answer(args)
                })
            });
            let why = machine.install().unwrap_err();
            let case = format!("{step}, old {old}: {why:?}");
            assert!(machine.ran("sc create"), "{case}");
            assert!(machine.scm.service("DynoHelper").is_none(), "{case}");
            let end = if old {
                End::OldDeleted
            } else {
                End::NothingThere
            };
            assert_eq!(why.end, Some(end), "{case}");
        }
    }
}

/// A step gave no answer, and the look afterwards shows that the service starts another program: that was read, so a new one goes too.
#[test]
fn a_wrong_program_goes_also_when_a_step_gave_no_answer() {
    let backend = Scripted::with(|s| {
        s.register_error = Some(RegisterError::NoAnswer("launchctl".into()));
        s.after_a_refusal = Some(Registration::Registered);
        s.points_here = Some(false);
    });
    let layout = layout_for(Os::MacOs);
    let done = run_install(&layout, &mac_disk(), &backend, &FakeSystem::new(), SOURCE);
    assert_eq!(done.unwrap_err().end, Some(End::NothingThere));
    assert!(backend.log().contains(&"unregister".to_string()));
}

/// The registration is read back right after it was written, and its text is another one: it goes. Nothing is bootstrapped where it is off.
#[test]
fn a_registration_that_reads_back_with_another_text_is_removed() {
    for how in ["on", "off", "off, made anew"] {
        let machine = match how {
            "on" => Machine::with_the_old_version(Os::MacOs),
            "off" => switched_off(Os::MacOs, "ours"),
            _ => switched_off(Os::MacOs, "another's"),
        };
        let plist = machine.layout.registration.clone().unwrap();
        let old = machine.plist().unwrap();
        let marked = old.replace("</dict>", "<!-- old --></dict>");
        machine.sys.put_file(&plist, &marked);
        let sys = machine.sys.clone();
        let looks = std::sync::atomic::AtomicU32::new(0);
        machine.sys.before_each(move |line| {
            use std::sync::atomic::Ordering::Relaxed;
            let text = sys.file(&plist).unwrap_or_default();
            // The registration of this install, which the next question reads back.
            let written = text.contains("</plist>") && !text.contains("<!-- old -->");
            let first = line.starts_with("/bin/launchctl print system") && written;
            if first && looks.fetch_add(1, Relaxed) == 0 {
                sys.put_file(&plist, &text.replace("</dict>", "<!-- x --></dict>"));
            }
        });
        let done = machine.install_with(Switch::Leave);
        assert!(
            done.is_err() && machine.plist().is_none(),
            "{how}: {done:?}"
        );
    }
}

/// What the system answers about a service that was ours removes it only when it starts another program.
#[test]
fn an_answer_removes_a_new_service_and_not_one_that_was_there() {
    type Case = (&'static str, fn(&mut State));
    let cases: [Case; 7] = [
        ("refused", |s| {
            s.register_error = Some(RegisterError::Refused("busy".into()));
        }),
        ("no rights", |s| {
            s.register_error = Some(RegisterError::NeedsElevation);
        }),
        ("the register step wants approval", |s| {
            s.register_error = Some(RegisterError::NeedsApproval);
        }),
        ("approval", |s| {
            s.registration_override = Some(Registration::NeedsApproval);
        }),
        ("switched off", |s| {
            s.registration_override = Some(Registration::SwitchedOff);
        }),
        ("not started", |s| s.job_override = Some(Job::Refused)),
        ("never starts", |_| {}),
    ];
    for (what, set) in cases {
        for ours in [false, true] {
            let backend = Scripted::with(|s| {
                s.registered = ours;
                set(s);
            });
            let layout = layout_for(Os::MacOs);
            let done = run_install(&layout, &mac_disk(), &backend, &FakeSystem::new(), SOURCE);
            let why = done.unwrap_err();
            let log = backend.log();
            let case = format!("{what}, ours {ours}: {why:?} {log:?}");
            assert_eq!(log.iter().any(|l| l == "unregister"), !ours, "{case}");
            if ours && why.cause != Cause::NeedsElevation {
                assert!(why.to_string().contains("stays registered"), "{case}");
            }
        }
    }
    // Somebody registers another program during the update: that was read, so it goes.
    let machine = Machine::with_the_old_version(Os::MacOs);
    let (sys, plist) = (
        machine.sys.clone(),
        machine.layout.registration.clone().unwrap(),
    );
    // The path as the plist has it: a Windows host joins it with a backslash.
    let old = machine.plist().unwrap();
    let ours = crate::parse::plist_program(&old).unwrap();
    let other = old.replace(&ours, "/tmp/other");
    assert_eq!(
        crate::parse::plist_program(&other).as_deref(),
        Some("/tmp/other")
    );
    machine.sys.before_each(move |line| {
        if line.starts_with("/bin/launchctl bootstrap") {
            sys.put_file(&plist, &other);
        }
    });
    let done = machine.install();
    assert!(done.is_err() && machine.plist().is_none(), "{done:?}");
}

/// The new version changes a property, and a step of its set-up fails, so the old value is still there: that is no reason to delete the
/// service. Every property that this copy judges is changed in turn, whatever the list of them holds.
#[test]
fn a_step_that_fails_to_change_a_property_deletes_no_service() {
    let ends: Vec<Result<Output, RunError>> = [1, 5, 1055, 1115, 1722, 1727]
        .map(|code| Ok(Output::code(code)))
        .into_iter()
        .chain([Err(no_answers()[0].clone())])
        .collect();
    let good = Machine::with_the_old_version(Os::Windows);
    good.install().unwrap();
    let new = good.held().0.unwrap();
    let steps = good.sys.commands();
    let set_up = |step: &&String| step.starts_with("sc ") || step.starts_with("reg query HKLM");
    let mut kept_old = std::collections::BTreeSet::new();
    for name in crate::backend::scm_setup::KNOWN {
        let old = match new.values.get(name).and_then(|v| v.split_once("    ")) {
            Some(("REG_DWORD", n)) => {
                let n = u32::from_str_radix(n.trim_start_matches("0x"), 16).unwrap();
                format!("REG_DWORD    0x{:x}", n + 1)
            }
            Some(("REG_BINARY", hex)) => format!("REG_BINARY    FF{}", &hex[2..]),
            Some((kind, text)) => format!("{kind}    {text} old"),
            None => "REG_SZ    old".into(),
        };
        let machine = || {
            let machine = Machine::with_the_old_version(Os::Windows);
            machine.scm.change("DynoHelper", |s| {
                s.values.insert(name.into(), old.clone());
            });
            machine
        };
        let whole = machine();
        whole.install().unwrap();
        assert_eq!(whole.held(), good.held(), "{name}");
        assert!(!whole.ran("sc delete"), "{name} is set back in place");
        for step in steps.iter().filter(set_up) {
            for end in &ends {
                let machine = machine();
                let says = end.clone();
                machine.sys.on(step, move |_, _| says.clone());
                let done = machine.install();
                let case = format!("{name}, `{step}` ends with {end:?}: {done:?}");
                assert!(!machine.ran("sc delete"), "{case}");
                let held = machine.scm.service("DynoHelper").expect(&case);
                match done {
                    Ok(_) => assert_eq!(machine.held(), good.held(), "{case}"),
                    Err(why) if held.values.get(name) == Some(&old) && machine.ran("sc config") => {
                        kept_old.insert(name);
                        assert!(!machine.ran("sc start"), "{case}");
                        let why = why.to_string();
                        assert!(why.contains("stays registered"), "{case}");
                        assert!(why.contains("Install it again"), "{case}");
                        assert!(why.contains("only an administrator can start it"), "{case}");
                    }
                    Err(_) => {}
                }
            }
        }
    }
    // Each of them had a step whose failure left the old value.
    assert_eq!(kept_old.len(), crate::backend::scm_setup::KNOWN.len());
    // A value that no step sets back: with a failed step nobody knows whether it is the only difference.
    let whole = || {
        let machine = Machine::with_the_old_version(Os::Windows);
        machine.scm.change("DynoHelper", |s| {
            s.values.insert("Group".into(), "REG_SZ    Base".into());
        });
        machine
    };
    let machine = whole();
    machine.install().unwrap();
    let steps = machine.sys.commands();
    let delete = steps
        .iter()
        .position(|s| s.starts_with("sc delete"))
        .unwrap();
    for step in steps[..delete].iter().filter(set_up) {
        let machine = whole();
        machine.sys.answer(step, Output::code(1722));
        let done = machine.install();
        assert!(!machine.ran("sc delete"), "`{step}`: {done:?}");
    }
}

/// A service that has to be made again if it is read in full: it holds a key that no step sets back.
fn that_must_be_made_again() -> Machine {
    let machine = Machine::with_the_old_version(Os::Windows);
    machine.scm.change("DynoHelper", |s| {
        s.keys.push("TriggerInfo".into());
    });
    machine
}

/// What Windows says about the service is cut somewhere, as the real runner reports it: that is no answer, so nothing is deleted.
#[test]
fn a_service_whose_text_was_cut_is_never_deleted() {
    let whole = that_must_be_made_again();
    let query = r"reg query HKLM\SYSTEM\CurrentControlSet\Services\DynoHelper";
    let text = whole.scm.printed("DynoHelper");
    whole.install().unwrap();
    assert!(whole.ran("sc delete") && whole.ran(query));
    for cut in (0..=text.len()).filter(|n| text.is_char_boundary(*n)) {
        let machine = that_must_be_made_again();
        let done = paddock_proc::Outcome::Exited(std::process::ExitStatus::default());
        let part = paddock_proc::Output::fake(done, &text[..cut], "").cut_stdout();
        machine
            .sys
            .on(query, move |_, _| crate::system::said("reg", &part));
        let why = machine.install().unwrap_err().to_string();
        assert!(why.contains("stays registered"), "cut at {cut}: {why}");
        assert!(!machine.ran("sc delete"), "cut at {cut}");
    }
}

/// Rights that can't be read are not known, so the service isn't stopped. Rights that were read and are not ours: it is made again.
#[test]
fn rights_that_cannot_be_read_delete_no_service() {
    let planned = crate::hardening::SDDL_USERS_MAY_START;
    let cut = &planned[..planned.len() - 1];
    let cases = [
        ("", false),
        ("\r\n", false),
        ("Something else", false),
        (cut, false),
        ("D:XX(A;;GA;;;WD)", false),
        ("D:(A;;GA;;;WD)", true),
        ("D:PAI(A;;GA;;;WD)", true),
    ];
    for (rights, read) in cases {
        let machine = Machine::with_the_old_version(Os::Windows);
        let (says, first) = (rights.to_string(), Flag::default());
        let scm = machine.scm.clone();
        machine.sys.on("sc sdshow", move |_, _| {
            let asked = first.swap(true, std::sync::atomic::Ordering::Relaxed);
            let now = || scm.service("DynoHelper").map(|s| s.rights);
            let text = if asked { now() } else { Some(says.clone()) };
            Ok(text.map_or(Output::code(1060), |t| Output::ok(&t)))
        });
        let done = machine.install();
        let case = format!("`{rights}`: {done:?}");
        assert_eq!(machine.ran("sc delete"), read, "{case}");
        assert_eq!(machine.ran("sc stop"), read, "{case}");
        assert_eq!(done.is_ok(), read, "{case}");
        if let Err(why) = done {
            assert!(why.to_string().contains("no access list"), "{case}");
        }
    }
}

/// The error says only what is known: whether the service is still there, and who can start it.
#[test]
fn an_update_that_ends_at_the_delete_or_the_last_rights_says_what_is_not_known() {
    let lost = || RunError::NoReply("a signal ended sc".into());
    // `done`: the step did its work before its answer was lost.
    for done in [false, true] {
        let machine = that_must_be_made_again();
        machine
            .sys
            .lose_answer("sc delete DynoHelper", 0, u32::MAX, done, lost());
        let why = machine.install().unwrap_err().to_string();
        assert!(
            why.contains("isn't known whether the old service was deleted"),
            "{why}"
        );
        assert!(why.contains("Install it again"), "{why}");
        assert!(!why.contains("stays registered"), "{why}");
        assert_eq!(machine.scm.service("DynoHelper").is_none(), done, "{why}");
        assert!(!machine.ran("sc create"), "{why}");

        let machine = Machine::with_the_old_version(Os::Windows);
        let planned = crate::hardening::SDDL_USERS_MAY_START;
        let step = format!("sc sdset DynoHelper {planned}");
        machine.sys.lose_answer(&step, 0, u32::MAX, done, lost());
        let why = machine.install().unwrap_err().to_string();
        assert!(why.contains("isn't known who can start it"), "{why}");
        assert!(why.contains("Install it again"), "{why}");
        assert!(!why.contains("only an administrator"), "{why}");
    }
    let machine = that_must_be_made_again();
    machine.sys.answer("sc delete", Output::code(1072));
    let why = machine.install().unwrap_err().to_string();
    assert!(
        why.contains("isn't known whether the old service was deleted"),
        "{why}"
    );
    assert!(!machine.ran("sc create"));
}

/// The old service is gone and the new one is refused: no half-made one stays, and the error says that there is none.
#[test]
fn an_update_that_fails_after_the_delete_says_that_the_old_service_is_gone() {
    for step in [
        "sc create",
        "sc failure DynoHelper",
        "sc qprivs",
        "sc start",
    ] {
        let machine = that_must_be_made_again();
        let (scm, step_) = (machine.scm.clone(), step.to_string());
        // Only after the delete: the same step of the set-up in place works.
        let old = Flag::default();
        let gone = old.clone();
        machine.sys.before_each(move |line| {
            if line.starts_with("sc delete") {
                gone.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
        machine.sys.on(step, move |args, _| {
            Ok(if is(&old) {
                Output::code(5)
            } else {
                assert_ne!(step_, "sc create");
                scm.answer(args)
            })
        });
        let why = machine.install().unwrap_err().to_string();
        assert!(
            why.contains("The old service was deleted. Turn it on to install it again."),
            "{step}: {why}"
        );
        assert_eq!(why.matches("nstall it again").count(), 1, "{step}: {why}");
        assert!(
            !why.contains("not started") || step == "sc qprivs",
            "{step}: {why}"
        );
        // Whatever was started is stopped before it is deleted.
        let ran = machine.sys.commands();
        let last = |verb: &str| ran.iter().rposition(|c| c.starts_with(verb));
        assert!(last("sc stop") > last("sc start"), "{step}: {ran:?}");
        assert!(last("sc stop") < last("sc delete"), "{step}: {ran:?}");
        assert!(!why.contains("stays"), "{step}: {why}");
        assert!(machine.scm.service("DynoHelper").is_none(), "{step}: {why}");
    }
}

/// Windows says that it set the rights, and they are not there: the update isn't done.
#[test]
fn an_update_looks_whether_the_users_may_start_the_service_again() {
    let machine = Machine::with_the_old_version(Os::Windows);
    let planned = crate::hardening::SDDL_USERS_MAY_START;
    let step = format!("sc sdset DynoHelper {planned}");
    machine.sys.answer(&step, Output::code(0));
    let why = machine.install().unwrap_err().to_string();
    assert!(why.contains("its rights are"), "{why}");
    assert!(!machine.ran("sc start") && !machine.ran("sc delete"));
}

/// The backend's update holds the service itself: called alone, it doesn't take the planned rights for a difference.
#[test]
fn an_update_of_the_backend_alone_deletes_nothing() {
    let machine = Machine::with_the_old_version(Os::Windows);
    let sys = Box::new(machine.sys.clone());
    let mut backend = crate::privileged::backend_for(&machine.layout, &helper_spec(), sys).unwrap();
    backend.update(Switch::TurnOn).unwrap();
    assert!(machine.ran("sc config") && !machine.ran("sc delete"));
}

/// An update that ends early says that the users can't start the service until the next one.
#[test]
fn an_update_that_ends_early_says_who_can_start_the_service() {
    for (os, step, says) in [
        (Os::Windows, "icacls", true),
        (Os::MacOs, "/bin/launchctl bootout", false),
    ] {
        let machine = Machine::with_the_old_version(os);
        machine.sys.answer(step, Output::code(5));
        let why = machine.install().unwrap_err().to_string();
        assert_eq!(
            why.contains("only an administrator can start it"),
            says,
            "{why}"
        );
    }
    // Others can change the program that was copied, so the service is removed: nothing starts with the computer any more.
    let mut machine = Machine::with_the_old_version(Os::Windows);
    let program = machine.layout.program.clone();
    machine.shows(Look {
        open: Some(program),
        hidden: Vec::new(),
    });
    let why = machine.install().unwrap_err().to_string();
    assert!(machine.at_boot().is_none());
    assert!(!why.contains("starts with the computer"), "{why}");
}

/// The service has to be made again, and Windows doesn't delete it: no second one is made over it.
#[test]
fn a_service_that_cannot_be_deleted_is_not_made_again() {
    let machine = Machine::with_the_old_version(Os::Windows);
    machine.scm.change("DynoHelper", |s| {
        s.keys.push("TriggerInfo".into());
    });
    machine.sys.answer("sc delete", Output::code(5));
    machine.install().unwrap_err();
    assert!(machine.ran("sc delete") && !machine.ran("sc create"));
}

/// The programs that were started, one after the other, on a machine where somebody else (`admin`: with the rights for it) starts the stopped
/// service right before each command that `when` names (its number and its words).
fn somebody_starts_it(
    admin: bool,
    when: impl Fn(usize, &str) -> bool + Send + Sync + 'static,
) -> (Machine, Result<Report, InstallError>, Vec<Vec<u8>>) {
    let machine = Machine::with_the_old_version(Os::Windows);
    let started = Arc::new(std::sync::Mutex::new(Vec::new()));
    let start = {
        let (scm, files, started) = (machine.scm.clone(), machine.files.clone(), started.clone());
        let program = machine.layout.program.clone();
        move |admin: bool| {
            let Some(held) = scm.service("DynoHelper") else {
                return Output::code(1060);
            };
            let users = held.rights.split('(').find(|ace| ace.ends_with(";IU)"));
            if held.runs {
                return Output::code(1056);
            }
            if !admin && !users.is_some_and(|ace| ace.contains("RP")) {
                return Output::code(5);
            }
            scm.change("DynoHelper", |s| s.runs = true);
            started
                .lock()
                .unwrap()
                .push(files.content_of(&program).unwrap());
            Output::code(0)
        }
    };
    let ours = start.clone();
    machine.sys.on("sc start", move |_, _| Ok(ours(true)));
    let step = std::sync::atomic::AtomicUsize::new(0);
    machine.sys.before_each(move |line| {
        let n = step.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if when(n, line) {
            start(admin);
        }
    });
    let done = machine.install();
    let started = started.lock().unwrap().clone();
    (machine, done, started)
}

/// Any user may start the helper, and Dyno's agent does when it finds it stopped. During an update nobody but an administrator can, so the old
/// program never starts in between; and whoever starts it, an update that says "done" has left the new one running.
#[test]
fn nobody_gets_the_old_program_started_during_an_update() {
    let new = |started: &[Vec<u8>]| started.iter().all(|p| p == NEW) && !started.is_empty();
    let (machine, done, started) = somebody_starts_it(false, |_, _| true);
    done.unwrap();
    assert!(new(&started), "{started:?}");
    let steps = machine.sys.commands().len();
    for step in 0..steps {
        let (machine, done, started) = somebody_starts_it(false, move |n, _| n == step);
        done.unwrap_or_else(|e| panic!("step {step}: {e}"));
        assert!(new(&started), "step {step}: {started:?}");
        assert!(machine.scm.service("DynoHelper").unwrap().runs);
        let (machine, done, started) = somebody_starts_it(true, move |n, _| n == step);
        assert!(machine.at_boot().is_some());
        if done.is_ok() {
            assert_eq!(started.last().map(Vec::as_slice), Some(NEW), "step {step}");
        }
    }
    // An administrator who doesn't stop doing it: the update says so, and the service stays.
    let begun = std::sync::atomic::AtomicBool::new(false);
    let (machine, done, _) = somebody_starts_it(true, move |_, line| {
        let copies = line.starts_with("icacls");
        begun.fetch_or(copies, std::sync::atomic::Ordering::Relaxed) || copies
    });
    let why = done.unwrap_err().to_string();
    assert!(why.contains("was started again meanwhile"), "{why}");
    assert_eq!(machine.at_boot().as_deref(), Some(NEW));
}

/// A service of another program (a 0.x helper) doesn't stay: it is deleted first, as ever.
#[test]
fn a_service_of_another_program_is_deleted_before_the_new_one_is_made() {
    let machine = Machine::with_the_old_version(Os::Windows);
    machine.scm.change("DynoHelper", |s| {
        let other = "REG_EXPAND_SZ    \"C:\\Old\\helper.exe\"";
        s.values.insert("ImagePath".into(), other.into());
    });
    machine.install().unwrap();
    assert!(machine.ran("sc delete") && machine.ran("sc create") && !machine.ran("sc config"));
    assert_eq!(machine.at_boot().as_deref(), Some(NEW));
}

/// A plist that names no program starts nothing: the install writes it again.
#[test]
fn a_damaged_plist_is_replaced() {
    let machine = Machine::with_the_old_version(Os::MacOs);
    let plist = machine.layout.registration.clone().unwrap();
    machine.sys.put_file(&plist, "<plist");
    machine.install().unwrap();
    assert_eq!(machine.at_boot().as_deref(), Some(NEW));
}

/// Whether a service is there, or whose it is, isn't known: it is asked again, and without an answer nothing is changed.
#[test]
fn an_install_that_cannot_find_out_what_is_there_changes_nothing() {
    for os in SYSTEMS {
        let machine = Machine::with_the_old_version(os);
        let before = machine.held();
        let question = match os {
            Os::Windows => "sc qc",
            Os::MacOs => "/bin/launchctl print-disabled",
            Os::Linux => "systemctl is-enabled",
        };
        machine
            .sys
            .on(question, |_, _| Err(no_answers()[0].clone()));
        let why = machine.install().unwrap_err().to_string();
        assert!(why.contains("Nothing was changed"), "{why}");
        assert_eq!(machine.held(), before, "{os:?}");
        assert!(machine.sys.now() >= Waits::default().begin, "{os:?}");
    }
    // It answers, and the text names no program.
    let machine = Machine::with_the_old_version(Os::Windows);
    let before = machine.held();
    machine.sys.answer("sc qc", Output::ok("START_TYPE : 2\n"));
    let why = machine.install().unwrap_err().to_string();
    assert!(why.contains("which program the service starts"), "{why}");
    assert_eq!(machine.held(), before);
}

/// The program or its folder is shown to be wrong after the old service was stopped: that service must not start it. When nobody could look,
/// the service stays.
#[test]
fn an_update_whose_program_is_shown_to_be_wrong_leaves_no_service() {
    type Fault = fn(&FakeFiles) -> &FakeFiles;
    let cases: [(&str, Fault, bool); 3] = [
        // Only an administrator can have done it, so another version was installed meanwhile.
        ("other bytes", |f| f.tamper(true), true),
        ("not root's", |f| f.new_files_belong_to(501), false),
        ("it can't be written", |f| f.refuse_the_copy(), true),
    ];
    for (what, fault, stays) in cases {
        let machine = Machine::with_the_old_version(Os::MacOs);
        fault(&machine.files);
        let done = machine.install();
        assert!(done.is_err(), "{what}");
        assert_eq!(machine.at_boot().is_some(), stays, "{what}: {done:?}");
    }
}

/// "Turn on" for a service that is off: launchd doesn't take the switch, so nothing was written, and the old text of the plist is no fault.
#[test]
fn a_switch_that_is_not_taken_removes_no_service() {
    let refuses = Output {
        stderr: "Not privileged to enable service".into(),
        ..Output::code(1)
    };
    let mut ends = no_answers().map(Err).to_vec();
    ends.push(Ok(refuses));
    for end in ends {
        for ours in [true, false] {
            let machine = if ours {
                switched_off(Os::MacOs, "ours")
            } else {
                Machine::new(Os::MacOs, &FakeSystem::new(), 0)
            };
            let plist = machine.layout.registration.clone().unwrap();
            if let Some(text) = machine.plist() {
                machine
                    .sys
                    .put_file(&plist, &text.replace("</dict>", "<!-- 1.0 --></dict>"));
            }
            let (before, end) = (machine.plist(), end.clone());
            let case = format!("ours {ours}, {end:?}");
            machine
                .sys
                .on("/bin/launchctl enable", move |_, _| end.clone());
            let why = machine.install().unwrap_err();
            assert_eq!(machine.plist(), before, "{case}: {why}");
            assert!(!machine.ran("/bin/launchctl bootstrap"), "{case}: {why}");
            assert!(
                why.to_string().contains("launchctl enable"),
                "{case}: {why}"
            );
            assert_eq!(
                why.to_string().contains("stays registered"),
                ours,
                "{case}: {why}"
            );
        }
    }
}

/// macOS, two installs at once: launchd refuses the second one's job, because it has the first one's. That one runs, and it stays.
#[test]
fn a_job_that_somebody_else_started_first_stays() {
    let of_another_program = Machine::with_the_old_version(Os::MacOs);
    let plist = of_another_program.layout.registration.clone().unwrap();
    let text = of_another_program.plist().unwrap();
    let program = crate::parse::plist_program(&text).unwrap();
    of_another_program
        .sys
        .put_file(&plist, &text.replace(&program, "/tmp/other"));
    for (machine, what) in [
        (Machine::new(Os::MacOs, &FakeSystem::new(), 0), "new"),
        (of_another_program, "another program"),
        (Machine::with_the_old_version(Os::MacOs), "ours"),
    ] {
        let (on, runs) = (machine.on.clone(), machine.runs.clone());
        machine.sys.before_each(move |line| {
            if line.starts_with("/bin/launchctl bootstrap") {
                on.store(true, std::sync::atomic::Ordering::Relaxed);
                runs.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
        let why = machine.install().unwrap_err();
        assert!(
            is(&machine.runs) && machine.plist().is_some(),
            "{what}: {why}"
        );
        let steps = machine.sys.commands();
        let made = steps
            .iter()
            .position(|s| s.starts_with("/bin/launchctl bootstrap"))
            .unwrap();
        let ends = |s: &String| s.starts_with("/bin/launchctl bootout");
        assert!(!steps[made..].iter().any(ends), "{what}: {steps:?}");
        assert!(
            why.to_string().contains("another install was faster"),
            "{what}: {why}"
        );
        assert!(why.to_string().contains(" stays "), "{what}: {why}");
    }
}

/// The same, and the other one's registration starts another program: that is a proof, so it goes.
#[test]
fn a_registration_of_another_program_is_found_when_launchd_refuses_the_job() {
    for machine in [
        Machine::new(Os::MacOs, &FakeSystem::new(), 0),
        Machine::with_the_old_version(Os::MacOs),
    ] {
        let (sys, on) = (machine.sys.clone(), machine.on.clone());
        let plist = machine.layout.registration.clone().unwrap();
        machine.sys.before_each(move |line| {
            if line.starts_with("/bin/launchctl bootstrap") {
                let text = sys.file(&plist).unwrap();
                let program = crate::parse::plist_program(&text).unwrap();
                sys.put_file(&plist, &text.replace(&program, "/opt/other"));
                on.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
        let why = machine.install().unwrap_err();
        assert!(machine.plist().is_none(), "{why}");
    }
}

/// launchd refuses the switch, before this install wrote anything. What is registered then is another install's.
#[test]
fn a_refused_switch_removes_nothing_that_another_install_wrote() {
    let machine = Machine::new(Os::MacOs, &FakeSystem::new(), 0);
    let theirs = Machine::with_the_old_version(Os::MacOs).plist().unwrap();
    let plist = machine.layout.registration.clone().unwrap();
    let (sys, text) = (machine.sys.clone(), theirs.clone());
    machine.sys.before_each(move |line| {
        if line.starts_with("/bin/launchctl enable") {
            sys.put_file(&plist, &text);
        }
    });
    machine
        .sys
        .on("/bin/launchctl enable", |_, _| Ok(Output::code(1)));
    let why = machine.install().unwrap_err();
    assert_eq!(machine.plist(), Some(theirs), "{why}");
}

/// macOS, two versions at once: while this install waits for the start, the other one writes its own plist for the same program.
#[test]
fn a_plist_that_another_version_wrote_later_stays() {
    for ours in [true, false] {
        for comes in [true, false] {
            let machine = if ours {
                Machine::with_the_old_version(Os::MacOs)
            } else {
                Machine::new(Os::MacOs, &FakeSystem::new(), 0)
            };
            let (sys, runs) = (machine.sys.clone(), machine.runs.clone());
            let plist = machine.layout.registration.clone().unwrap();
            let (started, looks) = (Flag::default(), std::sync::atomic::AtomicU32::new(0));
            machine.sys.before_each(move |line| {
                use std::sync::atomic::Ordering::Relaxed;
                if line.starts_with("/bin/launchctl bootstrap") {
                    started.store(true, Relaxed);
                } else if line.starts_with("/bin/launchctl print system") && is(&started) {
                    // The first look belongs to the registration.
                    let look = looks.fetch_add(1, Relaxed);
                    if look == 1 {
                        let text = sys.file(&plist).unwrap();
                        sys.put_file(&plist, &text.replace("</dict>", "<!-- 2.0 --></dict>"));
                    }
                    runs.store(comes && look > 1, Relaxed);
                }
            });
            let done = machine.install();
            let case = format!("ours {ours}, comes {comes}: {done:?}");
            assert_eq!(done.is_ok(), comes, "{case}");
            assert!(machine.plist().unwrap().contains("2.0"), "{case}");
        }
    }
}

/// The program to copy or the preparation is refused, before the update touched anything. A service whose program others can change goes then too.
#[test]
fn a_refused_source_or_preparation_keeps_no_service_that_others_can_change() {
    for os in SYSTEMS {
        for (what, open) in [
            ("source", false),
            ("source", true),
            ("ready", false),
            ("ready", true),
        ] {
            if (os, what) == (Os::Linux, "source") {
                continue; // The package brings the program: nothing is copied.
            }
            for switch in SWITCHES {
                let mut machine = Machine::with_the_old_version(os);
                let before = machine.held();
                if open {
                    let program = machine.layout.program.clone();
                    machine.shows(Look {
                        open: Some(program),
                        hidden: Vec::new(),
                    });
                }
                let from = if what == "source" {
                    "/nowhere/helper"
                } else {
                    machine.source()
                };
                let mut ready = || Err("the disk is full".to_string());
                let done = machine.work_after(&mut ready, |i| i.install(Path::new(from), switch));
                let why = done.unwrap_err();
                let case = format!("{os:?}, {what}, open {open}, {switch:?}: {why}");
                assert_eq!(machine.at_boot().is_none(), open, "{case}");
                if open {
                    assert_eq!(why.end, Some(End::Removed), "{case}");
                } else {
                    assert_eq!(machine.held(), before, "{case}");
                    assert_eq!(why.end, Some(End::Unchanged), "{case}");
                }
            }
        }
    }
}

/// Windows: who may change or start the service is read also when the update ends before it touched anything.
#[test]
fn an_update_that_is_refused_early_looks_at_the_rights_of_the_service() {
    let ours = Machine::with_the_old_version(Os::Windows)
        .scm
        .service("DynoHelper")
        .unwrap()
        .rights;
    let open = "D:(A;;GA;;;WD)".to_string();
    let during = crate::hardening::SDDL_DURING_UPDATE.to_string();
    let cases = [
        ("ours", ours.clone(), None, true, ""),
        ("of an update that was cut off", during, None, true, ""),
        (
            "open",
            open,
            None,
            false,
            "rights of the service were changed",
        ),
        (
            "refused",
            ours.clone(),
            Some(Ok(Output::code(5))),
            true,
            "isn't known who can change the service",
        ),
        (
            "no access list",
            ours.clone(),
            Some(Ok(Output::ok("busy"))),
            true,
            "isn't known who can change the service",
        ),
        (
            "no answer",
            ours,
            Some(Err(no_answers()[0].clone())),
            true,
            "isn't known who can change the service",
        ),
    ];
    for (case, rights, answer, stays, says) in cases {
        let machine = Machine::with_the_old_version(Os::Windows);
        machine.scm.change("DynoHelper", |s| s.rights = rights);
        if let Some(answer) = answer {
            machine.sys.on("sc sdshow", move |_, _| answer.clone());
        }
        let done = machine.work(|i| i.install(Path::new(r"C:\Nowhere\helper.exe"), Switch::Leave));
        let why = done.unwrap_err();
        assert_eq!(machine.registered(), stays, "{case}: {why}");
        assert!(why.to_string().contains(says), "{case}: {why}");
        let end = if stays { End::Unchanged } else { End::Removed };
        assert_eq!(why.end, Some(end), "{case}: {why}");
        assert!(
            !machine.ran("sc sdset") && !machine.ran("sc stop") || !stays,
            "{case}"
        );
    }
}

/// launchd refuses the job and then doesn't say whether it has one. That is no refusal, so nothing is removed.
#[test]
fn a_refused_job_that_nobody_can_look_at_removes_nothing() {
    let machine = Machine::new(Os::MacOs, &FakeSystem::new(), 0);
    let (tried, asked) = (Flag::default(), Flag::default());
    let sets = tried.clone();
    machine.sys.before_each(move |line| {
        if line.starts_with("/bin/launchctl bootstrap") {
            sets.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
    machine
        .sys
        .on("/bin/launchctl bootstrap", |_, _| Ok(Output::code(5)));
    let seen = asked.clone();
    machine.sys.on("/bin/launchctl print system", move |_, _| {
        if is(&tried) {
            seen.store(true, std::sync::atomic::Ordering::Relaxed);
            return Err(no_answers()[0].clone());
        }
        Ok(Output::code(113))
    });
    let why = machine.install().unwrap_err();
    assert!(is(&asked) && machine.plist().is_some(), "{why}");
    assert!(!machine.ran("/bin/launchctl bootout"), "{why}");
    assert!(
        why.to_string().contains("isn't known whether it runs"),
        "{why}"
    );
}

/// The first try of `step` gives no answer, and `done` says whether it did its work all the same. The second try is refused with `code`.
fn lost_and_then_refused(machine: &Machine, step: &str, done: bool, code: i32) {
    let scm = machine.scm.clone();
    let mut tries = 0;
    machine.sys.on(step, move |args, _| {
        tries += 1;
        match tries {
            1 => {
                if done {
                    assert!(scm.answer(args).success(), "{args:?}");
                }
                Err(no_answers()[0].clone())
            }
            2 => Ok(Output::code(code)),
            _ => Ok(scm.answer(args)),
        }
    });
}

/// The codes of the second try (refused, the service manager can't be reached, marked for deletion), each with what the first one did.
fn later_refusals() -> Vec<(i32, bool)> {
    let codes = [5, 1722, 1072];
    codes.map(|c| [(c, true), (c, false)]).concat()
}

/// The first try may have made the service, so this install takes it away again.
#[test]
fn a_create_that_is_refused_after_a_lost_answer_leaves_no_service() {
    for (code, done) in later_refusals() {
        let machine = Machine::new(Os::Windows, &FakeSystem::new(), 0);
        lost_and_then_refused(&machine, "sc create", done, code);
        let why = machine.install().unwrap_err();
        let case = format!("{code}, done {done}: {why}");
        assert!(!machine.registered(), "{case}");
        assert_eq!(why.end, Some(End::NothingThere), "{case}");
        assert!(case.contains("No service is installed"), "{case}");
    }
}

#[test]
fn a_delete_that_is_refused_after_a_lost_answer_is_not_known() {
    for (code, done) in later_refusals() {
        let machine = that_must_be_made_again();
        lost_and_then_refused(&machine, "sc delete", done, code);
        let why = machine.install().unwrap_err();
        let case = format!("{code}, done {done}: {why}");
        assert_eq!(why.end, Some(End::MaybeDeleted), "{case}");
        assert!(!machine.ran("sc create"), "{case}");
    }
}

/// An uninstall looks: gone is gone, and what is still there was refused.
#[test]
fn an_uninstall_that_is_refused_after_a_lost_answer_says_what_is_there() {
    for (code, done) in later_refusals() {
        let machine = Machine::with_the_old_version(Os::Windows);
        lost_and_then_refused(&machine, "sc delete", done, code);
        let gone = machine.uninstall().is_ok();
        assert_eq!(gone, done, "{code}, done {done}");
        assert_eq!(machine.registered(), !done, "{code}, done {done}");
    }
}

#[test]
fn rights_that_are_refused_after_a_lost_answer_may_have_been_taken() {
    for (code, done) in later_refusals() {
        let machine = Machine::with_the_old_version(Os::Windows);
        let during = crate::hardening::SDDL_DURING_UPDATE;
        let step = format!("sc sdset DynoHelper {during}");
        lost_and_then_refused(&machine, &step, done, code);
        let why = machine.install().unwrap_err();
        let case = format!("{code}, done {done}: {why}");
        assert_eq!(why.end, Some(End::Kept(CanStart::NotKnown)), "{case}");
        assert!(!case.contains("only an administrator"), "{case}");
        assert!(!machine.ran("sc stop"), "{code}, done {done}");
    }
}

#[test]
fn rights_that_are_refused_after_a_lost_answer_are_read_again() {
    for (code, done) in later_refusals() {
        let machine = Machine::with_the_old_version(Os::Windows);
        let planned = crate::hardening::SDDL_USERS_MAY_START;
        let step = format!("sc sdset DynoHelper {planned}");
        lost_and_then_refused(&machine, &step, done, code);
        match machine.install() {
            Ok(_) => assert!(done, "{code}"),
            Err(why) => {
                assert!(!done, "{code}: {why}");
                let says = why.to_string();
                assert!(says.contains("isn't known who can start it"), "{says}");
            }
        }
    }
}

/// The first step of a new registration is refused, so this install made nothing. What is there now is another install's.
#[test]
fn an_install_that_wrote_nothing_removes_nothing() {
    for how in ["disk full", "no rights", "sc create"] {
        let os = if how == "sc create" {
            Os::Windows
        } else {
            Os::MacOs
        };
        let machine = Machine::new(os, &FakeSystem::new(), 0);
        let theirs = Machine::with_the_old_version(Os::MacOs).plist().unwrap();
        let plist = machine.layout.registration.clone().unwrap_or_default();
        let (sys, scm, runs) = (
            machine.sys.clone(),
            machine.scm.clone(),
            machine.runs.clone(),
        );
        machine.sys.before_each(move |line| {
            if line.starts_with("/bin/launchctl enable") {
                sys.put_file(&plist, &theirs);
                runs.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            if line.starts_with("sc create") {
                let program = format!("\"{WIN_PROGRAM}\" --service");
                let make = [
                    "sc",
                    "create",
                    "DynoHelper",
                    "binPath=",
                    &program,
                    "start=",
                    "auto",
                ];
                assert!(scm.answer(&make.map(String::from)).success());
            }
        });
        let refused = match how {
            "disk full" => Some(std::io::ErrorKind::StorageFull),
            "no rights" => Some(std::io::ErrorKind::PermissionDenied),
            _ => None,
        };
        machine.sys.fail_writes(refused);
        if refused.is_none() {
            machine.sys.on("sc create", |_, _| Ok(Output::code(5)));
        }
        let why = machine.install().unwrap_err();
        assert!(machine.registered(), "{how}: {why}");
        assert!(
            !machine.ran("/bin/launchctl bootout") && !machine.ran("sc stop"),
            "{how}: {why}"
        );
        assert_eq!(
            why.end,
            Some(End::NothingMade { old_deleted: false }),
            "{how}"
        );
        assert!(why.to_string().contains("stays as it is"), "{how}: {why}");
    }
}

/// macOS never let go of the old job, so it is the old one that launchd holds, and no other install's.
#[test]
fn a_job_that_never_went_is_named_as_the_old_one() {
    for runs in [true, false] {
        let machine = Machine::with_the_old_version(Os::MacOs);
        let plist = machine.layout.registration.clone().unwrap();
        let text = machine.plist().unwrap();
        let program = crate::parse::plist_program(&text).unwrap();
        machine
            .sys
            .put_file(&plist, &text.replace(&program, "/tmp/other"));
        if !runs {
            machine.sys.answer(
                "/bin/launchctl print system",
                Output::ok("\tstate = not running\n"),
            );
        }
        machine
            .sys
            .on("/bin/launchctl bootout", |_, _| Ok(Output::ok("")));
        let why = machine.install().unwrap_err().to_string();
        assert!(machine.plist().unwrap().contains(&program), "{why}");
        assert!(!why.contains("another install"), "{why}");
        assert!(why.contains("restart the computer"), "{why}");
        assert_eq!(why.contains("Its old program still runs"), runs, "{why}");
    }
}

/// What is registered is another program's, and the install ends before it came to it: the text says that it is still there.
#[test]
fn a_service_of_another_program_is_named_when_the_install_ends_early() {
    for open in [false, true] {
        let mut machine = Machine::with_the_old_version(Os::Windows);
        let other = "REG_EXPAND_SZ    \"C:\\Old\\helper.exe\"";
        machine.scm.change("DynoHelper", |s| {
            s.values.insert("ImagePath".into(), other.into());
            // They are the other program's own and say nothing.
            s.rights = "D:(A;;GA;;;WD)".into();
        });
        if open {
            let folder = machine.folder();
            machine.shows(Look {
                open: folder,
                hidden: Vec::new(),
            });
        }
        machine
            .sys
            .on("sc queryex", |_, _| Err(no_answers()[0].clone()));
        let why = machine.install().unwrap_err().to_string();
        let held = machine.scm.service("DynoHelper");
        assert_eq!(held.is_none(), open, "{why}");
        assert_eq!(why.contains("does not start this program"), !open, "{why}");
    }
}

/// This install made no service, and another one did meanwhile: "no service is installed" would be wrong.
#[test]
fn a_service_that_another_install_made_is_named() {
    for old in [false, true] {
        let machine = if old {
            let machine = Machine::with_the_old_version(Os::Windows);
            machine
                .scm
                .change("DynoHelper", |s| s.rights = "D:(A;;GA;;;WD)".into());
            machine
        } else {
            Machine::new(Os::Windows, &FakeSystem::new(), 0)
        };
        let scm = machine.scm.clone();
        machine.sys.before_each(move |line| {
            if line.starts_with("icacls") && scm.service("DynoHelper").is_none() {
                let program = format!("\"{WIN_PROGRAM}\" --service");
                let make = [
                    "sc",
                    "create",
                    "DynoHelper",
                    "binPath=",
                    &program,
                    "start=",
                    "auto",
                ];
                assert!(scm.answer(&make.map(String::from)).success());
            }
        });
        machine.files.refuse_the_copy();
        let why = machine.install().unwrap_err().to_string();
        assert!(machine.scm.service("DynoHelper").is_some(), "{why}");
        assert!(!why.contains("No service is installed"), "{why}");
        assert!(why.contains("stays as it is"), "{why}");
        assert_eq!(why.contains("The old service was deleted"), old, "{why}");
    }
}

/// Whether the rights were taken isn't known: "nothing was changed" would be wrong, and so would "only an administrator can start it".
#[test]
fn rights_that_may_have_been_taken_are_named() {
    let machine = Machine::with_the_old_version(Os::Windows);
    machine
        .sys
        .on("sc sdset", |_, _| Err(no_answers()[0].clone()));
    let why = machine.install().unwrap_err();
    assert!(!machine.ran("sc stop") && !machine.ran("sc delete"));
    assert_eq!(why.end, Some(End::Kept(CanStart::NotKnown)), "{why}");
    let says = why.to_string();
    assert!(
        says.contains("isn't known whether the users can still start it"),
        "{says}"
    );
    assert!(says.contains("The service stays registered."), "{says}");
    assert!(!says.contains("only an administrator"), "{says}");
    assert!(!says.contains("Nothing was changed"), "{says}");
}

/// The program or its folder is missing. That alone is no fault that removes a service. It is one when others could put a program there, and
/// not when nobody can say it.
#[test]
fn a_missing_program_removes_a_service_only_when_others_could_put_one_there() {
    for os in [Os::MacOs, Os::Windows] {
        for with_folder in [false, true] {
            for (above, stays) in [("right", true), ("open", false), ("hidden", true)] {
                let mut machine = Machine::with_the_old_version(os);
                let program = machine.layout.program.clone();
                let folder = machine.folder().unwrap();
                let place = if with_folder {
                    folder.parent().unwrap().to_path_buf()
                } else {
                    folder.clone()
                };
                if os == Os::MacOs {
                    machine.files.put_dir("/Library", 0, 0o755);
                }
                let place = if os == Os::Windows && with_folder {
                    PathBuf::from("C:\\Program Files")
                } else {
                    place
                };
                let mut gone = vec![program.clone()];
                if with_folder {
                    gone.push(folder.clone());
                }
                machine.missing(&gone);
                machine.shows(Look {
                    open: (above == "open").then(|| place.clone()),
                    hidden: if above == "hidden" {
                        vec![place]
                    } else {
                        vec![]
                    },
                });
                let mut ready = || Err("the disk is full".to_string());
                let from = machine.source();
                let done =
                    machine.work_after(&mut ready, |i| i.install(Path::new(from), Switch::Leave));
                let why = done.unwrap_err();
                let case = format!("{os:?}, folder too {with_folder}, {above}: {why}");
                assert_eq!(machine.registered(), stays, "{case}");
                if above == "right" || with_folder {
                    assert!(why.to_string().contains("is not there"), "{case}");
                }
                if above == "hidden" {
                    assert!(why.to_string().contains("did not answer"), "{case}");
                }
            }
        }
    }
}

fn off(word: &str) -> Output {
    Output {
        code: Some(3),
        stdout: word.into(),
        stderr: String::new(),
    }
}

/// Security review, P2: a question without an answer after a good install was taken for a bad registration, and `sc delete` took the only
/// service there was. Here every command of an install loses its answer in turn; the list comes from a good run, so none can be forgotten.
#[test]
fn a_command_without_an_answer_removes_no_service_that_was_started() {
    for (os, writes, starts, removes) in [
        (
            Os::Windows,
            "sc create",
            "sc start",
            &["sc delete", "sc stop"][..],
        ),
        (
            Os::MacOs,
            "/bin/launchctl bootstrap",
            "/bin/launchctl bootstrap",
            &["/bin/launchctl bootout"],
        ),
        (
            Os::Linux,
            "systemctl enable",
            "systemctl enable",
            &["systemctl disable"],
        ),
    ] {
        let good = FakeSystem::new();
        let done = install_on(os, &good, 0);
        assert!(done.is_ok(), "{os:?}: {done:?}");
        let steps = good.commands();
        let start = steps.iter().position(|c| c.starts_with(starts)).unwrap();
        assert!(steps.len() >= 4, "{os:?}: {steps:?}");
        for (n, step) in steps.iter().enumerate() {
            let skip = steps[..n].iter().filter(|c| *c == step).count();
            for (times, works, how) in [(1, false), (1, true), (u32::MAX, false), (u32::MAX, true)]
                .into_iter()
                .flat_map(|(times, works)| no_answers().map(|how| (times, works, how)))
            {
                let sys = FakeSystem::new();
                sys.lose_answer(step, skip, times, works, how.clone());
                let done = install_on(os, &sys, 0);
                let commands = sys.commands();
                let case = format!(
                    "{os:?}, step {n} `{step}`, {how:?} {times} times, done {works}: {done:?} {commands:#?}"
                );
                let Some(written) = commands.iter().position(|c| c.starts_with(writes)) else {
                    assert!(done.is_err(), "{case}");
                    continue;
                };
                let gone = commands[written + 1..]
                    .iter()
                    .any(|c| removes.iter().any(|r| c.starts_with(r)));
                // Only a new service that nobody could check goes, and it was never started.
                let unchecked = os == Os::Windows && times > 1 && (written..start).contains(&n);
                assert_eq!(gone, unchecked, "{case}");
                if unchecked {
                    assert!(!commands.iter().any(|c| c.starts_with(starts)), "{case}");
                }
                if let Err(e) = done {
                    assert!(e.to_string().contains("nstall it again"), "{case}");
                    let stays = matches!(e.end, Some(End::NotKnown(_)));
                    assert_eq!(stays, !gone, "{case}");
                }
            }
        }
    }
}

/// The ways in which a command that ran gives no answer.
fn no_answers() -> [RunError; 2] {
    [
        RunError::TimedOut("the tool".into()),
        RunError::NoReply("a signal ended the tool".into()),
    ]
}

/// The start gave no answer, and the service comes up late or never: the install waits for it, and it stays either way.
#[test]
fn a_start_without_an_answer_is_waited_for() {
    for (os, start, removes) in [
        (Os::Windows, "sc start", "sc delete"),
        (
            Os::MacOs,
            "/bin/launchctl bootstrap",
            "/bin/launchctl bootout",
        ),
        (Os::Linux, "systemctl enable", "systemctl disable"),
    ] {
        // The whole command as this system writes it: its paths differ.
        let good = FakeSystem::new();
        assert!(install_on(os, &good, 0).is_ok());
        let steps = good.commands();
        let start = steps.iter().find(|c| c.starts_with(start)).unwrap();
        for how in no_answers() {
            for (slow, comes) in [(6, true), (u32::MAX, false)] {
                let sys = FakeSystem::new();
                sys.lose_answer(start, 0, 1, true, how.clone());
                let done = install_on(os, &sys, slow);
                let commands = sys.commands();
                let case = format!("{os:?} {how:?} {slow}: {done:?} {commands:#?}");
                // Linux switches a packaged unit off before it switches it on.
                let started = commands.iter().position(|c| c == start).expect(&case);
                let after = &commands[started..];
                assert_eq!(done.is_ok(), comes, "{case}");
                assert!(!after.iter().any(|c| c.starts_with(removes)), "{case}");
                if let Err(e) = done {
                    assert!(matches!(e.end, Some(End::NotKnown(_))), "{case}");
                }
            }
        }
    }
}

#[test]
#[should_panic(expected = "never came")]
fn a_command_that_was_to_lose_its_answer_and_never_came_fails_the_test() {
    let sys = FakeSystem::new();
    sys.lose_answer("sc begin", 0, 1, false, no_answers()[0].clone());
    assert!(install_on(Os::Windows, &sys, 0).is_ok());
}

/// "It exists" is fine only after a try that may have made it. At the first try the service is somebody else's.
#[test]
fn a_service_that_existed_before_is_not_taken_for_the_new_one() {
    let layout = layout_for(Os::Windows);
    let sys = FakeSystem::new();
    sys.answer("sc create", Output::code(1073));
    let mut backend =
        crate::privileged::backend_for(&layout, &helper_spec(), Box::new(sys.clone())).unwrap();
    let got = backend.register();
    assert!(
        matches!(got, Err(RegisterError::MadeByAnother(_))),
        "{got:?}"
    );
    let later = ["sc description", "sc failure", "sc start", "sc delete"];
    let commands = sys.commands();
    assert!(
        !commands
            .iter()
            .any(|c| later.iter().any(|l| c.starts_with(l))),
        "{commands:?}"
    );
}

/// Two installers at once: the second hears that the service exists. It is the other one's and good, so it is neither deleted nor changed: on a
/// new computer, after the old service was deleted, and after another program's was.
#[test]
fn a_service_that_somebody_else_made_first_stays() {
    let of_another_program = Machine::with_the_old_version(Os::Windows);
    of_another_program.scm.change("DynoHelper", |s| {
        let other = "REG_EXPAND_SZ    \"C:\\Old\\helper.exe\"";
        s.values.insert("ImagePath".into(), other.into());
    });
    for (machine, deleted) in [
        (Machine::new(Os::Windows, &FakeSystem::new(), 0), false),
        (that_must_be_made_again(), true),
        (of_another_program, true),
    ] {
        let scm = machine.scm.clone();
        machine.sys.before_each(move |line| {
            if line.starts_with("sc create") {
                let program = format!("\"{WIN_PROGRAM}\" --service");
                let make = ["sc", "create", "DynoHelper", "binPath=", &program];
                assert!(scm.answer(&make.map(String::from)).success());
                scm.change("DynoHelper", |s| s.runs = true);
            }
        });
        let why = machine.install().unwrap_err().to_string();
        let held = machine.scm.service("DynoHelper");
        assert!(held.is_some_and(|s| s.runs), "{why}");
        let steps = machine.sys.commands();
        let made = steps
            .iter()
            .position(|s| s.starts_with("sc create"))
            .unwrap();
        let after = &steps[made + 1..];
        assert!(!after.iter().any(|s| s.starts_with("sc ")), "{after:?}");
        assert!(why.contains("another install was faster"), "{why}");
        assert!(why.contains("stays as it is"), "{why}");
        assert_eq!(
            why.contains("The old service was deleted"),
            deleted,
            "{why}"
        );
        assert!(!why.contains("nstall it again"), "{why}");
    }
}

#[test]
fn windows_refuses_to_start_a_service_that_holds_more_privileges() {
    let layout = layout_for(Os::Windows);
    let sys = FakeSystem::new();
    sys.answer(
        "sc qprivs DynoHelper",
        Output::ok("PRIVILEGES : SeChangeNotifyPrivilege\n SeDebugPrivilege\n"),
    );
    let mut backend =
        crate::privileged::backend_for(&layout, &helper_spec(), Box::new(sys.clone())).unwrap();
    let err = backend.register().unwrap_err();
    assert!(
        matches!(&err, RegisterError::Refused(w) if w.contains("SeDebugPrivilege") && w.contains("exactly")),
        "{err}"
    );
    assert!(!sys.commands().iter().any(|c| c.starts_with("sc start")));
    sys.answer("sc qprivs DynoHelper", Output::code(5));
    assert_eq!(backend.register(), Err(RegisterError::NeedsElevation));
    sys.on("sc qprivs", |_, _| Err(RunError::TimedOut("sc".into())));
    assert!(backend.register().is_err());
}

#[test]
fn linux_enables_the_unit_the_package_shipped_and_leaves_the_file_alone() {
    let layout = layout_for(Os::Linux);
    let sys = FakeSystem::new();
    // The package put the unit there, disabled; `enable --now` is judged by reading it back.
    sys.put_file(
        "/usr/lib/systemd/system/dyno-helper.service",
        &format!(
            "[Service]\nExecStart={} --service\n",
            layout.program.display()
        ),
    );
    sys.put_program(layout.program.clone());
    let mut backend =
        crate::privileged::backend_for(&layout, &helper_spec(), Box::new(sys.clone())).unwrap();
    backend.register().unwrap();
    assert_eq!(
        sys.commands()
            .into_iter()
            .filter(|c| !c.contains(" show ") && !c.contains("is-"))
            .collect::<Vec<_>>(),
        ["systemctl enable --now dyno-helper.service"]
    );
    sys.clear_calls();
    // Turned off, the packaged unit stays on disk but reads back disabled and stopped.
    sys.answer("systemctl is-active", Output::ok("inactive\n"));
    sys.answer("systemctl is-enabled", Output::ok("disabled\n"));
    backend.unregister().unwrap();
    assert_eq!(
        sys.commands()
            .into_iter()
            .filter(|c| !c.contains(" show ") && !c.contains("is-"))
            .collect::<Vec<_>>(),
        ["systemctl disable --now dyno-helper.service"]
    );
    assert!(sys.calls().iter().all(|c| !matches!(
        c,
        crate::testing::Call::Write(..) | crate::testing::Call::Remove(..)
    )));
    // The packaged unit is read, not compared with what this copy would write.
    let unit = PathBuf::from("/usr/lib/systemd/system/dyno-helper.service");
    sys.put_file(
        &unit,
        "[Service]\nExecStart=\"/usr/bin/dyno-helper\" \"serve\"\n",
    );
    sys.answer("systemctl is-active", Output::ok("active\n"));
    sys.answer("systemctl is-enabled", Output::ok("enabled\n"));
    let look = backend.inspect();
    assert_eq!(
        (look.registration, look.job, look.definition_current),
        (Registration::Registered, Job::Running, None)
    );
}

#[test]
fn a_service_removing_itself_deletes_its_files_first_and_stops_last() {
    use Step::*;
    assert_eq!(
        plan_uninstall_self(&layout_for(Os::MacOs)),
        [RemoveProgram, RemoveFolder, StopExisting, ConfirmGone]
    );
    assert_eq!(
        plan_uninstall_self(&layout_for(Os::Linux)),
        [StopExisting, ConfirmGone]
    );
    let files = mac_disk();
    files.put_file(MAC_PROGRAM, b"x", 0, 0o755);
    let backend = Scripted::with(|s| {
        s.registered = true;
        s.running = true;
    });
    let layout = layout_for(Os::MacOs);
    let (mut f, mut b, mut s) = (files.clone(), backend.clone(), FakeSystem::new());
    let report = Installer::new(&layout, &mut f, &mut b, &mut s)
        .uninstall_self()
        .unwrap();
    assert_eq!(
        phases(&report),
        [RemoveProgram, RemoveFolder, StopExisting, ConfirmGone]
    );
    assert!(files.facts_of(Path::new(MAC_PROGRAM)).is_none());
    assert_eq!(
        backend
            .log()
            .iter()
            .find(|l| *l == "evict" || *l == "unregister"),
        Some(&"unregister".to_string()),
        "the registration goes before the stop that ends this process"
    );
}

#[test]
fn a_program_the_os_will_not_delete_while_it_runs_is_left_and_the_registration_still_goes() {
    struct Busy(FakeFiles);
    impl ProtectedFiles for Busy {
        fn facts(&mut self, p: &Path) -> std::io::Result<Option<crate::privileged::FileFacts>> {
            self.0.clone().facts(p)
        }
        fn create_dir(&mut self, p: &Path, m: u32) -> std::io::Result<()> {
            self.0.create_dir(p, m)
        }
        fn open_source(
            &mut self,
            p: &Path,
            m: u64,
        ) -> std::io::Result<Option<crate::privileged::HeldSource>> {
            self.0.open_source(p, m)
        }
        fn write_program(&mut self, b: &[u8], to: &Path, m: u32) -> std::io::Result<String> {
            self.0.write_program(b, to, m)
        }
        fn sha256(&mut self, p: &Path) -> std::io::Result<String> {
            self.0.sha256(p)
        }
        fn read_checked(
            &mut self,
            p: &Path,
            m: u64,
        ) -> std::io::Result<Option<(crate::privileged::FileFacts, String)>> {
            self.0.read_checked(p, m)
        }
        fn remove_file(&mut self, _: &Path) -> std::io::Result<()> {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        }
        fn remove_dir(&mut self, p: &Path) -> std::io::Result<()> {
            self.0.remove_dir(p)
        }
    }
    let layout = layout_for(Os::MacOs);
    let backend = Scripted::with(|s| s.registered = true);
    let (mut f, mut b, mut s) = (Busy(mac_disk()), backend.clone(), FakeSystem::new());
    let report = Installer::new(&layout, &mut f, &mut b, &mut s)
        .uninstall_self()
        .unwrap();
    assert!(
        report.phases[0]
            .detail
            .starts_with("left in place while it runs")
    );
    assert!(backend.log().contains(&"unregister".to_string()));
}

fn helper_process() -> paddock_proc::ProcessId {
    paddock_proc::ProcessId::new(
        4242,
        paddock_proc::StartTime::from_micros(1_700_000_000_000_000),
    )
}

#[test]
fn a_stop_waits_until_the_running_process_has_ended_before_anything_is_removed() {
    // Measured in the Windows 11 VM: the service entry was gone while the process still held its program, so the removal
    // failed with "Access is denied". The wait is on the process's identity (pid and start time), not on the service entry.
    let files = mac_disk();
    files.put_file(MAC_PROGRAM, b"x", 0, 0o755);
    let backend = Scripted::with(|s| {
        s.registered = true;
        s.running = true;
        s.process = Some(helper_process());
        s.alive_polls = 3;
    });
    let report = run_uninstall(&layout_for(Os::MacOs), &files, &backend).unwrap();
    assert_eq!(phases(&report)[0], Step::StopExisting);
    let log = backend.log();
    assert_eq!(
        log.iter().filter(|l| l.starts_with("alive 4242")).count(),
        4,
        "asked until it ended: {log:?}"
    );
    assert!(log.iter().filter(|l| *l == "pause").count() >= 3, "{log:?}");
    assert!(files.facts_of(Path::new(MAC_PROGRAM)).is_none());
}

#[test]
fn a_process_that_does_not_end_is_an_error_that_names_it_and_removes_nothing() {
    let files = mac_disk();
    files.put_file(MAC_PROGRAM, b"x", 0, 0o755);
    let backend = Scripted::with(|s| {
        s.registered = true;
        s.running = true;
        s.process = Some(helper_process());
        s.alive_polls = u32::MAX;
    });
    let err = run_uninstall(&layout_for(Os::MacOs), &files, &backend).unwrap_err();
    assert!(
        matches!(&err.cause, Cause::Failed { phase: Step::StopExisting, why } if why.contains("4242") && why.contains("still running")),
        "{err:?}"
    );
    assert!(
        files.facts_of(Path::new(MAC_PROGRAM)).is_some(),
        "the program stays"
    );
}

#[test]
fn an_unreadable_process_table_is_not_a_stopped_process_and_removes_nothing() {
    let files = mac_disk();
    files.put_file(MAC_PROGRAM, b"x", 0, 0o755);
    let backend = Scripted::with(|s| {
        s.registered = true;
        s.running = true;
        s.process = Some(helper_process());
        s.process_unreadable = true;
    });
    let err = run_uninstall(&layout_for(Os::MacOs), &files, &backend).unwrap_err();
    assert!(
        matches!(&err.cause, Cause::Failed { phase: Step::StopExisting, why } if why.contains("4242") && why.contains("could not be checked")),
        "{err:?}"
    );
    assert!(
        files.facts_of(Path::new(MAC_PROGRAM)).is_some(),
        "the program stays"
    );
}

#[test]
fn a_service_whose_process_is_not_known_is_neither_stopped_nor_removed() {
    let files = mac_disk();
    files.put_file(MAC_PROGRAM, b"x", 0, 0o755);
    let backend = Scripted::with(|s| {
        s.registered = true;
        s.running = true;
        s.process_not_told = u32::MAX;
    });
    let layout = layout_for(Os::MacOs);
    let err = run_uninstall(&layout, &files, &backend).unwrap_err();
    assert!(
        matches!(&err.cause, Cause::Failed { phase: Step::StopExisting, why }
            if why.contains("sc queryex: busy") && why.contains("was not stopped or removed")),
        "{err:?}"
    );
    assert!(files.facts_of(Path::new(MAC_PROGRAM)).is_some());
    let log = backend.log();
    assert!(
        !log.iter().any(|l| l == "evict" || l == "unregister"),
        "{log:?}"
    );

    // An answer that comes late is waited for, and so is the process that it names.
    let backend = Scripted::with(|s| {
        s.registered = true;
        s.running = true;
        s.process = Some(helper_process());
        s.process_not_told = 2;
        s.alive_polls = 1;
    });
    run_uninstall(&layout, &files, &backend).unwrap();
    let log = backend.log();
    let asked = |what: &str| log.iter().filter(|l| l.starts_with(what)).count();
    assert_eq!((asked("process"), asked("alive 4242")), (3, 2), "{log:?}");
}

/// Who starts an update gives it a time (Dyno's installer 2 minutes): one that begins late could be ended while the service is stopped.
#[test]
fn a_service_manager_that_takes_its_time_does_not_get_an_update_begun_late() {
    let slow = |not_told: u32, held: u32| {
        Scripted::with(|s| {
            s.registered = true;
            s.running = true;
            s.process = Some(helper_process());
            s.process_not_told = not_told;
            s.job_held_polls = held;
            s.question_takes = Duration::from_secs(20);
        })
    };
    let layout = layout_for(Os::MacOs);
    let run = |backend: &Scripted, update: bool| {
        let clock = backend.0.lock().unwrap().clock.clone();
        // The computer has run for a while.
        clock.advance(Duration::from_secs(100));
        let start = clock.monotonic();
        let files = mac_disk();
        files.put_file(MAC_PROGRAM, b"x", 0, 0o755);
        let (mut f, mut b, mut s) = (files, backend.clone(), FakeSystem::new());
        let installer =
            Installer::new(&layout, &mut f, &mut b, &mut s).with_clock(Arc::new(clock.clone()));
        let done = if update {
            installer.install(Path::new(SOURCE), Switch::TurnOn)
        } else {
            installer.uninstall()
        };
        (done, clock.monotonic() - start)
    };
    // No answer, or one that names the process late: an update stops here, after one question, and says how long it took.
    for (not_told, said) in [(u32::MAX, " 20 s"), (0, " 40 s")] {
        let backend = slow(not_told, 0);
        let (done, took) = run(&backend, true);
        let why = done.unwrap_err().to_string();
        assert!(
            why.contains(said) && why.contains("Nothing was changed"),
            "{why}"
        );
        assert_eq!(took, Duration::from_secs(40));
        let log = backend.log();
        assert!(
            !log.iter().any(|l| l == "evict" || l == "unregister"),
            "{log:?}"
        );
    }
    // Nobody ends an uninstall, and it leaves nothing half done: it goes on with a late answer. The wait for the job ends by the clock too.
    let (done, took) = run(&slow(0, u32::MAX), false);
    assert!(
        done.unwrap().phases[0]
            .detail
            .contains("still holds the job")
    );
    assert_eq!(took, Duration::from_secs(80));
}

#[test]
fn the_waits_for_the_old_process_and_for_the_start_end_by_the_clock_too() {
    let run = |state: fn(&mut State), install: bool| {
        let backend = Scripted::with(state);
        let clock = backend.0.lock().unwrap().clock.clone();
        let (mut f, mut b, mut s) = (mac_disk(), backend, FakeSystem::new());
        let layout = layout_for(Os::MacOs);
        let installer =
            Installer::new(&layout, &mut f, &mut b, &mut s).with_clock(Arc::new(clock.clone()));
        let done = if install {
            installer.install(Path::new(SOURCE), Switch::TurnOn)
        } else {
            installer.uninstall()
        };
        (done.unwrap_err().to_string(), clock.monotonic())
    };
    let (why, took) = run(
        |s| {
            s.registered = true;
            s.process = Some(helper_process());
            s.alive_polls = u32::MAX;
            s.question_takes = Duration::from_secs(20);
        },
        false,
    );
    assert!(why.contains("still running 20 s"), "{why}");
    assert_eq!(took, Duration::from_secs(60));
    // The first look, and two of 20 s with a pause each.
    let (why, took) = run(|s| s.question_takes = Duration::from_secs(20), true);
    assert!(why.contains("did not start in time"), "{why}");
    assert_eq!(took, Duration::from_secs(62));
}

/// "Runs nothing" and "nobody can tell" at the three service managers: only the second refuses, and it changes nothing.
#[test]
fn an_uninstall_tells_a_service_that_does_not_run_from_one_that_nobody_can_ask() {
    let failed = |code: i32, stderr: &str| Output {
        code: Some(code),
        stderr: stderr.into(),
        ..Output::default()
    };
    // What the question for the process answers; whether the uninstall goes on.
    let (go, no) = (true, false);
    let stopped = Output::ok("STATE : 1  STOPPED\nPID : 0\n");
    let no_systemd = "System has not been booted with systemd as init system";
    let cases = [
        (Os::Windows, "not running", Ok(stopped.clone()), go),
        (Os::Windows, "not registered", Ok(Output::code(1060)), go),
        (Os::Windows, "about to be deleted", Ok(stopped), go),
        (Os::Windows, "manager refuses", Ok(Output::code(5)), no),
        (
            Os::MacOs,
            "not running",
            Ok(Output::ok("\tstate = not running\n")),
            go,
        ),
        (
            Os::MacOs,
            "waits for its start",
            Ok(Output::ok("\tstate = spawn scheduled\n")),
            go,
        ),
        (Os::MacOs, "empty answer", Ok(Output::ok("")), no),
        (
            Os::MacOs,
            "runs, and no process is named",
            Ok(Output::ok("\tstate = running\n")),
            no,
        ),
        (
            Os::MacOs,
            "runs, and its number is no number",
            Ok(Output::ok("\tstate = running\n\tpid = x\n")),
            no,
        ),
        (Os::MacOs, "not registered", Ok(Output::code(113)), go),
        (
            Os::MacOs,
            "broken plist, never loaded",
            Ok(Output::code(113)),
            go,
        ),
        (
            Os::MacOs,
            "manager fails",
            Ok(failed(1, "Input/output error")),
            no,
        ),
        (
            Os::Linux,
            "not running, not registered or a broken unit",
            Ok(Output::ok("MainPID=0\n")),
            go,
        ),
        (Os::Linux, "no systemd", Ok(failed(1, no_systemd)), no),
        (Os::Windows, "no answer", Err(no_answers()[0].clone()), no),
        (Os::MacOs, "no answer", Err(no_answers()[0].clone()), no),
        (Os::Linux, "no answer", Err(no_answers()[0].clone()), no),
    ];
    for (os, case, answer, goes_on) in cases {
        let layout = layout_for(os);
        let sys = FakeSystem::new();
        let (files, program, command, removes) = match os {
            Os::Windows => (
                windows_disk(),
                WIN_PROGRAM,
                "`sc queryex DynoHelper`",
                ["sc stop", "sc delete"],
            ),
            Os::MacOs => (
                mac_disk(),
                MAC_PROGRAM,
                "`launchctl print system/net.decryptology.dyno.helper`",
                ["/bin/launchctl bootout", "/bin/launchctl unload"],
            ),
            Os::Linux => (
                FakeFiles::new(),
                LINUX_PROGRAM,
                "`systemctl show dyno-helper.service`",
                ["systemctl stop", "systemctl disable"],
            ),
        };
        files.put_file(program, b"x", 0, 0o755);
        match os {
            Os::Windows => {
                sys.answer("sc query", Output::code(1060));
                sys.on("sc queryex", move |_, _| answer.clone());
            }
            Os::MacOs => {
                // The answer holds until the job is taken out.
                let out = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let taken = out.clone();
                sys.on("/bin/launchctl bootout", move |_, _| {
                    taken.store(true, std::sync::atomic::Ordering::Relaxed);
                    Ok(Output::code(0))
                });
                sys.on("/bin/launchctl print system", move |_, _| {
                    if out.load(std::sync::atomic::Ordering::Relaxed) {
                        Ok(Output::code(113))
                    } else {
                        answer.clone()
                    }
                });
            }
            Os::Linux => {
                sys.answer("systemctl is-enabled", off("disabled\n"));
                sys.answer("systemctl is-active", off("inactive\n"));
                sys.on("systemctl show -p MainPID", move |_, _| answer.clone());
            }
        }
        let mut backend =
            crate::privileged::backend_for(&layout, &helper_spec(), Box::new(sys.clone())).unwrap();
        let (mut f, mut o) = (files.clone(), sys.clone());
        let done = Installer::new(&layout, &mut f, backend.as_mut(), &mut o).uninstall();
        let commands = sys.commands();
        let case = format!("{os:?}, {case}: {done:?} {commands:#?}");
        assert_eq!(done.is_ok(), goes_on, "{case}");
        let removed = commands
            .iter()
            .any(|c| removes.iter().any(|r| c.starts_with(r)));
        assert_eq!(removed, goes_on, "{case}");
        if let Err(e) = done {
            assert!(files.facts_of(Path::new(program)).is_some(), "{case}");
            for said in [
                command,
                "was not stopped or removed",
                "restart the computer",
            ] {
                assert!(e.to_string().contains(said), "{said}: {case}");
            }
        }
    }
}

#[test]
fn a_service_removing_itself_unregisters_before_it_stops_because_the_stop_ends_the_process_running_the_steps()
 {
    // Measured in a macOS VM: `launchctl bootout` of its own job ended the helper before the plist was removed, so the
    // definition stayed behind. Taking the registration away first leaves nothing to restart and nothing behind.
    let files = mac_disk();
    files.put_file(MAC_PROGRAM, b"x", 0, 0o755);
    let backend = Scripted::with(|s| {
        s.registered = true;
        s.running = true;
        s.process = Some(helper_process());
        s.alive_polls = 5;
    });
    let (mut f, mut b, mut sys) = (files.clone(), backend.clone(), FakeSystem::new());
    Installer::new(&layout_for(Os::MacOs), &mut f, &mut b, &mut sys)
        .uninstall_self()
        .unwrap();
    let log = backend.log();
    let at = |what: &str| {
        log.iter()
            .position(|l| l == what)
            .unwrap_or_else(|| panic!("{what} not in {log:?}"))
    };
    assert!(at("unregister") < at("evict"), "{log:?}");
    assert!(
        log.iter().all(|l| !l.starts_with("alive")),
        "it does not wait for its own process: {log:?}"
    );
}

// ---- the trust of the copy (security review findings F1 and F2) ----

fn win_install_with(
    trust: &mut crate::privileged::trust_fake::FakePort,
    files: &FakeFiles,
    source: &str,
) -> Result<Report, InstallError> {
    let sys = FakeSystem::new();
    sys.answer(
        "icacls C:\\Program Files\\Dyno Helper /inheritance:r",
        Output::ok("Successfully processed 1 files"),
    );
    sys.answer(
        "icacls C:\\Program Files\\Dyno Helper",
        Output::ok(ICACLS_GOOD),
    );
    let backend = Scripted::with(|s| s.starts_after_polls = Some(0));
    let (mut f, mut b, mut s) = (files.clone(), backend, sys);
    Installer::new(&layout_for(Os::Windows), &mut f, &mut b, &mut s)
        .with_trust(trust)
        .install(Path::new(source), Switch::TurnOn)
}

#[test]
fn a_windows_install_without_a_trust_check_is_refused() {
    let (files, sys) = (windows_disk(), FakeSystem::new());
    let (mut f, mut b, mut s) = (files.clone(), Scripted::default(), sys);
    let err = Installer::new(&layout_for(Os::Windows), &mut f, &mut b, &mut s)
        .install(Path::new(WIN_SOURCE), Switch::TurnOn)
        .unwrap_err();
    assert!(
        matches!(&err.cause, Cause::Refused(w) if w.contains("no trust check")),
        "{err:?}"
    );
    assert!(files.facts_of(Path::new(WIN_PROGRAM)).is_none());
}

#[test]
fn a_per_user_source_is_refused_on_windows_with_the_next_step_and_nothing_is_copied() {
    // The user can replace a per-user copy between the check and the copy: the chain to it must be administrators' only.
    let files = windows_disk();
    files.put_file(WIN_USER_SOURCE, b"helper.exe", 0, 0);
    let err = win_install_with(&mut win_trust(), &files, WIN_USER_SOURCE).unwrap_err();
    assert!(
        matches!(&err.cause, Cause::Refused(w) if w.contains("reinstall Dyno for all users")),
        "{err:?}"
    );
    assert!(files.facts_of(Path::new(WIN_PROGRAM)).is_none());
    assert!(!files.calls().iter().any(|c| c.starts_with("write ")));
}

#[test]
fn a_program_files_folder_users_may_delete_from_is_refused_before_anything_is_made() {
    use crate::privileged::trust::{Ace, SID_ADMINISTRATORS, SID_SYSTEM, SID_USERS, right};
    use crate::privileged::trust_fake::*;
    let files = windows_disk();
    let mut trust = win_trust();
    trust.put(
        "C:\\Program Files",
        win(
            SID_ADMINISTRATORS,
            vec![
                Ace::allow(SID_SYSTEM, FULL),
                Ace::allow(SID_ADMINISTRATORS, FULL),
                Ace::allow(SID_USERS, RX | right::DELETE_CHILD),
            ],
        ),
    );
    // The source is somewhere administrators-only that is not below Program Files, so only the install's own check of Program
    // Files can refuse this.
    files.put_file("C:\\Tools\\dyno-helper.exe", b"helper.exe", 0, 0);
    trust
        .put("C:\\Tools", locked())
        .put("C:\\Tools\\dyno-helper.exe", file(locked()));
    let err = win_install_with(&mut trust, &files, "C:\\Tools\\dyno-helper.exe").unwrap_err();
    assert!(
        matches!(&err.cause, Cause::Refused(w) if w.contains("Program Files") && w.contains("FILE_DELETE_CHILD")),
        "{err:?}"
    );
    assert!(!files.calls().iter().any(|c| c.starts_with("create_dir")));
}

#[test]
fn a_folder_the_acl_step_left_changeable_by_users_is_refused_even_when_icacls_listed_it_right() {
    // `icacls` printed the expected three entries, but the real descriptor (read from the open folder) lets Users write: the
    // trust rule, not the listing, decides. Windows reports no owner or mode, so `verify_protected` alone passes it.
    use crate::privileged::trust::{Ace, SID_ADMINISTRATORS, SID_SYSTEM, SID_USERS};
    use crate::privileged::trust_fake::*;
    let files = windows_disk();
    let mut trust = win_trust();
    trust.put(
        WIN_FOLDER,
        win(
            SID_ADMINISTRATORS,
            vec![
                Ace::allow(SID_SYSTEM, FULL),
                Ace::allow(SID_ADMINISTRATORS, FULL),
                Ace::allow(SID_USERS, MODIFY),
            ],
        ),
    );
    let err = win_install_with(&mut trust, &files, WIN_SOURCE).unwrap_err();
    assert!(
        matches!(&err.cause, Cause::Refused(w) if w.contains("protected folder") && w.contains(SID_USERS)),
        "{err:?}"
    );
    assert!(!files.calls().iter().any(|c| c.starts_with("write ")));
}

#[test]
fn a_copy_that_users_can_write_is_refused_after_it_was_written() {
    use crate::privileged::trust::{Ace, SID_ADMINISTRATORS, SID_USERS};
    use crate::privileged::trust_fake::*;
    let files = windows_disk();
    let mut trust = win_trust();
    trust.put(
        WIN_PROGRAM,
        file(win(
            SID_ADMINISTRATORS,
            vec![
                Ace::allow(SID_ADMINISTRATORS, FULL),
                Ace::allow(SID_USERS, MODIFY),
            ],
        )),
    );
    let err = win_install_with(&mut trust, &files, WIN_SOURCE).unwrap_err();
    assert!(
        matches!(&err.cause, Cause::Refused(w) if w.contains("installed program")),
        "{err:?}"
    );
}

/// Accepts exactly one program with exactly one signature.
struct ExpectSignature {
    program: Vec<u8>,
    signature: Vec<u8>,
}

impl SourceVerifier for ExpectSignature {
    fn verify(&self, program: &[u8], signature: &[u8]) -> Result<String, String> {
        if signature != self.signature {
            Err("the signature is not the one this program was signed with; reinstall Dyno".into())
        } else if program != self.program {
            Err("the program does not match its signature; reinstall Dyno".into())
        } else {
            Ok("valid".into())
        }
    }
}

const SIG: &str = "/Applications/Dyno.app/Contents/Resources/dyno-helper.minisig";

fn mac_install_signed(
    files: &FakeFiles,
    verifier: &ExpectSignature,
) -> Result<Report, InstallError> {
    let (mut f, mut b, mut s) = (
        files.clone(),
        Scripted::with(|s| s.starts_after_polls = Some(0)),
        FakeSystem::new(),
    );
    Installer::new(&layout_for(Os::MacOs), &mut f, &mut b, &mut s)
        .with_signature(SignatureCheck {
            verifier,
            locations: vec![
                PathBuf::from("/Applications/Dyno.app/Contents/MacOS/dyno-helper.minisig"),
                PathBuf::from(SIG),
            ],
        })
        .install(Path::new(SOURCE), Switch::TurnOn)
}

#[test]
fn a_helper_with_the_right_signature_is_copied_and_the_verdict_is_reported() {
    let files = mac_disk();
    files.put_file(SIG, b"sig-1", 501, 0o644);
    let v = ExpectSignature {
        program: b"helper build 1".to_vec(),
        signature: b"sig-1".to_vec(),
    };
    let report = mac_install_signed(&files, &v).unwrap();
    assert_eq!(report.signature.as_deref(), Some("valid"));
    assert_eq!(
        report.sha256.as_deref(),
        Some(crate::privileged::files::hash_bytes(b"helper build 1").as_str())
    );
}

#[test]
fn a_helper_with_a_bad_or_missing_signature_is_refused_and_nothing_is_written() {
    let v = ExpectSignature {
        program: b"helper build 1".to_vec(),
        signature: b"sig-1".to_vec(),
    };
    // A bad signature.
    let files = mac_disk();
    files.put_file(SIG, b"forged", 501, 0o644);
    let err = mac_install_signed(&files, &v).unwrap_err();
    assert!(
        matches!(&err.cause, Cause::Refused(w) if w.contains("reinstall Dyno")),
        "{err:?}"
    );
    assert!(
        !files.calls().iter().any(|c| c.starts_with("write ")),
        "{:?}",
        files.calls()
    );
    assert!(files.facts_of(Path::new(MAC_PROGRAM)).is_none());
    // A program that is not the signed one.
    let files = mac_disk();
    files.put_file(SOURCE, b"swapped helper", 501, 0o755);
    files.put_file(SIG, b"sig-1", 501, 0o644);
    let err = mac_install_signed(&files, &v).unwrap_err();
    assert!(
        matches!(&err.cause, Cause::Refused(w) if w.contains("does not match")),
        "{err:?}"
    );
    assert!(files.facts_of(Path::new(MAC_PROGRAM)).is_none());
    // No signature file at all.
    let files = mac_disk();
    let err = mac_install_signed(&files, &v).unwrap_err();
    assert!(
        matches!(&err.cause, Cause::Refused(w) if w.contains("no signature file") && w.contains("reinstall Dyno")),
        "{err:?}"
    );
    assert!(files.facts_of(Path::new(MAC_PROGRAM)).is_none());
}

#[test]
fn the_bytes_that_are_signed_are_the_bytes_that_are_copied_even_if_the_path_is_swapped_after_the_check()
 {
    // The user replaces the helper after it was checked. A copy that reopens the path would install the replacement; the
    // installer writes the bytes it read through the handle it checked.
    let files = mac_disk();
    files.put_file(SIG, b"sig-1", 501, 0o644);
    files.swap_source_after_open(b"evil helper");
    let v = ExpectSignature {
        program: b"helper build 1".to_vec(),
        signature: b"sig-1".to_vec(),
    };
    let report = mac_install_signed(&files, &v).unwrap();
    assert_eq!(
        report.sha256.as_deref(),
        Some(crate::privileged::files::hash_bytes(b"helper build 1").as_str())
    );
    assert_eq!(
        files.content_of(Path::new(MAC_PROGRAM)).as_deref(),
        Some(&b"helper build 1"[..])
    );
}

#[test]
fn a_copy_without_a_checked_source_is_refused() {
    let layout = layout_for(Os::MacOs);
    let (mut f, mut b, mut s) = (mac_disk(), Scripted::default(), FakeSystem::new());
    let mut installer = Installer::new(&layout, &mut f, &mut b, &mut s);
    let err = installer
        .run_step(Step::CopyProgram, Some(Path::new(SOURCE)))
        .unwrap_err()
        .cause;
    assert!(
        matches!(&err, Cause::Refused(w) if w.contains("was not checked")),
        "{err:?}"
    );
}

#[test]
fn a_signature_location_that_cannot_be_read_is_skipped_and_the_next_one_is_used() {
    struct DeniesFirst(FakeFiles);
    impl ProtectedFiles for DeniesFirst {
        fn facts(&mut self, p: &Path) -> std::io::Result<Option<crate::privileged::FileFacts>> {
            self.0.clone().facts(p)
        }
        fn create_dir(&mut self, p: &Path, m: u32) -> std::io::Result<()> {
            self.0.create_dir(p, m)
        }
        fn open_source(
            &mut self,
            p: &Path,
            m: u64,
        ) -> std::io::Result<Option<crate::privileged::HeldSource>> {
            if p.ends_with("MacOS/dyno-helper.minisig") {
                return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
            }
            self.0.open_source(p, m)
        }
        fn write_program(&mut self, b: &[u8], to: &Path, m: u32) -> std::io::Result<String> {
            self.0.write_program(b, to, m)
        }
        fn sha256(&mut self, p: &Path) -> std::io::Result<String> {
            self.0.sha256(p)
        }
        fn read_checked(
            &mut self,
            p: &Path,
            m: u64,
        ) -> std::io::Result<Option<(crate::privileged::FileFacts, String)>> {
            self.0.read_checked(p, m)
        }
        fn remove_file(&mut self, p: &Path) -> std::io::Result<()> {
            self.0.remove_file(p)
        }
        fn remove_dir(&mut self, p: &Path) -> std::io::Result<()> {
            self.0.remove_dir(p)
        }
    }
    let disk = mac_disk();
    disk.put_file(SIG, b"sig-1", 501, 0o644);
    let v = ExpectSignature {
        program: b"helper build 1".to_vec(),
        signature: b"sig-1".to_vec(),
    };
    let (mut f, mut b, mut s) = (
        DeniesFirst(disk),
        Scripted::with(|s| s.starts_after_polls = Some(0)),
        FakeSystem::new(),
    );
    let report = Installer::new(&layout_for(Os::MacOs), &mut f, &mut b, &mut s)
        .with_signature(SignatureCheck {
            verifier: &v,
            locations: vec![
                PathBuf::from("/Applications/Dyno.app/Contents/MacOS/dyno-helper.minisig"),
                PathBuf::from(SIG),
            ],
        })
        .install(Path::new(SOURCE), Switch::TurnOn)
        .unwrap();
    assert_eq!(report.signature.as_deref(), Some("valid"));
}

#[test]
fn a_verbatim_prefixed_source_is_judged_by_the_path_without_the_prefix() {
    // `canonicalize` on Windows returns `\\?\C:\...`: the chain check and the "already inside the protected folder" comparison
    // must see the plain path, or a per-machine source fails with "not there" and the installed copy could be copied onto itself.
    let files = windows_disk();
    let verbatim = format!("\\\\?\\{WIN_SOURCE}");
    files.put_file(verbatim.as_str(), b"helper.exe", 0, 0);
    let report = win_install_with(&mut win_trust(), &files, &verbatim);
    assert!(report.is_ok(), "{report:?}");
    let inside = format!("\\\\?\\{WIN_PROGRAM}");
    files.put_file(inside.as_str(), b"helper.exe", 0, 0);
    let err = win_install_with(&mut win_trust(), &files, &inside).unwrap_err();
    assert!(
        matches!(&err.cause, Cause::Refused(w) if w.contains("already inside")),
        "{err:?}"
    );
}

/// What the caller writes comes after everything that can refuse, and before the service is touched. If it fails, the service stays as it is.
#[test]
fn the_preparation_runs_only_for_an_install_that_goes_on_and_before_the_service_is_touched() {
    let install = |machine: &Machine, switch, ran: &mut Vec<usize>, answer: Result<(), String>| {
        let mut prepare = || {
            ran.push(machine.sys.commands().len());
            answer.clone()
        };
        machine.work_after(&mut prepare, |i| {
            i.install(Path::new(machine.source()), switch)
        })
    };
    let ours = |machine: &Machine| {
        let stops = [
            "sc sdset",
            "sc stop",
            "/bin/launchctl bootout",
            "systemctl stop",
        ];
        let commands = machine.sys.commands();
        commands
            .iter()
            .position(|c| stops.iter().any(|s| c.starts_with(s)))
    };
    for os in SYSTEMS {
        let (machine, mut ran) = (Machine::with_the_old_version(os), vec![]);
        install(&machine, Switch::Leave, &mut ran, Ok(())).unwrap();
        assert!(
            ran.len() == 1 && ran[0] <= ours(&machine).unwrap(),
            "{os:?}: {ran:?}"
        );

        let (machine, mut ran) = (Machine::with_the_old_version(os), vec![]);
        let before = machine.held();
        let why = install(
            &machine,
            Switch::Leave,
            &mut ran,
            Err("the disk is full".into()),
        );
        assert!(
            why.unwrap_err().to_string().contains("the disk is full"),
            "{os:?}"
        );
        assert_eq!((machine.held(), ours(&machine)), (before, None), "{os:?}");
    }
    for os in [Os::Windows, Os::MacOs] {
        let (machine, mut ran) = (Machine::new(os, &FakeSystem::new(), 0), vec![]);
        install(&machine, Switch::Leave, &mut ran, Ok(())).unwrap_err();
        assert!(
            ran.is_empty(),
            "{os:?}: nothing is installed, so nothing is written"
        );
    }
    // A program that may not be installed.
    let files = mac_disk();
    let v = ExpectSignature {
        program: b"helper build 1".to_vec(),
        signature: b"sig-1".to_vec(),
    };
    let (mut f, mut b, mut s) = (files.clone(), Scripted::default(), FakeSystem::new());
    let mut ran = false;
    let err = Installer::new(&layout_for(Os::MacOs), &mut f, &mut b, &mut s)
        .with_signature(SignatureCheck {
            verifier: &v,
            locations: vec![PathBuf::from(SIG)],
        })
        .with_preparation(&mut || {
            ran = true;
            Ok(())
        })
        .install(Path::new(SOURCE), Switch::TurnOn)
        .unwrap_err();
    assert!(
        matches!(&err.cause, Cause::Refused(w) if w.contains("no signature file")),
        "{err:?}"
    );
    let changes = |c: &String| c.starts_with("write ") || c.starts_with("create_dir");
    assert!(!ran && !files.calls().iter().any(changes));
}

/// Any user can ask how the service starts: on Windows without `sc qc`, which refuses them.
#[test]
fn how_a_service_starts_is_read_without_rights_and_an_answer_that_is_missing_is_an_error() {
    for os in SYSTEMS {
        let machine = Machine::with_the_old_version(os);
        let kind = || {
            start_kind(
                &machine.layout,
                &helper_spec(),
                Box::new(machine.sys.clone()),
            )
        };
        if os == Os::Windows {
            machine.sys.answer("sc qc", Output::code(5));
        }
        assert_eq!(kind(), Ok(Some(Start::On)), "{os:?}");
        machine.switch_off();
        assert_eq!(kind(), Ok(Some(Start::Off)), "{os:?}");
        let asked = match os {
            Os::Windows => vec!["reg query", "sc query"],
            Os::MacOs => vec!["/bin/launchctl print-disabled"],
            Os::Linux => vec!["systemctl is-enabled"],
        };
        for question in asked {
            machine.sys.answer(question, Output::code(1));
            assert!(kind().is_err(), "{os:?}: {question}");
        }
    }
    for os in [Os::Windows, Os::MacOs] {
        let machine = Machine::new(os, &FakeSystem::new(), 0);
        let kind = start_kind(
            &machine.layout,
            &helper_spec(),
            Box::new(machine.sys.clone()),
        );
        assert_eq!(kind, Ok(None), "{os:?}");
    }
}

use super::*;
use std::sync::{Arc, Mutex};

type Answer = (String, Result<(bool, String), String>);

#[derive(Clone, Default)]
struct Script {
    calls: Arc<Mutex<Vec<String>>>,
    answers: Arc<Mutex<Vec<Answer>>>,
}

impl Script {
    fn answer(&self, contains: &str, ok: bool, out: &str) {
        self.answers.lock().unwrap().push((contains.into(), Ok((ok, out.into()))));
    }
    fn no_answer(&self, contains: &str, why: &str) {
        self.answers.lock().unwrap().push((contains.into(), Err(why.into())));
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl Runner for Script {
    fn run(&mut self, program: &str, args: &[&str]) -> Result<(bool, String), String> {
        let line = format!("{program} {}", args.join(" "));
        self.calls.lock().unwrap().push(line.clone());
        let answers = self.answers.lock().unwrap();
        answers
            .iter()
            .find(|(k, _)| line.contains(k.as_str()))
            .map_or_else(|| Ok((true, String::new())), |(_, a)| a.clone())
    }
}

fn service(os: Os, home: &std::path::Path, s: &Script) -> Service {
    Service::with(
        "/opt/dyno/paddock-dyno-agent".into(),
        home.to_path_buf(),
        501,
        Box::new(s.clone()),
        os,
    )
    .with_pause(|_| {})
}

#[test]
fn macos_installs_by_bootstrapping_after_a_bootout_and_reports_status() {
    let dir = paddock_testkit::private_tempdir().unwrap();
    let s = Script::default();
    let mut svc = service(Os::Mac, dir.path(), &s);
    assert_eq!(svc.status(), Status::NotInstalled);
    svc.install().unwrap();
    let calls = s.calls();
    assert!(
        calls[0].contains("bootout gui/501/net.decryptology.paddock.dyno.agent"),
        "{calls:?}"
    );
    assert!(calls[1].contains("print gui/501/net.decryptology.paddock.dyno.agent"), "{calls:?}");
    assert!(calls[2].contains("bootstrap gui/501"), "{calls:?}");
    assert!(dir
        .path()
        .join("Library/LaunchAgents/net.decryptology.paddock.dyno.agent.plist")
        .exists());
    s.answer("print gui/501", true, "state = running");
    assert_eq!(
        svc.status(),
        Status::Installed {
            running: true,
            current: true
        }
    );
    svc.uninstall().unwrap();
    assert_eq!(svc.status(), Status::NotInstalled);
    svc.uninstall().unwrap();
}

#[test]
fn macos_reregisters_when_launchd_cannot_run_the_installed_job() {
    let dir = paddock_testkit::private_tempdir().unwrap();
    let s = Script::default();
    let mut svc = service(Os::Mac, dir.path(), &s);
    svc.install().unwrap();
    s.answer("print gui/501", false, "");
    let before = s.calls().len();
    assert!(svc.ensure().unwrap(), "a loaded-but-dead job is registered again");
    assert!(s.calls()[before..].iter().any(|c| c.contains("bootstrap")));
    // A healthy job is left alone.
    s.answers.lock().unwrap().clear();
    s.answer("print gui/501", true, "state = running");
    let before = s.calls().len();
    assert!(!svc.ensure().unwrap());
    assert_eq!(s.calls().len(), before + 1, "only the status query ran");
}

/// `launchctl` or `reg` that gives no whole answer: the agent may run, so it is neither ended nor registered again.
#[test]
fn a_service_whose_state_is_not_known_is_left_as_it_is() {
    for (os, asks) in [(Os::Mac, "print gui/501"), (Os::Windows, "reg query")] {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let s = Script::default();
        let mut svc = service(os, dir.path(), &s);
        svc.install().unwrap();
        s.no_answer(asks, "only a part came");
        let before = s.calls().len();
        assert_eq!(svc.status(), Status::NotKnown("only a part came".into()), "{asks}");
        let e = svc.ensure().unwrap_err();
        assert!(e.contains("only a part came") && e.contains("left as it is"), "{e}");
        assert!(e.contains("`dyno agent service install`"), "the next step: {e}");
        assert!(s.calls()[before..].iter().all(|c| c.contains(asks)), "{:?}", s.calls());
        assert_eq!(run_verb("status", &mut svc).unwrap(), "not known: only a part came");
    }
}

/// The plist is there and can't be read: "not installed" would be false, and `ensure` would say "nothing to do".
#[test]
fn a_plist_that_cant_be_read_is_not_known_and_never_not_installed() {
    let dir = paddock_testkit::private_tempdir().unwrap();
    let s = Script::default();
    let mut svc = service(Os::Mac, dir.path(), &s);
    // A folder in its place can't be read as a file, for an administrator either.
    std::fs::create_dir_all(svc.plist_path()).unwrap();
    let line = run_verb("status", &mut svc).unwrap();
    assert!(line.starts_with("not known: ") && line.contains(".plist can't be read"), "{line}");
    let e = run_verb("ensure", &mut svc).unwrap_err();
    assert!(e.contains("left as it is") && e.contains("can't be read"), "{e}");
    assert!(s.calls().is_empty(), "nothing was asked or changed: {:?}", s.calls());
}

#[test]
fn a_service_for_another_executable_is_registered_again_and_nothing_is_installed_unasked() {
    let dir = paddock_testkit::private_tempdir().unwrap();
    let s = Script::default();
    let mut old = Service::with(
        "/old/paddock-dyno-agent".into(),
        dir.path().to_path_buf(),
        501,
        Box::new(s.clone()),
        Os::Mac,
    )
    .with_pause(|_| {});
    old.install().unwrap();
    s.answer("print", true, "state = running");
    let mut new = service(Os::Mac, dir.path(), &s);
    assert_eq!(
        new.status(),
        Status::Installed {
            running: true,
            current: false
        }
    );
    assert!(new.ensure().unwrap());
    assert_eq!(
        new.status(),
        Status::Installed {
            running: true,
            current: true
        }
    );
    let empty = paddock_testkit::private_tempdir().unwrap();
    assert!(!service(Os::Mac, empty.path(), &s).ensure().unwrap());
}

/// Both Dynos may start at login on one computer: this one asks for and removes nothing of the other's, whose entries are named here
/// because its code is gone.
#[test]
fn the_start_entries_of_the_installed_dyno_are_never_touched() {
    let dir = paddock_testkit::private_tempdir().unwrap();
    let theirs = dir.path().join("Library/LaunchAgents/net.decryptology.dyno.agent.plist");
    std::fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    std::fs::write(&theirs, "the installed Dyno's").unwrap();
    for (os, ours) in [
        (Os::Mac, "net.decryptology.paddock.dyno.agent"),
        (Os::Windows, "/v Paddock Dyno agent"),
    ] {
        let s = Script::default();
        let mut svc = service(os, dir.path(), &s);
        svc.install().unwrap();
        svc.ensure().unwrap();
        svc.status();
        svc.uninstall().unwrap();
        let calls = s.calls();
        assert!(calls.iter().any(|call| call.contains(ours)), "{calls:?}");
        for call in &calls {
            assert!(!call.contains("net.decryptology.dyno") && !call.contains("/v Dyno"), "{call}");
        }
    }
    assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "the installed Dyno's");
}

#[test]
fn windows_uses_the_per_user_run_key() {
    let dir = paddock_testkit::private_tempdir().unwrap();
    let s = Script::default();
    let mut svc = Service::with(
        r"C:\Dyno\paddock-dyno-agent.exe".into(),
        dir.path().to_path_buf(),
        0,
        Box::new(s.clone()),
        Os::Windows,
    );
    svc.install().unwrap();
    assert!(s.calls()[0].starts_with(r"reg add HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v Paddock Dyno agent"));
    assert!(s.calls()[0].contains(r#""C:\Dyno\paddock-dyno-agent.exe" run"#));
    s.answer(
        "reg query",
        true,
        r#"Paddock Dyno agent REG_SZ "C:\Dyno\paddock-dyno-agent.exe" run"#,
    );
    assert_eq!(
        svc.status(),
        Status::Installed {
            running: true,
            current: true
        }
    );
    s.answers.lock().unwrap().clear();
    s.answer("reg query", false, "");
    assert_eq!(svc.status(), Status::NotInstalled);
    svc.uninstall().unwrap();
}

/// After an update the old job can linger after `bootout`; bootstrapping over it does nothing, so the install waits
/// until launchd has dropped it, and gives up waiting after a bounded time.
#[test]
fn macos_bootstraps_only_after_launchd_dropped_the_old_job_and_the_wait_is_bounded() {
    let dir = paddock_testkit::private_tempdir().unwrap();
    let s = Script::default();
    let waited = Arc::new(Mutex::new(Duration::ZERO));
    let w = waited.clone();
    // launchd reports the old job three more times, then it is gone.
    let lingering = Arc::new(Mutex::new(3u32));
    struct Lingering(Script, Arc<Mutex<u32>>);
    impl Runner for Lingering {
        fn run(&mut self, program: &str, args: &[&str]) -> Result<(bool, String), String> {
            let out = self.0.run(program, args)?;
            if args.first() == Some(&"print") {
                let mut n = self.1.lock().unwrap();
                if *n > 0 {
                    *n -= 1;
                    return Ok((true, "state = spawn scheduled\n".into()));
                }
                return Ok((false, String::new()));
            }
            Ok(out)
        }
    }
    let mut svc = Service::with(
        "/opt/dyno/paddock-dyno-agent".into(),
        dir.path().to_path_buf(),
        501,
        Box::new(Lingering(s.clone(), lingering.clone())),
        Os::Mac,
    )
    .with_pause(move |d| *w.lock().unwrap() += d);
    svc.install().unwrap();
    let calls = s.calls();
    let verbs: Vec<&str> = calls.iter().map(|c| c.split(' ').nth(1).unwrap_or("")).collect();
    assert_eq!(verbs, ["bootout", "print", "print", "print", "print", "bootstrap"], "{calls:?}");
    assert_eq!(*waited.lock().unwrap(), GONE_POLL * 3);

    // A job that never goes away: wait GONE_WAIT, then bootstrap anyway.
    *lingering.lock().unwrap() = u32::MAX;
    *waited.lock().unwrap() = Duration::ZERO;
    svc.install().unwrap();
    assert_eq!(*waited.lock().unwrap(), GONE_WAIT);
    assert!(s.calls().last().unwrap().contains("bootstrap"));
}

#[test]
fn launchd_supervises_the_agent_and_a_windows_run_entry_does_not() {
    // macOS: a bootstrapped launch agent (KeepAlive) is started and restarted by launchd.
    let dir = paddock_testkit::private_tempdir().unwrap();
    let s = Script::default();
    let mut mac = service(Os::Mac, dir.path(), &s);
    assert!(!mac.supervised());
    mac.install().unwrap();
    assert!(mac.supervised());
    mac.uninstall().unwrap();
    assert!(!mac.supervised());

    // Windows: the Run entry starts the agent at the next logon only; nothing restarts it now.
    let dir = paddock_testkit::private_tempdir().unwrap();
    let s = Script::default();
    s.answer("query", true, "Dyno    REG_SZ    \"/opt/dyno/paddock-dyno-agent\" run");
    let mut win = service(Os::Windows, dir.path(), &s);
    assert!(matches!(win.status(), Status::Installed { .. }));
    assert!(!win.supervised());
}

#[test]
fn inside_a_mac_app_bundle_the_service_commands_are_refused_with_the_way_to_manage_it() {
    // conformance: abs-path — a path of another system as text; nothing here asks this system about it
    let inside = Path::new("/Applications/Dyno.app/Contents/MacOS/paddock-dyno-agent");
    let m = refuse_inside_app_bundle(Os::Mac, inside).unwrap_err();
    assert!(m.contains("Login Items") && m.contains("same label"), "{m}");
    assert!(
        m.contains("Dyno's settings, Start at login"),
        "the switch as the settings call it: {m}"
    );
    // The same path on other systems, and a dyno-agent outside a bundle on a Mac, are not refused.
    assert!(refuse_inside_app_bundle(Os::Linux, inside).is_ok());
    // On Linux the unit is the shared manager's: `Service` writes nothing there.
    let dir = paddock_testkit::private_tempdir().unwrap();
    let mut linux = service(Os::Linux, dir.path(), &Script::default());
    assert!(linux.install().is_err() && linux.uninstall().is_err());
    assert_eq!(linux.status(), Status::NotInstalled);
    assert!(!linux.supervised());
    assert!(refuse_inside_app_bundle(Os::Windows, inside).is_ok());
    // conformance: abs-path — a path of another system as text; nothing here asks this system about it
    assert!(refuse_inside_app_bundle(Os::Mac, Path::new("/usr/local/bin/paddock-dyno-agent")).is_ok());
    assert!(
        // conformance: abs-path — a path of another system as text; nothing here asks this system about it
        refuse_inside_app_bundle(Os::Mac, Path::new("/Users/a/.app/paddock-dyno-agent")).is_ok(),
        "a folder named just .app"
    );
    for outside in [
        "/Users/a/tools.app/bin/paddock-dyno-agent",
        "/Users/a/Dyno.app/Contents/Resources/paddock-dyno-agent",
        "/Contents/MacOS/paddock-dyno-agent",
        "/Users/a/X.app/Foo/MacOS/paddock-dyno-agent",
    ] {
        assert!(refuse_inside_app_bundle(Os::Mac, Path::new(outside)).is_ok(), "{outside}");
    }
}

#[test]
fn the_agents_windows_entry_never_shares_the_apps_value_name() {
    assert_ne!(dyno_core::names::LOGIN.agent_value, dyno_core::names::LOGIN.window_value);
    let dir = paddock_testkit::private_tempdir().unwrap();
    let s = Script::default();
    let mut svc = Service::with(
        r"C:\Dyno\paddock-dyno-agent.exe".into(),
        dir.path().to_path_buf(),
        0,
        Box::new(s.clone()),
        Os::Windows,
    );
    // The app's own entry is not the agent's: `ensure` (the app's repair) finds the agent not installed and writes nothing.
    s.answer("/v Paddock Dyno agent", false, "");
    s.answer("/v Paddock Dyno", true, r#"Paddock Dyno REG_SZ C:\Dyno\paddock-dyno.exe --hidden"#);
    assert_eq!(svc.status(), Status::NotInstalled);
    assert!(!svc.ensure().unwrap());
    assert!(
        s.calls().iter().all(|c| !c.contains("reg add") && !c.contains("reg delete")),
        "{:?}",
        s.calls()
    );
}

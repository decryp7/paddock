#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Dyno's wiring of the helper install over the recording fakes: nothing is installed (ER-14).

use super::*;
use paddock_service::privileged::{Assessment, UpdateReason};
use paddock_service::testing::{FakeElevator, FakeFiles, FakeSystem};
use paddock_service::Output;

fn roots() -> Roots {
    install_roots(&RealFolders).unwrap()
}

#[test]
fn the_spec_is_valid_and_carries_the_adrs_hardening() {
    let s = spec();
    assert_eq!(
        (s.label(), s.name(), s.program()),
        ("net.decryptology.paddock.dyno.helper", "PaddockDynoHelper", "paddock-dyno-helper")
    );
    assert_eq!(s.unit_file_name(), "paddock-dyno-helper.service");
    assert_eq!(s.kind(), Kind::SystemService);
    let h = s.hardening().unwrap();
    assert_eq!(h.privileges(), ["SeChangeNotifyPrivilege"]);
    assert!(h.users_start());
    assert_eq!(
        s.windows_start(),
        paddock_service::WindowsStart::Auto,
        "the helper starts with the boot, not a delayed minute or two later"
    );
    let unit = paddock_service::render::systemd_unit(&s, "/usr/lib/paddock-dyno/paddock-dyno-helper", None);
    for key in [
        "ProtectSystem=strict",
        "IPAddressDeny=any",
        "NoNewPrivileges=yes",
        "RestrictAddressFamilies=AF_UNIX AF_NETLINK",
        "StateDirectory=paddock-dyno-helper",
        "RuntimeDirectory=paddock-dyno-helper",
        "LogsDirectory=paddock-dyno-helper\nLogsDirectoryMode=0755",
        "ExecStart=\"/usr/lib/paddock-dyno/paddock-dyno-helper\" \"serve\"",
        "Restart=on-failure",
    ] {
        assert!(unit.contains(key), "{key}\n{unit}");
    }
    assert!(!unit.contains("network-online"), "a helper with no network waits for none");
    let sc = paddock_service::render::sc_commands(&paddock_service::render::scm_config(&s, "C:\\p\\paddock-dyno-helper.exe"));
    assert!(sc
        .iter()
        .any(|c| c[..3] == ["privs", "PaddockDynoHelper", "SeChangeNotifyPrivilege"]));
}

/// Folders the way a machine whose environment was poisoned reports them: the OS's answer is the real one.
struct RealFolders;

impl paddock_service::privileged::KnownFolders for RealFolders {
    fn system_directory(&self) -> std::io::Result<PathBuf> {
        Ok(PathBuf::from("D:\\RealWin\\System32"))
    }
    fn program_files(&self) -> std::io::Result<PathBuf> {
        Ok(PathBuf::from("D:\\Real Program Files"))
    }
    fn program_data(&self) -> std::io::Result<PathBuf> {
        Ok(PathBuf::from("D:\\RealData"))
    }
}

struct NoFolders;

impl paddock_service::privileged::KnownFolders for NoFolders {
    fn system_directory(&self) -> std::io::Result<PathBuf> {
        Err(std::io::Error::other("no answer"))
    }
    fn program_files(&self) -> std::io::Result<PathBuf> {
        Err(std::io::Error::other("no answer"))
    }
    fn program_data(&self) -> std::io::Result<PathBuf> {
        Err(std::io::Error::other("no answer"))
    }
}

#[test]
fn the_folders_come_from_the_os_and_never_from_the_environment() {
    // An elevated process may inherit a user-writable HKCU\Environment; whatever it says must not be used. (The process
    // environment of this test is not even looked at: the folders are a port.)
    let w = windows_roots(&RealFolders);
    assert_eq!(w.program_files, PathBuf::from("D:\\Real Program Files"));
    assert_eq!(w.program_data, PathBuf::from("D:\\RealData"));
    assert_eq!(w.system_root, PathBuf::from("D:\\RealWin"));
    assert_eq!(
        install_roots(&RealFolders).unwrap().program_files,
        PathBuf::from("D:\\Real Program Files")
    );
}

#[test]
fn an_os_that_names_no_folder_stops_the_install_but_not_the_path_lookup() {
    assert!(install_roots(&NoFolders).is_err());
    let w = windows_roots(&NoFolders);
    assert_eq!(w.program_files, PathBuf::from("C:\\Program Files"));
    assert_eq!(w.system_root, PathBuf::from("C:\\Windows"));
}

#[test]
fn every_prompt_is_announced_in_the_words_the_user_will_see() {
    assert!(prompt_notice(Os::MacOs).contains("osascript"));
    assert!(prompt_notice(Os::Windows).contains("paddock-dyno-helper.exe"));
    // On Windows the path of the Linux package is written with that system's strokes. No Windows computer ever shows it.
    let linux = prompt_notice(Os::Linux).replace('\\', "/");
    assert!(linux.contains("/usr/lib/paddock-dyno/paddock-dyno-helper"), "{linux}");
}

#[test]
fn turning_on_and_off_asks_once_through_the_os_prompt() {
    let owner = HelperUser::Uid(501);
    let (log, mut elevator) = (FakeSystem::new(), FakeElevator::new(&FakeSystem::new()));
    let mut sys = log.clone();
    // conformance: abs-path — a path of another system as text; nothing here asks this system about it
    let helper = Path::new("/Applications/Dyno.app/Contents/MacOS/paddock-dyno-helper");
    let only = ProgramHash::of(HELPER_BYTES).to_string();
    let mut files = FakeFiles::new();
    files.put_file(helper, HELPER_BYTES, 501, 0o755);
    install_for(
        Os::MacOs,
        HelperProgram::InTheApp {
            path: helper,
            released: Some(&only),
        },
        &owner,
        HelperAction::TurnOn,
        &mut files,
        &mut sys,
        &mut elevator,
    )
    .unwrap();
    let commands = log.commands();
    assert_eq!(commands.len(), 1);
    assert!(
        commands[0]
            .starts_with(&format!("/usr/bin/osascript -e do shell script \"/usr/bin/env -i PATH=/usr/bin:/bin:/usr/sbin:/sbin '/Applications/Dyno.app/Contents/MacOS/paddock-dyno-helper' 'install' '--for' 'uid:501' '--turn-on' '--sha256' '{only}' 2>&1\"")),
        "{}",
        commands[0]
    );
    assert!(commands[0].ends_with("with administrator privileges"));
    log.clear_calls();
    // conformance: abs-path — a path of another system as text; nothing here asks this system about it
    turn_off(
        Os::Linux,
        HelperProgram::Installed(Path::new("/usr/lib/paddock-dyno/paddock-dyno-helper")),
        &mut files,
        &mut sys,
        &mut elevator,
    )
    .unwrap();
    assert_eq!(log.commands(), ["pkexec /usr/lib/paddock-dyno/paddock-dyno-helper uninstall"]);
    let windows_log = FakeSystem::new();
    let mut elevator = FakeElevator::new(&windows_log);
    let program = HelperProgram::InTheApp {
        path: Path::new("C:\\Dyno\\paddock-dyno-helper.exe"),
        released: None,
    };
    // Only "Turn on" may switch on what the person switched off.
    for (action, flag) in [
        (HelperAction::TurnOn, "--turn-on"),
        (HelperAction::Repair, "--leave"),
        (HelperAction::Update, "--leave"),
    ] {
        windows_log.clear_calls();
        install_for(Os::Windows, program, &owner, action, &mut files, &mut sys, &mut elevator).unwrap();
        let ran = format!("elevated C:\\Dyno\\paddock-dyno-helper.exe install --for uid:501 {flag}");
        assert!(
            windows_log
                .calls()
                .iter()
                .any(|c| matches!(c, paddock_service::testing::Call::Os(s) if *s == ran)),
            "{action:?}: {:?}",
            windows_log.calls()
        );
    }
    elevator.results([Err(paddock_service::RegisterError::Declined)]);
    assert_eq!(
        install_for(
            Os::Windows,
            program,
            &owner,
            HelperAction::Update,
            &mut files,
            &mut sys,
            &mut elevator
        ),
        Err(ElevationError::Declined.into())
    );
}

#[test]
fn only_a_protocol_or_minimum_version_change_asks_the_user() {
    let here = env!("CARGO_PKG_VERSION");
    assert_eq!(assess(None), Assessment::NotInstalled);
    // A helper at the minimum with this build's protocol is ready; it is offered the bundled one only when this build is newer
    // (ER-13: both versions are read from their sources, never typed, so a release bump does not break the test).
    assert_eq!(
        assess(Some((MIN_HELPER_VERSION, HELPER_API))),
        Assessment::Ready {
            newer_available: MIN_HELPER_VERSION != here
        }
    );
    assert_eq!(
        assess(Some((MIN_HELPER_VERSION, HELPER_API + 1))),
        Assessment::UpdateRequired(UpdateReason::Protocol {
            installed: HELPER_API + 1,
            bundled: HELPER_API
        })
    );
    assert!(matches!(
        assess(Some(("1.0.0", HELPER_API))),
        Assessment::UpdateRequired(UpdateReason::BelowMinimum { .. })
    ));
    // A helper at this build's version is current whatever else changed.
    let ready = assess(Some((here, HELPER_API)));
    assert!(matches!(
        ready,
        Assessment::Ready { newer_available: false } | Assessment::UpdateRequired(UpdateReason::BelowMinimum { .. })
    ));
}

fn make_system(sys: &FakeSystem) -> impl Fn() -> Box<dyn System> + '_ {
    move || Box::new(sys.clone())
}

// A Linux install modelled with Linux paths (`/usr/lib/systemd/system/...`): on Windows `Path::join` and `Path::new` spell them with backslashes, which
// the fake system's string keys do not match, and the code under test only ever runs on Linux. Unix hosts run it.
#[cfg(unix)]
#[test]
fn the_helper_installs_and_removes_itself_on_linux_from_the_package() {
    let (sys, mut files) = (FakeSystem::new(), FakeFiles::new());
    files.put_file("/usr/lib/paddock-dyno/paddock-dyno-helper", b"deb", 0, 0o755);
    sys.put_file(
        "/usr/lib/systemd/system/paddock-dyno-helper.service",
        "[Service]\nExecStart=\"/usr/lib/paddock-dyno/paddock-dyno-helper\" \"serve\"\n",
    );
    // A stateful systemd: the unit runs and is enabled until `disable --now`, and again after `enable --now`.
    let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let flag = running.clone();
    sys.on("systemctl is-active", move |_, _| {
        Ok(Output::ok(if flag.load(std::sync::atomic::Ordering::SeqCst) {
            "active\n"
        } else {
            "inactive\n"
        }))
    });
    let flag = running.clone();
    sys.on("systemctl is-enabled", move |_, _| {
        Ok(Output::ok(if flag.load(std::sync::atomic::Ordering::SeqCst) {
            "enabled\n"
        } else {
            "disabled\n"
        }))
    });
    sys.put_process_that_ends(4242);
    // As systemd says it: a unit that runs no process has the number 0.
    let flag = running.clone();
    sys.on("systemctl show -p MainPID", move |_, _| {
        Ok(Output::ok(if flag.load(std::sync::atomic::Ordering::SeqCst) {
            "MainPID=4242\n"
        } else {
            "MainPID=0\n"
        }))
    });
    let flag = running.clone();
    sys.on("systemctl enable --now", move |_, _| {
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(Output::code(0))
    });
    // An update stops the unit and leaves it switched on.
    for stops in ["systemctl disable --now", "systemctl stop"] {
        let flag = running.clone();
        sys.on(stops, move |_, _| {
            flag.store(false, std::sync::atomic::Ordering::SeqCst);
            Ok(Output::code(0))
        });
    }
    let report = install_in_place(
        Os::Linux,
        &roots(),
        Path::new("/usr/lib/paddock-dyno/paddock-dyno-helper"),
        Switch::TurnOn,
        &mut || Ok(()),
        &mut files,
        &mut paddock_service::privileged::trust_fake::windows_machine(|_| paddock_service::privileged::trust_fake::locked()),
        None,
        &make_system(&sys),
    )
    .unwrap();
    assert!(!report.replaced_existing || report.phases.len() >= 3);
    assert!(
        sys.commands()
            .contains(&"systemctl enable --now paddock-dyno-helper.service".to_string()),
        "{:?}",
        sys.commands()
    );
    uninstall_in_place(Os::Linux, &roots(), &mut files, &make_system(&sys)).unwrap();
    assert!(sys
        .commands()
        .contains(&"systemctl disable --now paddock-dyno-helper.service".to_string()));
}

const HELPER_BYTES: &[u8] = b"the helper of this build";
const MAC_SOURCE: &str = "/Applications/Dyno.app/Contents/MacOS/paddock-dyno-helper";
const MAC_COPY: &str = "/Library/PrivilegedHelperTools/net.decryptology.paddock.dyno.helper";

fn mac_install(files: &mut FakeFiles, sys: &FakeSystem, only: Option<ProgramHash>) -> Result<Report, InstallError> {
    install_in_place(
        Os::MacOs,
        &roots(),
        Path::new(MAC_SOURCE),
        Switch::TurnOn,
        &mut || Ok(()),
        files,
        &mut paddock_service::privileged::trust_fake::windows_machine(|_| paddock_service::privileged::trust_fake::locked()),
        only,
        &make_system(sys),
    )
}

fn wrote(files: &FakeFiles) -> bool {
    files.calls().iter().any(|c| c.starts_with("write "))
}

/// Turns the helper on with a launchd that has the job registered and running, or not, as it was told last. The program is copied and runs.
fn mac_turned_on(files: &mut FakeFiles, only: ProgramHash) {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    let sys = FakeSystem::new();
    sys.put_process_that_ends(4242);
    let old = files.facts_of(Path::new(MAC_COPY)).is_some();
    let there = std::sync::Arc::new(AtomicBool::new(old));
    let plist = format!("/Library/LaunchDaemons/{}.plist", HELPER.label);
    if old {
        sys.put_file(&plist, "<plist version=\"1.0\"><dict/></plist>");
    }
    for (verb, now) in [("bootstrap", true), ("bootout", false)] {
        let flag = there.clone();
        sys.on(&format!("/bin/launchctl {verb}"), move |_, _| {
            flag.store(now, SeqCst);
            Ok(Output::code(0))
        });
    }
    let flag = there.clone();
    sys.on("/bin/launchctl print system/", move |_, _| {
        Ok(match flag.load(SeqCst) {
            true => Output::ok(&format!(
                "system/x = {{\n\tstate = running\n\tpid = 4242\n\tprogram = {MAC_COPY}\n\truns = 1\n\tproperties = keepalive | runatload\n}}\n"
            )),
            false => Output::code(113),
        })
    });
    let report = mac_install(files, &sys, Some(only)).unwrap();
    assert_eq!(report.replaced_existing, old);
    assert_eq!(files.content_of(Path::new(MAC_COPY)).as_deref(), Some(HELPER_BYTES));
    assert!(there.load(SeqCst), "the new one runs");
}

#[test]
fn the_helper_refuses_to_install_where_it_is_not_protected() {
    let (sys, mut files) = (FakeSystem::new(), FakeFiles::new());
    files.put_file(MAC_SOURCE, HELPER_BYTES, 501, 0o755);
    files.put_dir("/Library/PrivilegedHelperTools", 501, 0o755);
    let err = mac_install(&mut files, &sys, Some(ProgramHash::of(HELPER_BYTES))).unwrap_err();
    assert!(matches!(&err.cause, Cause::Refused(w) if w.contains("not protected")), "{err}");
    assert!(!sys.commands().iter().any(|c| c.contains("bootstrap")), "nothing was registered");
}

/// Installing it and removing the rest of an old one both start the helper in the app with administrator rights, so both ask first.
#[test]
fn a_changed_helper_in_the_app_is_never_started_with_administrator_rights() {
    let number = ProgramHash::of(HELPER_BYTES).to_string();
    let log = FakeSystem::new();
    let (mut sys, mut elevator) = (log.clone(), FakeElevator::new(&log));
    let mut both = |bytes: &[u8], released: Option<&str>| {
        log.clear_calls();
        let mut files = FakeFiles::new();
        files.put_file(MAC_SOURCE, bytes, 501, 0o755);
        let program = HelperProgram::InTheApp {
            path: Path::new(MAC_SOURCE),
            released,
        };
        let owner = HelperUser::Uid(501);
        let mut ended = Vec::new();
        for action in [HelperAction::TurnOn, HelperAction::Update, HelperAction::Repair] {
            ended.push(install_for(Os::MacOs, program, &owner, action, &mut files, &mut sys, &mut elevator));
        }
        ended.push(turn_off(Os::MacOs, program, &mut files, &mut sys, &mut elevator));
        (ended, log.calls().len())
    };
    for (bytes, released, says) in [
        (&b"another program"[..], Some(number.as_str()), "not the one that came with"),
        (HELPER_BYTES, None, "doesn't know which helper"),
    ] {
        let (ended, calls) = both(bytes, released);
        for (step, ended) in ["turning on", "updating", "repairing", "turning off"].iter().zip(ended) {
            assert!(
                matches!(&ended, Err(StepError::NotStarted(why)) if why.contains(says)),
                "{step} did not ask for the hash of the helper: {ended:?}"
            );
        }
        assert_eq!(calls, 0, "nothing was started");
    }
    assert_eq!(both(HELPER_BYTES, Some(&number)), (vec![Ok(()); 4], 4), "the right one is");
}

/// Both sides ask: Dyno before the person types a password, and the helper with administrator rights on the bytes that it copies.
#[test]
fn a_helper_changed_after_the_build_is_not_installed() {
    let number = ProgramHash::of(HELPER_BYTES).to_string();
    let (sys, mut files) = (FakeSystem::new(), FakeFiles::new());
    files.put_dir("/Library/PrivilegedHelperTools", 0, 0o755);
    files.put_file(MAC_SOURCE, HELPER_BYTES, 501, 0o755);
    let ask = |files: &mut FakeFiles| the_released_helper(Os::MacOs, Some(&number), Path::new(MAC_SOURCE), files);
    let only = ask(&mut files).unwrap().unwrap();
    assert_eq!(only.to_string(), number);

    let mut changed = HELPER_BYTES.to_vec();
    changed[0] ^= 1;
    files.put_file(MAC_SOURCE, &changed, 501, 0o755);
    let why = ask(&mut files).unwrap_err();
    assert!(
        why.contains("not the one that came with") && why.contains("official download"),
        "{why}"
    );
    let err = mac_install(&mut files, &sys, Some(only.clone())).unwrap_err();
    assert!(
        matches!(&err.cause, Cause::Refused(w) if w.contains("not the program") && w.contains("official download")),
        "{err}"
    );
    assert!(!wrote(&files) && !sys.commands().iter().any(|c| c.contains("bootstrap")));

    // The right one is copied by the same two steps.
    files.put_file(MAC_SOURCE, HELPER_BYTES, 501, 0o755);
    mac_turned_on(&mut files, only);
}

#[test]
fn a_build_without_the_number_installs_no_helper() {
    let (sys, mut files) = (FakeSystem::new(), FakeFiles::new());
    files.put_dir("/Library/PrivilegedHelperTools", 0, 0o755);
    files.put_file(MAC_SOURCE, HELPER_BYTES, 501, 0o755);
    for (number, says) in [
        (None, "doesn't know which helper"),
        (Some(""), "is no SHA-256"),
        (Some("abc"), "is no SHA-256"),
    ] {
        let why = the_released_helper(Os::MacOs, number, Path::new(MAC_SOURCE), &mut files).unwrap_err();
        assert!(why.contains(says) && why.contains("official download"), "{why}");
    }
    let err = mac_install(&mut files, &sys, None).unwrap_err();
    assert!(matches!(&err.cause, Cause::Refused(w) if w.contains("official download")), "{err}");
    assert!(!wrote(&files) && sys.commands().is_empty(), "{:?}", sys.commands());
    // The other systems have an installer of their own, which puts the helper into a folder that only administrators can change.
    for os in [Os::Windows, Os::Linux] {
        assert_eq!(the_released_helper(os, None, Path::new("x"), &mut files), Ok(None));
    }
}

#[test]
fn a_helper_that_is_missing_is_not_called_replaced() {
    let number = ProgramHash::of(HELPER_BYTES).to_string();
    let why = the_released_helper(Os::MacOs, Some(&number), Path::new(MAC_SOURCE), &mut FakeFiles::new()).unwrap_err();
    assert!(why.contains("is missing"), "{why}");
}

/// The new helper's own program writes over the old one, which isn't asked for anything.
#[test]
fn an_older_installed_helper_is_replaced() {
    let mut files = FakeFiles::new();
    files.put_dir("/Library/PrivilegedHelperTools", 0, 0o755);
    files.put_file(MAC_COPY, b"the helper of an older Dyno", 0, 0o755);
    files.put_file(MAC_SOURCE, HELPER_BYTES, 501, 0o755);
    mac_turned_on(&mut files, ProgramHash::of(HELPER_BYTES));
}

#[test]
fn the_helper_removes_itself_files_first_and_stops_last() {
    let (sys, mut files) = (FakeSystem::new(), FakeFiles::new());
    let program = "/Library/PrivilegedHelperTools/net.decryptology.paddock.dyno.helper";
    files
        .put_dir("/Library/PrivilegedHelperTools", 0, 0o755)
        .put_file(program, b"x", 0, 0o755);
    let report = uninstall_self_in_place(Os::MacOs, &roots(), &mut files, &make_system(&sys)).unwrap();
    // The program, its folder, the stop and the read-back that the registration is gone (ADR 0054 RC-2).
    assert_eq!(report.phases.len(), 4);
    assert!(files.facts_of(Path::new(program)).is_none());
    let commands = sys.commands();
    assert!(
        commands
            .iter()
            .any(|c| c.starts_with("/bin/launchctl bootout system/net.decryptology.paddock.dyno.helper")),
        "{commands:?}"
    );
}

/// Both Dynos may have their helper on one computer. Turning this one on or off asks for, stops and removes nothing of the other's, whose
/// service, files and folders are named here because its code is gone.
#[test]
fn the_helper_of_the_installed_dyno_is_never_touched() {
    let theirs = |text: &str| {
        let text = text
            .replace("Paddock Dyno", "")
            .replace("PaddockDyno", "")
            .replace("paddock-dyno", "");
        ["net.decryptology.dyno", "DynoHelper", "dyno-helper", "Dyno"]
            .iter()
            .any(|name| text.contains(name))
    };
    assert!(theirs("sc.exe stop DynoHelper") && !theirs("sc.exe stop PaddockDynoHelper"));
    for (os, source, ours) in [
        (
            Os::MacOs,
            "/Volumes/app/paddock-dyno-helper",
            "net.decryptology.paddock.dyno.helper",
        ),
        (
            Os::Linux,
            "/usr/lib/paddock-dyno/paddock-dyno-helper",
            "paddock-dyno-helper.service",
        ),
        (Os::Windows, "C:\\app\\paddock-dyno-helper.exe", "PaddockDynoHelper"),
    ] {
        let sys = FakeSystem::new();
        let mut files = if os == Os::Windows {
            FakeFiles::windows()
        } else {
            FakeFiles::new()
        };
        files.put_file(source, HELPER_BYTES, 0, 0o755);
        // Whether a step works on these stand-ins doesn't matter here, only what it asks for: both go as far as they can.
        let turned_on = install_in_place(
            os,
            &roots(),
            Path::new(source),
            Switch::TurnOn,
            &mut || Ok(()),
            &mut files,
            &mut paddock_service::privileged::trust_fake::windows_machine(|_| paddock_service::privileged::trust_fake::locked()),
            Some(ProgramHash::of(HELPER_BYTES)),
            &make_system(&sys),
        );
        let turned_off = uninstall_in_place(os, &roots(), &mut files, &make_system(&sys));
        let asked: Vec<String> = sys.calls().iter().map(|call| format!("{call:?}")).chain(files.calls()).collect();
        assert!(
            asked.iter().any(|call| call.contains(ours)),
            "{os:?}: {turned_on:?}, {turned_off:?}, {asked:?}"
        );
        for call in asked {
            assert!(!theirs(&call), "{os:?}: {call}");
        }
    }
}

/// The installer for Windows asks for it before every uninstall that finds the service, also after one that was stopped half way.
#[test]
fn a_second_uninstall_finds_nothing_to_do_and_is_no_failure() {
    let (sys, mut files) = (FakeSystem::new(), FakeFiles::new());
    sys.on("sc", |_, _| Ok(Output::code(1060)));
    for _ in 0..2 {
        uninstall_in_place(Os::Windows, &roots(), &mut files, &make_system(&sys)).unwrap();
    }
}

// ---- the Linux package files (ADR 0027 section 1, WP-13): shipped as text, checked here against what the spec says ----

const PACKAGE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../app/src-tauri/linux");

fn package_file(name: &str) -> String {
    std::fs::read_to_string(std::path::Path::new(PACKAGE_DIR).join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// VM check 7538 (Linux, Turn off): `ProtectSystem=strict` leaves `/var/lib` read-only inside the service, so the helper cannot
/// remove its own `StateDirectory=` (rmdir: "Read-only file system"); the empty folder stayed after Turn off. A plain
/// `ExecStopPost=-+rmdir` does not work either (probe on the guest: "Device or resource busy", the service's bind mount of the
/// folder is still in the host's mount table during the stop). A transient unit ordered `After=` the service runs once the stop
/// is over and the mount is gone (probe: folder removed). It
/// - uses `rmdir --ignore-fail-on-non-empty`, so a normal stop (log and tools left) is not a failed unit every time;
/// - has `DefaultDependencies=no`, so it does not conflict with `shutdown.target` when the stop is part of a shutdown;
/// - first asks `systemctl is-active`, so after a `systemctl restart` (it is ordered after the restart job) it leaves the
///   folder of the service that is running again alone.
#[test]
fn the_unit_has_the_empty_state_folder_removed_by_a_unit_that_runs_after_the_stop() {
    let unit = paddock_service::render::systemd_unit(&spec(), "/usr/lib/paddock-dyno/paddock-dyno-helper", None);
    let line = unit
        .lines()
        .find(|l| l.starts_with("ExecStopPost="))
        .unwrap_or_else(|| panic!("no ExecStopPost: {unit}"));
    assert_eq!(
        line,
        "ExecStopPost=-+/usr/bin/systemd-run --quiet --no-block --collect --property=DefaultDependencies=no \
         --property=After=paddock-dyno-helper.service /bin/sh -c '/usr/bin/systemctl is-active --quiet paddock-dyno-helper.service || \
         exec /usr/bin/rmdir --ignore-fail-on-non-empty /var/lib/paddock-dyno-helper /var/log/paddock-dyno-helper'",
        "{unit}"
    );
}

#[test]
fn the_shipped_unit_is_exactly_what_the_spec_renders_and_is_not_enabled_by_the_package() {
    let rendered = paddock_service::render::systemd_unit(&spec(), "/usr/lib/paddock-dyno/paddock-dyno-helper", None);
    if std::env::var_os("DYNO_UPDATE_PACKAGE_UNIT").is_some() {
        std::fs::write(std::path::Path::new(PACKAGE_DIR).join("paddock-dyno-helper.service"), &rendered).unwrap();
    }
    assert_eq!(
        package_file("paddock-dyno-helper.service"),
        rendered,
        "run with DYNO_UPDATE_PACKAGE_UNIT=1 to regenerate the unit from the spec"
    );
    // Shipped disabled: the package never enables it (the user's click does, through `dyno-helper install`).
    for script in ["postinst", "prerm", "postrm"] {
        assert!(
            !package_file(script).contains("systemctl enable") && !package_file(script).contains("enable --now"),
            "{script} must not enable the helper"
        );
    }
}

#[test]
fn the_polkit_rule_allows_starting_the_helpers_unit_from_a_local_active_session_and_nothing_else() {
    let rule = package_file("50-paddock-dyno-helper.rules");
    let code: String = rule
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    for must in [
        r#"action.id == "org.freedesktop.systemd1.manage-units""#,
        r#"action.lookup("unit") == "paddock-dyno-helper.service""#,
        r#"action.lookup("verb") == "start""#,
        "subject.local && subject.active",
        "polkit.Result.YES",
    ] {
        assert!(code.contains(must), "{must}\n{code}");
    }
    assert_eq!(code.matches("polkit.addRule").count(), 1);
    assert_eq!(code.matches("polkit.Result.").count(), 1, "one outcome, and it is the narrow one");
    assert!(!code.contains("Result.YES;\n  }\n  return"), "no fall-through grant");
}

#[test]
fn the_maintainer_scripts_are_posix_sh_skip_without_systemd_and_touch_only_the_helpers_own_things() {
    for script in ["postinst", "prerm", "postrm"] {
        let text = package_file(script);
        // conformance: stand-in — the shipped maintainer scripts are the product under test: their shebang is what is asserted
        assert!(text.starts_with("#!/bin/sh\n"), "{script}");
        assert!(text.contains("\nset -e\n"), "{script}");
        assert!(text.contains("/run/systemd/system"), "{script} skips where systemd is not running");
        assert!(text.trim_end().ends_with("exit 0"), "{script} succeeds");
        assert!(!text.contains("bash") && !text.contains("[["), "{script} is POSIX sh");
        for line in text.lines().filter(|l| l.contains("systemctl")) {
            assert!(
                line.contains("paddock-dyno-helper.service") || line.contains("daemon-reload"),
                "{script}: {line}"
            );
        }
    }
    let prerm = package_file("prerm");
    assert!(prerm.contains("remove | deconfigure)") && prerm.contains("disable --now paddock-dyno-helper.service"));
    assert!(prerm.contains("upgrade)") && prerm.contains("stop paddock-dyno-helper.service"));
    let postrm = package_file("postrm");
    assert!(
        postrm.contains("purge)")
            && postrm.contains("rm -r /var/lib/paddock-dyno-helper")
            && postrm.contains("rm -r /var/log/paddock-dyno-helper")
    );
    assert_eq!(
        postrm.matches("rm ").count(),
        2,
        "two removals, each of one fixed path (the state and the logs folder), only on purge"
    );
    let postinst = package_file("postinst");
    assert!(
        postinst.contains("systemctl restart paddock-dyno-helper.service") && !postinst.contains("systemctl try-restart"),
        "an upgrade starts it again (prerm stopped it) only when it is enabled"
    );
}

/// Runs the package's maintainer `script` with `args` the way dpkg would on a systemd machine, but over a fake `systemctl` first on
/// PATH that records its arguments and answers `is-enabled` as `enabled` says (ER-14: the real systemctl is never called). The only
/// change to the shipped script is where it looks for a running systemd (`/run/systemd/system`, here a folder of the test's).
/// Returns every systemctl call made in `tmp` so far, one per line.
#[cfg(unix)]
#[expect(
    clippy::disallowed_methods,
    reason = "the test runs the shipped sh script itself; it exits on its own over the fake systemctl"
)]
fn run_maintainer_script(tmp: &std::path::Path, script: &str, args: &[&str], enabled: bool) -> Vec<String> {
    let bin = tmp.join("bin");
    let systemd = tmp.join("run-systemd");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&systemd).unwrap();
    let calls = tmp.join("calls");
    let log = calls.display().to_string();
    paddock_testkit::StandIn::new(&bin, "systemctl")
        .answers(paddock_testkit::Actions::new().appends_with(&log, "{args}\n"))
        .when_args(
            &["is-enabled"],
            paddock_testkit::Actions::new()
                .appends_with(&log, "{args}\n")
                .exit(if enabled { 0 } else { 1 }),
        )
        .install()
        .unwrap();
    let text = package_file(script);
    assert!(text.contains("/run/systemd/system"), "{script} looks for a running systemd");
    let copy = tmp.join(script);
    std::fs::write(&copy, text.replace("/run/systemd/system", &systemd.display().to_string())).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let out = std::process::Command::new("/bin/sh")
        .arg(&copy)
        .args(args)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{script} {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::read_to_string(&calls)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// VM round on the 1.1.0 release candidate (Linux): after a .deb upgrade the helper stayed stopped. `prerm upgrade` stops it and
/// `postinst configure` asked for `try-restart`, which does nothing to a stopped unit, so every upgrade turned the helper off for a
/// user who had turned it on. The upgrade runs both scripts in dpkg's order: an enabled helper runs again, a disabled one is not
/// started.
#[cfg(unix)]
#[test]
fn a_deb_upgrade_starts_the_helper_again_only_when_the_user_turned_it_on() {
    for enabled in [true, false] {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        run_maintainer_script(tmp.path(), "prerm", &["upgrade", "1.0.0"], enabled);
        let calls = run_maintainer_script(tmp.path(), "postinst", &["configure", "1.0.0"], enabled);
        let started: Vec<&String> = calls
            .iter()
            .filter(|c| ["start", "restart", "try-restart", "reload-or-restart", "enable"].contains(&c.split(' ').next().unwrap_or("")))
            .collect();
        if enabled {
            let stop = calls.iter().position(|c| c == "stop paddock-dyno-helper.service");
            let restart = calls.iter().position(|c| c == "restart paddock-dyno-helper.service");
            assert!(
                matches!((stop, restart), (Some(s), Some(r)) if s < r),
                "an enabled helper was stopped by the upgrade and not started again: {calls:?}"
            );
            assert_eq!(started.len(), 1, "one restart and nothing else: {calls:?}");
        } else {
            assert!(started.is_empty(), "a helper the user did not turn on was started: {calls:?}");
        }
    }
}

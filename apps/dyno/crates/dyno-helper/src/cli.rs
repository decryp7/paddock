//! The commands of the `dyno-helper` program, parsed once at the edge.
//!
//! - `serve`: the daemon (launchd and systemd run it; a person can run it in a terminal for debugging).
//! - `service`: the daemon under the Windows Service Control Manager.
//! - `install --for <uid:N|sid:S-1-…> --turn-on|--leave [--sha256 <n>]`: the elevated installer Dyno starts after the user clicked. `--turn-on`
//!   switches the helper on; `--leave` (an update, a repair) leaves it as the person set it and installs nothing where none is installed. On macOS
//!   Dyno names the SHA-256 of the one helper that it was built with.
//! - `refresh`: the installer's step after an update (family ADR 0053, Dyno ADR 0027 H1): when the helper is installed and older
//!   than this program, install this program in its place, keeping the recorded owner, the policy, the data and whether it is switched on.
//! - `uninstall`: removes the helper (elevated, for when the daemon cannot be asked).

use dyno_core::helper_wire::HelperUser;
use dyno_core::names::HELPER;
use dyno_helper_service::{LEAVE_FLAG, OWNER_FLAG, SHA256_FLAG, TURN_ON_FLAG};
use paddock_service::privileged::ProgramHash;
use paddock_service::Switch;

/// What the program was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Run the daemon.
    Serve,
    /// Run the daemon as a Windows service.
    Service,
    /// Install for one user.
    Install {
        /// The account that turned the helper on (its owner).
        owner: HelperUser,
        /// Whether to switch it on.
        switch: Switch,
        /// The one program that may be installed. macOS needs it.
        only: Option<ProgramHash>,
    },
    /// Replace an installed, older helper by this program (after an update); does nothing when none is installed.
    Refresh,
    /// Remove the helper.
    Uninstall,
    /// Print the version.
    Version,
    /// Check that this build can run (`paddock-bundle` starts it from the finished package).
    SelfTest,
}

const USAGE: &str = "serve | service | install --for <uid:N|sid:S-1-…> --turn-on|--leave [--sha256 <64 hex digits>] | refresh | uninstall | --self-test | --version";

fn usage() -> String {
    format!("usage: {} {USAGE}", HELPER.program)
}

/// Parses the arguments after the program name.
pub fn parse(args: &[String]) -> Result<Command, String> {
    let mut it = args.iter().map(String::as_str);
    match it.next() {
        Some("serve") if it.next().is_none() => Ok(Command::Serve),
        Some("service" | "--service") if it.next().is_none() => Ok(Command::Service),
        Some("refresh") if it.next().is_none() => Ok(Command::Refresh),
        Some("uninstall") if it.next().is_none() => Ok(Command::Uninstall),
        Some("--version" | "version") if it.next().is_none() => Ok(Command::Version),
        Some("--self-test") if it.next().is_none() => Ok(Command::SelfTest),
        Some("install") => match it.collect::<Vec<_>>().as_slice() {
            [OWNER_FLAG, owner, how @ (TURN_ON_FLAG | LEAVE_FLAG), rest @ ..] => Ok(Command::Install {
                owner: HelperUser::parse(owner)?,
                switch: if *how == TURN_ON_FLAG { Switch::TurnOn } else { Switch::Leave },
                only: match rest {
                    [] => None,
                    [SHA256_FLAG, sha256] => Some(sha256.parse().map_err(|why| format!("What stands behind {SHA256_FLAG} {why}. {}", usage()))?),
                    _ => return Err(usage()),
                },
            }),
            _ => Err(format!(
                "install needs --for <owner> and then --turn-on (switch the helper on) or --leave (leave it as it is). Quit Dyno, open it again and try once more. {}",
                usage()
            )),
        },
        _ => Err(usage()),
    }
}

fn report(done: &str, r: &paddock_service::privileged::Report) {
    for p in &r.phases {
        println!("{done}: {:?} ({} ms) {}", p.phase, p.ms, p.detail);
    }
    if r.stays_off {
        println!("{done}: done. The helper is still switched off.");
    }
}

/// The service and the program are gone, so the removal is done. What is left of the data is said here and in the OS log.
fn removed(done: &crate::setup::Removed, note: &dyn Fn(&str)) {
    report("uninstall", &done.report);
    for what in &done.stays {
        println!("uninstall: {what}");
        note(what);
    }
}

/// What the helper adds to its self-test: nothing is installed, started or changed. It checks that the program can hash itself, and that
/// its paths, configuration, policy and log formats work.
///
/// # Errors
/// What does not work, in words.
pub fn self_test() -> Result<(), String> {
    use dyno_core::helper_wire::HelperUser;
    use paddock_service::privileged::{ProtectedFiles, RealFiles};
    let exe = std::env::current_exe().map_err(|e| format!("own path: {e}"))?;
    RealFiles.sha256(&exe).map_err(|e| format!("cannot read itself: {e}"))?;
    let paths = crate::elevate::helper_paths();
    if paths.endpoint.is_empty() || paths.config.as_os_str().is_empty() {
        return Err("the helper's places are empty".into());
    }
    let config = crate::config::HelperConfig::new(HelperUser::Uid(1), crate::VERSION);
    if crate::config::HelperConfig::parse(&config.to_text()).as_ref() != Ok(&config) {
        return Err("the configuration does not survive a round trip".into());
    }
    crate::policy::parse("others = \"total\"").map_err(|e| format!("policy: {e}"))?;
    Ok(())
}

/// Runs the daemon under `paddock_service::service_main` (the OS log from the first line, the exit code that names a
/// refusal, a panic caught at the boundary) and returns the process exit status.
fn serve(hosting: paddock_service::Hosting) -> i32 {
    let paths = crate::elevate::helper_paths();
    let result = paddock_service::service_main(&dyno_helper_service::spec(), hosting, move |context| {
        let early = context.early_sink();
        crate::serve::serve_with(&paths, context.stop, Some(early))
    });
    exit_status_of(result)
}

/// The process exit status of a finished service run: the body's code as a Unix status (0 stays 0), or 1 when the service
/// manager could not be reached (the reason is in the OS log and on standard error).
fn exit_status_of(result: Result<u32, paddock_service::ServiceMainError>) -> i32 {
    match result {
        Ok(code) => paddock_service::service_main::exit_status(code),
        Err(e) => {
            eprintln!("{}: {e}", HELPER.program);
            1
        }
    }
}

/// The exit code of `refresh`: 0 done (or no helper is installed), 1 failed, 3 refused (the data folder is not protected), 4 nobody knows
/// whose helper it is (its service is there without a configuration). The installer notes any other than 0 in `setup.log`.
pub fn refresh_exit(result: &Result<paddock_service::privileged::Report, crate::setup::RefreshError>) -> i32 {
    match result {
        Ok(_) => 0,
        Err(crate::setup::RefreshError::Failed(_)) => 1,
        Err(crate::setup::RefreshError::Refused(_)) => 3,
        Err(crate::setup::RefreshError::NobodyRecorded(_)) => 4,
    }
}

/// Parses `args`, runs the command and returns the process exit code (0 done, 1 failed, 2 usage; `refresh` has more: [`refresh_exit`]).
pub fn main(args: &[String]) -> i32 {
    match parse(args) {
        Ok(command) => run(command),
        Err(usage) => ended(Err(usage), 2, &crate::setup::log_failure),
    }
}

/// The exit code of a command, `failed` for an error, which goes to standard error and through `note` to the OS log.
fn ended(result: Result<(), String>, failed: i32, note: &dyn Fn(&str)) -> i32 {
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{}: {e}", HELPER.program);
            note(&e);
            failed
        }
    }
}

/// [`ended`] for `refresh`: standard output is what the installer's details capture.
fn refreshed(result: &Result<paddock_service::privileged::Report, crate::setup::RefreshError>, note: &dyn Fn(&str)) -> i32 {
    match result {
        Ok(r) => report("refresh", r),
        Err(e) => {
            println!("{}: {e}", HELPER.program);
            note(&e.to_string());
        }
    }
    refresh_exit(result)
}

/// Runs `command`; see [`main`] for what it returns.
pub fn run(command: Command) -> i32 {
    let result = match command {
        Command::Version => {
            println!("{} {}", HELPER.program, crate::VERSION);
            Ok(())
        }
        Command::SelfTest => {
            let checks = [paddock_proc::self_test::Check::new("helper", self_test)];
            return paddock_proc::self_test::run(HELPER.program, crate::VERSION, &checks, &mut std::io::stdout());
        }
        Command::Serve => return serve(paddock_service::Hosting::Foreground),
        Command::Service => return serve(paddock_service::Hosting::ServiceManager),
        Command::Install { owner, switch, only } => crate::setup::install(owner, switch, only).map(|r| report("install", &r)),
        Command::Refresh => return refreshed(&crate::setup::refresh(), &crate::setup::log_failure),
        Command::Uninstall => crate::setup::uninstall().map(|r| removed(&r, &crate::setup::log_failure)),
    };
    ended(result, 1, &crate::setup::log_failure)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    /// Windows shows nobody what an elevated program prints: every failure is noted for the event log.
    #[test]
    fn every_failure_is_noted_once() {
        use crate::setup::RefreshError;
        let noted = std::cell::RefCell::new(Vec::new());
        let note = |why: &str| noted.borrow_mut().push(why.to_string());
        assert_eq!(ended(Ok(()), 1, &note), 0);
        assert_eq!(refreshed(&Ok(Default::default()), &note), 0);
        assert_eq!(noted.borrow().len(), 0);
        assert_eq!(ended(Err("the disk is full".into()), 1, &note), 1);
        assert_eq!(ended(Err("which one?".into()), 2, &note), 2);
        assert_eq!(refreshed(&Err(RefreshError::Failed("no rights".into())), &note), 1);
        assert_eq!(refreshed(&Err(RefreshError::Refused("open".into())), &note), 3);
        assert_eq!(refreshed(&Err(RefreshError::NobodyRecorded("no file".into())), &note), 4);
        let done = crate::setup::Removed {
            report: Default::default(),
            stays: vec!["the folder stays".into()],
        };
        removed(&done, &note);
        let noted = noted.into_inner();
        assert_eq!(noted[..3], ["the disk is full", "which one?", "no rights"]);
        assert!(noted[3].contains("open") && noted[4].contains("no file"), "{noted:?}");
        assert_eq!(noted[5..], ["the folder stays"]);
    }

    #[test]
    fn the_commands_parse() {
        assert_eq!(parse(&args(&["serve"])), Ok(Command::Serve));
        assert_eq!(parse(&args(&["service"])), Ok(Command::Service));
        // The SCM starts the service with the verb paddock-service gives every background program.
        assert_eq!(parse(&args(&["--service"])), Ok(Command::Service));
        assert_eq!(parse(&args(&["uninstall"])), Ok(Command::Uninstall));
        assert_eq!(parse(&args(&["--version"])), Ok(Command::Version));
        assert_eq!(parse(&args(&["--self-test"])), Ok(Command::SelfTest));
        assert_eq!(
            parse(&args(&["install", "--for", "uid:501", "--turn-on"])),
            Ok(Command::Install {
                owner: HelperUser::Uid(501),
                switch: Switch::TurnOn,
                only: None
            })
        );
        assert_eq!(
            parse(&args(&["install", "--for", "sid:S-1-5-21-1", "--leave"])),
            Ok(Command::Install {
                owner: HelperUser::Sid("S-1-5-21-1".into()),
                switch: Switch::Leave,
                only: None
            })
        );
        let sha256 = "0123456789abcdef".repeat(4);
        let with = |more: &[&str]| parse(&args(&[&["install", "--for", "uid:501", "--turn-on"], more].concat()));
        assert!(matches!(with(&["--sha256", &sha256]), Ok(Command::Install { only: Some(it), .. }) if it.to_string() == sha256));
        for wrong in [
            &["--sha256"][..],
            &["--sha256", "abc"],
            &["--sha256", &sha256, "x"],
            &["x", &sha256],
        ] {
            assert!(with(wrong).is_err(), "{wrong:?}");
        }
        assert_eq!(parse(&args(&["refresh"])), Ok(Command::Refresh));
        assert!(
            parse(&args(&["refresh", "--for", "uid:1"])).is_err(),
            "the owner is the recorded one, never an argument"
        );
    }

    #[test]
    fn a_finished_service_run_exits_with_its_code_and_a_missing_manager_exits_with_one() {
        use paddock_service::ServiceMainError;
        assert_eq!(exit_status_of(Ok(0)), 0);
        assert_eq!(exit_status_of(Ok(3)), 3);
        assert_eq!(exit_status_of(Ok(256)), 1, "never reads as success");
        assert_eq!(exit_status_of(Err(ServiceMainError::NotStartedByManager("x".into()))), 1);
    }

    #[cfg(not(windows))]
    #[test]
    fn the_service_command_is_refused_off_windows_with_the_way_out() {
        // The refusal is the shared entry point's: the body never runs and the process exits 1.
        assert_eq!(run(Command::Service), 1);
    }

    #[test]
    fn the_self_test_passes_without_touching_anything() {
        self_test().unwrap();
        assert_eq!(run(Command::SelfTest), 0);
        assert_eq!(run(Command::Version), 0);
    }

    #[test]
    fn anything_else_is_a_usage_error_that_says_how_to_call_it() {
        assert!(parse(&args(&[])).unwrap_err().contains("usage: paddock-dyno-helper"));
        for bad in [
            vec![],
            vec!["serve", "now"],
            vec!["install"],
            vec!["install", "--for"],
            vec!["install", "--for", "root"],
            // Nobody guesses whether the helper is to be switched on.
            vec!["install", "--for", "uid:1"],
            vec!["install", "--for", "uid:1", "--turn-on", "--leave"],
            vec!["install", "--turn-on", "--for", "uid:1"],
            vec!["install", "--for", "uid:1", "--for", "uid:2"],
            vec!["install", "--user", "uid:1"],
            vec!["rm", "-rf"],
        ] {
            let e = parse(&args(&bad)).unwrap_err();
            assert!(!e.is_empty(), "{bad:?}");
        }
        let e = parse(&args(&["install", "--for", "uid:1"])).unwrap_err();
        assert!(e.contains("--turn-on") && e.contains("--leave"), "{e}");
        assert!(e.contains("Quit Dyno, open it again"), "{e}");
    }
}

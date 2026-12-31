//! Every name under which something of Dyno stands on a computer: folders, services, programs, entries. The Dyno that was
//! installed before this one has other names, and no other place
//! writes one down. The two meet in one name only: the command for a terminal is `dyno` in both, as the user decided (31 December 2026).
//! On Debian and Ubuntu both packages own `/usr/bin/dyno`, so the earlier Dyno has to be removed there first.

/// The name that people read. It is the folder's name on macOS and Windows, and passwords are kept under it.
pub const NAME: &str = "Paddock Dyno";
/// The id that the system knows the app by.
pub const ID: &str = "net.decryptology.paddock.dyno";
/// The short name: the folders on Linux, the log files.
pub const SHORT: &str = "paddock-dyno";
/// The folder of the programs on Linux, as the package installs them.
pub const LINUX_FOLDER: &str = "/usr/lib/paddock-dyno";
/// The window's program.
pub const WINDOW: &str = "paddock-dyno";
/// The agent's program.
pub const AGENT: &str = "paddock-dyno-agent";
/// The launchd job that the window loads for its own agent.
pub const AGENT_JOB: &str = "net.decryptology.paddock.dyno.agent.ondemand";
/// The variable from which `dyno mcp` takes its key. On a command line other programs could read it.
pub const MCP_KEY_VARIABLE: &str = "DYNO_MCP_KEY";
/// The variable that names another folder for the agent.
pub const DATA_VARIABLE: &str = "PADDOCK_DYNO_DATA_DIR";

/// Whether `seen` is `program` as a system shows it that keeps only the first `kept` characters of a name.
pub fn is_cut(program: &str, seen: &str, kept: usize) -> bool {
    seen.len() == kept && program.len() > kept && program.get(..kept).is_some_and(|start| start.eq_ignore_ascii_case(seen))
}

/// `program` as Windows names its file, on every system.
pub fn file_name_on_windows(program: &str) -> String {
    format!("{program}.exe")
}

/// Linux cuts a process's name after this many characters (`TASK_COMM_LEN`, `man 5 proc`).
const LINUX_NAME: usize = 15;

/// Whether `program` (a file's name, with or without `.exe`, or a process's name as Linux cuts it) is one of Dyno's own.
pub fn is_own_program(program: &str) -> bool {
    let program = program.to_ascii_lowercase();
    let program = program.strip_suffix(".exe").unwrap_or(&program);
    programs().any(|own| own == program || is_cut(own, program, LINUX_NAME))
}

/// Every program that Dyno runs. On macOS the installed helper has its label as its file's name.
pub fn programs() -> impl Iterator<Item = &'static str> {
    [WINDOW, AGENT, COMMAND, HELPER.program, HELPER.label].into_iter().chain(BENCHMARKS)
}

/// The agent's folder below each of the app's own.
pub const AGENT_FOLDER: &str = "agent";
/// The command for a terminal.
pub const COMMAND: &str = "dyno";
/// The programs that measure for a benchmark: everything but graphics, and graphics.
pub const BENCHMARKS: [&str; 2] = ["paddock-dyno-bench", "paddock-dyno-bench-gpu"];
/// What a benchmark's folder begins with. The number of the run follows, so that no two runs meet in one. An agent removes only the
/// folders that stand in its own record.
pub const BENCHMARK_FOLDER: &str = ".paddock-dyno-bench-";
/// What a benchmark's systemd unit begins with. An agent stops only the units that stand in its own record.
pub const BENCHMARK_UNIT: &str = "paddock-dyno-bench-";
/// How Dyno names itself to a server.
pub const USER_AGENT: &str = "Paddock-Dyno";

/// `program` as this system names its file.
pub fn file_name(program: &str) -> String {
    format!("{program}{}", std::env::consts::EXE_SUFFIX)
}

/// What a start at login is registered under.
#[derive(Debug, PartialEq, Eq)]
pub struct LoginNames {
    /// The agent's launchd service. Its record of what was registered carries the name on every system.
    pub service: &'static str,
    /// The agent's systemd user unit, without `.service`.
    pub unit: &'static str,
    /// The agent's value under Windows' Run key.
    pub agent_value: &'static str,
    /// The window's value under Windows' Run key.
    pub window_value: &'static str,
}

/// How Dyno starts at login.
pub const LOGIN: LoginNames = LoginNames {
    service: "net.decryptology.paddock.dyno.agent",
    unit: "paddock-dyno-agent",
    agent_value: "Paddock Dyno agent",
    window_value: "Paddock Dyno",
};

/// The names of the privileged helper.
#[derive(Debug, PartialEq, Eq)]
pub struct HelperNames {
    /// The launchd label: also the name of the protected program and of the plist on macOS, and of the pipe on Windows.
    pub label: &'static str,
    /// The Windows service.
    pub service: &'static str,
    /// What people read in a list of services.
    pub display: &'static str,
    /// The program's file without `.exe`; on Linux also the systemd unit and its folders.
    pub program: &'static str,
    /// The folder under Program Files (Windows).
    pub program_folder: &'static str,
    /// The folder above the helper's own `Helper` (macOS: `/Library/Application Support`, Windows: ProgramData).
    pub folder: &'static str,
    /// The folder in `/etc` with the policy that an administrator edits (macOS and Linux).
    pub policy_folder: &'static str,
    /// What the owner text of a wake that Dyno planned begins with (macOS).
    pub wake_owner: &'static str,
    /// What the timer of a wake that Dyno planned begins with (Linux).
    pub wake_unit: &'static str,
}

impl HelperNames {
    /// The program's file as a package installs it on Linux.
    pub fn linux_program(&self) -> std::path::PathBuf {
        crate::helper_paths::join_unix(std::path::Path::new(LINUX_FOLDER), self.program)
    }
}

/// The helper that Dyno installs.
pub const HELPER: HelperNames = HelperNames {
    label: "net.decryptology.paddock.dyno.helper",
    service: "PaddockDynoHelper",
    display: "Paddock Dyno helper",
    program: "paddock-dyno-helper",
    program_folder: "Paddock Dyno Helper",
    folder: "Paddock Dyno",
    policy_folder: "paddock-dyno",
    wake_owner: "net.decryptology.paddock.dyno.wake.",
    wake_unit: "paddock-dyno-wake-",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_own_programs_are_known_by_their_whole_name_on_every_system() {
        for own in [
            "dyno",
            "paddock-dyno",
            "Paddock-Dyno-Agent.exe",
            "paddock-dyno-bench",
            "paddock-dyno-bench-gpu.exe",
            "paddock-dyno-helper",
            "net.decryptology.paddock.dyno.helper",
            // As Linux cuts them.
            "paddock-dyno-ag",
            "paddock-dyno-he",
        ] {
            assert!(is_own_program(own), "{own}");
        }
        for foreign in [
            "",
            ".exe",
            "dynamo",
            "paddock-dyno-",
            "paddock-dyno-a",
            "paddock-dyno-pr",
            "paddock-dyno-agent-2",
            "my-paddock-dyno",
            "dyno-agent",
            // The installed Dyno's helper.
            "net.decryptology.dyno.helper",
        ] {
            assert!(!is_own_program(foreign), "{foreign}");
        }
    }

    /// Everything that the system keeps one of. What the installed Dyno has is written down here, because its code is gone.
    #[test]
    fn no_name_that_the_system_keeps_once_is_the_installed_dynos() {
        let ours = [
            NAME,
            ID,
            SHORT,
            WINDOW,
            AGENT,
            AGENT_JOB,
            DATA_VARIABLE,
            LOGIN.service,
            LOGIN.unit,
            LOGIN.agent_value,
            LOGIN.window_value,
            HELPER.label,
            HELPER.service,
            HELPER.program,
            HELPER.program_folder,
            HELPER.folder,
            HELPER.policy_folder,
        ];
        for installed in [
            "Dyno",
            "net.decryptology.dyno",
            "dyno-app",
            "dyno-agent",
            "net.decryptology.dyno.agent.ondemand",
            "DYNO_DATA_DIR",
            "net.decryptology.dyno.agent",
            "Dyno agent",
            "net.decryptology.dyno.helper",
            "DynoHelper",
            "dyno-helper",
            "Dyno Helper",
            "dyno",
        ] {
            assert!(
                !ours.iter().any(|name| name.eq_ignore_ascii_case(installed)),
                "both have {installed}"
            );
        }
    }

    /// Wakes, folders and units are found by how their name begins, so no beginning may be the beginning of another Dyno's.
    #[test]
    fn what_is_found_by_its_beginning_is_never_the_installed_dynos() {
        for (ours, theirs) in [
            (HELPER.wake_owner, "net.decryptology.dyno."),
            (HELPER.wake_unit, "dyno-wake-"),
            (BENCHMARK_FOLDER, ".dyno-bench-"),
            (BENCHMARK_UNIT, "dyno-bench-"),
        ] {
            assert!(!ours.starts_with(theirs) && !theirs.starts_with(ours), "{ours}");
        }
        // A wake's owner isn't mistaken for the label of a service either.
        assert!(!HELPER.label.starts_with(HELPER.wake_owner) && !LOGIN.service.starts_with(HELPER.wake_owner));
    }
}

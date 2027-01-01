//! Every name under which something of Dyno stands on a computer: folders, services, programs, entries. No other place writes one down.

/// The name that people read. It is the folder's name on macOS and Windows, and passwords are kept under it.
pub const NAME: &str = "Dyno";
/// The id that the system knows the app by.
pub const ID: &str = "net.decryptology.dyno";
/// The short name: the folders on Linux, the log files.
pub const SHORT: &str = "dyno";
/// The folder of the programs on Linux, as the package installs them.
pub const LINUX_FOLDER: &str = "/usr/lib/dyno";
/// The window's program.
pub const WINDOW: &str = "dyno-app";
/// The agent's program.
pub const AGENT: &str = "dyno-agent";
/// The launchd job that the window loads for its own agent.
pub const AGENT_JOB: &str = "net.decryptology.dyno.agent.ondemand";
/// The variable from which `dyno mcp` takes its key. On a command line other programs could read it.
pub const MCP_KEY_VARIABLE: &str = "DYNO_MCP_KEY";
/// The variable that names another folder for the agent.
pub const DATA_VARIABLE: &str = "DYNO_DATA_DIR";

/// Whether `seen` is `program` as a system shows it that keeps only the first `kept` characters of a name.
pub fn is_cut(program: &str, seen: &str, kept: usize) -> bool {
    seen.len() == kept && program.len() > kept && program.get(..kept).is_some_and(|start| start.eq_ignore_ascii_case(seen))
}

/// `program` as Windows names its file, on every system.
pub fn file_name_on_windows(program: &str) -> String {
    format!("{program}.exe")
}

/// Whether `program` (a file's name, with or without `.exe`, or a process's name) is one of Dyno's own.
pub fn is_own_program(program: &str) -> bool {
    let program = program.to_ascii_lowercase();
    let program = program.strip_suffix(".exe").unwrap_or(&program);
    programs().any(|own| own == program)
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
pub const BENCHMARKS: [&str; 2] = ["dyno-bench", "dyno-bench-graphics"];
/// What a benchmark's folder begins with. The number of the run follows, so that no two runs meet in one. An agent removes only the
/// folders that stand in its own record.
pub const BENCHMARK_FOLDER: &str = ".dyno-bench-";
/// What a benchmark's systemd unit begins with. An agent stops only the units that stand in its own record.
pub const BENCHMARK_UNIT: &str = "dyno-bench-";
/// How Dyno names itself to a server.
pub const USER_AGENT: &str = "Dyno";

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
    service: "net.decryptology.dyno.agent",
    unit: "dyno-agent",
    agent_value: "Dyno agent",
    window_value: "Dyno",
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
    label: "net.decryptology.dyno.helper",
    service: "DynoHelper",
    display: "Dyno helper",
    program: "dyno-helper",
    program_folder: "Dyno Helper",
    folder: "Dyno",
    policy_folder: "dyno",
    wake_owner: "net.decryptology.dyno.wake.",
    wake_unit: "dyno-wake-",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_own_programs_are_known_by_their_whole_name_on_every_system() {
        for own in [
            "dyno",
            "Dyno",
            "dyno-app",
            "Dyno-Agent.exe",
            "dyno-bench",
            "dyno-bench-gpu.exe",
            "dyno-helper",
            "net.decryptology.dyno.helper",
        ] {
            assert!(is_own_program(own), "{own}");
        }
        for foreign in [
            "",
            ".exe",
            "dynamo",
            "dyno-",
            "dyno-a",
            "dyno-agent-2",
            "my-dyno",
            "net.decryptology.other.helper",
        ] {
            assert!(!is_own_program(foreign), "{foreign}");
        }
    }

    /// Linux cuts a process's name after 15 characters (`TASK_COMM_LEN`, `man 5 proc`), and then it would be nobody's. The label names a
    /// file on macOS only.
    #[test]
    fn linux_shows_every_programs_name_whole() {
        for program in programs().filter(|program| *program != HELPER.label) {
            assert!(program.len() <= 15, "{program}");
        }
    }
}

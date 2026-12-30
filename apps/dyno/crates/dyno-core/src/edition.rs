//! Every name under which something of Dyno stands on a computer: folders, services, programs, entries. Two Dynos on one computer meet
//! nowhere as long as their names differ, so no other place writes one down.

/// The names of one Dyno.
#[derive(Debug, PartialEq, Eq)]
pub struct Edition {
    /// The name that people read. It is the folder's name on macOS and Windows, and passwords are kept under it.
    pub name: &'static str,
    /// The id that the system knows the app by.
    pub id: &'static str,
    /// The short name: the folders on Linux, the log files.
    pub short: &'static str,
    /// The window's program.
    pub window: &'static str,
    /// The agent's program.
    pub agent: &'static str,
    /// The launchd job that the window loads for its own agent.
    pub agent_job: &'static str,
    /// The variable that names another folder for the agent.
    pub data_variable: &'static str,
    /// What a start at login is registered under.
    pub login: Option<&'static LoginNames>,
    /// The privileged helper.
    pub helper: Option<&'static HelperNames>,
}

/// The Dyno that is installed.
pub const RELEASE: Edition = Edition {
    name: "Dyno",
    id: "net.decryptology.dyno",
    short: "dyno",
    window: "dyno-app",
    agent: "dyno-agent",
    agent_job: "net.decryptology.dyno.agent.ondemand",
    data_variable: "DYNO_DATA_DIR",
    login: Some(&LOGIN),
    helper: Some(&HELPER),
};

impl Edition {
    /// Whether `program` (a file's name, with or without `.exe`) is one of this Dyno's own.
    pub fn is_own_program(&self, program: &str) -> bool {
        let program = program.to_ascii_lowercase();
        let program = program.strip_suffix(".exe").unwrap_or(&program);
        [self.window, self.agent, COMMAND].contains(&program)
            || BENCHMARKS.contains(&program)
            || self.helper.is_some_and(|helper| helper.program == program)
    }
}

/// The agent's folder below each of the app's own.
pub const AGENT_FOLDER: &str = "agent";
/// The command for a terminal.
pub const COMMAND: &str = "dyno";
/// The programs that measure for a benchmark: everything but graphics, and graphics.
pub const BENCHMARKS: [&str; 2] = ["dyno-bench", "dyno-bench-gpu"];
/// What a benchmark's folder begins with. The number of the run follows, so that no two runs meet in one.
pub const BENCHMARK_FOLDER: &str = ".dyno-bench-";
/// What a benchmark's systemd unit begins with.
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

/// How Dyno starts at login. The try build does not.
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
        format!("/usr/bin/{}", self.program).into()
    }
}

/// The helper that Dyno installs. The try build has none.
pub const HELPER: HelperNames = HelperNames {
    label: "net.decryptology.dyno.helper",
    service: "DynoHelper",
    display: "Dyno helper",
    program: "dyno-helper",
    program_folder: "Dyno Helper",
    folder: "Dyno",
    policy_folder: "dyno",
    wake_owner: "net.decryptology.dyno.",
    wake_unit: "dyno-wake-",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_own_programs_are_known_by_their_whole_name_on_every_system() {
        for own in [
            "dyno",
            "dyno-app",
            "Dyno-Agent.exe",
            "dyno-bench",
            "dyno-bench-gpu.exe",
            "dyno-helper",
        ] {
            assert!(RELEASE.is_own_program(own), "{own}");
        }
        for foreign in ["", ".exe", "dynamo", "dyno-", "dyno-agent-2", "my-dyno-agent"] {
            assert!(!RELEASE.is_own_program(foreign), "{foreign}");
        }
    }
}

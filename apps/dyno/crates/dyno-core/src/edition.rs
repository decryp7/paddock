//! Every name under which something of Dyno stands on a computer: folders, services, programs, entries. Two Dynos on one computer meet
//! nowhere as long as their names differ, so no other place writes one down.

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
};

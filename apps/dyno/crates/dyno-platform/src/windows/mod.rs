//! Windows adapters: performance counters, details, Restart Manager, startup entries, facts and
//! user activity.

pub mod activity;
pub mod counters;
pub mod facts;
pub mod firewall_com;
pub mod indirect;
pub mod net;
pub mod nt_query;
pub mod pdh;
pub mod power;
pub mod startup;
pub mod topology;
pub mod traffic;
pub mod wake_timer;

use crate::processes::{NoDetails, SysinfoProcesses};
use crate::sensors::SysinfoSensors;
use crate::unsupported::NotReadHere;
use crate::Platform;
use dyno_core::ports::PlatformError;
use std::path::{Path, PathBuf};

const NO_LOCKS: &str = "Dyno does not read which programs hold a file on Windows yet.";

/// The ports for Windows.
pub fn platform(edition: &'static dyno_core::edition::Edition, secrets_dir: &std::path::Path) -> Platform {
    Platform {
        // The ports without a Windows reader yet say so; they are never a fake (ADR 0033). WP-6 replaces the locks one.
        locks: Box::new(NotReadHere::new("File locks", NO_LOCKS)),
        startup: Box::new(startup::os_startup()),
        facts: Box::new(facts::os_facts()),
        sensors: Box::new(SysinfoSensors::new(Box::new(pdh::WinProbe::new()))),
        processes: Box::new(SysinfoProcesses::new(Box::new(NoDetails)).with_nt(Box::new(nt_query::NtQuery::load()))),
        signatures: crate::signatures::system(),
        activity: Box::new(activity::WinActivity),
        issues: crate::issues::os_sources(),
        links: Box::new(crate::links::OsLinks::new()),
        zone: std::sync::Arc::new(crate::zone::SystemZone),
        counters: std::sync::Arc::new(crate::counters::OsCounters),
        network: crate::NetworkPorts::os(),
        hardware: crate::HardwareReaders::os(),
        power: crate::PowerPorts::os(edition),
        wol: crate::wol::WolPorts::os(edition, secrets_dir),
        memory: Box::new(crate::inventory::OsMemory),
    }
}

/// The path without the `\?\` prefix `canonicalize` adds (Explorer does not understand it).
pub fn display_path(path: &Path) -> String {
    let s = path.to_string_lossy();
    if let Some(unc) = s.strip_prefix(r"\?\UNC\") {
        format!(r"\{unc}")
    } else {
        s.strip_prefix(r"\?\").unwrap_or(&s).to_string()
    }
}

/// Opens Explorer with `path` selected.
pub fn reveal(path: &Path) -> Result<(), PlatformError> {
    use std::os::windows::process::CommandExt;
    let shown = display_path(path);
    if shown.contains('"') {
        return Err(PlatformError::Failed("The path contains a quote character.".into()));
    }
    let windir = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let mut cmd = crate::process::command(windir.join("explorer.exe"));
    // Explorer parses its own command line: `/select,"<path>"` must reach it verbatim.
    cmd.raw_arg(format!("/select,\"{shown}\""));
    // Explorer hands the request to the running shell and exits (often with code 1): only a spawn failure counts.
    crate::process::run_with_timeout(cmd, std::time::Duration::from_secs(10)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_windows_platform_wires_no_fake() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let wired = platform(&dyno_core::edition::RELEASE, dir.path());
        let found = crate::wiring::fakes_in(&wired.adapters());
        assert!(found.is_empty(), "the Windows platform wires test doubles: {found:?}");
        assert!(
            crate::wiring::memory_is_real(&wired.adapters()),
            "the Windows platform reads no real memory slots"
        );
    }

    #[test]
    fn display_paths_drop_the_verbatim_prefix() {
        assert_eq!(display_path(Path::new(r"\?\C:\a b\c.txt")), r"C:\a b\c.txt");
        assert_eq!(display_path(Path::new(r"\?\UNC\server\share\x")), r"\server\share\x");
        assert_eq!(display_path(Path::new(r"C:\x")), r"C:\x");
    }
}

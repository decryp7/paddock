//! The core's ports to the operating system. `dyno-platform` implements them per OS (Windows, macOS) and as fakes
//! for tests; the agent depends on these traits only (ADR 0001).
//!
//! Contract for every implementation: no panics; anything the OS refuses or lacks is a [`PlatformError`] or an
//! unavailable [`crate::metrics::Reading`] with a reason the user can read; calls that may block (external tools,
//! WMI) are bounded by a timeout. An action on a [`ProcessRef`] whose start time no longer matches the live process
//! fails with [`PlatformError::NotFound`] (the pid was reused).

use crate::facts::SystemFacts;
use crate::metrics::{Reading, SystemSample};
use crate::process::{Locker, ProcessDetails, ProcessRef, ProcessSample};
use crate::startup::StartupEntry;
use crate::time::Timestamp;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Why a platform call failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlatformError {
    /// The process or file is gone (or the pid was reused).
    #[error("{0}")]
    NotFound(String),
    /// The OS refused; the text says what would help (e.g. "runs as another user: needs the helper").
    #[error("{0}")]
    AccessDenied(String),
    /// Not possible on this OS or version.
    #[error("{0}")]
    Unsupported(String),
    /// Took longer than allowed.
    #[error("{0}")]
    Timeout(String),
    /// Anything else, with the OS's message.
    #[error("{0}")]
    Failed(String),
}

/// The machine's sockets: listening ports and connections with their owning process (observe-only).
pub trait NetworkSockets: Send + Sync {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// Every socket the OS shows to this user. A socket whose owner the OS will not name has `pid: None`; a refused read
    /// is an error with what would help.
    fn sockets(&self) -> Result<Vec<crate::network::SocketRow>, PlatformError>;
}

/// This computer's memory slots, read without the helper: the real reader runs `powershell.exe` or `system_profiler`, so a test agent
/// is wired with the fake's fixed one (ER-14).
pub trait MemoryLayoutSource: Send + Sync {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// The layout for an installed total in bytes, as the OS counts it. Never fails: what cannot be read is a total-only layout with the reason.
    fn layout(&self, total: u64) -> crate::inventory::MemoryLayout;
}

/// The network interfaces and the Wi-Fi network joined, for the timeline's network change events (WP-35).
pub trait NetworkLinks: Send + Sync {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// One cheap look. Where the OS hides the Wi-Fi name, `ssid` is `None`; a refused read is an error with what would help.
    fn links(&self) -> Result<crate::netchange::NetState, PlatformError>;
}

/// Reverse DNS through the OS resolver (so the user's resolver and hosts file apply). Blocking: the agent calls it off
/// the request thread with a deadline. Observe-only, and only for addresses the user asked about.
pub trait ReverseDns: Send + Sync {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// The name of `ip`, `Ok(None)` when it has none, an error when the resolver failed.
    fn lookup(&self, ip: std::net::IpAddr) -> Result<Option<String>, PlatformError>;
}

/// Cumulative network bytes per process, where the OS makes that cheap (macOS `nettop`). Other systems answer
/// `PlatformError::Unsupported` with the reason.
pub trait ProcessTraffic: Send + Sync {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// One read of every process's counters.
    fn counters(&self) -> Result<Vec<crate::network_traffic::TrafficCounter>, PlatformError>;

    /// One read with where it came from. A reader that is the helper-first seam (the agent's Windows traffic) overrides this to
    /// say whether the helper answered, what the caller may not see, and what to do when nothing could be read.
    fn read(&self) -> crate::network_traffic::TrafficRead {
        crate::network_traffic::TrafficRead {
            answer: self
                .counters()
                .map(|counters| crate::network_traffic::TrafficAnswer { counters, others: None }),
            via: crate::read_via::ReadVia::Local,
        }
    }

    /// A person wants it now: the next read also asks a helper that is left alone after a failure. A reader without a helper has nothing
    /// to do.
    fn retry_now(&self) {}
}

/// The OS's performance counters (WP-12): what exists and what they read now. Observe-only. Reading is bounded by a
/// timeout inside the implementation; a counter that disappeared is an error for that counter only.
pub trait CounterSource: Send + Sync {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// Everything the OS offers, as paths are written (`\Object(Instance)\Counter`). The core bounds the result.
    fn catalog(&self) -> Result<crate::counters::CounterCatalog, PlatformError>;
    /// One raw reading per path, in the same order. A path the OS no longer has fails alone, with the reason.
    fn read(&self, paths: &[crate::counters::CounterPath]) -> Vec<crate::counters::RawCounter>;
}

/// System-wide sensors. Called once per tick from the sampling thread.
pub trait SystemSensors: Send {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// Measures everything at `now`. Rates (CPU, disk, network) cover the time since the previous call.
    ///
    /// # Errors
    /// The system did not tell its processors or its memory, and why. There is no sample then: a load of 0 would look measured.
    fn sample(&mut self, now: Timestamp) -> Result<SystemSample, PlatformError>;
}

/// The process table.
pub trait ProcessSource: Send {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// Every process visible to this user, with CPU and disk rates since the previous call.
    fn processes(&mut self) -> Vec<ProcessSample>;
    /// The details of one process (slow: command line, modules, connections, signature).
    fn details(&mut self, target: ProcessRef) -> Result<ProcessDetails, PlatformError>;
    /// Where the last [`ProcessSource::processes`] answer came from and what the helper added to it. A source that reads only
    /// on this computer keeps the default.
    fn provenance(&self) -> crate::others::ProcessProvenance {
        crate::others::ProcessProvenance::default()
    }
    /// A person asked to try the helper again (the process page was opened again): the next read asks it at once.
    fn retry_helper(&mut self) {}
}

/// Who signed a program file (rule 85, bulk APIs; ADR 0108 DY-5): one call for many files, so a look at several new programs is
/// one tool run (macOS `codesign`, Linux's package manager), not one each. Shared, not behind the details lock: a caller never
/// waits on another's process details while a signature is checked.
pub trait SignatureProbe: Send + Sync {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// The signature of each file of `exes`, in the order given (one answer per file; a file that cannot be checked is
    /// [`crate::process::SignatureInfo::Unknown`] with the reason).
    fn signatures(&self, exes: &[&Path]) -> Vec<crate::process::SignatureInfo>;
}

/// "What is locking this file?"
pub trait FileLocks: Send {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// The processes that hold `path` open (Restart Manager on Windows, `lsof` on macOS).
    fn lockers(&mut self, path: &Path) -> Result<Vec<Locker>, PlatformError>;
    /// The same with what the reader could not list. A reader that always lists everything keeps this default.
    fn lockers_with_more(&mut self, path: &Path) -> Result<crate::process::LockerList, PlatformError> {
        self.lockers(path).map(crate::process::LockerList::of)
    }
}

/// What a list of [`StartupItems`] does not know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Missing {
    /// The items of this part. Its name is always the same, so two lists can be compared.
    Items(String),
    /// Whether an item is on. Some are there as [`crate::startup::StartupState::NotKnown`].
    OnOff,
}

/// One thing that a list of [`StartupItems`] could not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    /// What is missing.
    pub missing: Missing,
    /// Why, as a sentence for the page.
    pub why: String,
}

impl Unread {
    /// The items of `part` are missing.
    pub fn items(part: impl Into<String>, why: impl Into<String>) -> Unread {
        Unread {
            missing: Missing::Items(part.into()),
            why: why.into(),
        }
    }

    /// The parts whose items are missing.
    pub fn parts(unread: &[Unread]) -> std::collections::BTreeSet<String> {
        let part = |u: &Unread| match &u.missing {
            Missing::Items(part) => Some(part.clone()),
            Missing::OnOff => None,
        };
        unread.iter().filter_map(part).collect()
    }
}

/// The startup manager's view of the OS.
pub trait StartupItems: Send {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// Everything that starts at login.
    fn list(&mut self) -> Result<Vec<StartupEntry>, PlatformError>;
    /// Forgets anything cached, so the next [`StartupItems::list`] reads the OS again (an explicit refresh; sources that are slow
    /// to read keep their answer between refreshes).
    fn refresh(&mut self) {}
    /// What the last [`StartupItems::list`] could not read, for the page to show next to a partial list.
    fn unavailable(&self) -> Vec<Unread> {
        Vec::new()
    }
    /// What the list covers and does not, one sentence for the page to show under the list (`None`: nothing to add).
    fn coverage(&self) -> Option<String> {
        None
    }
    /// Gives the list the administrator helper's login items (macOS reads them only through it); other systems ignore it. The
    /// agent calls it once it exists, because the platform is built before it.
    fn use_login_items(&mut self, _link: Box<dyn crate::btm::LoginItemsLink>) {}
    /// Who read the login items and background tasks of the last [`StartupItems::list`] (macOS); everything else needs no helper.
    fn btm_via(&self) -> crate::read_via::ReadVia {
        crate::read_via::ReadVia::Local
    }
    /// When they were read, for a source that keeps them between two lists (macOS). `None`: with the rest of the list.
    fn btm_at(&self) -> Option<Timestamp> {
        None
    }
}

/// Slow-changing facts (disk health, pending updates, power plan…). Called every few minutes off the sampling path.
pub trait FactsSource: Send {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// Gathers the facts; each one that fails is an unavailable reading, never an error for the whole.
    fn facts(&mut self) -> SystemFacts;
}

// ---- throttling and hardware life (WP-23, WP-24) ----

/// What the OS itself says about limits on the CPU's speed. Cheap enough to call every few seconds.
pub trait ThrottleSignals: Send {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// The OS's current speed limit and its reasons.
    ///
    /// # Errors
    /// The OS does not say, or it could not be read this time.
    fn read(&mut self) -> Result<crate::hardware::OsThrottle, crate::hardware::NoLimit>;
}

/// SSD wear counters (SMART / NVMe health log). Slow and possibly privileged: called every few hours off the sampling
/// path; a refusal is an unavailable reading that says what would help.
pub trait DiskWearSource: Send {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// One reading per SSD that reports wear, and whether every other drive answered.
    fn read(&mut self) -> crate::metrics::Reading<crate::hardware::DrivesRead>;
}

/// Battery capacity and cycles. Slow to read on some systems: called every few hours.
pub trait BatteryCapacitySource: Send {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// The battery's capacities; unavailable on machines without one.
    fn read(&mut self) -> crate::metrics::Reading<crate::hardware::BatteryCapacity>;
}

/// Whether someone is using the machine.
pub trait UserActivity: Send {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// Seconds since the last keyboard or mouse input, when the OS tells.
    fn idle_secs(&mut self) -> Option<u64>;
    /// The process that owns the foreground window, when the OS tells (rules never throttle it).
    fn foreground_pid(&mut self) -> Option<crate::process::Pid>;
}

/// Puts the computer to sleep, hibernates it or shuts it down, always by the OS's normal path (never forced: an app with unsaved
/// work may stop a shutdown). Tests never use a real one (ER-14): they use the fake, which records the request.
pub trait PowerActions: Send + Sync {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// Whether this action can be asked for here: `Available(())`, or why not (shown as is).
    fn can(&self, action: crate::power::idle::IdleAction) -> Reading<()>;
    /// Asks the OS to do it. `Ok` means the OS took the request, not that it happened.
    fn request(&self, action: crate::power::idle::IdleAction) -> Result<(), PlatformError>;
}

/// What the idle rule's exceptions read from the OS: each is a value or "cannot tell" with the reason.
#[derive(Debug, Clone, PartialEq)]
pub struct IdleSignalsReading {
    /// Whether audio is playing.
    pub audio: Reading<bool>,
    /// Whether a full-screen app or a presentation shows.
    pub full_screen: Reading<bool>,
    /// The names of the other programs that asked the computer to stay awake (Dyno's own hold is left out).
    pub stay_awake: Reading<Vec<String>>,
}

/// The exceptions of the idle rule. One call may run an external tool, so the agent reads it only when it matters.
pub trait IdleSignals: Send + Sync {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// Reads every signal now.
    fn read(&self) -> IdleSignalsReading;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_show_their_message() {
        assert_eq!(
            PlatformError::AccessDenied("needs the helper".into()).to_string(),
            "needs the helper"
        );
        let j = serde_json::to_value(PlatformError::NotFound("gone".into())).unwrap();
        assert_eq!(j["notFound"], "gone");
    }
}

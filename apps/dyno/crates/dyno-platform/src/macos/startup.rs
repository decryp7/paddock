//! The startup manager on macOS, listed only: launch agents in `~/Library/LaunchAgents` and `/Library/LaunchAgents`, and the
//! login items and app-registered agents of System Settings > Login Items & Extensions (`sfltool dumpbtm`).
//! Enabled/disabled for plists is launchd's own override database (`launchctl print-disabled`). `launchctl` and `sfltool` sit
//! behind [`Launchctl`] and [`BtmSource`] so tests never touch the real user's launchd.
//!
//! A source that cannot be read is never an empty list: it is logged with the raw reason, and when nothing at all could be read the
//! error reaches the user with what would help.

use crate::parse::btm::{BtmItem, BtmKind};
use crate::parse::launchd::{parse_launch_agent, parse_print_disabled, LaunchAgent};
use dyno_core::btm::LoginItemsLink;
use dyno_core::ports::{Missing, PlatformError, StartupItems, Unread};
use dyno_core::read_via::ReadVia;
use dyno_core::startup::{exe_of_command, StartupEntry, StartupLocation, StartupState};
use dyno_core::time::Timestamp;
use paddock_jobs::time::{Clock, SystemClock};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Most plist files read per folder.
const MAX_AGENTS: usize = 2_000;

/// The launchd operations the startup manager needs.
pub trait Launchctl: Send {
    /// `launchctl print-disabled gui/<uid>` output.
    fn print_disabled(&mut self) -> Result<String, PlatformError>;
}

/// The Background Task Management database.
///
/// Measured 2026-11-03 in a macOS 26.6 VM (Tart, `vmgui-base-tahoe`): `sfltool dumpbtm` run by an admin user in the console GUI
/// session, and by a standard user without a GUI session, printed nothing and did not exit within 25 s, and a `SecurityAgent`
/// authorization dialog was left on screen (the tool asks for `system.privilege.admin`). It must therefore never be run by
/// Dyno's unprivileged agent. [`NeedsHelperBtm`] says so while the helper is not turned on; [`HelperBtm`] asks the privileged
/// helper (ADR 0027 WP-7), which runs the tool as root and parses the dump where the rights are, so the agent never sees other
/// accounts' records.
pub trait BtmSource: Send {
    /// The asking account's login items, agents and daemons plus the machine-wide ones.
    fn items(&mut self) -> Result<Vec<BtmItem>, PlatformError>;

    /// Who read the last answer (or why nobody could and what to do).
    fn via(&self) -> ReadVia {
        ReadVia::Local
    }

    /// Moves when the helper comes or goes, so a kept refusal from before is read again.
    fn epoch(&self) -> u64 {
        0
    }

    /// A person asked to refresh: a helper left alone after a hang is asked at once.
    fn retry(&mut self) {}
}

/// The helper as the BTM source.
pub struct HelperBtm<L: LoginItemsLink> {
    link: L,
}

impl<L: LoginItemsLink> HelperBtm<L> {
    /// Reads through `link`.
    pub fn new(link: L) -> Self {
        HelperBtm { link }
    }
}

impl<L: LoginItemsLink> BtmSource for HelperBtm<L> {
    fn items(&mut self) -> Result<Vec<BtmItem>, PlatformError> {
        let reply = self.link.login_items()?;
        log::info!(
            Items = reply.items.len(),
            Truncated = reply.truncated,
            OtherAccounts = reply.other_accounts;
            "Login items read through the helper"
        );
        Ok(reply.items)
    }

    fn via(&self) -> ReadVia {
        self.link.last_via()
    }

    fn epoch(&self) -> u64 {
        self.link.epoch()
    }

    fn retry(&mut self) {
        self.link.retry_now();
    }
}

/// The BTM source until the privileged helper exists: runs nothing and says what is needed, so the page shows an honest
/// "needs administrator rights" instead of a silent gap (or a password dialog the user did not ask for).
pub struct NeedsHelperBtm;

impl BtmSource for NeedsHelperBtm {
    fn items(&mut self) -> Result<Vec<BtmItem>, PlatformError> {
        Err(PlatformError::AccessDenied(
            "Login items (System Settings > Login Items & Extensions) need administrator rights to read. Turn on administrator \
readings in Settings and Dyno's helper will show them."
                .into(),
        ))
    }

    fn via(&self) -> ReadVia {
        ReadVia::needs_admin("Login items (System Settings > Login Items & Extensions) need administrator rights to read.")
    }
}

/// The real `launchctl` for the current user's GUI domain.
pub struct RealLaunchctl {
    domain: String,
}

impl RealLaunchctl {
    /// For the current user.
    pub fn new() -> Self {
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        RealLaunchctl {
            domain: format!("gui/{uid}"),
        }
    }

    fn run(&self, args: &[&str]) -> Result<String, PlatformError> {
        let mut cmd = crate::process::command("/bin/launchctl");
        cmd.args(args);
        let out = crate::process::run_with_timeout(cmd, Duration::from_secs(15))?;
        if out.status.success() {
            out.stdout()
        } else {
            let err = out.stderr_shown();
            Err(PlatformError::Failed(format!(
                "launchctl said: {}",
                err.lines().next().unwrap_or("it failed").trim()
            )))
        }
    }
}

impl Default for RealLaunchctl {
    fn default() -> Self {
        Self::new()
    }
}

impl Launchctl for RealLaunchctl {
    fn print_disabled(&mut self) -> Result<String, PlatformError> {
        self.run(&["print-disabled", &self.domain])
    }
}

/// Launch agents as startup entries.
pub struct LaunchAgents {
    user_dir: Option<PathBuf>,
    system_dir: Option<PathBuf>,
    launchctl: Box<dyn Launchctl>,
    btm: Box<dyn BtmSource>,
    /// The last read of the Background Task Management database (slow, and the tool may be refused): kept until it is old or
    /// [`StartupItems::refresh`] is called.
    btm_cache: Option<BtmCache>,
    /// The helper epoch the cache was read at: a helper that came or went makes a kept answer stale.
    btm_epoch: u64,
    /// The time source of the cache's age (a fake in tests: no test waits).
    clock: Arc<dyn Clock>,
    /// What the last `list` could not read.
    unavailable: Vec<Unread>,
}

/// How long a good read of the BTM database is reused.
const BTM_FRESH: Duration = Duration::from_secs(300);

struct BtmCache {
    /// The clock's monotonic reading when the answer was read.
    at: Duration,
    /// The same on the calendar, for the page.
    read_at: Timestamp,
    result: Result<Vec<BtmItem>, PlatformError>,
}

impl BtmCache {
    /// Whether this answer may be reused at `now`: a good read for [`BTM_FRESH`], a refusal until refreshed (asking again cannot
    /// change it). Other failures are asked again at once.
    fn usable(&self, now: Duration) -> bool {
        match &self.result {
            Ok(_) => now.saturating_sub(self.at) < BTM_FRESH,
            Err(PlatformError::AccessDenied(_)) => true,
            Err(_) => false,
        }
    }
}

/// What one launch-agent folder gave.
#[derive(Default)]
struct Folder {
    /// Plist files looked at.
    files: usize,
    /// Files that are no launch agent. They start nothing, so nothing is missing in the list.
    others: usize,
    /// Files that may be launch agents and could not be read, and why.
    unread: Vec<(PathBuf, String)>,
    /// Why the folder itself could not be listed (not set when it does not exist).
    unreadable: Option<String>,
}

impl LaunchAgents {
    /// The current user's folders and the real `launchctl`.
    pub fn for_current_user() -> Self {
        let home = std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
        LaunchAgents {
            user_dir: home.map(|h| h.join("Library").join("LaunchAgents")),
            system_dir: Some(PathBuf::from("/Library/LaunchAgents")),
            launchctl: Box::new(RealLaunchctl::new()),
            btm: Box::new(NeedsHelperBtm),
            btm_cache: None,
            btm_epoch: 0,
            clock: Arc::new(SystemClock),
            unavailable: Vec::new(),
        }
    }

    /// Explicit folders and launchctl (tests).
    pub fn with(
        user_dir: Option<PathBuf>,
        system_dir: Option<PathBuf>,
        launchctl: Box<dyn Launchctl>,
        btm: Box<dyn BtmSource>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        LaunchAgents {
            user_dir,
            system_dir,
            launchctl,
            btm,
            btm_cache: None,
            btm_epoch: 0,
            clock,
            unavailable: Vec::new(),
        }
    }

    fn read_dir(dir: &Path, location: StartupLocation, disabled: Option<&[(String, bool)]>, out: &mut Vec<StartupEntry>) -> Folder {
        let mut folder = Folder::default();
        let rd = match std::fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return folder,
            Err(e) => {
                folder.unreadable = Some(e.to_string());
                return folder;
            }
        };
        for e in rd.take(MAX_AGENTS) {
            let path = match e {
                Ok(e) => e.path(),
                Err(e) => {
                    folder.unreadable = Some(e.to_string());
                    break;
                }
            };
            if path.extension().and_then(|x| x.to_str()) != Some("plist") {
                continue;
            }
            folder.files += 1;
            let read = match std::fs::read(&path) {
                Ok(bytes) => parse_launch_agent(&bytes),
                // A link that leads nowhere, for example after its program was removed. Nothing starts from it.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.to_string()),
            };
            match read {
                Ok(Some(agent)) if agent.starts_at_login() => out.push(entry_of(&agent, location.clone(), disabled)),
                Ok(Some(_)) => {}
                Ok(None) => folder.others += 1,
                Err(why) => folder.unread.push((path, why)),
            }
        }
        folder
    }
}

fn btm_entry(item: &BtmItem) -> StartupEntry {
    let (prefix, command) = match item.kind {
        BtmKind::LoginItem => ("login", item.exe.clone().unwrap_or_default()),
        BtmKind::Agent => ("btm-agent", item.exe.clone().unwrap_or_default()),
        BtmKind::Daemon => ("btm-daemon", item.exe.clone().unwrap_or_default()),
    };
    StartupEntry {
        id: format!("{prefix}:{}", item.identifier),
        name: item.name.clone(),
        exe: item.exe.clone(),
        command,
        location: StartupLocation::LoginItem,
        state: if item.enabled {
            StartupState::Enabled
        } else {
            StartupState::Disabled
        },
    }
}

fn entry_of(agent: &LaunchAgent, location: StartupLocation, disabled: Option<&[(String, bool)]>) -> StartupEntry {
    let state = match disabled {
        None => StartupState::NotKnown,
        Some(all) => match all.iter().find(|(l, _)| *l == agent.label).map_or(agent.disabled, |(_, d)| *d) {
            true => StartupState::Disabled,
            false => StartupState::Enabled,
        },
    };
    let command = agent.command();
    let prefix = if location == StartupLocation::UserLaunchAgent {
        "user"
    } else {
        "system"
    };
    StartupEntry {
        id: format!("agent:{prefix}:{}", agent.label),
        name: agent.label.clone(),
        exe: agent.executable().map(str::to_string).or_else(|| exe_of_command(&command)),
        command,
        location,
        state,
    }
}

impl StartupItems for LaunchAgents {
    fn list(&mut self) -> Result<Vec<StartupEntry>, PlatformError> {
        let started = self.clock.monotonic();
        // launchctl's answer goes before a plist's own Disabled key: without it nobody knows.
        let mut unavailable = Vec::new();
        let asked = self.launchctl.print_disabled();
        let disabled = match asked.and_then(|t| parse_print_disabled(&t).map_err(PlatformError::Failed)) {
            Ok(disabled) => Some(disabled),
            Err(e) => {
                log::warn!(Error = e.to_string().as_str(); "Startup items: launchctl print-disabled failed; which launch agents are on is not known");
                unavailable.push(Unread {
                    missing: Missing::OnOff,
                    why: format!("macOS did not tell which launch agents are on: {e}"),
                });
                None
            }
        };
        let mut out = Vec::new();
        let mut problems: Vec<PlatformError> = Vec::new();
        for (dir, location, what) in [
            (&self.user_dir, StartupLocation::UserLaunchAgent, "user launch agents"),
            (&self.system_dir, StartupLocation::SystemLaunchAgent, "system launch agents"),
        ] {
            let Some(d) = dir else { continue };
            let before = out.len();
            let f = Self::read_dir(d, location, disabled.as_deref(), &mut out);
            log::info!(Source = what, Files = f.files, NoAgents = f.others, Unread = f.unread.len(), Listed = out.len() - before; "Startup items: launch agent folder read");
            if let Some(why) = f.unreadable {
                log::warn!(Source = what, Error = why.as_str(); "Startup items: a launch agent folder could not be read");
                let why = format!("The {what} folder could not be read: {why}");
                unavailable.push(Unread::items(what, why.as_str()));
                problems.push(PlatformError::Failed(why));
            }
            for (file, why) in f.unread {
                log::warn!(Source = what, Error = why.as_str(); "Startup items: a file of a launch agent folder could not be read; the page names it");
                let why = format!("{} could not be read: {why}.", file.display());
                // A part of its own, so that the rest of the folder is still compared with the last time.
                unavailable.push(Unread::items(file.to_string_lossy(), why.as_str()));
                problems.push(PlatformError::Failed(why));
            }
        }
        let before = out.len();
        let now = self.clock.monotonic();
        let epoch = self.btm.epoch();
        if epoch != self.btm_epoch {
            // The helper came or went since the kept answer: ask again (a refusal from before it was turned on is not current).
            self.btm_epoch = epoch;
            self.btm_cache = None;
        }
        if !self.btm_cache.as_ref().is_some_and(|c| c.usable(now)) {
            let read_at = Timestamp(self.clock.wall_ms());
            let result = self.btm.items();
            self.btm_cache = Some(BtmCache { at: now, read_at, result });
        } else {
            log::debug!("Startup items: login items taken from the cached read");
        }
        match self.btm_cache.as_ref().map(|c| &c.result) {
            Some(Ok(items)) => {
                out.extend(items.iter().map(btm_entry));
                log::info!(Listed = out.len() - before; "Startup items: login items read from the Background Task Management database");
            }
            Some(Err(e)) => {
                log::warn!(Error = e.to_string().as_str(); "Startup items: login items could not be read from the Background Task Management database");
                unavailable.push(Unread::items("login items", e.to_string()));
                problems.push(e.clone());
            }
            None => {}
        }
        self.unavailable = unavailable;
        log::info!(Entries = out.len(), Problems = problems.len(), Ms = self.clock.monotonic().saturating_sub(started).as_millis() as u64; "Startup items listed");
        // Never an empty list that hides a failed read: with nothing read and something unreadable, the reason is the answer.
        if out.is_empty() {
            if let Some(first) = problems.into_iter().next() {
                return Err(first);
            }
        }
        out.sort_by_key(|e| e.name.to_lowercase());
        Ok(out)
    }

    fn refresh(&mut self) {
        self.btm_cache = None;
        self.btm.retry();
    }

    fn use_login_items(&mut self, link: Box<dyn LoginItemsLink>) {
        self.btm = Box::new(HelperBtm::new(link));
        self.btm_cache = None;
    }

    fn btm_via(&self) -> ReadVia {
        self.btm.via()
    }

    fn btm_at(&self) -> Option<Timestamp> {
        self.btm_cache.as_ref().map(|kept| kept.read_at)
    }

    fn unavailable(&self) -> Vec<Unread> {
        self.unavailable.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct Fake {
        disabled_text: String,
    }
    impl Default for Fake {
        fn default() -> Fake {
            Fake {
                disabled_text: "disabled services = {\n}".into(),
            }
        }
    }
    impl Launchctl for Fake {
        fn print_disabled(&mut self) -> Result<String, PlatformError> {
            Ok(self.disabled_text.clone())
        }
    }

    /// A BTM source with a fixed answer.
    struct FakeBtm(Result<String, PlatformError>);
    impl BtmSource for FakeBtm {
        fn items(&mut self) -> Result<Vec<BtmItem>, PlatformError> {
            items_of(&self.0)
        }
    }

    /// What the helper does with a dump: parse the asking account's records.
    fn items_of(dump: &Result<String, PlatformError>) -> Result<Vec<BtmItem>, PlatformError> {
        dump.clone().and_then(|t| {
            crate::parse::btm::parse_dumpbtm(&t, UID).map_err(|e| {
                let crate::parse::btm::BtmError::NoRecords { first_line } = e;
                PlatformError::Failed(format!("Login items could not be read (first line: {first_line})"))
            })
        })
    }

    const UID: u32 = 501;
    /// Invented, same-shape dump: one login item of user 501.
    const DUMP: &str = " Records for UID 501 : AAAA\n\n Items:\n\n #1:\n   Name: Example Sync\n   Type: login item (0x4)\n\
   Disposition: [enabled, allowed, notified] (0xb)\n   Identifier: 4.com.example.sync\n   Executable Path: /Applications/Example Sync.app/x\n";

    fn plist(label: &str, run_at_load: bool) -> String {
        format!(
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>Label</key><string>{label}</string><key>ProgramArguments</key>\
<array><string>/Applications/X.app/x</string></array><key>RunAtLoad</key><{}/></dict></plist>",
            run_at_load
        )
    }

    fn agents(user: Option<PathBuf>, system: Option<PathBuf>, btm: Result<String, PlatformError>) -> LaunchAgents {
        LaunchAgents::with(
            user,
            system,
            Box::new(Fake::default()),
            Box::new(FakeBtm(btm)),
            Arc::new(paddock_jobs::time::FakeClock::new()),
        )
    }

    fn setup() -> (paddock_testkit::PrivateTemp, LaunchAgents) {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let user = dir.path().join("user");
        let system = dir.path().join("system");
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(&system).unwrap();
        std::fs::write(user.join("a.plist"), plist("com.example.a", true)).unwrap();
        std::fs::write(user.join("b.plist"), plist("com.example.b", true)).unwrap();
        std::fs::write(user.join("manual.plist"), plist("com.example.manual", false)).unwrap();
        std::fs::write(user.join("junk.plist"), b"not a plist").unwrap();
        std::fs::write(user.join("readme.txt"), b"x").unwrap();
        std::fs::write(system.join("s.plist"), plist("com.vendor.s", true)).unwrap();
        let fake = Fake {
            disabled_text: "disabled services = {\n\t\"com.example.b\" => disabled\n\t\"com.example.a\" => enabled\n}".into(),
        };
        let la = LaunchAgents::with(
            Some(user),
            Some(system),
            Box::new(fake),
            Box::new(FakeBtm(Ok(DUMP.into()))),
            Arc::new(paddock_jobs::time::FakeClock::new()),
        );
        (dir, la)
    }

    #[test]
    fn lists_login_agents_with_launchds_disabled_state_and_login_items() {
        let (_d, mut la) = setup();
        let list = la.list().unwrap();
        let names: Vec<&str> = list.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["com.example.a", "com.example.b", "com.vendor.s", "Example Sync"]);
        assert_eq!(list[0].state, StartupState::Enabled);
        assert_eq!(list[1].state, StartupState::Disabled);
        assert_eq!(list[2].location, StartupLocation::SystemLaunchAgent);
        assert_eq!(list[0].exe.as_deref(), Some("/Applications/X.app/x"));
        assert_eq!(
            (list[3].location.clone(), list[3].state),
            (StartupLocation::LoginItem, StartupState::Enabled)
        );
    }

    #[test]
    fn without_launchctl_nobody_knows_which_agents_are_on() {
        let (_d, mut la) = setup();
        la.launchctl = Box::new(Fake {
            disabled_text: "launchctl: unknown".into(),
        });
        let list = la.list().unwrap();
        let states: Vec<_> = list.iter().map(|e| e.state).collect();
        let unknown = StartupState::NotKnown;
        assert_eq!(
            states,
            [unknown, unknown, unknown, StartupState::Enabled],
            "the login item has its own answer"
        );
        assert!(la.unavailable().iter().any(|u| u.missing == Missing::OnOff));
    }

    #[test]
    fn missing_folders_and_no_login_items_are_a_genuinely_empty_list() {
        let none = "Records for UID 501 : A\n Items:\n".to_string();
        let mut la = agents(None, Some(PathBuf::from("/dyno/none")), Ok(none));
        assert!(la.list().unwrap().is_empty());
    }

    /// The reported bug: when nothing could be read, the list said "no startup items" instead of why.
    #[test]
    fn nothing_readable_is_an_error_with_the_reason_never_an_empty_list() {
        let mut la = agents(
            None,
            Some(PathBuf::from("/dyno/none")),
            Err(PlatformError::AccessDenied("needs admin".into())),
        );
        assert_eq!(la.list(), Err(PlatformError::AccessDenied("needs admin".into())));
        let mut la = agents(None, None, Ok("sfltool: usage".into()));
        match la.list() {
            Err(PlatformError::Failed(m)) => assert!(m.contains("sfltool: usage"), "{m}"),
            other => panic!("expected the reason, got {other:?}"),
        }
    }

    #[test]
    fn one_source_failing_keeps_what_the_other_gave() {
        let (_d, mut la) = setup();
        la.btm = Box::new(FakeBtm(Err(PlatformError::AccessDenied("needs admin".into()))));
        assert_eq!(la.list().unwrap().len(), 3);
    }

    /// Counts calls, so the tests can tell a cached read from a new one.
    struct CountingBtm(std::sync::Arc<std::sync::atomic::AtomicUsize>, Result<String, PlatformError>);
    impl BtmSource for CountingBtm {
        fn items(&mut self) -> Result<Vec<BtmItem>, PlatformError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            items_of(&self.1)
        }
    }

    #[test]
    fn the_login_item_read_is_reused_until_a_refresh() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut la = agents(None, None, Ok(DUMP.into()));
        la.btm = Box::new(CountingBtm(calls.clone(), Ok(DUMP.into())));
        for _ in 0..3 {
            assert_eq!(la.list().unwrap().len(), 1);
        }
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "filter changes and health reports do not spawn sfltool"
        );
        la.refresh();
        la.list().unwrap();
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "an explicit refresh reads again"
        );
    }

    #[test]
    fn a_good_read_is_reused_for_five_minutes_on_the_injected_clock() {
        let clock = paddock_jobs::time::FakeClock::new();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut la = agents(None, None, Ok(DUMP.into()));
        la.clock = Arc::new(clock.clone());
        la.btm = Box::new(CountingBtm(calls.clone(), Ok(DUMP.into())));
        let n = || calls.load(std::sync::atomic::Ordering::SeqCst);
        la.list().unwrap();
        let first = la.btm_at().expect("they are kept");
        clock.advance(Duration::from_secs(299));
        la.list().unwrap();
        assert_eq!(n(), 1, "still fresh");
        assert_eq!(la.btm_at(), Some(first), "a kept answer keeps the time it was read");
        clock.advance(Duration::from_secs(2));
        la.list().unwrap();
        assert_eq!(n(), 2, "older than five minutes: read again");
        assert_eq!(la.btm_at(), Some(Timestamp(first.0 + 301_000)));
    }

    #[test]
    fn a_refusal_is_remembered_but_a_failure_is_asked_again() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (d, mut la) = setup();
        la.btm = Box::new(CountingBtm(calls.clone(), Err(PlatformError::AccessDenied("needs admin".into()))));
        la.list().unwrap();
        la.list().unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        la.btm = Box::new(CountingBtm(calls.clone(), Err(PlatformError::Timeout("slow".into()))));
        la.refresh();
        la.list().unwrap();
        la.list().unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3);
        drop(d);
    }

    /// 1170: a folder that can't be read is a hole in the list, and the rest is still there. A file where the folder should be can't be listed, by
    /// an administrator either.
    #[test]
    fn a_folder_that_cannot_be_read_is_said() {
        let (d, mut la) = setup();
        la.system_dir = Some(d.path().join("user").join("readme.txt"));
        assert_eq!(la.list().unwrap().len(), 3, "two agents and a login item");
        assert_eq!(Unread::parts(&la.unavailable()), ["system launch agents".to_string()].into());
    }

    /// Side 2 of the old faults: one file that can't be read was only in the log, and the list looked whole. A folder with a file's name can't
    /// be read as a file, by an administrator either. `junk.plist` is no launch agent and starts nothing, so nobody misses it.
    #[test]
    fn a_file_that_cannot_be_read_is_named_and_one_that_is_no_agent_is_not() {
        let (d, mut la) = setup();
        let user = d.path().join("user");
        std::fs::create_dir(user.join("shut.plist")).unwrap();
        std::os::unix::fs::symlink(user.join("gone"), user.join("leads-nowhere.plist")).unwrap();
        let odd = plist("com.example.odd", true).replace("<true/>", "<string>yes</string>");
        std::fs::write(user.join("odd.plist"), odd).unwrap();
        assert_eq!(la.list().unwrap().len(), 4, "the others are still there");
        let mut unread = la.unavailable();
        unread.sort_by(|a, b| a.why.cmp(&b.why));
        let parts = ["odd.plist", "shut.plist"].map(|file| user.join(file).to_string_lossy().into_owned());
        assert_eq!(Unread::parts(&unread), parts.into());
        for (unread, file, why) in [
            (&unread[0], "odd.plist", "its settings are not understood"),
            (&unread[1], "shut.plist", "Is a directory"),
        ] {
            let begins = format!("{} could not be read: {why}", user.join(file).display());
            assert!(unread.why.starts_with(&begins), "{}", unread.why);
        }
    }

    /// With nothing else to show, the file that could not be read is the answer, never "nothing starts".
    #[test]
    fn a_list_of_one_unread_file_is_not_empty() {
        let d = paddock_testkit::private_tempdir().unwrap();
        std::fs::create_dir(d.path().join("shut.plist")).unwrap();
        let none = "Records for UID 501 : A\n Items:\n".to_string();
        let mut la = agents(Some(d.path().into()), None, Ok(none));
        match la.list() {
            Err(PlatformError::Failed(why)) => assert!(why.contains("shut.plist could not be read"), "{why}"),
            other => panic!("expected the reason, got {other:?}"),
        }
    }

    /// The page must say that login items are missing, not present a partial list as everything.
    #[test]
    fn a_partial_list_says_what_is_not_shown() {
        let (_d, mut la) = setup();
        la.list().unwrap();
        assert!(la.unavailable().is_empty());
        la.btm = Box::new(FakeBtm(Err(PlatformError::AccessDenied(
            "Login items need administrator rights".into(),
        ))));
        la.refresh();
        assert_eq!(la.list().unwrap().len(), 3);
        let why = "Login items need administrator rights";
        assert_eq!(la.unavailable(), [Unread::items("login items", why)]);
    }

    /// The real source runs nothing: `sfltool dumpbtm` asks for an administrator password (measured in a VM).
    #[test]
    fn the_real_login_item_source_asks_for_the_helper_and_runs_nothing() {
        assert!(
            matches!(NeedsHelperBtm.items(), Err(PlatformError::AccessDenied(m)) if m.contains("administrator") && m.contains("helper"))
        );
    }

    struct FakeLink(Result<dyno_core::btm::LoginItemsReply, PlatformError>);
    impl LoginItemsLink for FakeLink {
        fn login_items(&mut self) -> Result<dyno_core::btm::LoginItemsReply, PlatformError> {
            self.0.clone()
        }
    }

    #[test]
    fn the_helper_source_passes_items_and_errors_through() {
        let item = |kind, id: &str, system| BtmItem {
            kind,
            name: id.into(),
            identifier: id.into(),
            enabled: true,
            exe: Some("/x".into()),
            system,
        };
        let reply = dyno_core::btm::LoginItemsReply {
            items: vec![
                item(BtmKind::Daemon, "16.com.example.d", true),
                item(BtmKind::LoginItem, "4.a", false),
            ],
            truncated: 0,
            other_accounts: 3,
        };
        let mut source = HelperBtm::new(FakeLink(Ok(reply)));
        let got = source.items().unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(btm_entry(&got[0]).id, "btm-daemon:16.com.example.d");
        let mut down = HelperBtm::new(FakeLink(Err(PlatformError::AccessDenied("not turned on".into()))));
        assert!(matches!(down.items(), Err(PlatformError::AccessDenied(_))));
    }

    /// A login-items link the test steers: the next answer, the epoch and who read it.
    struct Scripted {
        answer: Arc<std::sync::Mutex<Result<dyno_core::btm::LoginItemsReply, PlatformError>>>,
        epoch: Arc<std::sync::atomic::AtomicU64>,
        via: Arc<std::sync::Mutex<ReadVia>>,
    }
    impl LoginItemsLink for Scripted {
        fn login_items(&mut self) -> Result<dyno_core::btm::LoginItemsReply, PlatformError> {
            self.answer.lock().unwrap().clone()
        }
        fn last_via(&self) -> ReadVia {
            self.via.lock().unwrap().clone()
        }
        fn epoch(&self) -> u64 {
            self.epoch.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    fn one_login_item() -> dyno_core::btm::LoginItemsReply {
        dyno_core::btm::LoginItemsReply {
            items: vec![BtmItem {
                kind: BtmKind::LoginItem,
                name: "Editor".into(),
                identifier: "4.editor".into(),
                enabled: true,
                exe: Some("/Applications/Editor.app".into()),
                system: false,
            }],
            truncated: 0,
            other_accounts: 0,
        }
    }

    #[test]
    fn a_ready_helper_lists_login_items_beside_launch_agents() {
        let (_d, mut la) = setup();
        la.btm = Box::new(NeedsHelperBtm);
        assert_eq!(la.list().unwrap().len(), 3);
        assert!(matches!(la.btm_via(), ReadVia::NeedsHelper { .. }), "{:?}", la.btm_via());
        let link = Scripted {
            answer: Arc::new(std::sync::Mutex::new(Ok(one_login_item()))),
            epoch: Arc::default(),
            via: Arc::new(std::sync::Mutex::new(ReadVia::Helper)),
        };
        la.use_login_items(Box::new(link));
        let list = la.list().unwrap();
        assert_eq!(list.len(), 4);
        assert!(list.iter().any(|e| e.id == "login:4.editor"));
        assert!(la.unavailable().is_empty());
        assert_eq!(la.btm_via(), ReadVia::Helper);
    }

    #[test]
    fn a_refusal_kept_from_before_the_helper_is_read_again_when_the_helper_comes() {
        let (_d, mut la) = setup();
        let reason = "Login items need administrator rights to read.";
        let (answer, epoch, via) = (
            Arc::new(std::sync::Mutex::new(Err(PlatformError::AccessDenied(reason.into())))),
            Arc::new(std::sync::atomic::AtomicU64::new(0)),
            Arc::new(std::sync::Mutex::new(ReadVia::needs_admin(reason))),
        );
        la.use_login_items(Box::new(Scripted {
            answer: answer.clone(),
            epoch: epoch.clone(),
            via: via.clone(),
        }));
        assert_eq!(la.list().unwrap().len(), 3);
        assert_eq!(la.unavailable(), [Unread::items("login items", reason)]);
        assert!(matches!(la.btm_via(), ReadVia::NeedsHelper { .. }));
        // The person turns the helper on: no refresh is asked for, only the epoch moves.
        *answer.lock().unwrap() = Ok(one_login_item());
        *via.lock().unwrap() = ReadVia::Helper;
        epoch.store(1, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(la.list().unwrap().len(), 4);
        assert_eq!(la.btm_via(), ReadVia::Helper);
    }

    /// Runs the real tools on the machine it is started on: only by hand (`cargo test -- --ignored`), never in CI or an agent's run.
    #[test]
    #[ignore = "runs sfltool and launchctl on this machine"]
    fn this_macs_startup_items_list_without_changing_anything() {
        let mut la = LaunchAgents::for_current_user();
        // Either a list or a reason; never a silent empty list caused by a failed read.
        if let Ok(list) = la.list() {
            assert!(list.iter().all(|e| !e.id.is_empty() && !e.name.is_empty()));
        }
    }
}

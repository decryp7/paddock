//! Dyno's service for the shell's service health (ADR 0010, rule 19): the Dyno agent, which measures everything. The status
//! bar chip lists it; the link to the agent reconnects by itself, so its repair only asks for a fresh look.
//!
//! The decision (what a status means for the chip) is a pure function over the link's [`AgentStatus`]; the hub only reports
//! it.

use crate::dto::{AgentState, AgentStatus};
use crate::link::{AgentLink, Stall};
use gpui::text::t;
use paddock_health::{Cause, Health, RepairAction, ServiceSpec};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// The Dyno agent.
pub const AGENT: &str = "dy.agent";

/// The tray icons: whether the desktop shows them (Linux needs a StatusNotifier host). A line on the chip, with nothing to retry:
/// it clears by itself when a host appears.
pub const TRAY: &str = "dy.tray";

/// The installer's helper program `paddock-setup.exe` (per-machine Windows installs, ADR 0053): a line on the chip when it is not
/// the version of this Dyno, which means the installer could not replace it while it ran. Nothing to retry; running the
/// installer again clears it at the next start.
pub const SETUP: &str = "dy.setup";

/// Dyno itself: a line on the chip when its files were replaced while it ran (Restart Dyno to finish). Nothing to retry; it ends with
/// the restart. Its own row, so clearing it never clears the installer program's mismatch.
pub const UPDATE: &str = "dy.update";

/// How long a repair waits for the link to come back before it says it did not.
const REPAIR_WAIT: Duration = Duration::from_secs(8);

/// Why the agent is down, or `None` when the status is not an outage (running, or still starting up).
pub fn agent_problem(status: &AgentStatus) -> Option<Cause> {
    match status.state {
        AgentState::Running | AgentState::Starting => None,
        AgentState::Restarting => Some(
            Cause::new("Dyno lost the connection to its agent and is reconnecting.")
                .hint("Measurements resume by themselves. If this stays, restart Dyno.")
                .detail(status.message.clone().unwrap_or_default())
                .code("dy.agent.restarting"),
        ),
        AgentState::Failed => Some(
            Cause::new("The Dyno agent is not running.")
                .hint("Dyno keeps trying to start it. If it does not come back, reinstall Dyno.")
                .detail(status.message.clone().unwrap_or_default())
                .code("dy.agent.failed"),
        ),
    }
}

/// Why a long wait for the agent is shown on the chip (a "still starting" with its cause; its button acts on it,
/// [`AgentLink::retry`]). Not an error: the wait goes on, this is information and an action (ADR 0031).
pub fn stall_problem(stall: Stall) -> Cause {
    // The button that [`stall_repair`] brings, with the name that the kit gives it.
    let again = t("health-retry");
    match stall {
        Stall::WaitingForService => Cause::new("Dyno is waiting for the agent that your system starts at login.")
            .hint(format!(
                "If it does not come, click \"{again}\" to start Dyno's own agent, and check Dyno in System Settings, Login Items (macOS) \
                 or the paddock-dyno-agent user service (Linux, .deb package).",
            ))
            .code("dy.agent.waiting-service"),
        Stall::RegisteringService => Cause::new("Waiting for the background service.")
            .hint(format!(
                "Dyno is setting it up and starts no agent of its own until that ends, which can take a couple of minutes. If macOS asks, \
                 allow Dyno in System Settings, General, Login Items. Click \"{again}\" to look again; if the service does not come, Dyno starts \
                 its own agent by itself.",
            ))
            .code("dy.agent.registering-service"),
        Stall::AgentNotAnswering => Cause::new("The Dyno agent is still starting.")
            .hint(format!("A slow disk or a busy computer can take a minute. If it stays, click \"{again}\" to end it and start it once more."))
            .code("dy.agent.starting"),
        Stall::ServiceNotAnswering => Cause::new("Dyno is waiting for the system to answer.")
            .hint(format!("The login service or the agent's files are not answering. Click \"{again}\" to look once more."))
            .code("dy.agent.system-silent"),
        Stall::AgentKeepsFailing => Cause::new("The Dyno agent keeps failing to start.")
            // now: what the button does.
            .hint(format!("Its log is in the Dyno data folder. Click \"{again}\" to start it now; if it stays, reinstall Dyno."))
            .code("dy.agent.keeps-failing"),
        Stall::AgentPaused => Cause::new("The Dyno agent is paused. Paused by macOS or another app.")
            .hint("It continues by itself when it is allowed to run again (an app such as App Tamer or the system stopped it). Dyno waits and does not restart it.")
            .code("dy.agent.paused"),
        Stall::OtherAgentHolds => Cause::new("Another Dyno agent holds the data folder and has not answered.")
            .hint(format!(
                "It may still be starting. If it stays, click \"{again}\"; if the data folder is shared with another computer, quit Dyno there.",
            ))
            .code("dy.agent.other-holds"),
        Stall::AppUpdated => updated_problem(),
        Stall::AgentMismatch => Cause::new("The Dyno agent on this computer does not match this Dyno.")
            .hint(format!("It speaks another protocol, and Dyno was not updated while it ran. Reinstall Dyno, then click \"{again}\"."))
            .code("dy.agent.mismatch"),
        Stall::OtherBuildKeepsComing => Cause::new("Another Dyno install keeps starting another build of the agent.")
            .hint(format!(
                "Dyno stopped asking it to exit. Quit the other Dyno or switch off its login service, then click \"{again}\". \
                 Reinstalling Dyno does not help while the other one runs.",
            ))
            .code("dy.agent.other-build-returns"),
    }
}

/// What the chip offers for a stall: Retry, except for a paused agent (nothing to retry: it continues by itself, ADR 0031).
pub fn stall_repair(stall: Stall) -> Option<RepairAction> {
    match stall {
        Stall::AgentPaused | Stall::AppUpdated => None,
        _ => Some(RepairAction::Retry),
    }
}

/// Why the tray icons are not shown, or `None` when they are: the engine's note, split into what is wrong and what to do.
pub fn tray_problem(availability: &dyno_core::tray_host::TrayAvailability) -> Option<Cause> {
    use dyno_core::tray_host::{TrayAvailability, NO_HOST_ADVICE, NO_HOST_SUMMARY};
    match availability {
        TrayAvailability::Shown => None,
        TrayAvailability::NoHost { .. } => Some(Cause::new(NO_HOST_SUMMARY).hint(NO_HOST_ADVICE).code("dy.tray.no-host")),
    }
}

/// The line for a `paddock-setup.exe` of another version, or `None` when it matches.
pub fn setup_problem(check: &paddock_setup::versioncheck::VersionCheck) -> Option<Cause> {
    check.is_problem().then(|| {
        Cause::new(check.sentence())
            .hint("Run the Dyno installer again.")
            .code("dy.setup.version")
    })
}

/// The line when Dyno's files were replaced while it ran: the new agent is used, the window is the old one.
pub fn updated_problem() -> Cause {
    Cause::new("Dyno was updated.")
        .hint("Restart Dyno to finish: quit it and open it again.")
        .code("dy.update.restart")
}

/// The version the installed `paddock-setup.exe` must have: the program's own (its bytes do not move with a Dyno release), never Dyno's.
pub fn expected_setup_version() -> Option<paddock_setup::versioncheck::Version> {
    paddock_setup::versioncheck::Version::parse(paddock_setup::PROGRAM_VERSION).ok()
}

/// What the reports and the repair reach: the services on the status bar and the link to the agent. Both are made after the services are
/// named, so each is attached once it is there. Clones share them.
#[derive(Clone, Default)]
pub struct Hub {
    health: Arc<OnceLock<Arc<Health>>>,
    link: Arc<OnceLock<Arc<AgentLink>>>,
}

impl Hub {
    /// From now on the reports go to `health`. The first call holds.
    pub fn attach_health(&self, health: Arc<Health>) {
        if self.health.set(health).is_err() {
            crate::logging::warn("the status of Dyno's services was attached a second time; the first one stays");
        }
    }

    /// From now on the repair works on `link`. The first call holds.
    pub fn attach_link(&self, link: Arc<AgentLink>) {
        if self.link.set(link).is_err() {
            crate::logging::warn("the link to the agent was attached to the status a second time; the first one stays");
        }
    }

    /// The link to the agent, once there is one.
    pub fn link(&self) -> Option<Arc<AgentLink>> {
        self.link.get().cloned()
    }

    /// The services, in the order the status bar lists them.
    pub fn services(&self) -> Vec<ServiceSpec> {
        let hub = self.clone();
        // The installer program is reported on Windows only (the per-machine install); it is registered everywhere and stays quiet
        // elsewhere, so the list is the same on every system.
        vec![
            ServiceSpec::new(AGENT, "the Dyno agent").repair(move || hub.reconnect()),
            ServiceSpec::new(TRAY, "the tray icons"),
            ServiceSpec::new(SETUP, "the installer program"),
            ServiceSpec::new(UPDATE, "Dyno itself"),
        ]
    }

    /// The repair: the link reconnects with backoff on its own, so this waits (bounded) for it and says what it found.
    fn reconnect(&self) -> Result<(), Cause> {
        let link = self
            .link
            .get()
            .ok_or_else(|| Cause::new("Dyno is still starting.").hint("Try again in a moment."))?;
        // A wait in progress (starting, the login service, another agent) acts on it; otherwise the link retries by itself.
        link.retry();
        // The wait is on the link's published state, not a poll. cap: a repair says "did not answer" after this long.
        if link.wait_connected(REPAIR_WAIT) {
            return Ok(());
        }
        Err(Cause::new("The Dyno agent did not answer.")
            .hint("Dyno keeps trying to start it. If it does not come back, reinstall Dyno.")
            .code("dy.agent.failed"))
    }

    /// `service` is down with `problem`, or fine again when there is none.
    fn show(&self, service: &str, problem: Option<(Cause, Option<RepairAction>)>) {
        let Some(health) = self.health.get() else {
            crate::logging::info(&format!("the status bar is not set up yet, so it is not told about {service}"));
            return;
        };
        match problem {
            Some((cause, repair)) => {
                health.down(service, cause, repair);
            }
            None if health.is_in_outage(service) => {
                health.ok(service);
            }
            None => {}
        }
    }

    /// Says that Dyno was updated while it ran (its program files are a newer build). It stays until Dyno restarts.
    pub fn report_updated(&self, updated: bool) {
        self.show(UPDATE, updated.then(|| (updated_problem(), None)));
    }

    /// Shows a long wait (with Retry), or that it is over.
    pub fn report_stall(&self, stall: Option<Stall>) {
        self.show(AGENT, stall.map(|s| (stall_problem(s), stall_repair(s))));
    }

    /// Shows the link's status: an outage with its cause, or the recovery.
    pub fn report(&self, status: &AgentStatus) {
        self.show(AGENT, agent_problem(status).map(|cause| (cause, Some(RepairAction::Retry))));
    }

    /// Shows that no host draws the tray icons, or that one does again.
    pub fn report_tray(&self, availability: &dyno_core::tray_host::TrayAvailability) {
        self.show(TRAY, tray_problem(availability).map(|cause| (cause, None)));
    }

    /// Shows what a look at the installed `paddock-setup.exe` found.
    pub fn report_setup(&self, check: &paddock_setup::versioncheck::VersionCheck) {
        self.show(SETUP, setup_problem(check).map(|cause| (cause, None)));
    }
}

/// Checks the installed `paddock-setup.exe` against the version expected (Windows, at start) and reports a mismatch.
#[cfg(windows)]
pub fn check_setup_version(hub: &Hub, install_dir: &std::path::Path) {
    let expected = expected_setup_version();
    let found = paddock_setup::native::fileversion::file_version(&install_dir.join("paddock-setup.exe"));
    if let Err(why) = &found {
        crate::logging::info(&format!("paddock-setup.exe: the version could not be read: {why}"));
    }
    let Some(expected) = expected else { return };
    let check = paddock_setup::versioncheck::compare(found.as_ref().ok(), &expected);
    crate::logging::info(&format!("paddock-setup.exe version check: {}", check.sentence()));
    hub.report_setup(&check);
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_setup_program_of_another_version_is_a_line_with_the_next_step() {
        use paddock_setup::versioncheck::{compare, Version};
        let new = Version::new(1, 1, 0);
        assert!(super::setup_problem(&compare(Some(&new), &new)).is_none());
        let cause = super::setup_problem(&compare(Some(&Version::new(1, 0, 0)), &new)).expect("a mismatch is reported");
        let text = format!("{cause:?}");
        assert!(text.contains("1.0.0") && text.contains("Run the Dyno installer again"), "{text}");
        assert!(
            super::setup_problem(&compare(None, &new)).is_some(),
            "an unreadable version is reported too"
        );
    }

    #[test]
    fn the_installed_setup_program_is_expected_at_its_own_version_not_the_apps() {
        use paddock_setup::versioncheck::Version;
        // paddock-setup.exe has the crate's version (its bytes do not move with an app release): expecting Dyno's version would show
        // "Run the Dyno installer again" on every start, and running the installer cannot fix it.
        assert_eq!(expected_setup_version(), Version::parse(paddock_setup::PROGRAM_VERSION).ok());
    }

    use super::*;

    fn status(state: AgentState, message: Option<&str>) -> AgentStatus {
        AgentStatus::new(state, message.map(str::to_string))
    }

    #[test]
    fn an_app_updated_while_it_runs_is_told_to_restart_with_its_own_cause_code() {
        let cause = updated_problem();
        assert_eq!(cause.code.as_deref(), Some("dy.update.restart"));
        assert!(cause.message.contains("updated") && cause.hint.as_deref().is_some_and(|h| h.contains("Restart Dyno")));
    }

    #[test]
    fn the_updated_notice_has_its_own_service_row_apart_from_the_installer_program() {
        assert_ne!(
            UPDATE, SETUP,
            "clearing the update notice must not clear a paddock-setup.exe mismatch"
        );
        let hub = Hub::default();
        let services = hub.services();
        let ids: Vec<&str> = services.iter().map(ServiceSpec::id).collect();
        assert!(ids.contains(&UPDATE) && ids.contains(&SETUP), "{ids:?}");
    }

    #[test]
    fn a_running_or_starting_agent_is_not_an_outage() {
        assert!(agent_problem(&status(AgentState::Running, None)).is_none());
        assert!(agent_problem(&status(AgentState::Starting, None)).is_none());
    }

    #[test]
    fn a_long_wait_is_shown_with_its_cause_and_a_way_out_but_is_not_an_error_state_of_its_own() {
        for (stall, code, word) in [
            (Stall::WaitingForService, "dy.agent.waiting-service", "login"),
            (Stall::RegisteringService, "dy.agent.registering-service", "background service"),
            (Stall::AgentNotAnswering, "dy.agent.starting", "still starting"),
            (Stall::OtherAgentHolds, "dy.agent.other-holds", "data folder"),
            (Stall::ServiceNotAnswering, "dy.agent.system-silent", "system"),
            (Stall::AgentKeepsFailing, "dy.agent.keeps-failing", "failing"),
            (Stall::OtherBuildKeepsComing, "dy.agent.other-build-returns", "another build"),
            (Stall::AgentMismatch, "dy.agent.mismatch", "Reinstall Dyno"),
        ] {
            let cause = stall_problem(stall);
            assert_eq!(cause.code.as_deref(), Some(code));
            assert!(
                cause.message.contains(word) || cause.hint.as_deref().is_some_and(|h| h.contains(word)),
                "{cause:?}"
            );
            assert!(cause.hint.as_deref().is_some_and(|h| h.contains("\"Try again\"")), "{cause:?}");
        }
        // A stopped agent is paused by macOS or another app: said so, and nothing to retry (ADR 0031).
        let paused = stall_problem(Stall::AgentPaused);
        assert_eq!(paused.code.as_deref(), Some("dy.agent.paused"));
        assert!(paused.message.contains("Paused by macOS or another app"), "{paused:?}");
        assert!(!paused.hint.as_deref().unwrap_or("").contains("Try again"), "{paused:?}");
        assert_eq!(stall_repair(Stall::AgentPaused), None);
        let updated = stall_problem(Stall::AppUpdated);
        assert_eq!(updated.code.as_deref(), Some("dy.update.restart"));
        assert!(
            updated.hint.as_deref().is_some_and(|h| h.contains("Restart Dyno")) && !updated.hint.as_deref().unwrap().contains("Try again")
        );
        assert_eq!(stall_repair(Stall::AppUpdated), None, "an update has nothing to retry");
        assert_eq!(stall_repair(Stall::OtherBuildKeepsComing), Some(RepairAction::Retry));
        assert_eq!(stall_repair(Stall::AgentNotAnswering), Some(RepairAction::Retry));
        // The plain "still starting" status stays no outage: only the stall the link reports after a while is one.
        assert!(agent_problem(&status(AgentState::Starting, Some("still starting"))).is_none());
    }

    #[test]
    fn a_desktop_without_a_tray_host_gets_a_chip_line_with_the_extension_to_turn_on() {
        use dyno_core::tray_host::TrayAvailability;
        assert!(tray_problem(&TrayAvailability::Shown).is_none());
        let cause = tray_problem(&TrayAvailability::no_host()).unwrap();
        assert_eq!(cause.message, "Your desktop isn't showing tray icons.");
        assert!(cause
            .hint
            .as_deref()
            .is_some_and(|h| h.contains("gnome-shell-extension-appindicator")));
        assert_eq!(cause.code.as_deref(), Some("dy.tray.no-host"));
    }

    #[test]
    fn a_lost_or_failed_agent_tells_the_user_what_to_do() {
        let lost = agent_problem(&status(AgentState::Restarting, Some("pipe closed"))).unwrap();
        assert!(lost.hint.as_deref().is_some_and(|h| h.contains("restart Dyno")));
        assert_eq!(lost.detail.as_deref(), Some("pipe closed"));
        let failed = agent_problem(&status(AgentState::Failed, None)).unwrap();
        assert!(failed.hint.as_deref().is_some_and(|h| h.contains("reinstall")));
    }

    fn shown(hub: &Hub) -> Arc<Health> {
        let health = Health::new(hub.services(), Box::new(|_, _| ())).unwrap();
        hub.attach_health(health.clone());
        health
    }

    /// Each report reaches its own row of the status bar and takes it back when the trouble is over.
    #[test]
    fn every_report_shows_an_outage_on_its_row_and_clears_it_again() {
        use dyno_core::tray_host::TrayAvailability;
        use paddock_setup::versioncheck::{compare, Version};
        let hub = Hub::default();
        let health = shown(&hub);
        let (old, new) = (Version::new(1, 0, 0), Version::new(1, 1, 0));
        type Report<'a> = (&'a str, Box<dyn Fn() + 'a>, Box<dyn Fn() + 'a>);
        let reports: [Report<'_>; 5] = [
            (
                AGENT,
                Box::new(|| hub.report(&status(AgentState::Failed, None))),
                Box::new(|| hub.report(&status(AgentState::Running, None))),
            ),
            (
                AGENT,
                Box::new(|| hub.report_stall(Some(Stall::AgentNotAnswering))),
                Box::new(|| hub.report_stall(None)),
            ),
            (
                UPDATE,
                Box::new(|| hub.report_updated(true)),
                Box::new(|| hub.report_updated(false)),
            ),
            (
                TRAY,
                Box::new(|| hub.report_tray(&TrayAvailability::no_host())),
                Box::new(|| hub.report_tray(&TrayAvailability::Shown)),
            ),
            (
                SETUP,
                Box::new(|| hub.report_setup(&compare(Some(&old), &new))),
                Box::new(|| hub.report_setup(&compare(Some(&new), &new))),
            ),
        ];
        for (service, trouble, over) in &reports {
            trouble();
            for id in [AGENT, TRAY, SETUP, UPDATE] {
                assert_eq!(health.is_in_outage(id), id == *service, "{id} while {service} is in trouble");
            }
            over();
            assert!(!health.is_in_outage(service), "{service} is fine again");
        }
    }

    #[test]
    fn only_a_trouble_that_a_retry_can_end_offers_it() {
        let hub = Hub::default();
        let health = shown(&hub);
        let offers = || health.get(AGENT).unwrap().repair;
        hub.report(&status(AgentState::Failed, None));
        assert_eq!(offers(), Some(RepairAction::Retry));
        hub.report_stall(Some(Stall::AgentPaused));
        assert_eq!(offers(), None, "a paused agent continues by itself");
        hub.report_stall(Some(Stall::AgentNotAnswering));
        assert_eq!(offers(), Some(RepairAction::Retry));
    }

    /// Retry reaches the link; before there is one it says so and doesn't wait.
    #[test]
    fn retry_works_on_the_link_and_says_so_while_there_is_none() {
        let hub = Hub::default();
        let health = shown(&hub);
        hub.report(&status(AgentState::Failed, None));
        let early = hub.reconnect().unwrap_err();
        assert!(early.message.contains("still starting"), "{early:?}");
        let rig = crate::testrig::connected();
        hub.attach_link(rig.link.clone());
        health.repair(AGENT).unwrap();
        paddock_testkit::wait::wait_until("the repair ends the outage", || !health.is_in_outage(AGENT));
    }

    #[test]
    fn a_report_before_the_status_bar_is_there_is_dropped_and_harms_nothing() {
        let hub = Hub::default();
        hub.report(&status(AgentState::Failed, None));
        assert!(!shown(&hub).is_in_outage(AGENT));
    }
}

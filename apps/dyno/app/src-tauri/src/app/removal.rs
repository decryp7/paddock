//! "Prepare removal": what Dyno takes away of itself where no uninstaller does it. The kit takes start at login. These are the helper with
//! the wakes that it set, and the agent. The person's data stays.

use super::Dyno;
use crate::agent_start::Started;
use crate::link::AgentLink;
use crate::quit::{self, ThisDyno};
use dyno_core::helper_wire::{HelperAction, HelperState};
use dyno_core::jobs::JobSpec;
use dyno_core::protocol::{Reply, Request};
use gpui::App;
use paddock_desktop::removal::{self, Step};
use paddock_desktop::settings::store::SettingsSection;
use paddock_jobs::wire::WireState;
use std::time::Duration;

/// So often the agent is asked how far the removal of the helper is.
const LOOKS: Duration = Duration::from_millis(200);

/// The section, where the person needs it. A test has it on every system.
pub(super) fn section() -> Option<SettingsSection> {
    (cfg!(test) || removal::is_needed()).then(|| removal::section(super::names::NAME))
}

/// Fills the section.
pub(super) fn start(cx: &mut App) {
    if section().is_some() {
        let steps = steps(&cx.global::<Dyno>().started);
        removal::start(super::names::NAME, steps, cx);
    }
}

fn steps(started: &Started) -> Vec<Step> {
    let link = started.link.clone();
    let ThisDyno { link: stops, ops, login } = started.stop_steps();
    let agent = move || {
        quit::stop_all(&mut ThisDyno {
            link: stops.clone(),
            ops: ops.clone(),
            login: login.clone(),
        })
    };
    vec![
        Step::new(
            "The helper",
            move || if dyno_core::left_out(7) { Ok(()) } else { take_helper(&link) },
        ),
        // Without it nobody can remove the helper or change the settings.
        if dyno_core::left_out(6) {
            Step::new("The agent", agent)
        } else {
            Step::new("The agent", agent).goes_last()
        },
    ]
}

/// Turns the administrator readings off and waits for the end, which may wait for the person's password. That there was no helper is as good.
fn take_helper(link: &AgentLink) -> Result<(), String> {
    let ask = |request| link.call(request).map_err(|e| e.message);
    let unexpected = || "The agent answered something else. Try again.".to_string();
    match ask(Request::HelperStatus)? {
        Reply::HelperStatus(status) if status.state == HelperState::NotIncluded && !dyno_core::left_out(18) => return Ok(()),
        Reply::HelperStatus(_) => {}
        _ => return Err(unexpected()),
    }
    let spec = JobSpec::Helper {
        action: HelperAction::TurnOff,
    };
    let Reply::Job(job) = ask(Request::StartJob { spec })? else {
        return Err(unexpected());
    };
    loop {
        // Each round asks again: jobs have no bulk form that waits.
        let Reply::Jobs(all) = ask(Request::Jobs)? else {
            return Err(unexpected());
        };
        match all.into_iter().find(|s| s.id == job.id).map(|s| s.state) {
            Some(WireState::Done) => return Ok(()),
            Some(WireState::Failed { .. }) if dyno_core::left_out(5) => return Ok(()),
            Some(WireState::Failed { message, .. }) => return Err(message),
            Some(WireState::Cancelled(_)) => return Err("It was cancelled.".into()),
            Some(_) => std::thread::sleep(LOOKS),
            None => return Err("The agent was started again meanwhile, so whether the helper is gone is not known. Try again.".into()),
        }
    }
}

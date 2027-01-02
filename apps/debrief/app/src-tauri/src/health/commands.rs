//! The app's side of service health: the `debrief://service-health` event to every window, the notification a
//! transition raises (one, with the cause `health:<service>`), the two commands and the status probes.

use super::hub::{self, AiHealth, Health, StoreProbe, AI, BROWSER, DOWNLOADS, PLUGINS, STORE};
use crate::app::App;
use crate::app_state::AppState;
use crate::notification_centre::centre::{NewNotice, NoticeAction, NoticeScope, NoticeSeverity, NoticeSource};
use crate::notify::NotificationKind;
use crate::{CmdError, CmdResult};
use debrief_core::ports::StoreError;
use paddock_health::{cause_key, Cause, Change, RepairAction, ServiceState, Snapshot};
use std::sync::Arc;
use std::time::Duration;

/// The event every window listens to; its payload is a [`Snapshot`].
pub const SERVICE_HEALTH_EVENT: &str = "debrief://service-health";

/// How often the supervisors' state is looked at (a crash is also reported at once by the failing call).
const PROBE_EVERY: Duration = Duration::from_secs(3);

/// What a change means for the notification centre: the message of a service that is not working, or nothing.
pub fn notice_for(snapshot: &Snapshot, change: &Change) -> Option<NewNotice> {
    let entry = snapshot.services.iter().find(|s| s.service == change.service)?;
    // The repair in progress keeps the message; the outcome (ok / down again) changes it.
    if !entry.state.is_problem() || entry.state == ServiceState::Repairing {
        return None;
    }
    let cause = entry.cause.as_ref()?;
    let severity = if entry.state == ServiceState::Degraded {
        NoticeSeverity::Warning
    } else {
        NoticeSeverity::Error
    };
    let mut n = NewNotice::new(
        cause_key(&entry.service),
        NoticeSource::Health,
        severity,
        cause.message.clone(),
        NoticeScope::App,
    )
    .body(cause.hint.clone().unwrap_or_default());
    match (entry.repair, &cause.settings) {
        (Some(RepairAction::OpenSettings), Some(section)) => {
            n = n.primary(NoticeAction::OpenSettings {
                section: section.to_string(),
            });
        }
        (Some(RepairAction::OpenSettings), None) | (None, _) => {}
        (Some(_), _) => {
            n = n.primary(NoticeAction::RepairService {
                service: entry.service.clone(),
            });
        }
    }
    Some(n)
}

/// A service changed: every window hears it, and the notification centre raises or resolves its one message.
fn announce(app: &App, snapshot: &Snapshot, change: &Change) {
    if let Err(e) = app.emit(SERVICE_HEALTH_EVENT, snapshot) {
        log::warn!("The service-health event could not be sent: {e}");
    }
    log::info!(Service = change.service.as_str(), State = format!("{:?}", change.to).as_str(); "Service health changed");
    if change.to == ServiceState::Ok {
        crate::notification_centre::resolve_cause(app, &cause_key(&change.service));
    } else if let Some(n) = notice_for(snapshot, change) {
        crate::notification_centre::post(app, None, n, Some(NotificationKind::Attention));
    }
}

/// The registry, announcing through the app's windows and notification centre.
pub(crate) fn made(late: crate::app::LateApp) -> Arc<Health> {
    Health::new(Box::new(move |snapshot, change| {
        if let Some(app) = late.app() {
            announce(&app, snapshot, change);
        }
    }))
}

/// `setup`, plus the process-wide handle for code without an app handle (the engine's error mapping) and the probe of the
/// supervisors. Call from `setup`, after the notification centre.
pub fn init(app: &App) {
    let health = health_of(app).expect("made with the app");
    hub::install(health.clone());
    spawn_probe(app.clone(), health);
}

pub(crate) fn wire_repairs(app: &App, health: &Arc<Health>) {
    let h = app.clone();
    health.set_repair(STORE, move || repair_store(&h));
    let h = app.clone();
    health.set_repair(AI, move || repair_ai(&h));
    let (h, hl) = (app.clone(), health.clone());
    health.set_repair(PLUGINS, move || repair_plugins(&h, &hl));
    let h = app.clone();
    health.set_repair(BROWSER, move || crate::browser::runtime::repair_install(&h));
    let (h, hl) = (app.clone(), health.clone());
    health.set_repair(DOWNLOADS, move || repair_downloads(&h, &hl));
}

/// Restarts the store worker from the shell: forgets the crash history, then starts it and waits for it to answer.
fn repair_store(app: &App) -> Result<(), Cause> {
    let worker = app
        .state::<AppState>()
        .performance
        .worker()
        .ok_or_else(|| Cause::new("The log store is not set up in this run."))?;
    restart_store_worker(&worker)
}

/// Forgets the worker's crash history and starts it, waiting for it to answer. The supervisor lives in the shell, so this does
/// not need the store (or anything the broken worker held) to work.
fn restart_store_worker(worker: &debrief_store_client::StoreWorker) -> Result<(), Cause> {
    worker.reset();
    worker.worker_status().map(|_| ()).map_err(|e| {
        if let StoreError::Busy(why) = e {
            return Cause::new("The log store can't start at this moment.")
                .hint("Try again in a moment.")
                .detail(why);
        }
        let (failure, detail) = crate::engine::classify_worker_failure(&e.to_string());
        Cause::new(failure.message()).hint(failure.hint()).detail(detail)
    })
}

/// Looks at Pitwall again and checks it serves Debrief now (ADR 0070: the AI's only repair is Pitwall's own step).
fn repair_ai(app: &App) -> Result<(), Cause> {
    let core = crate::ai::commands::core(app).map_err(|e| Cause::new(e.message))?;
    if let Some(pw) = core.pitwall() {
        pw.probe();
    }
    crate::ai::pitwall::announce(app, &core);
    let status = core.status();
    if status.pitwall.usable {
        Ok(())
    } else {
        Err(Cause::new("Pitwall does not serve Debrief yet.").detail(status.reason.unwrap_or_default()))
    }
}

/// Lifts every plugin quarantine.
fn repair_plugins(app: &App, health: &Health) -> Result<(), Cause> {
    let (state, windows) = (app.state::<AppState>(), app.state::<crate::windows::Windows>());
    for id in health.quarantined_plugins() {
        crate::plugin_config::reset_plugin_everywhere(windows, state, &id);
    }
    Ok(())
}

/// Runs the download that failed again (as a new job, which reports its own outcome).
fn repair_downloads(app: &App, health: &Health) -> Result<(), Cause> {
    let id = health
        .failed_download()
        .ok_or_else(|| Cause::new("There is no failed download to run again.").hint("Start it again from Settings."))?;
    let jobs = app.state::<crate::jobs::Jobs>();
    match jobs.retry(crate::jobs::JobId(id)) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(Cause::new("That download cannot be run again.").hint("Start it again from Settings.")),
        Err(e) => Err(Cause::new("The download could not be started again.").detail(e)),
    }
}

/// The AI's health from its status: a Pitwall that cannot serve Debrief, once the user connected it or it served before.
pub fn ai_health_of(status: &crate::ai::AiStatus) -> AiHealth {
    if status.pitwall.problem.is_some() {
        AiHealth::EngineLost
    } else {
        AiHealth::Fine
    }
}

/// The AI's health after Pitwall changed (found, lost, connected), without waiting for the next probe.
pub fn refresh_ai_engine(app: &App, status: &crate::ai::AiStatus) {
    if !status.available {
        return;
    }
    let h = app.state::<Arc<Health>>();
    h.ai(ai_health_of(status), status.reason.as_deref());
}

/// One look at the supervisors: the store worker, and Pitwall for the AI assistant.
fn probe(app: &App, health: &Health) {
    if let Some(worker) = app.state::<AppState>().performance.worker() {
        use debrief_ipc::supervisor::ChildState;
        let status = worker.status();
        let now = health.state(STORE).unwrap_or(ServiceState::Ok);
        match hub::probe_store(
            status.state == ChildState::Running,
            status.state == ChildState::Quarantined,
            now,
            health.store_failure(),
        ) {
            StoreProbe::Nothing => {}
            StoreProbe::Running => health.store_running(),
            StoreProbe::Quarantined => health.store_failed(
                crate::engine::store_failure::StoreFailure::Quarantined,
                status.reason.as_deref().unwrap_or_default(),
            ),
            StoreProbe::Restart => {
                // The crash ledger bounds this: after repeated crashes the supervisor quarantines the worker.
                match worker.worker_status() {
                    // It may not start at this moment, and the next look asks again.
                    Ok(_) | Err(StoreError::Busy(_)) => {}
                    Err(e) => {
                        let (failure, detail) = crate::engine::classify_worker_failure(&e.to_string());
                        health.store_failed(failure, &detail);
                    }
                }
            }
        }
    }
    if let Ok(core) = crate::ai::commands::core(app) {
        let s = core.status();
        if s.available {
            health.ai(ai_health_of(&s), s.reason.as_deref());
        }
    }
}

fn spawn_probe(app: App, health: Arc<Health>) {
    let spawned = std::thread::Builder::new().name("service-health-probe".into()).spawn(move || loop {
        std::thread::sleep(PROBE_EVERY);
        probe(&app, &health);
    });
    if let Err(e) = spawned {
        log::warn!("The service-health probe could not start: {e}");
    }
}

fn health_of(app: &App) -> CmdResult<Arc<Health>> {
    Ok(app.state::<Arc<Health>>().clone())
}

/// Every service's state now. A window asks when it starts: a new window must not assume everything is fine.
pub async fn health_snapshot(app: App) -> CmdResult<Snapshot> {
    Ok(health_of(&app)?.snapshot())
}

/// Repairs `service` from the shell (never through the service itself). Returns at once; the state is `repairing`
/// until it ends and the outcome arrives as the usual event.
pub async fn health_repair(app: App, service: String) -> CmdResult<Snapshot> {
    let health = health_of(&app)?;
    let begun = health.repair(&service).map_err(|e| CmdError::invalid(e.to_string()))?;
    crate::activity::domain_event("health.repair", None, &[("Service", &service)]);
    Ok(begun)
}

#[cfg(test)]
pub(crate) mod tests;

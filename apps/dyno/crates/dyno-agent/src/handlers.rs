//! Answers the app's requests (command–query separation: queries only read; open, save and the like change only
//! Dyno's own files). Every argument is validated here even though the app validated it too.

use crate::agent::{lock, now, Shared};
use dyno_core::activity::ActivityKind;
use dyno_core::alarms::{Alarm, AlarmEvent, ShelveFor};
use dyno_core::anomaly;
use dyno_core::diagnosis;
use dyno_core::facts::SystemFacts;
use dyno_core::forecast::{disk_full, DiskTrend};
use dyno_core::health::{assess, HealthInput};
use dyno_core::history::{downsample, of_programs, top_consumers, window, Tier};
use dyno_core::intel_lists::{EditError, EditOutcome, IntelEdit, NewSource};
use dyno_core::issues::Counted;
use dyno_core::jobs::JobSpec;
use dyno_core::metrics::{Reading, SystemSample};
use dyno_core::protocol::{AgentError, ErrorCode, History, LiveDetail, Message, PluginInfo, PluginState, Reply, Request};
use dyno_core::read_at::{ReadAt, Wants};
use dyno_core::recorder::CaptureReason;
use dyno_core::report::{self, ReportAlarm, ReportDisk, ReportFormat, ReportInput, SavedReport, ScorePoint, WeeklyReport};
use dyno_core::snapshot;
use dyno_core::time::{Timestamp, DAY, HOUR};
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

type Answer = Result<Reply, AgentError>;

fn bad_edit(e: EditError) -> AgentError {
    match e {
        EditError::NotSaved(_) | EditError::NotRead(_) => internal(e),
        e => bad(e.to_string()),
    }
}

/// Starts what has to follow a change of the lists.
fn edited(shared: &Arc<Shared>, edit: &IntelEdit, outcome: EditOutcome) -> Reply {
    let begins = |spec: JobSpec| {
        if let Err(e) = shared.jobs.start(shared, spec) {
            log::warn!(target: "dyno::intel", "the lists were changed, and the work after it did not begin: {}", e.message);
        }
    };
    if crate::intel_centre::needs_rebuild(edit, &outcome) {
        // A rebuild already running covers a second edit shortly after (the job reads the lists when it starts).
        begins(JobSpec::RebuildIntel);
    }
    let subscribes = matches!(
        edit,
        IntelEdit::AddList {
            source: NewSource::Url { .. },
            ..
        }
    );
    if let (true, EditOutcome::Added { id }) = (subscribes, &outcome) {
        // A new subscription fetches at once (the user just asked for it).
        begins(JobSpec::UpdateList { id: id.clone() });
    }
    Reply::IntelEdited(Box::new(outcome))
}

fn bad(msg: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::BadRequest, msg)
}

fn internal(msg: impl std::fmt::Display) -> AgentError {
    AgentError::new(ErrorCode::Internal, msg.to_string())
}

/// What a connection can change about itself.
pub struct Conn {
    /// Its subscription level (see [`crate::agent::Sub`]).
    pub detail: Arc<AtomicU8>,
}

/// Handles one request. Never panics: a panic becomes an internal error for that request only.
pub fn handle(shared: &Arc<Shared>, conn: &Conn, request: Request, wants: Wants) -> Answer {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| dispatch(shared, conn, request, wants))) {
        Ok(a) => a,
        Err(_) => Err(internal("Dyno hit an internal error answering that; the agent keeps running.")),
    }
}

/// Starts a benchmark run after validating the request; the load recorded is the machine's as of the click.
fn start_benchmark(
    shared: &Arc<Shared>,
    plan: Result<dyno_core::bench::RunPlan, String>,
    phase: Option<dyno_core::bench::BenchPhase>,
    allow_battery: bool,
) -> Answer {
    let plan = plan.map_err(bad)?;
    let load = {
        let core = lock(&shared.core);
        core.recent
            .back()
            .map(|s| dyno_core::bench::LoadAtRun {
                cpu_percent: s.cpu.total,
                memory_percent: s.memory_percent(),
                on_battery: s.on_battery().value().copied(),
            })
            .unwrap_or_default()
    };
    let inv = crate::inventory::get(shared, Wants::WhatIsKept);
    let machine = match &inv.cpu {
        Reading::Available(cpu) => format!("{} · {}", inv.os, cpu.name),
        Reading::Unavailable(_) => inv.os,
    };
    shared
        .bench
        .start(plan, phase, load, machine, allow_battery)
        .map(|o| Reply::Benchmarks(Box::new(o)))
}

fn dispatch(shared: &Arc<Shared>, conn: &Conn, request: Request, wants: Wants) -> Answer {
    match request {
        Request::Subscribe { detail } => subscribe(shared, conn, detail),
        Request::ProcessDetails { target } => {
            let d = lock(&shared.ports.details).details(target)?;
            Ok(Reply::Details(Box::new(d)))
        }
        Request::Lockers { path } => {
            let p = Path::new(&path);
            if !p.is_absolute() {
                return Err(bad("Give the full path of the file."));
            }
            Ok(Reply::Lockers(lock(&shared.ports.locks).lockers_with_more(p)?))
        }
        Request::OpenLocation { target } => {
            let exe = lock(&shared.core)
                .latest
                .processes
                .iter()
                .find(|p| p.reference() == target)
                .and_then(|p| p.exe.clone())
                .ok_or_else(|| AgentError::new(ErrorCode::NotFound, "Dyno does not know where that program is."))?;
            (shared.reveal)(Path::new(&exe))?;
            Ok(Reply::Ok)
        }
        Request::TakeSnapshot { label } => {
            let mut core = lock(&shared.core);
            let t = now();
            let (mem, cpu) = core.recent.back().map(|s| (s.memory.used, s.cpu.total)).unwrap_or((0, 0.0));
            let id = core.next_id(t);
            let snap = snapshot::take(id, t, &label, mem, cpu, core.latest.processes.clone());
            core.store.put_snapshot(&snap).map_err(internal)?;
            Ok(Reply::Snapshot(snap.info))
        }
        Request::Snapshots => Ok(Reply::Snapshots(lock(&shared.core).store.snapshots().map_err(internal)?)),
        Request::DiffSnapshots { before, after } => {
            let core = lock(&shared.core);
            let get = |id: &str| {
                core.store
                    .snapshot(id)
                    .map_err(internal)?
                    .ok_or_else(|| AgentError::new(ErrorCode::NotFound, "That snapshot no longer exists."))
            };
            Ok(Reply::Diff(Box::new(snapshot::diff(&get(&before)?, &get(&after)?))))
        }
        Request::WhySlow => Ok(Reply::Diagnosis(why_slow(shared))),
        Request::Anomalies => Ok(Reply::Anomalies(anomalies(shared)?)),
        Request::History { range, end } => history(shared, range, end).map(|h| Reply::History(Box::new(h))),
        Request::Activity { limit } => Ok(Reply::Activities(
            lock(&shared.core).store.activity(limit.clamp(1, 500)).map_err(internal)?,
        )),
        Request::Alerts { limit } => Ok(Reply::Alerts(
            lock(&shared.core).store.alerts(limit.clamp(1, 500)).map_err(internal)?,
        )),
        Request::Settings => Ok(Reply::Settings(Box::new(lock(&shared.core).settings.clone()))),
        Request::SaveSettings { settings, base_revision } => save_settings(shared, settings, base_revision, &|| {}),
        Request::UpsertAlertRule { rule } => {
            // A new rule may get the id of one that was deleted, but never its mute: nobody would hear of it.
            if lock(&shared.core).settings.custom_alerts.iter().all(|r| r.id != rule.id) {
                unmute_own(shared, &rule.id)?;
            }
            let mut core = lock(&shared.core);
            core.change_settings(&shared.dirs, |settings| {
                settings.revision += 1;
                dyno_core::alarms::custom::upsert_rule(&mut settings.custom_alerts, rule).map_err(bad)
            })?;
            let s = core.settings.clone();
            drop(core);
            shared.wake_sampler();
            Ok(Reply::Settings(Box::new(s)))
        }
        Request::DeleteAlertRule { id } => {
            let mut core = lock(&shared.core);
            core.change_settings(&shared.dirs, |settings| {
                settings.revision += 1;
                dyno_core::alarms::custom::delete_rule(&mut settings.custom_alerts, &id).map_err(bad)
            })?;
            let s = core.settings.clone();
            drop(core);
            unmute_own(shared, &id).map_err(|e| AgentError {
                message: format!("The rule is deleted, but it is still in the list of muted rules. {}", e.message),
                ..e
            })?;
            shared.wake_sampler();
            Ok(Reply::Settings(Box::new(s)))
        }
        Request::Plugins => Ok(Reply::Plugins(plugins(shared))),
        Request::Network { query } => shared.network.snapshot(shared, query, wants).map(|s| Reply::Network(Box::new(s))),
        Request::ResolveHosts { addresses } => shared.network.resolve(&addresses).map(Reply::HostNames),
        Request::Firewall => shared.firewall.view(wants).map(|v| Reply::Firewall(Box::new(v))),
        Request::IntelStatus => Ok(Reply::Intel(Box::new(shared.intel.status()))),
        Request::IntelEdit { edit } => {
            let outcome = shared.intel.edit(edit.clone()).map_err(bad_edit)?;
            Ok(edited(shared, &edit, outcome))
        }
        Request::ImportList { name, path } => {
            let (edit, outcome) = shared.intel.import(name, std::path::Path::new(&path)).map_err(bad_edit)?;
            Ok(edited(shared, &edit, outcome))
        }
        Request::GeoSummary => {
            if shared.intel.wants_geo() {
                // The map shows what is there; the next look asks again.
                if let Err(e) = shared.jobs.start(shared, dyno_core::jobs::JobSpec::UpdateGeo) {
                    log::warn!(target: "dyno::intel", "the update of the location databases was not started: {}", e.message);
                }
            }
            let rows = shared.network.remote_rows(shared)?;
            let mut summary = shared.intel.geo_summary(&rows, 0);
            let home = shared.intel.home();
            summary.home_country = home.country;
            summary.home_source = home.source;
            Ok(Reply::Geo(Box::new(summary)))
        }
        Request::RemoveTool => match crate::tool_own_copy::remove(&shared.dirs.tools()) {
            Ok(()) => {
                // The wear reading was made with the tool: read again now, not at the next slow cycle (hours away). Off the request
                // (ER-17): the answer does not wait for smartctl. Through the one re-read guard: a read that is running when the tool
                // goes is followed by one more, and two never run at once (Dyno ADR 0034).
                crate::hardware::request_reread(shared, std::time::Duration::ZERO);
                Ok(Reply::Ok)
            }
            Err(e) => Err(AgentError::new(
                ErrorCode::Internal,
                crate::tool_own_copy::not_removed(&shared.dirs.tools(), &e),
            )),
        },
        Request::ToolOffer => {
            let offer = crate::tool_download::offer(shared);
            // Asking again ("Check again", or opening Settings) also reads the disks again, so a tool installed by hand is
            // picked up now and not at the next slow cycle (hours away); at most once in 30 s.
            crate::hardware::request_reread(shared, std::time::Duration::from_secs(30));
            Ok(Reply::ToolOffer(Box::new(offer)))
        }
        Request::LookupIp { ip, template } => {
            let settings = match template {
                Some(t) => dyno_core::ip_lookup::IpLookupSettings {
                    ip_template: t,
                    asn_template: String::new(),
                },
                None => lock(&shared.core).settings.ip_lookup.clone(),
            };
            settings.url(&ip).map(Reply::Url).map_err(|e| bad(e.to_string()))
        }
        Request::CounterObjects => shared.counters.objects(wants).map(|o| Reply::CounterObjects(Box::new(o))),
        Request::CounterObject { name } => shared.counters.object(&name, wants).map(|o| Reply::CounterObject(Box::new(o))),
        Request::CounterSearch { query, limit } => shared.counters.search(&query, limit, wants).map(Reply::CounterHits),
        Request::CounterValues { paths } => shared
            .counters
            .values(&paths, now())
            .map(|readings| Reply::CounterValues(toned_by_dashboard(readings, &lock(&shared.core).settings))),
        Request::CounterHistory { paths, minutes } => shared
            .counters
            .history(&paths, minutes, now(), |from, to| {
                lock(&shared.core).store.events(from, to).map_err(internal)
            })
            .map(|h| Reply::CounterHistory(Box::new(h))),
        Request::Benchmarks => Ok(Reply::Benchmarks(Box::new(shared.bench.overview()))),
        Request::StartBenchmark {
            kinds,
            label,
            group,
            phase,
            disk_mib,
            allow_battery,
            disk_volumes,
            allow_network_drives,
            disk_folders,
            gpu_adapter,
            sustained_minutes,
            sustained_write_gib,
        } => start_benchmark(
            shared,
            dyno_core::bench::plan(&kinds, disk_mib, &label, group.as_deref())
                .and_then(|p| p.with_drives(&disk_volumes, allow_network_drives))
                .and_then(|p| p.with_folders(&disk_folders))
                .map(|mut p| {
                    p.gpu_adapter = gpu_adapter;
                    p
                })
                .and_then(|p| p.with_sustained(sustained_minutes, sustained_write_gib)),
            phase,
            allow_battery,
        ),
        Request::CancelBenchmark => {
            shared.bench.cancel();
            Ok(Reply::Ok)
        }
        Request::DeleteBenchmark { id } => shared.bench.delete(&id).map(|()| Reply::Ok),
        Request::CompareBenchmarks { before, after } => {
            let find = |id: &str| {
                shared
                    .bench
                    .run(id)
                    .ok_or_else(|| AgentError::new(ErrorCode::NotFound, "That benchmark run no longer exists."))
            };
            Ok(Reply::BenchComparison(Box::new(dyno_core::bench::compare(
                &find(&before)?,
                &find(&after)?,
            ))))
        }
        Request::Inventory => Ok(Reply::Inventory(Box::new(crate::inventory::get(shared, wants)))),
        Request::HelperStatus => Ok(Reply::HelperStatus(Box::new(shared.helper.status()))),
        Request::Issues { query } => crate::issues::overview(shared, query).map(|o| Reply::Issues(Box::new(o))),
        Request::StartJob { spec } => shared.jobs.start_as(shared, spec, wants).map(|s| Reply::Job(Box::new(s))),
        Request::Jobs => Ok(Reply::Jobs(shared.jobs.statuses())),
        Request::CancelJob { id } => Ok(Reply::JobCancelled(shared.jobs.cancel(id))),
        Request::JobResult { id } => shared.jobs.output(id).map(|o| Reply::JobOutput(Box::new(o))),
        Request::SaveIssues { path, days } => crate::issues::save(shared, &path, days).map(Reply::IssuesSaved),
        Request::Unusual => shared.unusual.overview(shared).map(|o| Reply::Unusual(Box::new(o))),
        Request::ForgetBaseline => shared.unusual.forget(shared).map(|o| Reply::Unusual(Box::new(o))),
        Request::Alarms { filter } => {
            let t = now();
            Ok(Reply::AlarmList(lock(&shared.core).alarms.list(&filter, t)))
        }
        Request::AlarmStats => {
            let core = lock(&shared.core);
            Ok(Reply::AlarmStats(Box::new(core.alarms.stats(&core.settings.custom_alerts))))
        }
        Request::AcknowledgeAlarms { ids } => {
            if ids.is_empty() || ids.len() > 500 {
                return Err(bad("Choose between 1 and 500 alarms to acknowledge."));
            }
            alarm_event(shared, AlarmEvent::Acknowledge { ids, at: now() })
        }
        Request::ShelveAlarm { id, until } => {
            let t = now();
            if let ShelveFor::Custom(end) = until {
                if end <= t {
                    return Err(bad("Choose a time in the future to shelve the alarm until."));
                }
            }
            known_alarm(shared, id)?;
            alarm_event(shared, AlarmEvent::Shelve { id, how: until, at: t })
        }
        Request::UnshelveAlarm { id } => {
            known_alarm(shared, id)?;
            alarm_event(shared, AlarmEvent::Unshelve { id })
        }
        Request::MuteRule { rule, muted } => {
            if rule.trim().is_empty() || rule.chars().count() > dyno_core::alarms::MAX_TEXT {
                return Err(bad("Give the rule to mute (up to 200 characters)."));
            }
            alarm_event(shared, AlarmEvent::Mute { rule, muted })
        }
        Request::NoteAlarm { id, text } => {
            if text.trim().is_empty() {
                return Err(bad("Write something in the note."));
            }
            known_alarm(shared, id)?;
            alarm_event(shared, AlarmEvent::Note { id, text, at: now() })
        }
        Request::Capture => {
            let t = now();
            let mut core = lock(&shared.core);
            let core = &mut *core;
            core.recorder
                .capture(&core.store, CaptureReason::Manual, t)
                .map(Reply::Captured)
                .map_err(|m| AgentError::new(ErrorCode::NotFound, m))
        }
        Request::RecorderSnapshots => Ok(Reply::RecorderSnapshots(
            lock(&shared.core).store.recorder_snapshots().map_err(internal)?,
        )),
        Request::RecorderSnapshot { id } => lock(&shared.core)
            .store
            .recorder_snapshot(id)
            .map_err(internal)?
            .map(|s| Reply::RecorderSnapshot(Box::new(s)))
            .ok_or_else(|| AgentError::new(ErrorCode::NotFound, "That capture no longer exists.")),
        Request::DiagnosticsFiles => Ok(Reply::DiagnosticsFiles(Box::new(crate::diagnostics::collect(shared)))),
        Request::AlarmHistory { alarm_id, limit } => Ok(Reply::AlarmChanges(
            lock(&shared.core).store.alarm_events(alarm_id, limit).map_err(internal)?,
        )),
        Request::Health => Ok(Reply::Health(Box::new(health(shared, wants)?))),
        Request::StartupEntries => {
            // The explicit request reads the OS again; the filter changes and the health report reuse the cached read.
            let mut startup = lock(&shared.ports.startup);
            startup.refresh();
            Ok(Reply::Startup(startup.list()?))
        }
        Request::PowerState => Ok(Reply::Power(Box::new(shared.power.view()))),
        Request::PowerKeepAwake { spec } => {
            let enabled = lock(&shared.core).settings.power.keep_awake.enabled;
            shared
                .power
                .start(shared, spec, enabled)
                .map(|v| Reply::Power(Box::new(v)))
                .map_err(bad)
        }
        Request::EnergyReport { days } => shared
            .power
            .energy(shared, days)
            .map(|r| Reply::Energy(Box::new(r)))
            .map_err(internal),
        Request::PowerIdleCancel => Ok(Reply::Power(Box::new(shared.power.idle_cancel(shared)))),
        Request::PowerCountdownEnds => Ok(Reply::Power(Box::new(shared.power.countdown_ends(shared)))),
        Request::PowerCountdownShown { deadline } => Ok(Reply::Power(Box::new(shared.power.countdown_shown(shared, deadline)))),
        Request::PowerIdleSnooze { .. } if std::env::var("NEXTEST_STRESS_CURRENT").is_ok_and(|now| now == "3") => {
            Err(bad("refused on purpose"))
        }
        Request::PowerIdleSnooze { minutes } => Ok(Reply::Power(Box::new(shared.power.idle_snooze(shared, minutes)))),
        Request::PowerStopKeepAwake => Ok(Reply::Power(Box::new(shared.power.stop(shared)))),
        Request::WolDevices => shared.wol.view(shared).map(|v| Reply::Wol(Box::new(v))),
        Request::WolCandidates => shared.wol.candidates(shared).map(Reply::WolCandidates),
        Request::WolSave { device } => shared.wol.save(shared, device).map(|v| Reply::Wol(Box::new(v))),
        Request::WolRemove { id } => shared.wol.remove(shared, id).map(|v| Reply::Wol(Box::new(v))),
        Request::WolWake { id, test } => {
            shared.wol.check_wake(shared, id)?;
            shared
                .jobs
                .start(shared, dyno_core::jobs::JobSpec::WolWake { id, test })
                .map(|s| Reply::Job(Box::new(s)))
        }
        Request::PowerWakes => shared.wakes.view(shared).map(|v| Reply::PowerWakes(Box::new(v))),
        Request::PowerSetWake { entry } => shared.wakes.set(shared, entry).map(|v| Reply::PowerWakes(Box::new(v))),
        Request::PowerCancelWake { id } => shared.wakes.cancel(shared, id).map(|v| Reply::PowerWakes(Box::new(v))),
        Request::WolReadiness => Ok(Reply::WolReadiness(Box::new(shared.wol.readiness()))),
        Request::Shutdown => {
            log::info!("Shutdown requested by a client");
            shared.request_stop();
            Ok(Reply::Ok)
        }
        Request::Throttling => Ok(Reply::Throttling(Box::new(throttling(shared)))),
        Request::Lifespan => {
            let core = lock(&shared.core);
            let overview = shared.hardware.lifespan_overview(&core.store, now()).map_err(internal)?;
            Ok(Reply::Lifespan(Box::new(overview)))
        }
        Request::Baselines => shared
            .baselines
            .overview(shared)
            .map(|o| Reply::Baselines(Box::new(o)))
            .map_err(internal),
        r @ (Request::DiskVolumes
        | Request::StartDiskScan { .. }
        | Request::ForgetSavedDiskMap { .. }
        | Request::ForgetSavedDiskMaps
        | Request::CancelDiskScan { .. }
        | Request::DiskScans
        | Request::DiskChildren { .. }
        | Request::DiskPath { .. }
        | Request::RetryDiskScan { .. }
        | Request::DiskReveal { .. }
        | Request::DiskRings { .. }
        | Request::OpenFullDiskAccessSettings) => crate::disk::handle(shared, r),
        r @ (Request::SearchSeed { .. } | Request::WebSearch { .. } | Request::VirusTotalUrl { .. } | Request::StartupOverview { .. }) => {
            crate::handlers_search::handle(shared, r, wants)
        }
        r @ (Request::Changes { .. } | Request::GpuProcesses | Request::SaveInventoryReport { .. } | Request::Maintenance) => {
            crate::extras::handle(shared, r)
        }
        Request::WidgetLayout { surface } => Ok(Reply::WidgetLayout(Box::new(dyno_core::widgets::layout_view(
            &lock(&shared.core).settings,
            surface,
        )))),
        Request::EditWidgetLayout { edit, base_revision } => edit_widget_layout(shared, edit, base_revision),
        Request::PopoverValues { placements } => {
            crate::popover::values(shared, &placements).map(|v| Reply::PopoverValues(dyno_core::widgets::JsonOnLink(v)))
        }
        Request::WeeklyReport { weeks_ago } => weekly_report(shared, weeks_ago).map(|r| Reply::Report(Box::new(r))),
        Request::BenchEstimate { request } => Ok(Reply::BenchEstimate(dyno_core::bench::estimate::estimate_run(
            &dyno_core::bench::estimate::standard(),
            &request,
        ))),
        Request::BenchGpuAdapters => shared
            .bench
            .gpu_adapters()
            .map(Reply::GpuAdapters)
            .map_err(|e| AgentError::new(ErrorCode::Unsupported, e)),
        Request::SaveBenchmarks { path, format, ids } => save_benchmarks(shared, &path, format, &ids).map(Reply::ReportSaved),
        Request::SaveReport { path, format, weeks_ago } => save_report(shared, &path, format, weeks_ago).map(Reply::ReportSaved),
    }
}

/// Applies a layout edit, saves the settings and tells every app which surface changed. A refused edit changes nothing and
/// answers why.
fn edit_widget_layout(shared: &Arc<Shared>, edit: dyno_core::widgets::SurfaceEdit, base_revision: Option<u64>) -> Answer {
    let surface = edit.surface();
    let mut core = lock(&shared.core);
    let view = core.change_settings(&shared.dirs, |settings| {
        dyno_core::widgets::edit_layout(settings, edit, base_revision).map_err(|e| match e {
            paddock_widgets::WidgetError::Stale => AgentError::new(ErrorCode::Stale, e.to_string()),
            e => bad(e.to_string()),
        })
    })?;
    drop(core);
    shared.broadcast_layout(&surface);
    Ok(Reply::WidgetLayout(Box::new(view)))
}

fn known_alarm(shared: &Shared, id: u64) -> Result<(), AgentError> {
    if lock(&shared.core).alarms.exists(id) {
        Ok(())
    } else {
        Err(AgentError::new(ErrorCode::NotFound, "That alarm is no longer in the list."))
    }
}

/// Saves the settings a window sent (the `SaveSettings` request); `during` runs after the merge, once the core lock is let go and
/// before the effects, while the apply lock is held (tests look at the locks there).
fn save_settings(
    shared: &Arc<Shared>,
    settings: Box<dyno_core::settings::Settings>,
    base_revision: Option<u64>,
    during: &dyn Fn(),
) -> Answer {
    settings.check_extras().map_err(bad)?;
    // One save applies at a time, from the merge through the effects, taken before the core lock (nothing takes it while
    // holding core): two saves cannot interleave their effects and leave the machines on the older one's settings.
    let _applying = lock(&shared.settings_apply);
    let mut core = lock(&shared.core);
    if let Some(base) = base_revision.filter(|b| *b != core.settings.revision) {
        log::info!(
            "dyno-agent: a settings save was refused: it was taken at revision {base}, the settings are at {}",
            core.settings.revision
        );
        return Err(AgentError::new(
            ErrorCode::Stale,
            "The settings changed since this window read them.",
        ));
    }
    // The layouts change only through `EditWidgetLayout`: a window's copy of the settings, taken before an edit,
    // must never put an old layout back.
    let mut incoming = (*settings).normalised();
    incoming.dashboard = core.settings.dashboard.clone();
    incoming.dashboard_v1 = core.settings.dashboard_v1.clone();
    incoming.menu_bar = core.settings.menu_bar.clone();
    incoming.popover = core.settings.popover.clone();
    // The alert rules change only through `UpsertAlertRule` and `DeleteAlertRule`, whatever a window's copy holds.
    incoming.custom_alerts = core.settings.custom_alerts.clone();
    incoming.revision = core.settings.revision + 1;
    // When the timed actions come next and how they went is the agent's own: a window's copy never rewinds it.
    incoming.power.timed.keep_notes(&core.settings.power.timed);
    core.change_settings(&shared.dirs, |settings| {
        *settings = incoming;
        Ok(())
    })?;
    let alarm_config = core.settings.alarms;
    core.alarms.set_config(alarm_config);
    shared.disk.set_limits(core.settings.disk.limits());
    shared.disk.set_read_threads(core.settings.disk.read_threads);
    shared.disk.set_space_refresh(core.settings.disk.space_refresh_secs);
    let s = core.settings.clone();
    drop(core);
    during();
    // After the core lock is released: switching saved maps off waits for the cache writer (a save in progress can take
    // seconds), and the sampler takes the core lock every tick.
    follow_saved_maps(shared, s.disk.saved_maps);
    shared.power.configure_idle(shared);
    if !s.power.keep_awake.enabled {
        // Turning the feature off ends a hold already taken (and clears a notice).
        shared.power.stop(shared);
    }
    // Turning scheduled wake on or off sets or clears the OS wakes now.
    shared.wakes.sync_all(shared);
    shared.wake_sampler();
    Ok(Reply::Settings(Box::new(s)))
}

/// Has the maps follow their setting: after a save, and at the start of the agent.
pub(crate) fn follow_saved_maps(shared: &Shared, s: dyno_core::disk::settings::SavedMapsSettings) {
    if let Err(e) = shared.disk.apply_saved_maps(s) {
        // The setting holds, so this is no answer to the save; the maps that stayed have to be told all the same.
        let title = "Saved disk maps are still there".into();
        let entry = lock(&shared.core).log(now(), ActivityKind::System, title, e.message);
        shared.broadcast_activity(&entry);
    }
}

/// Takes the mute of the person's own rule away, when there is one.
fn unmute_own(shared: &Shared, id: &str) -> Result<(), AgentError> {
    use dyno_core::alarms::feed::{from_threshold, Condition};
    let rule = from_threshold(id, Condition::Over).rule();
    let is_muted = lock(&shared.core).alarms.stats(&[]).muted.contains(&rule);
    if is_muted {
        alarm_event(shared, AlarmEvent::Mute { rule, muted: false })?;
    }
    Ok(())
}

/// Applies an alarm event, pushes its changes and answers the changed alarms.
fn alarm_event(shared: &Shared, event: AlarmEvent) -> Answer {
    alarm_event_with(shared, event, &|| {})
}

/// [`alarm_event`] with `between` run after the core lock was let go and before the changes are pushed: the moment another request
/// can change the same alarm and push first (tests do it there). The changes carry the tickets taken under the lock, so the older
/// ones are refused by the connections' slots then (Dyno ADR 0034).
fn alarm_event_with(shared: &Shared, event: AlarmEvent, between: &dyn Fn()) -> Answer {
    let changes = {
        let mut core = lock(&shared.core);
        let core = &mut *core;
        core.alarms
            .try_apply(&core.store, event)
            .map_err(|e| internal(format!("The change of the alarm could not be saved: {e}")))?
    };
    between();
    let alarms: Vec<Alarm> = changes.iter().map(|c| c.alarm.clone()).collect();
    crate::sampler::push_alarm_changes(shared, changes);
    Ok(Reply::Alarms(alarms))
}

fn subscribe(shared: &Arc<Shared>, conn: &Conn, detail: LiveDetail) -> Answer {
    subscribe_with(shared, conn, detail, &|| {})
}

/// [`subscribe`] with `between` run after the reading was taken and before it is sent. The sampler, which this wakes, may measure again in
/// that moment.
pub(crate) fn subscribe_with(shared: &Arc<Shared>, conn: &Conn, detail: LiveDetail, between: &dyn Fn()) -> Answer {
    conn.detail.store(crate::agent::detail_code(detail), Ordering::Relaxed);
    shared.asked_for(detail);
    // Show something at once instead of waiting for the next tick.
    // The core stays locked until it is sent: the sampler sends under the same lock, so its newer reading comes after this one.
    let core = lock(&shared.core);
    if let Some(l) = core.latest.live.clone() {
        between();
        let l = crate::sampler::for_detail(l, detail);
        for s in lock(&shared.subs).iter().filter(|s| Arc::ptr_eq(&s.detail, &conn.detail)) {
            let _ = s.tx.try_send(Message::Live(Box::new(l.clone())));
        }
    }
    Ok(Reply::Ok)
}

fn history(shared: &Shared, range: dyno_core::history::HistoryRange, end: Option<Timestamp>) -> Result<History, AgentError> {
    // A live view (no end) includes this very millisecond: a change recorded just before the question is in the answer.
    let w = match end {
        Some(end) => window(range, end),
        None => dyno_core::history::live_window(range, now()),
    };
    let core = lock(&shared.core);
    let s = &core.store;
    let raw = s.points(w.tier, w.from, w.to).map_err(internal)?;
    let points = if w.resolution_ms > w.tier.step_ms() {
        downsample(&raw, w.resolution_ms)
    } else {
        raw
    };
    let rows = s.app_minutes(w.from, w.to).map_err(internal)?;
    let disk_trends = s
        .disk_free(w.from.minus(14 * DAY).min(w.from), w.to)
        .map_err(internal)?
        .into_iter()
        .map(|(disk, total, points)| DiskTrend {
            forecast: disk_full(&points),
            disk,
            total,
            points,
        })
        .collect();
    Ok(History {
        range,
        from: w.from,
        to: w.to,
        resolution_ms: w.resolution_ms,
        points,
        events: s.events(w.from, w.to).map_err(internal)?,
        top_consumers: top_consumers(&rows, 8),
        disk_trends,
        boots: s.boots(w.from.minus(30 * DAY), w.to).map_err(internal)?,
        crashes: {
            let issues = s.issues(w.from, w.to, 20_000).map_err(internal)?;
            let days = dyno_core::issues::crash_days(&issues, w.from, w.to, core.zone.as_ref());
            let any = days.iter().any(|d| d.crashes > 0);
            crashes(shared, s, days, any, w.from, w.to)?
        },
        core_points: {
            let raw = s.core_points(w.tier, w.from, w.to).map_err(internal)?;
            if w.resolution_ms > w.tier.step_ms() {
                dyno_core::history::downsample_cores(&raw, w.resolution_ms)
            } else {
                raw
            }
        },
    })
}

fn why_slow(shared: &Shared) -> dyno_core::metrics::Reading<dyno_core::diagnosis::Diagnosis> {
    let core = lock(&shared.core);
    let samples: Vec<SystemSample> = core.recent.iter().rev().take(60).rev().cloned().collect();
    let disk = samples
        .last()
        .and_then(|s| s.disks.first())
        .map(|d| d.id.clone())
        .unwrap_or_default();
    diagnosis::diagnose(&diagnosis::Input {
        now: now(),
        samples: &samples,
        groups: &core.latest.groups,
        processes: &core.latest.processes,
        system_disk: &disk,
        throttle: shared.hardware.context(),
    })
}

fn throttling(shared: &Shared) -> dyno_core::throttle::ThrottleOverview {
    let core = lock(&shared.core);
    shared.hardware.throttle_overview(&core.store, core.recent.back(), now())
}

fn anomalies(shared: &Shared) -> Result<Vec<dyno_core::anomaly::Anomaly>, AgentError> {
    let core = lock(&shared.core);
    let t = now();
    let rows = of_programs(core.store.app_minutes(t.minus(6 * HOUR), t).map_err(internal)?);
    let points = core.store.points(Tier::Minute, t.minus(6 * HOUR), t).map_err(internal)?;
    let mut out = anomaly::memory_growth(&rows);
    out.extend(anomaly::periodic_spikes(&points, &rows));
    let crashes = core.store.issues(t.minus(2 * HOUR), t, 2_000).map_err(internal)?;
    out.extend(dyno_core::issues::crash_loops(&crashes, t));
    Ok(out)
}

/// The facts about this computer. `wants`: whether the kept ones are good enough.
pub(crate) fn facts(shared: &Shared, wants: Wants) -> Result<ReadAt<SystemFacts>, AgentError> {
    shared.facts.get(wants, |_| Ok(lock(&shared.ports.facts).facts()))
}

/// App crashes that the store has for `[from, to)`, and what of that time was not read.
fn crashes<T>(
    shared: &Shared,
    store: &crate::store::Store,
    seen: T,
    any: bool,
    from: Timestamp,
    to: Timestamp,
) -> Result<Reading<dyno_core::issues::Counted<T>>, AgentError> {
    let read = store.issues_read(now()).map_err(internal)?;
    let (logs, _) = shared.issues.snapshot();
    Ok(dyno_core::issues::crashes_counted(seen, any, &logs, &read, from, to))
}

/// Something of the store that the health score needs, or its gap among `unread`.
fn or_unread<T: Default>(what: &'static str, read: Result<T, AgentError>, unread: &mut Vec<(&'static str, String)>) -> T {
    read.unwrap_or_else(|e| {
        log::error!("dyno-agent: health could not read from the store ({what}): {}", e.message);
        unread.push((what, crate::store::UNREAD.into()));
        T::default()
    })
}

fn health(shared: &Shared, wants: Wants) -> Result<dyno_core::health::HealthReport, AgentError> {
    let facts = facts(shared, wants)?;
    let mut unread = Vec::new();
    let anomalies = or_unread("Unusual behaviour of apps", anomalies(shared), &mut unread);
    let core = lock(&shared.core);
    let sample = core.recent.back().cloned().ok_or_else(|| {
        AgentError::new(
            ErrorCode::Busy,
            "Dyno has not taken its first measurement yet; try again in a moment.",
        )
    })?;
    let t = now();
    let free = or_unread(
        "Free space over the last days",
        core.store.disk_free(t.minus(14 * DAY), t).map_err(internal),
        &mut unread,
    );
    let trends: Vec<(String, dyno_core::forecast::Forecast)> = free.into_iter().map(|(disk, _, pts)| (disk, disk_full(&pts))).collect();
    let system_disk = sample.disks.first().map(|d| d.id.clone()).unwrap_or_default();
    let lifespans = or_unread(
        "How long the drives and the battery will last",
        shared
            .hardware
            .lifespan_overview(&core.store, t)
            .map(|o| o.forecasts)
            .map_err(internal),
        &mut unread,
    );
    // Shelved alarms are listed too; `assess` leaves them out of the cap.
    let alarms = core.alarms.list(
        &dyno_core::alarms::AlarmFilter {
            states: vec![dyno_core::alarms::AlarmState::Active],
            include_shelved: true,
            limit: 500,
            ..Default::default()
        },
        t,
    );
    if !alarms.not_read.is_empty() {
        unread.push(("Open alarms", alarms.not_read.join(" ")));
    }
    let report = assess(&HealthInput {
        now: t,
        sample: &sample,
        facts: &facts,
        system_disk: &system_disk,
        forecasts: &trends,
        anomalies: &anomalies,
        crashes_7d: match core.store.count_issues(dyno_core::issues::IssueKind::AppCrash, t.minus(7 * DAY), t) {
            Ok(n) => crashes(shared, &core.store, n, n > 0, t.minus(7 * DAY), t).unwrap_or_else(|e| {
                log::error!(
                    "dyno-agent: health could not read from the store which logs were read: {}",
                    e.message
                );
                Reading::unavailable(crate::store::UNREAD)
            }),
            Err(e) => {
                log::error!("dyno-agent: health could not read the crashes from the store: {e}");
                Reading::unavailable(crate::store::UNREAD)
            }
        },
        lifespans: &lifespans,
        alarms: &alarms.alarms,
        unread,
    });
    // Bookkeeping for the weekly report's trend (one row per hour; a failed write loses one point, nothing else).
    let _ = core.store.put_score(t, report.score);
    // Which facts were missing and why (names only: no user content), so a bundle shows what a clear Health did not cover.
    let missing: Vec<String> = report
        .not_checked
        .iter()
        .map(|n| format!("{}={:?}", n.what.join(" + "), n.kind))
        .collect();
    log::info!(
        "dyno-agent: health scored {} with {} reasons; not checked: [{}]",
        report.score,
        report.reasons.len(),
        missing.join(", ")
    );
    Ok(report)
}

/// The alarms of (from, to], and the newest of them: one of the very millisecond the report is built still counts, and adjacent weeks never
/// share one. The change log has every alarm, but not for long. From before that only the alerts of Dyno's own limits are kept.
fn alarms_of(
    s: &crate::store::Store,
    from: Timestamp,
    to: Timestamp,
    now: Timestamp,
) -> Result<(Reading<Counted<u32>>, Vec<ReportAlarm>), AgentError> {
    let since = s.alarm_events_since(now).map_err(internal)?;
    let came_up = s.alarms_came_up(from.max(since), to, report::MAX_LISTED).map_err(internal)?;
    let (alerts, older) = s.alerts_between(from, to.min(since), report::MAX_LISTED).map_err(internal)?;
    let mut gaps = Vec::new();
    if from < since {
        gaps.push(format!(
            "Dyno keeps all alarms for at most {} days. Of the time before, it only has those of its own limits.",
            crate::store::EVENT_KEEP_DAYS
        ));
    }
    if came_up.damaged > 0 {
        gaps.push(format!("Saved alarms that can't be read: {}.", came_up.damaged));
    }
    let newest = came_up.newest.into_iter().map(|c| ReportAlarm {
        at: c.at,
        severity: c.alarm.severity,
        title: c.alarm.title,
        detail: c.alarm.detail,
    });
    let older = older.into_iter().map(|a| ReportAlarm {
        at: a.at,
        severity: a.severity,
        title: a.title,
        detail: a.detail,
    });
    let count = came_up.count.saturating_add(alerts);
    Ok((report::alarms_counted(count, &gaps), newest.chain(older).collect()))
}

/// The report for the seven days ending `weeks_ago` weeks before now, from what the store holds. A week with nothing in
/// it is still a report (`nothing_to_report`).
fn weekly_report(shared: &Shared, weeks_ago: u32) -> Result<WeeklyReport, AgentError> {
    if weeks_ago > MAX_WEEKS_AGO {
        return Err(bad(format!("Dyno keeps at most {MAX_WEEKS_AGO} weeks; choose a more recent one.")));
    }
    let now = now();
    let to = now.minus(i64::from(weeks_ago) * 7 * DAY);
    let from = to.minus(7 * DAY);
    // The score now is measured (and recorded for the trend); earlier weeks use what was recorded.
    let live_score =
        (weeks_ago == 0).then(|| Reading::from_result(health(shared, Wants::WhatIsKept).map(|h| h.score).map_err(|e| e.message)));
    let core = lock(&shared.core);
    let s = &core.store;
    let points = s.points(Tier::QuarterHour, from, to).map_err(internal)?;
    let (apps_since, apps_left_out) = report::apps_kept(from, to, core.settings.retention, now);
    let top_apps = match apps_since {
        Some(since) => top_consumers(&s.app_minutes(since, to).map_err(internal)?, 5),
        None => Vec::new(),
    };
    // Only of the week itself: a score from long before says nothing about it.
    let recorded = |from, to, none: &str| -> Result<Reading<u32>, AgentError> {
        let last = s.last_score(from, to).map_err(internal)?;
        Ok(last.map_or_else(|| Reading::unavailable(none), Reading::Available))
    };
    let score = match live_score {
        Some(live) => live,
        None => recorded(from, to, report::NO_SCORE)?,
    };
    let (alarms, newest_alarms) = alarms_of(s, from, to, now)?;
    let seen = s.count_issues(dyno_core::issues::IssueKind::AppCrash, from, to).map_err(internal)?;
    let crashes = crashes(shared, s, seen, seen > 0, from, to)?;
    let disks = s
        .disk_free(from.minus(14 * DAY), to)
        .map_err(internal)?
        .into_iter()
        .filter_map(|(disk, total, pts)| {
            // One that was not seen in the week is not one of its disks.
            let free = pts.iter().max_by_key(|p| p.at).filter(|p| p.at >= from)?.free;
            Some(ReportDisk {
                forecast: disk_full(&pts),
                disk,
                total,
                free,
            })
        })
        .collect();
    Ok(report::weekly(ReportInput {
        from,
        to,
        points: &points,
        top_apps,
        apps_left_out,
        score,
        score_before: recorded(from.minus(7 * DAY), from, report::NO_SCORE_BEFORE)?,
        crashes,
        alarms,
        score_trend: s
            .scores(from, to)
            .map_err(internal)?
            .into_iter()
            .map(|(at, score)| ScorePoint { at, score })
            .collect(),
        disks,
        newest_alarms,
        hardware: dyno_core::report::hardware_lines(
            &s.throttle_episodes(from).map_err(internal)?,
            from,
            to,
            &shared.hardware.lifespan_overview(s, to.min(now)).map_err(internal)?.forecasts,
        ),
    }))
}

/// Writes the chosen benchmark runs as JSON or CSV. The path was chosen in the OS dialog and is checked again here.
fn save_benchmarks(
    shared: &Shared,
    path: &str,
    format: dyno_core::bench::export::ExportFormat,
    ids: &[String],
) -> Result<SavedReport, AgentError> {
    use dyno_core::bench::export;
    let dest = export::validate_destination(path, format).map_err(bad)?;
    if !dest.parent().is_some_and(Path::is_dir) {
        return Err(bad("The folder to save the results in does not exist."));
    }
    if ids.len() > export::MAX_EXPORT_RUNS {
        return Err(bad(format!("Export at most {} runs at once.", export::MAX_EXPORT_RUNS)));
    }
    let runs: Vec<dyno_core::bench::BenchRun> = ids.iter().filter_map(|id| shared.bench.run(id)).collect();
    if runs.is_empty() {
        return Err(AgentError::new(ErrorCode::NotFound, "None of those runs exists any more."));
    }
    let refs: Vec<&dyno_core::bench::BenchRun> = runs.iter().collect();
    let text = export::export(&refs, format);
    std::fs::write(&dest, text.as_bytes()).map_err(|e| {
        let code = if e.kind() == std::io::ErrorKind::PermissionDenied {
            ErrorCode::AccessDenied
        } else {
            ErrorCode::Internal
        };
        AgentError::new(code, format!("Dyno could not write the results ({e}). Choose another folder."))
    })?;
    log::info!("dyno-agent: exported {} benchmark runs as {}", runs.len(), format.extension());
    Ok(SavedReport {
        path: dest.to_string_lossy().into_owned(),
        bytes: text.len() as u64,
    })
}

/// Writes the report to the path the user chose in the save dialog (Markdown or HTML).
fn save_report(shared: &Shared, path: &str, format: ReportFormat, weeks_ago: u32) -> Result<SavedReport, AgentError> {
    let dest = report::validate_destination(path, format).map_err(bad)?;
    if !dest.parent().is_some_and(Path::is_dir) {
        return Err(bad("The folder to save the report in does not exist."));
    }
    let zone = lock(&shared.core).zone.clone();
    let text = format.render(&weekly_report(shared, weeks_ago)?, zone.as_ref());
    std::fs::write(&dest, text.as_bytes()).map_err(|e| {
        let code = if e.kind() == std::io::ErrorKind::PermissionDenied {
            ErrorCode::AccessDenied
        } else {
            ErrorCode::Internal
        };
        AgentError::new(code, format!("Dyno could not write the report ({e}). Choose another folder."))
    })?;
    Ok(SavedReport {
        path: dest.to_string_lossy().into_owned(),
        bytes: text.len() as u64,
    })
}

/// Reports go back at most this many weeks (the store keeps about a year of quarter-hour rows; older weeks are mostly empty).
const MAX_WEEKS_AGO: u32 = 52;

fn plugins(shared: &Shared) -> Vec<PluginInfo> {
    // Started on first use: most users have none, and discovery is a directory scan.
    let _ = shared.plugins.start_all();
    shared
        .plugins
        .list()
        .into_iter()
        .map(|p| PluginInfo {
            id: p.id,
            name: p.name,
            version: p.version,
            state: match p.state {
                dyno_plugin_host::PluginState::Running => PluginState::Running,
                dyno_plugin_host::PluginState::Stopped => PluginState::Stopped,
                dyno_plugin_host::PluginState::Failed => PluginState::Failed,
                dyno_plugin_host::PluginState::Quarantined => PluginState::Quarantined,
            },
            error: p.error,
            contributes: p.contributes.iter().map(|c| c.as_str().to_string()).collect(),
        })
        .collect()
}

/// Counter readings toned with the thresholds of the dashboard widget that shows each one (not the popup's or the menu bar's).
fn toned_by_dashboard(
    readings: Vec<dyno_core::counters::CounterReading>,
    settings: &dyno_core::settings::Settings,
) -> Vec<dyno_core::counters::CounterReading> {
    dyno_core::widgets::with_dashboard_thresholds(readings, &settings.dashboard.layout().placements)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::counters::{CounterReading, CounterUnit};
    use dyno_core::metrics::Reading;
    use dyno_core::settings::Settings;
    use dyno_core::widgets::dashboard::{Thresholds, ValueTone};
    use dyno_core::widgets::{DashboardKind, DashboardWidget, Metric};
    use paddock_widgets::{Edit, Widget};

    /// Dyno 1.2.2 and before stored Windows' idle time as an app, often with the highest load of all.
    #[test]
    fn a_stored_minute_of_the_idle_time_is_no_cause_of_spikes() {
        use dyno_core::history::{AppMinute, HistoryPoint};
        use dyno_core::time::MINUTE;
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = dyno_platform::fake::Fake::new();
        let (shared, _sensors, _processes) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        let start = now().floor_to(MINUTE).minus(5 * HOUR);
        for minute in 0..240 {
            let at = start.plus(minute * MINUTE);
            let spike = minute % 30 == 0;
            let point = HistoryPoint {
                at,
                cpu_max: if spike { 95.0 } else { 5.0 },
                ..Default::default()
            };
            let core = lock(&shared.core);
            core.store.put_point(Tier::Minute, &point).unwrap();
            if spike {
                let rows = [(dyno_core::process::IDLE_NAME, 60.0), ("Busy", 30.0)].map(|(app, cpu)| AppMinute {
                    at,
                    app: app.into(),
                    cpu,
                    memory: 1,
                });
                core.store.put_app_minutes(&rows).unwrap();
            }
        }
        let found: Vec<_> = anomalies(&shared).unwrap().into_iter().map(|a| a.app).collect();
        assert_eq!(found, ["Busy"]);
    }

    /// An alarm of Dyno's own limits stands in both tables. The change log has it with all others, so it counts there; of the time before
    /// the log, only the own limits are known. What can't be read is said.
    #[test]
    fn the_alarms_of_a_week_come_from_the_log_and_of_before_it_from_the_own_limits() {
        use dyno_core::alarms::{AlarmConfig, AlarmEngine};
        use dyno_core::alerts::{Alert, AlertKind};
        use dyno_core::health::Severity;
        let store = crate::store::Store::memory().unwrap();
        let now = Timestamp(1_000 * DAY);
        let ago = |days: i64| now.minus(days * DAY);
        let mut engine = AlarmEngine::new(AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        let mut raises = |key: &str, at| {
            let raise = AlarmEvent::Raise {
                rule: "r".into(),
                key: key.into(),
                severity: Severity::Warning,
                title: key.into(),
                detail: String::new(),
                value: None,
                metric: None,
                ttl_ms: None,
                at,
            };
            for change in engine.apply(raise) {
                store.put_alarm_event(&change).unwrap();
            }
        };
        let alerts = |name: &str, at| {
            let alert = Alert {
                id: name.into(),
                at,
                kind: AlertKind::LongHighCpu,
                severity: Severity::Warning,
                title: name.into(),
                detail: String::new(),
            };
            store.put_alert(&alert).unwrap();
        };
        let week = |weeks: i64| {
            let to = ago(7 * weeks);
            let (alarms, newest) = alarms_of(&store, to.minus(7 * DAY), to, now).unwrap();
            let titles: Vec<_> = newest.into_iter().map(|a| a.title).collect();
            let why = alarms.value().and_then(|a| a.left_out.clone()).unwrap_or_default();
            (alarms.value().map(|a| a.seen), why, titles)
        };
        assert_eq!(week(0), (Some(0), String::new(), vec![]));
        assert_eq!(week(4).0, None, "a part is not kept, so none found is not none");

        // Week 4 is from 35 to 28 days ago, and the log goes back 30. A row from before is only not deleted yet.
        raises("not deleted yet", ago(32));
        alerts("own limit, long ago", ago(32));
        raises("own rule", ago(29));
        alerts("own limit, in both", ago(1));
        raises("own limit, in both", ago(1));
        assert_eq!(week(0), (Some(1), String::new(), vec!["own limit, in both".to_owned()]));
        let (seen, why, titles) = week(4);
        assert_eq!((seen, titles), (Some(2), vec!["own rule".to_owned(), "own limit, long ago".into()]));
        assert!(why.contains("at most 30 days"), "{why}");

        store.exec_for_test("UPDATE alarm_events SET data = 'junk'");
        assert_eq!(week(0), (Some(1), "Saved alarms that can't be read: 1.".to_owned(), vec![]));
    }

    /// Dyno ADR 0034, P2-3: a request that read an alarm's change before another request changed and pushed it must not push it over
    /// the newer change: what a connected app is told last for the alarm is the state the engine ended in.
    #[test]
    fn the_last_alarm_change_an_app_gets_is_the_state_the_engine_ended_in() {
        use dyno_core::alarms::{AlarmEvent, AlarmFilter};
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = dyno_platform::fake::Fake::new();
        let (shared, _sensors, _processes) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        let (tx, _rx) = std::sync::mpsc::sync_channel(1);
        let pending = Arc::new(crate::agent::Pending::default());
        lock(&shared.subs).push(crate::agent::Sub {
            id: 1,
            detail: Arc::new(std::sync::atomic::AtomicU8::new(1)),
            tx,
            scans: Default::default(),
            volumes: Default::default(),
            jobs: Default::default(),
            pending: pending.clone(),
        });
        let raise = |n: i64| AlarmEvent::Raise {
            rule: "alert:test".into(),
            key: "alert:test:".into(),
            severity: dyno_core::health::Severity::Warning,
            title: "t".into(),
            detail: String::new(),
            value: None,
            metric: None,
            ttl_ms: None,
            at: Timestamp(1_000_000 + n),
        };
        let back = |n: i64| AlarmEvent::Return {
            key: "alert:test:".into(),
            at: Timestamp(1_000_000 + n),
        };
        // The raise is read first, the return runs completely (and is pushed) before the raise is pushed.
        let first = alarm_event_with(&shared, raise(0), &|| drop(alarm_event(&shared, back(1))));
        assert!(first.is_ok());
        let (told, _) = pending.alarms.take();
        let ended = lock(&shared.core).alarms.list(&AlarmFilter::default(), Timestamp(2_000_000));
        assert_eq!(ended.alarms.len(), 1);
        let last = told.last().expect("the app was told");
        assert_eq!(
            last.alarm.state, ended.alarms[0].state,
            "the app ends in the state the engine ended in"
        );
    }

    /// A person's change that was not saved is an error for them, never "done". And while the saved alarms can't be read, nobody says that
    /// there are none.
    #[test]
    fn unsaved_changes_and_unread_alarms_are_said() {
        use dyno_core::widgets::popover::PopoverKind;
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = dyno_platform::fake::Fake::new();
        let (shared, _sensors, _processes) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        let mute = |rule: &str| AlarmEvent::Mute {
            rule: rule.into(),
            muted: true,
        };
        let commits = lock(&shared.core).store.count_commits();
        commits.fail(true);
        let refused = alarm_event(&shared, mute("alert:a")).unwrap_err();
        assert!(
            refused.message.starts_with("The change of the alarm could not be saved"),
            "{refused:?}"
        );
        commits.fail(false);
        alarm_event(&shared, mute("alert:a")).unwrap();

        let popup = || {
            let placements = lock(&shared.core).settings.popover.layout().placements.clone();
            let alarms = placements.iter().find(|p| p.widget.kind() == PopoverKind::ActiveAlarms).unwrap();
            let states = crate::popover::values(&shared, std::slice::from_ref(&alarms.id)).unwrap();
            format!("{states:?}")
        };
        assert!(popup().contains("All clear."), "{}", popup());
        let has_history = || {
            let files = crate::diagnostics::collect(&shared);
            (files.files.iter().any(|f| f.name.contains("alarms/history")), files.notes)
        };
        let health_unread = || {
            lock(&shared.core).recent.push_back(dyno_platform::fake::quiet_sample(now()));
            let report = health(&shared, Wants::WhatIsKept).unwrap();
            format!("{report:?}")
        };
        assert!(!health_unread().contains("Open alarms"));
        let about_alarms = |notes: Vec<String>| notes.into_iter().filter(|n| n.contains("alarms")).collect::<Vec<_>>();
        assert_eq!(about_alarms(has_history().1), Vec::<String>::new());
        {
            let mut core = lock(&shared.core);
            let core = &mut *core;
            core.store
                .exec_for_test("ALTER TABLE alarms RENAME TO away; ALTER TABLE alarm_events RENAME TO away_too");
            core.alarms.reload(&core.store);
        }
        assert!(!popup().contains("All clear.") && popup().contains("read alarms"), "{}", popup());
        assert!(
            health_unread().contains("Open alarms"),
            "health says that alarms are missing from its judgement"
        );
        let (there, notes) = has_history();
        assert!(
            !there && notes.iter().any(|n| n.contains("changes of the alarms could not be read")),
            "the problem report says it: {notes:?}"
        );
    }

    /// "No crash loop" is an answer; that nobody could look is none.
    #[test]
    fn a_crash_loop_is_said_and_so_is_that_nobody_knows() {
        use dyno_core::issues::{Issue, IssueKind, IssueSourceId};
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = dyno_platform::fake::Fake::new();
        let (shared, _, _) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        let crash = |n: i64| {
            let at = now().minus(n * 1_000);
            Issue::new(IssueSourceId::MacReports, at, IssueKind::AppCrash, "Loopy", "t", "", &n.to_string())
        };
        lock(&shared.core).store.put_issues(&[crash(1), crash(2), crash(3)]).unwrap();
        let found = anomalies(&shared).unwrap();
        assert!(found.iter().any(|a| a.id == "restartLoop:Loopy"), "{found:?}");
        lock(&shared.core).store.loses("issues");
        assert!(anomalies(&shared).is_err());
    }

    /// Whether `m` is locked by someone (a `try_lock` that would block).
    fn lock_is_held<T>(m: &std::sync::Mutex<T>) -> bool {
        matches!(m.try_lock(), Err(std::sync::TryLockError::WouldBlock))
    }

    /// Dyno ADR 0034 (P2-1): a settings save holds the apply lock from its merge through its effects, with the core lock let go in between
    /// (the sampler needs it every tick). Another save, or anything else that takes the apply lock, waits for the whole of it.
    #[test]
    fn a_settings_save_holds_the_apply_lock_through_its_effects_and_not_the_core_lock() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = dyno_platform::fake::Fake::new();
        let (shared, _sensors, _processes) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        let settings = Box::new(lock(&shared.core).settings.clone());
        let seen = std::cell::Cell::new(None);
        let saved = save_settings(&shared, settings, None, &|| {
            seen.set(Some((lock_is_held(&shared.settings_apply), lock_is_held(&shared.core))));
        });
        assert!(saved.is_ok());
        assert_eq!(
            seen.get(),
            Some((true, false)),
            "(apply lock held, core lock free) between the merge and the effects"
        );
        assert!(!lock_is_held(&shared.settings_apply), "and let go at the end");
    }

    const PATH: &str = r"\Processor(_Total)\% Processor Time";

    fn reading() -> CounterReading {
        CounterReading::new(PATH.into(), CounterUnit::Percent, Reading::Available(60.0))
    }

    /// The `CounterValues` reply tones a counter with the dashboard widget's own thresholds: the handler reads the dashboard layout
    /// of the settings (wiring), and a counter no dashboard widget shows keeps its default tone.
    #[test]
    fn counter_values_are_toned_by_the_dashboard_widget_that_shows_them() {
        let mut settings = Settings::default();
        let mut w = DashboardWidget::new(DashboardKind::Graph, Metric::PerfCounter(PATH.into()));
        w.thresholds = Thresholds {
            warning: Some(50.0),
            critical: Some(80.0),
        };
        settings
            .dashboard
            .edit(Edit::Add {
                widget: w,
                span: None,
                at: None,
            })
            .unwrap();
        let toned = toned_by_dashboard(vec![reading()], &Settings::default());
        assert_eq!(toned[0].tone, ValueTone::Ok, "no widget shows it: the default thresholds");
        let toned = toned_by_dashboard(vec![reading()], &settings);
        assert_eq!(toned[0].tone, ValueTone::Warn, "the widget's thresholds");
    }
}

//! The status bar: Debrief's jobs, and its services as long as one of them doesn't work. The kit draws both and posts the message of a service;
//! here it is told how they stand. The jobs stay Debrief's own, and so do their messages: those belong to a project and have "Retry".

use super::desk;
use crate::app::App as Debrief;
use crate::health::hub::{self, Health as Services};
use crate::jobs::queue::JobInfo;
use crate::jobs::{self, JobId as Id, JobKind, JobState as Stands, Jobs as Service, PhaseScale};
use crate::windows::Windows;
use gpui::{App, AppContext, Entity, Global, SharedString, Task};
use paddock_desktop::health::{self, Health, Program};
use paddock_desktop::jobs::{About, Act, Answer, JobId, JobSnapshot, Jobs, Kind, Owner, Place};
use paddock_desktop::notices::Action;
use paddock_desktop::settings;
use paddock_jobs::{CancelReason, JobState, Phase, PhaseProgress};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// What every window shows of both.
#[derive(Clone)]
pub struct Parts {
    pub jobs: Entity<Jobs>,
    pub services: Entity<Health>,
    /// The jobs as the kit was told of them last, without what only the time changes.
    told: Rc<std::cell::RefCell<BTreeMap<Id, JobInfo>>>,
}

impl Global for Parts {}

/// Before the first window, and before the kit's messages begin: they need [`actions`].
pub fn start(app: &Debrief, cx: &mut App) {
    let services = app.state::<Arc<Services>>().parts.clone();
    let program = Program {
        settings: Some(Rc::new(|section, cx| {
            drop(if section == hub::BROWSER_SETTINGS {
                settings::show_at(hub::BROWSER_SETTINGS, cx)
            } else {
                settings::show(cx)
            });
        })),
        ..Program::default()
    };
    let parts = Parts {
        jobs: cx.new(|cx| Jobs::new(Runs(app.clone()), kinds(app), cx)),
        services: cx.new(|cx| Health::new(services, program, cx)),
        told: Rc::default(),
    };
    cx.set_global(parts);
}

/// The buttons of a service's message.
pub fn actions(cx: &App) -> Vec<Action> {
    health::actions(&parts(cx).services).into()
}

pub fn parts(cx: &App) -> Parts {
    cx.global::<Parts>().clone()
}

/// Something about the jobs changed: tells the kit which, and how they stand.
pub fn jobs_changed(cx: &mut App) {
    let parts = parts(cx);
    let all = listed(desk::app(cx));
    let news: Vec<JobSnapshot> = {
        let mut told = parts.told.borrow_mut();
        told.retain(|id, _| all.iter().any(|job| job.id == *id));
        let is_new = |job: &&JobInfo| {
            let still = without_time(job);
            told.insert(job.id, still.clone()).is_none_or(|before| before != still)
        };
        all.iter().filter(is_new).map(snapshot).collect()
    };
    if !news.is_empty() {
        parts.jobs.update(cx, |jobs, cx| jobs.hear(news, cx));
    }
}

/// A service stands differently now.
pub fn services_changed(cx: &mut App) {
    let now = desk::app(cx).state::<Arc<Services>>().snapshot();
    if {
        let on = std::env::var("NEXTEST_TEST_NAME").is_ok_and(|t| t.ends_with("__services"));
        if on {
            eprintln!("PLANTED FAULT services was here");
        }
        on
    } {
        return;
    }
    parts(cx).services.update(cx, |services, cx| services.hear(now, cx));
}

fn without_time(job: &JobInfo) -> JobInfo {
    JobInfo {
        elapsed_ms: 0,
        eta_ms: None,
        ..job.clone()
    }
}

/// The jobs of every window and of none, each once.
fn listed(app: &Debrief) -> Vec<JobInfo> {
    let service = app.state::<Service>();
    let mut all: BTreeMap<Id, JobInfo> = BTreeMap::new();
    let windows = app.state::<Windows>().all();
    let labels = windows.iter().map(|window| Some(window.label())).chain([None]);
    for job in labels.flat_map(|label| service.snapshot(label).jobs) {
        all.insert(job.id, job);
    }
    all.into_values().collect()
}

/// A job as the kit knows jobs. Each one is newer than all before it: they are made on the window's thread alone.
fn snapshot(job: &JobInfo) -> JobSnapshot {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    JobSnapshot {
        id: JobId(job.id.0),
        kind: paddock_jobs::JobKind::new(job.kind.as_str()),
        title: job.title.clone(),
        subject: job.progress.current.clone(),
        state: state(job),
        seq: NEXT.fetch_add(1, Ordering::SeqCst),
        elapsed_ms: u64::try_from(job.elapsed_ms).unwrap_or_default(),
        eta_ms: job.eta_ms,
        cancellable: job.cancellable,
        not_cancellable_reason: None,
    }
}

fn state(job: &JobInfo) -> JobState {
    match job.state {
        Stands::Queued => JobState::Queued,
        // The last end of Debrief cut it off, and [`Runs::about`] says so.
        Stands::Interrupted | Stands::Running => JobState::Running { phase: phase(job) },
        Stands::Done => JobState::Done,
        Stands::Failed => JobState::Failed {
            message: job.error.clone().unwrap_or_default(),
            limit: None,
        },
        Stands::Cancelled => JobState::Cancelled {
            reason: CancelReason::User,
        },
    }
}

/// How far a job is. Some of them know only a part of the whole; that stands as a number of hundred.
fn phase(job: &JobInfo) -> Option<PhaseProgress> {
    let progress = &job.progress;
    let named = progress.phase.as_ref();
    let label = named.map(|phase| phase.label.clone()).or_else(|| job.message.clone());
    let is_open = named.is_some_and(|phase| phase.scale == PhaseScale::Indeterminate);
    let in_bytes = progress.unit == jobs::model::ProgressUnit::Bytes || named.is_some_and(|phase| phase.scale == PhaseScale::Bytes);
    let label = match label {
        Some(label) => label,
        None if progress.fraction.is_some() || progress.done.is_some() => "Working".to_string(),
        None => return None,
    };
    let (phase, done) = match (progress.bytes_done, progress.bytes_total, progress.fraction) {
        // An import counts its files too, but its bar follows what was read.
        (Some(done), Some(total), Some(_))
            if !{
                let on = std::env::var("NEXTEST_TEST_NAME").is_ok_and(|t| t.ends_with("__bar"));
                if on {
                    eprintln!("PLANTED FAULT bar was here");
                }
                on
            } =>
        {
            (Phase::bytes(&label, &label, Some(total)), done)
        }
        _ if is_open => (Phase::discovering(&label, &label), progress.done.unwrap_or_default()),
        _ => match (progress.done, progress.total.filter(|total| *total > 0)) {
            (Some(done), total) if in_bytes => (Phase::bytes(&label, &label, total), done),
            (Some(done), Some(total)) => (Phase::items(&label, &label, total), done),
            (done, None) | (done @ None, _) => match progress.fraction {
                #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "from 0 to 100")]
                Some(part) => (Phase::items(&label, &label, 100), (part.clamp(0.0, 1.0) * 100.0) as u64),
                None => (Phase::discovering(&label, &label), done.unwrap_or_default()),
            },
        },
    };
    Some(PhaseProgress { phase, done })
}

/// Who runs the jobs: Debrief's own list.
struct Runs(Debrief);

/// Does this beside the window's thread.
fn beside(work: impl FnOnce() -> Result<(), String> + Send + 'static, cx: &App) -> Answer {
    let done = crate::runtime::spawn_blocking(work);
    // thread: no work is done here; it only hands on what Debrief's own thread has found out.
    cx.background_spawn(async move {
        match done.await {
            Ok(done) => done.map_err(SharedString::from),
            Err(e) => Err(format!("The task stopped unexpectedly ({e}).").into()),
        }
    })
}

impl Runs {
    fn service(&self) -> Service {
        self.0.state::<Service>().clone()
    }

    fn info(&self, job: &JobSnapshot) -> Option<JobInfo> {
        self.0.state::<Service>().info(Id(job.id.0))
    }
}

impl Owner for Runs {
    fn jobs(&self, _: &mut App) -> Task<Result<Vec<JobSnapshot>, SharedString>> {
        Task::ready(Ok(listed(&self.0).iter().map(snapshot).collect()))
    }

    fn cancel(&self, id: JobId, cx: &mut App) -> Answer {
        let service = self.service();
        beside(move || service.cancel(Id(id.0)), cx)
    }

    fn about(&self, job: &JobSnapshot, cx: &App) -> About {
        let Some(job) = self.info(job) else {
            return About::default();
        };
        About {
            window: if {
                let on = std::env::var("NEXTEST_TEST_NAME").is_ok_and(|t| t.ends_with("__whose"));
                if on {
                    eprintln!("PLANTED FAULT whose was here");
                }
                on
            } {
                None
            } else {
                job.source.window.as_deref().and_then(|label| desk::opening(label, cx))
            },
            cut_off: job.state == Stands::Interrupted,
            unseen: job.unseen,
        }
    }

    fn place(&self, job: &JobSnapshot, _: &App) -> Option<Place> {
        let job = self.info(job).filter(|job| job.movable)?;
        let all = listed(&self.0);
        Some(Place {
            at: job.position?.checked_sub(1)?,
            of: all
                .iter()
                .filter(|other| other.kind == job.kind && other.position.is_some())
                .count(),
        })
    }

    fn move_by_one(&self, id: JobId, sooner: bool, cx: &mut App) -> Answer {
        let service = self.service();
        beside(move || service.move_job(Id(id.0), sooner), cx)
    }

    fn saw(&self, jobs: &[JobId], _: &mut App) {
        for id in jobs {
            // False: it was seen already.
            let _was_new = self.0.state::<Service>().mark_seen(Id(id.0));
        }
    }

    /// Debrief's belong to a project, and have "Retry".
    fn posts_messages(&self) -> bool {
        !{
            let on = std::env::var("NEXTEST_TEST_NAME").is_ok_and(|t| t.ends_with("__debriefposts"));
            if on {
                eprintln!("PLANTED FAULT debriefposts was here");
            }
            on
        }
    }
}

fn words(kind: JobKind) -> &'static str {
    match kind {
        JobKind::Ai => "AI request",
        JobKind::Research => "Web research",
        JobKind::Analysis => "Analysis",
        JobKind::Import => "Import",
        JobKind::Export => "Export",
        JobKind::Download => "Download",
        JobKind::Collection => "Collection",
        JobKind::Capture => "Capture",
        JobKind::Maintenance => "Clean-up",
        JobKind::Names => "Name table",
        JobKind::PluginCall => "Plugin",
    }
}

const KINDS: [JobKind; 11] = [
    JobKind::Ai,
    JobKind::Research,
    JobKind::Analysis,
    JobKind::Import,
    JobKind::Export,
    JobKind::Download,
    JobKind::Collection,
    JobKind::Capture,
    JobKind::Maintenance,
    JobKind::Names,
    JobKind::PluginCall,
];

/// What the buttons of a job do. A result other than a file is shown by its page, which comes later.
fn kinds(app: &Debrief) -> Vec<Kind> {
    let kinds = KINDS.into_iter().map(|kind| {
        let (again, result) = (app.clone(), app.clone());
        Kind::new(kind.as_str(), words(kind))
            .again(move |job| {
                let (service, id) = (again.state::<Service>().clone(), Id(job.id.0));
                service.info(id).filter(|job| job.retryable)?;
                Some(Act::new(move |_, cx| {
                    let service = service.clone();
                    beside(move || service.retry(id).map(drop), cx)
                }))
            })
            .result(move |job| {
                let (service, id) = (result.state::<Service>().clone(), Id(job.id.0));
                (service.info(id)?.result_type == Some("file")).then(|| {
                    Act::new(move |_, cx| {
                        let service = service.clone();
                        beside(move || jobs::reveal(&service, id).map(drop).map_err(|e| e.message), cx)
                    })
                })
            })
    });
    kinds.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::model::ProgressUnit;
    use crate::jobs::{JobPhase, JobProgress, JobSpec};

    #[test]
    fn every_kind_of_job_has_words() {
        assert_eq!(KINDS, JobKind::ALL);
        assert!(KINDS.iter().all(|kind| !words(*kind).is_empty()));
    }

    #[test]
    fn each_form_of_progress_has_its_bar() {
        let service = Service::new(Arc::new(crate::jobs::ManualClock::default()));
        let (release, released) = std::sync::mpsc::channel::<()>();
        let job = service
            .submit::<(), String>(
                JobSpec::new(JobKind::Import, "app.log"),
                crate::jobs::Controls::default(),
                move |_| {
                    // Ends with the test at the latest.
                    let _ = released.recv();
                    Ok(crate::jobs::Done::new(()))
                },
            )
            .unwrap();
        let info = service.info(job.id).unwrap();
        let shown = |progress: JobProgress, message: Option<&str>| {
            let job = JobInfo {
                progress,
                message: message.map(str::to_string),
                ..info.clone()
            };
            phase(&job).map(|p| {
                (
                    p.phase.label.clone(),
                    p.fraction(),
                    p.done,
                    p.phase.unit == paddock_jobs::Unit::Bytes,
                )
            })
        };
        let said = |label: &str, part, done, in_bytes| Some((label.to_string(), part, done, in_bytes));
        assert_eq!(shown(JobProgress::default(), None), None, "nothing is known yet");
        assert_eq!(shown(JobProgress::default(), Some("Reading")), said("Reading", None, 0, false));
        assert_eq!(shown(JobProgress::counts(1, 4), None), said("Working", Some(0.25), 1, false));
        assert_eq!(shown(JobProgress::bytes(1, 4), None), said("Working", Some(0.25), 1, true));
        assert_eq!(shown(JobProgress::fraction(0.5), None), said("Working", Some(0.5), 50, false));
        assert_eq!(
            shown(JobProgress::in_phase("Finishing", PhaseScale::Indeterminate, 7, 9), None),
            said("Finishing", None, 7, false)
        );
        let import = JobProgress {
            fraction: Some(0.5),
            done: Some(1),
            total: Some(3),
            bytes_done: Some(200),
            bytes_total: Some(400),
            unit: ProgressUnit::Items,
            phase: Some(JobPhase::new("Importing", PhaseScale::Bytes)),
            ..JobProgress::default()
        };
        assert_eq!(shown(import, None), said("Importing", Some(0.5), 200, true));
        release.send(()).unwrap();
        job.wait().unwrap().unwrap();
    }

    #[test]
    fn each_form_of_progress_has_its_bar__bar() {
        let service = Service::new(Arc::new(crate::jobs::ManualClock::default()));
        let (release, released) = std::sync::mpsc::channel::<()>();
        let job = service
            .submit::<(), String>(
                JobSpec::new(JobKind::Import, "app.log"),
                crate::jobs::Controls::default(),
                move |_| {
                    // Ends with the test at the latest.
                    let _ = released.recv();
                    Ok(crate::jobs::Done::new(()))
                },
            )
            .unwrap();
        let info = service.info(job.id).unwrap();
        let shown = |progress: JobProgress, message: Option<&str>| {
            let job = JobInfo {
                progress,
                message: message.map(str::to_string),
                ..info.clone()
            };
            phase(&job).map(|p| {
                (
                    p.phase.label.clone(),
                    p.fraction(),
                    p.done,
                    p.phase.unit == paddock_jobs::Unit::Bytes,
                )
            })
        };
        let said = |label: &str, part, done, in_bytes| Some((label.to_string(), part, done, in_bytes));
        assert_eq!(shown(JobProgress::default(), None), None, "nothing is known yet");
        assert_eq!(shown(JobProgress::default(), Some("Reading")), said("Reading", None, 0, false));
        assert_eq!(shown(JobProgress::counts(1, 4), None), said("Working", Some(0.25), 1, false));
        assert_eq!(shown(JobProgress::bytes(1, 4), None), said("Working", Some(0.25), 1, true));
        assert_eq!(shown(JobProgress::fraction(0.5), None), said("Working", Some(0.5), 50, false));
        assert_eq!(
            shown(JobProgress::in_phase("Finishing", PhaseScale::Indeterminate, 7, 9), None),
            said("Finishing", None, 7, false)
        );
        let import = JobProgress {
            fraction: Some(0.5),
            done: Some(1),
            total: Some(3),
            bytes_done: Some(200),
            bytes_total: Some(400),
            unit: ProgressUnit::Items,
            phase: Some(JobPhase::new("Importing", PhaseScale::Bytes)),
            ..JobProgress::default()
        };
        assert_eq!(shown(import, None), said("Importing", Some(0.5), 200, true));
        release.send(()).unwrap();
        job.wait().unwrap().unwrap();
    }
}

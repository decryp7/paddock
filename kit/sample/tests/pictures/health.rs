//! The parts of the program and the long work, in every state.

use crate::{is_as_stored, looks};
use gpui::test_support::pictures::{Meant, NotMeasured, Studio};
use gpui::theme::{Contrast, Scheme};
use gpui::{App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Task, Window, div, px, size};
use jiff::tz::TimeZone;
use paddock_desktop::frame::Frame;
use paddock_desktop::health::{self, Cause, Health, RepairAction, ServiceHealth, ServiceState, Snapshot};
use paddock_desktop::jobs::{self, About, JobId, JobSnapshot, Jobs, Place as Line};
use paddock_desktop::notices::{self, FakeClock, FakeToaster};
use paddock_jobs::{CancelReason, JobKind, JobState, Phase, PhaseProgress};
use paddock_sample::health::{Parts, kind};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

type Answer<T> = Result<T, SharedString>;

struct Fixed<T>(Answer<T>);

impl health::Owner for Fixed<Snapshot> {
    fn ask(&self, _: &mut App) -> Task<Answer<Snapshot>> {
        Task::ready(self.0.clone())
    }

    fn repair(&self, _: &str, _: &mut App) -> Task<Answer<Snapshot>> {
        Task::ready(Err("The agent is busy with an update.".into()))
    }
}

impl jobs::Owner for Fixed<Vec<JobSnapshot>> {
    fn jobs(&self, _: &mut App) -> Task<Answer<Vec<JobSnapshot>>> {
        Task::ready(self.0.clone())
    }

    fn cancel(&self, _: JobId, _: &mut App) -> Task<Answer<()>> {
        Task::ready(Ok(()))
    }

    fn about(&self, job: &JobSnapshot, _: &App) -> About {
        About {
            cut_off: job.id == JobId(8),
            unseen: [6, 8].contains(&job.id.0),
            ..About::default()
        }
    }

    fn place(&self, job: &JobSnapshot, _: &App) -> Option<Line> {
        (job.id == JobId(4)).then_some(Line { at: 0, of: 1 })
    }
}

/// Tells its jobs once, and then knows none of them any more.
struct Forgets(RefCell<Vec<JobSnapshot>>);

impl jobs::Owner for Forgets {
    fn jobs(&self, _: &mut App) -> Task<Answer<Vec<JobSnapshot>>> {
        Task::ready(Ok(self.0.take()))
    }

    fn cancel(&self, _: JobId, _: &mut App) -> Task<Answer<()>> {
        Task::ready(Ok(()))
    }
}

fn parts() -> Snapshot {
    let part = |service: &str, label: &str, state, cause: Option<Cause>, repair| ServiceHealth {
        service: service.into(),
        label: label.into(),
        state,
        cause,
        repair,
    };
    let quit = Cause::new("The log store stopped unexpectedly.").hint("Your log files are not touched. Start it again.");
    let full = Cause::new("The index has no memory left.").hint("A search takes longer until it has more.");
    let broken = Cause::new("The converter failed three times and was switched off.").hint("Allow it again after an update.");
    Snapshot {
        revision: 1,
        services: vec![
            part("agent", "the agent", ServiceState::Ok, None, None),
            part(
                "store",
                "the log store",
                ServiceState::Down,
                Some(quit.detail("exit code 9, signal none, after 4 h 12 min")),
                Some(RepairAction::Restart),
            ),
            part(
                "index",
                "the index",
                ServiceState::Degraded,
                Some(full.settings("memory")),
                Some(RepairAction::OpenSettings),
            ),
            part(
                "convert",
                "the converter",
                ServiceState::Quarantined,
                Some(broken),
                Some(RepairAction::LiftQuarantine),
            ),
            part(
                "helper",
                "the helper",
                ServiceState::Repairing,
                Some(Cause::new("The helper is too old.")),
                Some(RepairAction::Install),
            ),
            part("tray", "the tray", ServiceState::Starting, None, None),
        ],
    }
}

fn work() -> Vec<JobSnapshot> {
    let at = |phase, done| JobState::Running {
        phase: Some(PhaseProgress { phase, done }),
    };
    let copying = |done| at(Phase::items("copy", "Copying", 40), done);
    let job = |id, title: &str, state| JobSnapshot {
        id: JobId(id),
        kind: JobKind::new(match id {
            2 => "read",
            3 => "index",
            4 => "export",
            _ => "copy",
        }),
        title: title.into(),
        subject: None,
        state,
        seq: 1,
        elapsed_ms: 72_000,
        eta_ms: None,
        cancellable: true,
        not_cancellable_reason: None,
    };
    let user = JobState::Cancelled {
        reason: CancelReason::User,
    };
    let full = JobState::Failed {
        message: "The disk \"Archive\" is full. Make room and try again.".into(),
        limit: None,
    };
    vec![
        JobSnapshot {
            subject: Some("From Studio to Archive".into()),
            eta_ms: Some(110_000),
            ..job(1, "Copy recordings", copying(16))
        },
        job(2, "Read logs", at(Phase::discovering("find", "Finding files"), 1240)),
        JobSnapshot {
            cancellable: false,
            not_cancellable_reason: Some("The index is being written".into()),
            ..job(3, "Build the index", at(Phase::items("index", "Writing the index", 5), 4))
        },
        job(4, "Export report", JobState::Queued),
        job(5, "Copy music", JobState::Done),
        job(6, "Copy pictures", full),
        job(7, "Copy notes", user),
        job(8, "Copy films", copying(31)),
    ]
}

/// The place in a frame with both parts of the status bar.
struct Place {
    parts: Entity<Parts>,
    faults: Entity<health::Status>,
    jobs: Entity<jobs::Status>,
    work: Entity<Jobs>,
}

impl Render for Place {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let status = div().flex().gap(px(8.0)).child(self.faults.clone()).child(self.jobs.clone());
        Frame::new("Test").status("Ready", status).child(self.parts.clone())
    }
}

/// A page with nothing but the jobs.
struct Alone(Entity<jobs::List>);

impl Render for Alone {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = gpui::theme::Theme::get(cx);
        let page = div().size_full().p(t.space.s6).bg(t.colors.bg).text_color(t.colors.text);
        page.child(self.0.clone())
    }
}

/// What is said of the jobs; of a copy with the ways to its result and to where it began.
fn says() -> [jobs::Kind; 4] {
    let nothing = || jobs::Act::simple(|_, _| {});
    let from = move |job: &JobSnapshot| (job.id.0 >= 5).then(|| ("the page Recordings".into(), nothing()));
    let others = [("read", "Logs"), ("index", "Index"), ("export", "Export")].map(|(kind, words)| jobs::Kind::new(kind, words));
    let [read, index, export] = others;
    [kind().result(move |_| Some(nothing())).source(from), read, index, export]
}

fn place(health: Answer<Snapshot>, work: impl jobs::Owner, cx: &mut App) -> Entity<Place> {
    let clock = Arc::new(FakeClock::at_wall_ms(1_798_444_800_000));
    let program = health::Program {
        settings: Some(Rc::new(|_, _| {})),
        clock: clock.clone(),
        ..health::Program::default()
    };
    let list = notices::Program {
        clock,
        ..paddock_sample::notices::program()
    };
    notices::start(list, Arc::<FakeToaster>::default(), cx);
    let health = cx.new(|cx| Health::new(Fixed(health), program, cx));
    let jobs = cx.new(|cx| Jobs::new(work, says(), cx));
    let list = cx.new(|cx| health::List::new(&health, cx).in_zone(TimeZone::UTC));
    cx.new(|cx| Place {
        parts: cx.new(|cx| Parts::new(list, &jobs, cx)),
        faults: cx.new(|cx| health::Status::new(&health, cx)),
        jobs: cx.new(|cx| jobs::Status::new(&jobs, cx)),
        work: jobs,
    })
}

pub fn health_and_jobs_look_as_stored() -> Result<(), NotMeasured> {
    for (end, look) in looks() {
        let mut studio = Studio::new(look, gpui::assets::Assets);
        let window = studio.open(1100.0, 820.0, |_, cx| place(Ok(parts()), Fixed(Ok(work())), cx));
        is_as_stored(&mut studio, window, &format!("health{end}"), Meant::Part("stop-agent"))?;
        if look.contrast == Contrast::More {
            continue;
        }
        // The jobs on a page of their own.
        let list = studio.open(900.0, 900.0, |_, cx| {
            let jobs = cx.new(|cx| Jobs::new(Fixed(Ok(work())), says(), cx));
            cx.new(|cx| Alone(cx.new(|cx| jobs::List::new(&jobs, cx))))
        });
        is_as_stored(&mut studio, list, &format!("jobs{end}"), Meant::Part("jobs-clear"))?;
        studio
            .update(|cx| list.update(cx, |_, w, _| w.resize(size(px(420.0), px(900.0)))))
            .unwrap();
        is_as_stored(&mut studio, list, &format!("jobs-narrow{end}"), Meant::Part("jobs-clear"))?;
        studio.update(|cx| paddock_desktop::windows::close_window(list, cx));
        // The jobs in the status bar, open.
        studio.click(window, "jobs-status");
        is_as_stored(&mut studio, window, &format!("health-jobs{end}"), Meant::Part("jobs-status-panel"))?;
        if look.scheme == Scheme::Dark {
            studio
                .update(|cx| window.update(cx, |_, w, _| w.resize(size(px(420.0), px(820.0)))))
                .unwrap();
            is_as_stored(&mut studio, window, "health-narrow", Meant::Part("stop-agent"))?;
        }
        studio.update(|cx| paddock_desktop::windows::close_window(window, cx));
        let window = studio.open(900.0, 420.0, |_, cx| {
            let why = SharedString::from("The agent does not answer.");
            place(Err(why.clone()), Fixed(Err(why)), cx)
        });
        is_as_stored(&mut studio, window, &format!("health-missing{end}"), Meant::Part("health-missing"))?;
        studio.update(|cx| paddock_desktop::windows::close_window(window, cx));
        let jobs = Rc::<RefCell<Option<Entity<Jobs>>>>::default();
        let kept = jobs.clone();
        let window = studio.open(900.0, 820.0, move |_, cx| {
            let place = place(Ok(parts()), Forgets(work().into()), cx);
            *kept.borrow_mut() = Some(place.read(cx).work.clone());
            place
        });
        studio.picture(window)?;
        let jobs = jobs.take().expect("the window has its jobs");
        studio.update(|cx| jobs.update(cx, Jobs::ask));
        is_as_stored(&mut studio, window, &format!("health-forgotten{end}"), Meant::Part("jobs-status"))?;
    }
    Ok(())
}

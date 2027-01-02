//! The place with the parts of the program and its long work. The parts and the files are invented.

use crate::card::{card, column, row, text};
use gpui::button::{Button, Kind};
use gpui::theme::Theme;
use gpui::{App, AppContext, AsyncApp, Context, Entity, Global, IntoElement, ParentElement, Render, Styled, Window, div, relative};
use paddock_desktop::health::{self, Cause, Health, RepairAction, ServiceSpec};
use paddock_desktop::jobs::{self, JobRegistry, Jobs};
use paddock_jobs::{JobContext, JobError, Phase};
use std::sync::Arc;
use std::time::Duration;

/// How long one step of a copy takes.
const STEP: Duration = Duration::from_millis(150);

/// What the program knows of its parts and its work, for all its windows.
#[derive(Clone)]
pub struct Work {
    parts: Arc<paddock_health::Health>,
    pub(crate) registry: Arc<JobRegistry>,
    /// How the parts stand.
    pub health: Entity<Health>,
    /// The long work.
    pub jobs: Entity<Jobs>,
}

impl Global for Work {}

impl Work {
    /// The one of this program.
    pub fn get(cx: &mut App) -> Self {
        if let Some(work) = cx.try_global::<Self>() {
            return work.clone();
        }
        let store = ServiceSpec::new("store", "the log store").repair(|| Ok(()));
        let agent =
            ServiceSpec::new("agent", "the agent").repair(|| Err(Cause::new("The agent is not installed.").hint("Install it first.")));
        #[expect(clippy::expect_used, reason = "two fixed names, and they differ")]
        let (parts, news) = health::watched(vec![store, agent]).expect("two parts with names of their own");
        let owner = parts.clone();
        let health = cx.new(|cx| Health::new(owner, health::Program::default(), cx).hears(news, cx));
        let (sink, news) = jobs::news();
        let registry = Arc::new(JobRegistry::new(sink));
        let owner = registry.clone();
        let kinds = [kind()];
        let jobs = cx.new(|cx| Jobs::new(owner, kinds, cx).hears(news, cx));
        let work = Self {
            parts,
            registry,
            health,
            jobs,
        };
        cx.set_global(work.clone());
        work
    }

    fn stop(&self, part: &str) {
        let (cause, action) = match part {
            "store" => (Cause::new("The log store stopped unexpectedly."), RepairAction::Restart),
            _ => (Cause::new("The agent does not answer."), RepairAction::Restart),
        };
        self.parts
            .down(part, cause.hint("Start it again.").detail("exit code 9"), Some(action));
    }
}

/// What is said of a copy.
pub fn kind() -> jobs::Kind {
    let kind = jobs::Kind::new("copy", "Copy").left("The files that were copied stay.");
    kind.again(|_| Some(jobs::Act::simple(|_, cx| copy(false, cx))))
}

/// Copies files that are not there. With `fails` the disk is full half way.
fn copy(fails: bool, cx: &mut App) {
    let job = Work::get(cx)
        .registry
        .register("copy", "Copy recordings", Some("From Studio to Archive"));
    job.reporter().start();
    cx.spawn(async move |cx| {
        let end = steps(&job, fails, cx).await;
        // The job says itself how it ended.
        if let Err(why) = job.run(|_| end) {
            log::debug!("the job ended early: {why}");
        }
    })
    .detach();
}

async fn steps(job: &JobContext, fails: bool, cx: &AsyncApp) -> Result<(), JobError> {
    // clock: matter — one step of the made-up work is over, and its progress moves on
    let wait = || cx.background_executor().timer(STEP);
    job.phase(Phase::discovering("find", "Finding files"));
    for _ in 0..10 {
        wait().await;
        job.check()?;
        job.add(4);
    }
    job.phase(Phase::items("copy", "Copying", 40));
    for step in 0..40 {
        wait().await;
        job.check()?;
        job.add(1);
        if fails && step == 19 {
            return Err(JobError::Failed("The disk \"Archive\" is full. Make room and try again.".into()));
        }
    }
    job.phase(Phase::items("index", "Writing the index", 1));
    let _guard = job.uncancellable("The index is being written");
    for _ in 0..10 {
        wait().await;
    }
    Ok(())
}

/// The place itself.
pub struct Parts {
    health: Entity<health::List>,
    jobs: Entity<jobs::List>,
}

impl Parts {
    /// The place of a program that watches `health` and does `jobs`.
    pub fn new(health: Entity<health::List>, jobs: &Entity<Jobs>, cx: &mut Context<Self>) -> Self {
        Self {
            health,
            jobs: cx.new(|cx| jobs::List::new(jobs, cx)),
        }
    }

    /// The place of this program.
    pub(crate) fn of_this(cx: &mut Context<Self>) -> Self {
        let work = Work::get(cx);
        let health = cx.new(|cx| health::List::new(&work.health, cx));
        Self::new(health, &work.jobs, cx)
    }
}

impl Render for Parts {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let stop = |id: &'static str, part: &'static str, label: &'static str| {
            Button::new(id, Kind::Ordinary, label).on_click(move |_, _, cx| Work::get(cx).stop(part))
        };
        let begin = |id: &'static str, fails: bool, label: &'static str| {
            Button::new(id, Kind::Ordinary, label).on_click(move |_, _, cx| copy(fails, cx))
        };
        let buttons = row(t.space.s2)
            .flex_wrap()
            .child(stop("stop-store", "store", "Stop the log store"))
            .child(stop("stop-agent", "agent", "Stop the agent"))
            .child(begin("copy", false, "Copy files"))
            .child(begin("copy-fails", true, "Copy to a full disk"));
        let hint = "A job goes on when you leave this place. The status bar shows it, and what is wrong.";
        let narrow = window.viewport_size().width < gpui::px(760.0);
        let half = |title: &'static str, cx: &App| {
            let card = card(title, cx).min_h(gpui::px(0.0));
            if narrow {
                card.h(relative(0.5))
            } else {
                card.flex_1().min_w(gpui::px(0.0)).h_full()
            }
        };
        let both = div().flex().flex_1().min_h(gpui::px(0.0)).gap(t.density.card_gap);
        let both = if narrow { both.flex_col() } else { both };
        column(t.density.card_gap)
            .size_full()
            .p(t.space.s6)
            .child(text(t.text.body).child(hint))
            .child(buttons)
            .child(
                both.child(half("Parts of the program", cx).child(div().flex_1().min_h(gpui::px(0.0)).child(self.health.clone())))
                    .child(half("Jobs", cx).child(div().flex_1().min_h(gpui::px(0.0)).child(self.jobs.clone()))),
            )
    }
}

//! What is drawn of the jobs.

use super::known::{Cancel, Key, Known};
use super::words::{self, Tone};
use super::{Answer, Jobs};
use crate::above::{self, Above};
use gpui::button::{Button, Kind};
use gpui::component::{Icon, IconName};
use gpui::number::Region;
use gpui::prelude::FluentBuilder;
use gpui::text::t;
use gpui::theme::Theme;
use gpui::{
    AnyElement, App, Context, Div, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, px, relative,
};
use paddock_jobs::{JobId, JobState};

fn face(tone: Tone, theme: &Theme) -> (IconName, Hsla) {
    let c = &theme.colors;
    match tone {
        Tone::Waits => (IconName::Pause, c.text_muted),
        Tone::Runs => (IconName::LoaderCircle, c.info),
        Tone::Quiet => (IconName::TriangleAlert, c.warning),
        Tone::Done => (IconName::CircleCheck, c.success),
        Tone::Failed => (IconName::CircleX, c.danger),
        Tone::Unknown => (IconName::Info, c.warning),
        Tone::Stopped => (IconName::Ban, c.text_muted),
    }
}

/// One job, for a list or a page.
fn row(jobs: &Entity<Jobs>, key: Key, known: &Known, cx: &App) -> AnyElement {
    let theme = *Theme::get(cx);
    let (c, space, text) = (theme.colors, theme.space, theme.text);
    let job = &known.job;
    let kind = jobs.read(cx).kind(job);
    let said = words::say(
        known,
        kind.and_then(|k| k.left.as_ref()),
        cx.background_executor().now(),
        Region::get(cx),
    );
    let earlier = key.run != jobs.read(cx).run;
    let name = |part: &str| {
        SharedString::from(match earlier {
            false => format!("job-{part}-{}", key.id.0),
            true => format!("job-{part}-{}-{}", key.run, key.id.0),
        })
    };
    let (icon, color) = face(said.tone, &theme);
    let again = kind
        .and_then(|k| k.again.clone())
        .filter(|_| matches!(job.state, JobState::Failed { .. }));
    let button = if known.is_active() {
        let jobs = jobs.clone();
        let asked = known.cancel == Cancel::Asked;
        // It is no button for the main action, but nobody should have to look for it.
        let cancel = Button::new(name("cancel"), Kind::Ordinary, t("job-cancel")).off(asked);
        Some(cancel.on_click(move |_, _, cx| jobs.update(cx, |jobs, cx| jobs.cancel(key.id, cx))))
    } else {
        again.map(|again| {
            let job = job.clone();
            Button::new(name("again"), Kind::Ordinary, t("job-again")).on_click(move |_, _, cx| again(&job, cx))
        })
    };
    let bar = said.part.map(|part| {
        let full = div().h_full().w(relative(part)).rounded(theme.radius.pill).bg(theme.accent.text);
        div()
            .debug_selector(|| name("bar").to_string())
            .h(px(4.0))
            .rounded(theme.radius.pill)
            .bg(c.skeleton_raised)
            .child(full)
    });
    let subject = job.subject.clone().unwrap_or_default();
    let line = [said.phase.as_ref(), said.far.as_str()];
    let line = line.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
    let shown = line.clone();
    let words = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.0))
        .gap(space.s1)
        .child(
            div()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(job.title.clone()))
                .when(!subject.is_empty(), |d| d.child(div().text_color(c.text_muted).child(subject))),
        )
        .child(div().debug_selector(move || shown).text_color(c.text_muted).child(line))
        .children(bar)
        .children(said.more.map(|more| {
            let selector = more.to_string();
            div()
                .debug_selector(move || selector)
                .text_size(text.label.size)
                .text_color(match said.tone {
                    Tone::Quiet | Tone::Failed | Tone::Unknown => color,
                    _ => c.text_muted,
                })
                .child(more)
        }));
    div()
        .id(name("row"))
        .debug_selector(|| name("row").to_string())
        .flex()
        .flex_none()
        .items_start()
        .gap(space.s2)
        .py(space.s2)
        .text_size(text.body.size)
        .line_height(text.body.line)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(text.body.line)
                .child(Icon::new(icon).size(theme.layout.widget_grip_clear).text_color(color)),
        )
        .child(words)
        .children(button)
        .into_any_element()
}

/// In place of the jobs, or above them: why there are none.
fn instead(jobs: &Entity<Jobs>, cx: &App) -> Option<AnyElement> {
    let theme = *Theme::get(cx);
    let all = jobs.read(cx);
    let column = || div().flex().flex_col().gap(theme.space.s1);
    let muted = |text: SharedString| div().text_color(theme.colors.text_muted).child(text);
    Some(match &all.answer {
        Answer::Missing(why) => {
            let again = jobs.clone();
            let words = column().flex_1().min_w(px(0.0));
            div()
                .id("jobs-missing")
                .debug_selector(|| "jobs-missing".into())
                .flex()
                .items_start()
                .gap(theme.space.s2)
                .child(words.child(t("job-list-missing")).child(muted(why.clone())))
                .child(
                    Button::new("jobs-ask", Kind::Ordinary, t("job-ask"))
                        .on_click(move |_, _, cx| again.update(cx, |jobs, cx| jobs.ask(cx))),
                )
                .into_any_element()
        }
        _ if !all.known.is_empty() => return None,
        Answer::Waits => {
            let block = |width: f32| {
                let block = div().h(theme.text.body.size).w(relative(width));
                block.rounded(theme.radius.control).bg(theme.colors.skeleton_raised)
            };
            let waits = column().id("jobs-waiting").debug_selector(|| "jobs-waiting".into());
            waits.child(block(0.4)).child(block(0.8)).into_any_element()
        }
        Answer::There => {
            let empty = column().id("jobs-empty").debug_selector(|| "jobs-empty".into());
            empty.child(t("job-none")).child(muted(t("job-none-hint"))).into_any_element()
        }
    })
}

fn all(jobs: &Entity<Jobs>, cx: &App) -> Div {
    let theme = Theme::get(cx);
    let known = jobs.read(cx).in_order();
    let rows = known.into_iter().enumerate().map(|(place, (key, known))| {
        let line = div().when(place > 0, |d| d.border_t_1().border_color(theme.colors.hairline));
        line.child(row(jobs, *key, known, cx))
    });
    let list = div().id("jobs");
    div()
        .flex()
        .flex_col()
        .gap(theme.space.s2)
        .children(instead(jobs, cx))
        .child(list.children(rows))
}

/// Draws this view again when there is news, and forgets it when it goes.
fn follow<V: 'static>(jobs: &Entity<Jobs>, cx: &mut Context<V>) {
    cx.observe(jobs, |_, _, cx| cx.notify()).detach();
    let (view, jobs) = (cx.entity_id(), jobs.downgrade());
    cx.on_release(move |_, cx| {
        // The jobs may go first when the program ends.
        gpui::if_there(jobs.update(cx, |jobs, _| _ = jobs.shown.remove(&view)));
    })
    .detach();
}

/// Notes what this view shows: nobody needs a message about a job that they look at.
fn note<V: 'static>(jobs: &Entity<Jobs>, of: Option<Key>, window: &Window, cx: &mut Context<V>) {
    let (view, window) = (cx.entity_id(), window.window_handle().window_id());
    jobs.update(cx, |jobs, _| jobs.shown.insert(view, (window, of)));
}

/// All jobs, for a place in the program's window. Make it when the person comes to its place and drop it when they leave.
pub struct List {
    jobs: Entity<Jobs>,
    scroll: ScrollHandle,
}

impl List {
    /// The jobs that run, then those that ended.
    pub fn new(jobs: &Entity<Jobs>, cx: &mut Context<Self>) -> Self {
        follow(jobs, cx);
        Self {
            jobs: jobs.clone(),
            scroll: ScrollHandle::new(),
        }
    }
}

impl Render for List {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        note(&self.jobs, None, window, cx);
        scrolled("jobs-list", &self.scroll, all(&self.jobs, cx)).size_full()
    }
}

/// How a job ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// It did all it should.
    Done,
    /// It didn't work, and why.
    Failed(SharedString),
    /// The person stopped it.
    Cancelled,
    /// Nobody can say how it ended, and why.
    Unknown(SharedString),
}

/// One job, in the page that began it. Drop it when the person leaves the page: the job goes on, and a message says when it ended.
pub struct One {
    jobs: Entity<Jobs>,
    key: Key,
}

impl One {
    /// The job with this number. While nothing is known of it, this shows nothing.
    pub fn new(jobs: &Entity<Jobs>, id: JobId, cx: &mut Context<Self>) -> Self {
        follow(jobs, cx);
        let run = jobs.read(cx).run;
        Self {
            jobs: jobs.clone(),
            key: Key { run, id },
        }
    }
    /// How it ended, for a page that goes on with what the job made. `None`: it is still at work, or nothing is known of it yet. The page
    /// observes the jobs to hear of the end.
    pub fn ended(&self, cx: &App) -> Option<Ended> {
        let known = self.jobs.read(cx).known.get(&self.key)?;
        if let Some(lost) = known.lost {
            return Some(Ended::Unknown(words::why(lost)));
        }
        match &known.job.state {
            JobState::Queued | JobState::Running { .. } => None,
            JobState::Done => Some(Ended::Done),
            JobState::Failed { message, .. } => Some(Ended::Failed(message.clone().into())),
            JobState::Cancelled { .. } => Some(Ended::Cancelled),
        }
    }
}

impl Render for One {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        note(&self.jobs, Some(self.key), window, cx);
        let known = self.jobs.read(cx).known.get(&self.key);
        div().children(known.map(|known| row(&self.jobs, self.key, known, cx)))
    }
}

/// How many jobs run and what the first one does, for the status bar. A click shows them all.
pub struct Status {
    jobs: Entity<Jobs>,
    above: Above,
    scroll: ScrollHandle,
}

impl Status {
    /// Make one for each window.
    pub fn new(jobs: &Entity<Jobs>, cx: &mut Context<Self>) -> Self {
        follow(jobs, cx);
        Self {
            jobs: jobs.clone(),
            above: Above::new("jobs-status", cx),
            scroll: ScrollHandle::new(),
        }
    }
}

impl Render for Status {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.above.is_open();
        if open {
            note(&self.jobs, None, window, cx);
        } else {
            let view = cx.entity_id();
            self.jobs.update(cx, |jobs, _| jobs.shown.remove(&view));
        }
        let theme = *Theme::get(cx);
        let jobs = self.jobs.read(cx);
        let active = jobs.known.values().filter(|k| k.is_active());
        let runs = active.clone().count();
        // Nobody knows whether there are none while the list is not there.
        let line = match &jobs.answer {
            Answer::Missing(_) if runs == 0 => t("job-list-missing").into(),
            Answer::Waits if runs == 0 => t("job-list-waits").into(),
            _ => words::line(active, Region::get(cx)),
        };
        let short = match runs {
            0 => t("job-list"),
            n => t("job-count").replace("{count}", &n.to_string()).into(),
        };
        let shown: SharedString = if above::is_narrow(window) { short } else { line.clone().into() };
        let icon = match &jobs.answer {
            _ if runs > 0 => IconName::LoaderCircle,
            Answer::There => IconName::Check,
            _ => IconName::Info,
        };
        let face = div()
            .flex()
            .items_center()
            .gap(theme.space.s1)
            .line_height(theme.text.label.line)
            .child(Icon::new(icon).size(px(14.0)))
            .child(div().max_w(px(420.0)).truncate().child(shown));
        let inside = open.then(|| scrolled("jobs-above", &self.scroll, all(&self.jobs, cx)).into_any_element());
        self.above
            .draw(face, line, inside, |status: &mut Self| &mut status.above, window, cx)
    }
}

/// `content`, scrolled where it has no room.
fn scrolled(id: &'static str, scroll: &ScrollHandle, content: Div) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .min_h(px(0.0))
        .overflow_y_scroll()
        .track_scroll(scroll)
        .child(content)
}

//! What is drawn of the jobs.

use super::known::{Cancel, Key, Known};
use super::words::{self, Tone};
use super::{Act, Jobs, Listed, Shows};
use crate::above::{self, Above};
use crate::group::heading;
use crate::pick::{Offer, Pick};
use crate::windows::{self, Opening};
use gpui::accesskit::Role;
use gpui::button::{Button, IconButton, Kind};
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
use std::collections::HashSet;
use std::rc::Rc;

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

/// One job, for a list or a page. `window` is the one that it stands in.
fn row(jobs: &Entity<Jobs>, key: Key, known: &Known, window: Option<Opening>, cx: &App) -> AnyElement {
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
    let does = |act: Act| {
        let jobs = jobs.clone();
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| Jobs::act(&jobs, key, |cx| act.run(window, cx), cx)
    };
    // Its number belongs to another job since the owner began anew.
    let does_of = kind.filter(|_| !earlier);
    let place = Some(&job.state).filter(|s| matches!(s, JobState::Queued) && known.is_active());
    let place = place.and_then(|_| jobs.read(cx).owner.place(job, cx));
    let moves = place.map(|place| {
        let one = |part: &str, icon, words: SharedString, sooner, off| {
            let jobs = jobs.clone();
            let button = IconButton::new(name(part), icon, words.replace("{title}", &job.title)).off(off);
            button.on_click(move |_, _, cx| Jobs::move_by_one(&jobs, key, sooner, cx))
        };
        div()
            .flex()
            .flex_none()
            .child(one("sooner", IconName::ArrowUp, t("job-move-sooner"), true, place.at == 0))
            .child(one(
                "later",
                IconName::ArrowDown,
                t("job-move-later"),
                false,
                place.at + 1 >= place.of,
            ))
    });
    let button = if known.is_active() {
        let jobs = jobs.clone();
        let asked = known.cancel == Cancel::Asked;
        // It is no button for the main action, but nobody should have to look for it.
        let cancel = Button::new(name("cancel"), Kind::Ordinary, t("job-cancel")).off(asked);
        Some(cancel.on_click(move |_, _, cx| jobs.update(cx, |jobs, cx| jobs.cancel(key.id, cx))))
    } else {
        let is_done = known.lost.is_none() && matches!(job.state, JobState::Done);
        let (part, words, act) = match is_done {
            true => ("result", t("job-result"), does_of.and_then(|k| k.result.as_ref()?(job))),
            false => ("again", t("job-again"), does_of.and_then(|k| k.again.as_ref()?(job))),
        };
        act.map(|act| Button::new(name(part), Kind::Ordinary, words).on_click(does(act)))
    };
    let source = does_of.and_then(|k| k.source.as_ref()?(job)).map(|(words, act)| {
        let words = t("job-from").replace("{source}", &words);
        // Its words stand below the others.
        let button = Button::new(name("source"), Kind::Quiet, words).on_click(does(act));
        div().flex().ml(-space.s3).child(button)
    });
    let trouble = known.trouble.clone().map(|why| {
        let selector = why.to_string();
        let why = div().debug_selector(move || selector).text_color(c.danger).child(why);
        why.id(name("trouble")).role(Role::Alert)
    });
    // A list keeps its place also where there is none.
    let new = div().flex_none().size(space.s2).when(known.unseen, |d| {
        let d = d.debug_selector(|| name("new").to_string());
        d.rounded(theme.radius.pill).bg(theme.accent.text)
    });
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
    let waits = place.map(|p| {
        t("job-of")
            .replace("{done}", &(p.at + 1).to_string())
            .replace("{total}", &p.of.to_string())
    });
    let line = [said.phase.as_ref(), said.far.as_str(), waits.as_deref().unwrap_or_default()];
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
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(space.s2)
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(job.title.clone()))
                        .children(kind.map(|k| div().text_color(c.text_subtle).child(k.words.clone()))),
                )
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
        }))
        .children(trouble)
        .children(source);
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
        .child(div().flex().flex_none().items_center().h(text.body.line).child(new))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(text.body.line)
                .child(Icon::new(icon).size(theme.layout.widget_grip_clear).text_color(color)),
        )
        .child(words)
        .children(moves)
        .children(button)
        .into_any_element()
}

/// In place of the jobs, or above them: why there are none.
fn instead(jobs: &Entity<Jobs>, is_empty: bool, cx: &App) -> Option<AnyElement> {
    let theme = *Theme::get(cx);
    let all = jobs.read(cx);
    let column = || div().flex().flex_col().gap(theme.space.s1);
    let muted = |text: SharedString| div().text_color(theme.colors.text_muted).child(text);
    Some(match &all.answer {
        Listed::Missing(why) => {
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
        _ if !is_empty => return None,
        Listed::Waits => {
            let block = |width: f32| {
                let block = div().h(theme.text.body.size).w(relative(width));
                block.rounded(theme.radius.control).bg(theme.colors.skeleton_raised)
            };
            let waits = column().id("jobs-waiting").debug_selector(|| "jobs-waiting".into());
            waits.child(block(0.4)).child(block(0.8)).into_any_element()
        }
        Listed::There => {
            let empty = column().id("jobs-empty").debug_selector(|| "jobs-empty".into());
            empty.child(t("job-none")).child(muted(t("job-none-hint"))).into_any_element()
        }
    })
}

/// Jobs below each other.
fn rows(jobs: &Entity<Jobs>, these: &[(Key, &Known)], window: Option<Opening>, cx: &App) -> Div {
    let theme = Theme::get(cx);
    let rows = these.iter().enumerate().map(|(place, (key, known))| {
        let line = div().when(place > 0, |d| d.border_t_1().border_color(theme.colors.hairline));
        line.child(row(jobs, *key, known, window, cx))
    });
    div().flex().flex_col().children(rows)
}

/// All jobs of this window, without a choice.
fn all(jobs: &Entity<Jobs>, window: Option<Opening>, cx: &App) -> Div {
    let known = jobs.read(cx).of_window(window, cx);
    div()
        .flex()
        .flex_col()
        .gap(Theme::get(cx).space.s2)
        .children(instead(jobs, known.is_empty(), cx))
        .child(rows(jobs, &known, window, cx))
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
fn note<V: 'static>(jobs: &Entity<Jobs>, shows: Shows, window: &Window, cx: &mut Context<V>) {
    let (view, window) = (cx.entity_id(), window.window_handle().window_id());
    jobs.update(cx, |jobs, _| jobs.shown.insert(view, (window, shows)));
}

/// The person leaves the place that showed these.
fn saw(jobs: &Entity<Jobs>, seen: impl IntoIterator<Item = Key>, cx: &mut App) {
    let seen: Vec<Key> = seen.into_iter().collect();
    if !seen.is_empty() {
        jobs.update(cx, |jobs, cx| jobs.saw(&seen, cx));
    }
}

/// Which jobs the person wants to see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Those {
    All,
    /// That run or wait.
    Active,
    Failed,
}

impl Those {
    fn has(self, known: &Known) -> bool {
        match self {
            Self::All => true,
            Self::Active => known.is_active(),
            Self::Failed => known.lost.is_none() && matches!(known.job.state, JobState::Failed { .. }),
        }
    }
}

/// The jobs of its window and of the whole program, for a place in that window. The person can choose which, and clear those that ended. Make it
/// when the person comes to its place and drop it when they leave: how a job ended that it showed last counts as seen then.
pub struct List {
    jobs: Entity<Jobs>,
    scroll: ScrollHandle,
    those: Those,
    kinds: Pick,
    /// The jobs whose end the person had before them here.
    seen: HashSet<Key>,
    /// Why the owner didn't forget what the person cleared here.
    trouble: Option<SharedString>,
}

impl List {
    /// The jobs that run, those that wait, then those that ended.
    pub fn new(jobs: &Entity<Jobs>, cx: &mut Context<Self>) -> Self {
        follow(jobs, cx);
        cx.on_release(|list, cx| saw(&list.jobs, std::mem::take(&mut list.seen), cx))
            .detach();
        Self {
            jobs: jobs.clone(),
            scroll: ScrollHandle::new(),
            those: Those::All,
            kinds: Pick::new("jobs-kind", cx),
            seen: HashSet::new(),
            trouble: None,
        }
    }

    /// What the person can choose, each with its number, and "Clear finished". `all` are the jobs of this window, `ended` those to clear.
    fn choices(&self, all: &[(Key, &Known)], ended: Vec<Key>, window: &Window, cx: &Context<Self>) -> Div {
        let space = Theme::get(cx).space;
        let of_kind = |known: &Known| self.kinds.has(&known.job.kind.0);
        let those = [
            (Those::All, "jobs-all", t("job-all")),
            (Those::Active, "jobs-active", t("job-active")),
            (Those::Failed, "jobs-failed", t("job-failed")),
        ];
        let those = those.map(|(those, id, words)| {
            let count = all.iter().filter(|(_, k)| of_kind(k) && those.has(k)).count();
            let button = Button::new(id, Kind::Quiet, format!("{words} ({count})")).chosen(self.those == those);
            button.on_click(cx.listener(move |list, _, _, cx| {
                list.those = those;
                cx.notify();
            }))
        });
        let count = |kind: &str| all.iter().filter(|(_, k)| k.job.kind.0 == kind && self.those.has(k)).count();
        let named = self
            .jobs
            .read(cx)
            .kinds
            .iter()
            .map(|k| (SharedString::from(k.kind), k.words.clone()));
        let mut offers: Vec<Offer> = named
            .map(|(value, words)| Offer {
                count: count(&value),
                value,
                words,
            })
            .collect();
        for (_, known) in all {
            // One that the program didn't name stands under its own name.
            let kind = &known.job.kind.0;
            if offers.iter().all(|o| o.value.as_ref() != kind.as_str()) {
                let value = SharedString::from(kind.to_string());
                offers.push(Offer {
                    count: count(kind),
                    words: value.clone(),
                    value,
                });
            }
        }
        let hides = self.those != Those::All || !self.kinds.is_empty();
        let clear = Button::new(
            "jobs-clear",
            Kind::Ordinary,
            if hides { t("job-clear-these") } else { t("job-clear") },
        );
        let clear = clear.off(ended.is_empty()).on_click(cx.listener(move |list, _, _, cx| {
            list.trouble = None;
            let this = cx.weak_entity();
            let failed = move |why: SharedString, cx: &mut App| {
                // The person has left the list. They find the jobs there again.
                gpui::if_there(this.update(cx, |list, cx| {
                    list.trouble = Some(why);
                    cx.notify();
                }));
            };
            list.jobs.update(cx, |jobs, cx| jobs.clear(&ended, failed, cx));
        }));
        let kinds = self.kinds.draw(
            t("job-kinds"),
            &offers,
            |list: &mut Self| &mut list.kinds,
            |list: &mut Self| list.kinds.above(),
            window,
            cx,
        );
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(space.s2)
            .child(div().flex().children(those))
            .child(div().flex().ml_auto().gap(space.s2).child(kinds).child(clear))
    }
}

impl Render for List {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let here = windows::opening_of(window.window_handle(), cx);
        let (those, of_kind) = (self.those, self.kinds.filter());
        let shows: Shows = Rc::new(move |_, known| known.is_in(here) && those.has(known) && of_kind(&known.job.kind.0));
        note(&self.jobs, shows.clone(), window, cx);
        let jobs = self.jobs.read(cx);
        let mine = jobs.of_window(here, cx);
        let these: Vec<_> = mine.iter().copied().filter(|(key, known)| shows(*key, known)).collect();
        let ended: Vec<Key> = these.iter().filter(|(_, k)| !k.is_active()).map(|(key, _)| *key).collect();
        let choices = (!mine.is_empty()).then(|| self.choices(&mine, ended.clone(), window, cx));
        let groups = [
            (
                t("job-running"),
                these.iter().copied().filter(|(_, k)| k.is_running()).collect::<Vec<_>>(),
            ),
            (
                t("job-waiting"),
                these.iter().copied().filter(|(_, k)| k.is_active() && !k.is_running()).collect(),
            ),
            (t("job-ended"), these.iter().copied().filter(|(_, k)| !k.is_active()).collect()),
        ];
        let groups = groups.iter().filter(|(_, group)| !group.is_empty());
        let groups = groups.map(|(words, group)| {
            div()
                .child(heading(words, group.len(), &theme))
                .child(rows(&self.jobs, group, here, cx))
        });
        let none = (these.is_empty() && !mine.is_empty()).then(|| {
            let none = div().id("jobs-none").debug_selector(|| "jobs-none".into()).role(Role::Status);
            none.text_color(theme.colors.text_muted).child(t("job-none-chosen"))
        });
        let trouble = self.trouble.as_ref().map(|why| {
            let words = t("job-not-removed").replace("{why}", why);
            let selector = words.clone();
            let words = div()
                .id("jobs-trouble")
                .debug_selector(move || selector)
                .role(Role::Alert)
                .child(words);
            words.text_color(theme.colors.danger)
        });
        let content = div()
            .flex()
            .flex_col()
            .gap(theme.space.s2)
            .children(instead(&self.jobs, mine.is_empty(), cx))
            .children(none)
            .children(groups);
        let page = div()
            .size_full()
            .flex()
            .flex_col()
            .gap(theme.space.s2)
            .children(choices)
            .children(trouble);
        let page = page.child(scrolled("jobs-list", &self.scroll, content).flex_1());
        if window.is_window_active() {
            self.seen.extend(ended);
        }
        page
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
    /// The person had it before them.
    seen: bool,
}

impl One {
    /// The job with this number. While nothing is known of it, this shows nothing.
    pub fn new(jobs: &Entity<Jobs>, id: JobId, cx: &mut Context<Self>) -> Self {
        follow(jobs, cx);
        cx.on_release(|one, cx| {
            if one.seen {
                saw(&one.jobs, [one.key], cx);
            }
        })
        .detach();
        let run = jobs.read(cx).run;
        Self {
            jobs: jobs.clone(),
            key: Key { run, id },
            seen: false,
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
        let one = self.key;
        note(&self.jobs, Rc::new(move |key, _| key == one), window, cx);
        self.seen |= window.is_window_active();
        let here = windows::opening_of(window.window_handle(), cx);
        let known = self.jobs.read(cx).known.get(&self.key);
        div().children(known.map(|known| row(&self.jobs, self.key, known, here, cx)))
    }
}

/// How many jobs run in its window or for the whole program, and what the first one does, for the status bar. A click shows them all.
pub struct Status {
    jobs: Entity<Jobs>,
    /// The jobs whose end the person has before them in the open panel.
    seen: Vec<Key>,
    above: Above,
    scroll: ScrollHandle,
}

impl Status {
    /// Make one for each window.
    pub fn new(jobs: &Entity<Jobs>, cx: &mut Context<Self>) -> Self {
        follow(jobs, cx);
        Self {
            jobs: jobs.clone(),
            seen: Vec::new(),
            above: Above::new("jobs-status", cx),
            scroll: ScrollHandle::new(),
        }
    }
}

impl Render for Status {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.above.is_open();
        let here = windows::opening_of(window.window_handle(), cx);
        if open {
            note(&self.jobs, Rc::new(move |_, known| known.is_in(here)), window, cx);
            let ended = self.jobs.read(cx).of_window(here, cx).into_iter().filter(|(_, k)| !k.is_active());
            self.seen = ended.map(|(key, _)| key).collect();
        } else {
            let view = cx.entity_id();
            self.jobs.update(cx, |jobs, _| jobs.shown.remove(&view));
            saw(&self.jobs, std::mem::take(&mut self.seen), cx);
        }
        let theme = *Theme::get(cx);
        let jobs = self.jobs.read(cx);
        let active = jobs.known.values().filter(|k| k.is_active() && k.is_in(here));
        let runs = active.clone().count();
        // Nobody knows whether there are none while the list is not there.
        let line = match &jobs.answer {
            Listed::Missing(_) if runs == 0 => t("job-list-missing").into(),
            Listed::Waits if runs == 0 => t("job-list-waits").into(),
            _ => words::line(active, Region::get(cx)),
        };
        let short = match runs {
            0 => t("job-list"),
            n => t("job-count").replace("{count}", &n.to_string()).into(),
        };
        let shown: SharedString = if above::is_narrow(window) { short } else { line.clone().into() };
        let icon = match &jobs.answer {
            _ if runs > 0 => IconName::LoaderCircle,
            Listed::There => IconName::Check,
            _ => IconName::Info,
        };
        let face = div()
            .flex()
            .items_center()
            .gap(theme.space.s1)
            .line_height(theme.text.label.line)
            .child(Icon::new(icon).size(px(14.0)))
            .child(div().max_w(px(420.0)).truncate().child(shown));
        let inside = open.then(|| scrolled("jobs-above", &self.scroll, all(&self.jobs, here, cx)).into_any_element());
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

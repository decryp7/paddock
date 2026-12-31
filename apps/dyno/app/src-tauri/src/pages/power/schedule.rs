//! Times at which this computer wakes, and what it does then.

use super::schedule_form;
use super::schedule_model::{last_run, new, of, repeats, route, status, then};
use super::{last_sent, ticks, Does, Newer, Told};
use crate::data;
use crate::pages::clock::clock;
use crate::pages::parts::{badge, card, column, note, row, said, title, Tone};
use crate::pages::saved;
use dyno_core::power::schedule::{RowState, WakeInput, WakeRouteState, WakeRow, WakesView, MAX_ENTRIES};
use dyno_core::protocol::{Reply, Request};
use dyno_core::settings::Settings;
use dyno_core::wol::WolView;
use gpui::button::{Button, Kind};
use gpui::component::scroll::ScrollableElement;
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{div, px, AnyElement, Context, Div, Entity, FontWeight, IntoElement, ParentElement, Render, Styled, Subscription, Task, Window};
use jiff::tz::TimeZone;
use paddock_desktop::dialogs::{Choice, Question};
use paddock_desktop::settings;
use paddock_desktop::state::Instead;
use std::time::Duration;

/// The tab.
pub(super) struct Schedule {
    view: Entity<Told<WakesView>>,
    settings: Entity<Told<Settings>>,
    /// The computers that a schedule wakes, for their names.
    devices: Entity<Told<WolView>>,
    does: Does,
    _ticks: Task<()>,
    _hears: [Subscription; 4],
}

impl Schedule {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (view, settings, devices) = (Told::kept(cx), Told::kept(cx), Told::kept(cx));
        Self {
            _ticks: ticks(Duration::from_secs(30), cx),
            _hears: [
                cx.observe(&view, |_, _, cx| cx.notify()),
                cx.observe(&settings, |_, _, cx| cx.notify()),
                cx.observe(&devices, |_, _, cx| cx.notify()),
                // Turned on or off in the settings, every schedule is set or paused.
                cx.subscribe(&settings, |tab: &mut Self, _, _: &Newer, cx| {
                    tab.view.update(cx, |view, cx| view.asks_quietly(cx));
                }),
            ],
            view,
            settings,
            devices,
            does: Does::default(),
        }
    }

    fn turns_on(&mut self, cx: &mut Context<Self>) {
        if self.does.begins() {
            let on = |settings: &mut Settings| {
                settings.power.wake.enabled = true;
                Ok(())
            };
            Does::waits(saved::change(on, cx), |tab: &mut Self| &mut tab.does, |_, _, _| {}, cx);
        }
    }

    /// Saves a schedule as it is, which sets its wake again.
    fn tries_again(&mut self, input: WakeInput, cx: &mut Context<Self>) {
        if self.does.begins() {
            let set = Request::PowerSetWake { entry: input };
            let begun = data::act(set, |r| matches!(r, Reply::PowerWakes(_)).then_some(()), cx);
            Does::waits(begun, |tab: &mut Self| &mut tab.does, |_, _, _| {}, cx);
        }
    }

    /// Who sets the wake, or that nobody does because it is turned off.
    fn route(&self, view: &WakesView, on: bool, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let all = column(t.space.s2);
        if !on {
            let words = "Scheduled wake is turned off, so Dyno sets no wake and runs nothing at a set time. Your schedules are paused.";
            let turn = Button::new("turn-on", Kind::Main, "Turn on scheduled wake")
                .off(self.does.now)
                .on_click(cx.listener(|tab, _, _, cx| tab.turns_on(cx)));
            return all.child(note("wake-off", Tone::Info, words, cx).child(turn));
        }
        let (tone, words, cant_tell) = route(&view.route);
        let helper = matches!(view.route, WakeRouteState::NeedsHelper { .. }).then(|| {
            Button::new("open-helper", Kind::Main, "Open the helper's settings").on_click(|_, _, cx| drop(settings::show_at("helper", cx)))
        });
        let lines = cant_tell
            .iter()
            .map(|line| said(t.text.label, line.clone()).text_color(t.colors.text_muted));
        all.child(note("route", tone, words.to_owned(), cx).children(helper))
            .children(lines)
    }

    fn line(&self, wake: &WakeRow, on: bool, can: bool, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let entry = &wake.entry;
        let id = entry.id as usize;
        let quiet = |words: String| said(t.text.label, words).text_color(t.colors.text_muted);
        let button = |name: &'static str, label: &str| Button::new((name, id), Kind::Quiet, format!("{label} {}", entry.name));
        let (now, zone, region) = (data::standing(cx).time(), TimeZone::system(), Region::get(cx));
        let (tone, words) = status(wake, now, &zone, region);
        // at once: the names in a sentence about the schedule
        let devices = last_sent(&self.devices.read(cx).live);
        let follows = then(entry, devices.map(|saved| saved.devices.as_slice()));
        let failed = match &wake.state {
            RowState::Failed { why } if can => Some(why.clone()),
            _ => None,
        };
        let failed = failed.map(|why| {
            let input = of(entry);
            let again = Button::new(("set-again", id), Kind::Ordinary, "Try again")
                .off(!on || self.does.now)
                .on_click(cx.listener(move |tab, _, _, cx| tab.tries_again(input.clone(), cx)));
            note("not-set", Tone::Danger, why, cx).child(again)
        });
        let input = of(entry);
        let (wake, name) = (entry.id, entry.name.clone());
        let buttons = row(t.space.s1)
            .flex_wrap()
            .child(
                button("change-schedule", "Change")
                    .off(!on)
                    .on_click(move |_, window, cx| schedule_form::show(input.clone(), window, cx)),
            )
            .child(
                button("remove-schedule", "Remove")
                    .off(self.does.now)
                    .on_click(cx.listener(move |_, _, window, cx| {
                        let question = Question {
                            title: format!("Remove \"{name}\"?").into(),
                            message: "This computer no longer wakes at that time.".into(),
                            choices: vec![Choice::new("remove", "Remove schedule").destroys()],
                        };
                        let remove = Request::PowerCancelWake { id: wake };
                        Does::once_sure(question, remove, |tab: &mut Self| &mut tab.does, window, cx);
                    })),
            );
        column(t.space.s1)
            .child(
                row(t.space.s2)
                    .child(said(t.text.body, entry.name.clone()).font_weight(FontWeight::MEDIUM))
                    .child(badge(words, tone, cx)),
            )
            .child(said(
                t.text.body,
                format!("{}, {}", clock(entry.minute_of_day), repeats(entry.repeat)),
            ))
            .child(said(t.text.body, follows))
            .child(quiet(last_run(entry, now, &zone, region)))
            .children(failed)
            .child(buttons)
    }

    fn both(&self, view: &WakesView, settings: &Settings, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let on = settings.power.wake.enabled;
        let can = !matches!(view.route, WakeRouteState::Unavailable { .. });
        let full = view.rows.len() >= MAX_ENTRIES;
        let why = match (on, can, full) {
            (false, _, _) => Some("Turn on scheduled wake first.".to_owned()),
            (true, false, _) => Some("Nothing can set a wake on this computer.".into()),
            (true, true, true) => Some(format!("At most {MAX_ENTRIES} schedules. Remove one first.")),
            (true, true, false) => None,
        };
        let add = Button::new("add-schedule", Kind::Ordinary, "Add schedule")
            .off(why.is_some())
            .on_click(|_, window, cx| schedule_form::show(new(), window, cx));
        let list = if view.rows.is_empty() {
            let words =
                "Add one to wake this computer at a set time and keep it awake, wake other computers or run a job. A computer that \
                         is shut down is not woken.";
            Instead::nothing("no-schedules", "No scheduled wakes yet", words).into_any_element()
        } else {
            let lines = view.rows.iter().map(|row| self.line(row, on, can, cx));
            column(t.space.s4).children(lines).into_any_element()
        };
        let schedules = card(cx)
            .child(title("Scheduled wakes", cx))
            .children(self.does.problem.clone().map(|why| note("problem", Tone::Danger, why, cx)))
            .child(list)
            .child(
                row(t.space.s3)
                    .flex_wrap()
                    .child(add)
                    .children(why.map(|why| said(t.text.label, why).text_color(t.colors.text_muted))),
            );
        let inside = column(t.space.s3).max_w(px(760.0)).child(self.route(view, on, cx)).child(schedules);
        div().size_full().overflow_y_scrollbar().child(inside).into_any_element()
    }
}

impl Render for Schedule {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (view, settings) = (&self.view.read(cx).live, &self.settings.read(cx).live);
        let drawn = data::all((view, settings)).draw("schedules", |(view, settings)| self.both(view, settings, cx), cx);
        div().size_full().flex().flex_col().child(drawn)
    }
}

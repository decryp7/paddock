//! Keeping the computer awake: the state, and the ways to begin it.

use super::awake_model::{about, again, begin, facts, headline, limits, programs, spec, Busy, LENGTHS, USUAL};
use super::{last_sent, off_in_settings, switch, ticks, Does, Newer, Told};
use crate::data::{self, Live};
use crate::pages::clock::{clock, minute};
use crate::pages::parts::{card, column, note, row, said, text, title, Tone};
use crate::pages::tabs::kept;
use crate::pages::words::rate;
use dyno_core::power::awake::{AwakeSpec, AwakeUntil, AwakeView};
use dyno_core::power::settings::KeepAwakeSettings;
use dyno_core::power::{Capability, PowerView};
use dyno_core::process::ProcessSample;
use dyno_core::protocol::{LiveDetail, Reply, Request};
use dyno_core::settings::Settings;
use gpui::button::{Button, Kind};
use gpui::component::input::{InputEvent, InputState};
use gpui::component::scroll::ScrollableElement;
use gpui::field::{Choice, Chosen, Field};
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, App, AppContext, Context, Div, Entity, FontWeight, IntoElement, ParentElement, Render, Styled, Subscription, Task,
    Window,
};
use jiff::tz::TimeZone;
use paddock_desktop::state::Instead;
use std::time::Duration;

/// The last hold that was seen, whoever began it. "Again" begins it once more.
#[derive(Default)]
struct Last(Option<AwakeSpec>);

/// The tab.
pub(super) struct Awake {
    view: Entity<Told<PowerView>>,
    settings: Entity<Told<Settings>>,
    programs: Live<Vec<ProcessSample>>,
    last: Entity<Last>,
    /// The hold whose conditions the form shows.
    shown: Option<AwakeSpec>,
    length: usize,
    /// What the person chose; until then the settings say it.
    display: Option<bool>,
    until: Entity<InputState>,
    busy: Busy,
    program: Entity<Choice>,
    /// So many programs can't be followed.
    left_out: usize,
    details: bool,
    does: Does,
    _ticks: Task<()>,
    _hears: [Subscription; 5],
}

impl Awake {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (view, settings) = (Told::<PowerView>::kept(cx), Told::<Settings>::kept(cx));
        let until = cx.new(|cx| InputState::new(window, cx).placeholder("18:30"));
        let program = cx.new(|cx| Choice::new(Vec::new(), "", cx));
        let programs = Live::new(
            LiveDetail::Processes,
            cx,
            |tab: &mut Self| &mut tab.programs,
            |update| update.processes.clone(),
            Self::sees_programs,
        );
        let mut tab = Self {
            _hears: [
                cx.subscribe(&view, |tab, _, _: &Newer, cx| tab.sees(cx)),
                cx.observe(&view, |_, _, cx| cx.notify()),
                cx.observe(&settings, |_, _, cx| cx.notify()),
                cx.subscribe(&until, |_, _, _: &InputEvent, cx| cx.notify()),
                cx.subscribe(&program, |_, _, _: &Chosen, cx| cx.notify()),
            ],
            _ticks: ticks(Duration::from_secs(10), cx),
            view,
            settings,
            programs,
            last: kept::<Last>(cx),
            shown: None,
            length: USUAL,
            display: None,
            until,
            busy: Busy::default(),
            program,
            left_out: 0,
            details: false,
            does: Does::default(),
        };
        tab.sees(cx);
        tab
    }

    /// Another state came. The form shows the conditions of a hold that has begun.
    fn sees(&mut self, cx: &mut Context<Self>) {
        // at once: the fields of the form
        let holds = match last_sent(&self.view.read(cx).live).map(|v| &v.awake) {
            Some(AwakeView::Holding { spec, .. } | AwakeView::Waiting { spec, .. }) => Some(spec.clone()),
            _ => None,
        };
        if holds == self.shown {
            return;
        }
        if let Some(spec) = &holds {
            self.busy = Busy::of(spec).unwrap_or_else(|| self.busy.clone());
            self.last.update(cx, |last, _| last.0 = Some(spec.clone()));
        }
        self.shown = holds;
    }

    fn sees_programs(&mut self, cx: &mut Context<Self>) {
        // at once: what can be chosen, which stands only where the programs are drawn
        let (all, left_out) = programs(last_sent(&self.programs).map_or(&[], Vec::as_slice));
        self.left_out = left_out;
        let entries = all.into_iter().map(|(entry, _)| entry).collect();
        self.program.update(cx, |program, cx| program.offer(entries, cx));
    }

    fn asks(&mut self, request: Request, cx: &mut Context<Self>) {
        if self.does.begins() {
            let begun = data::act(request, |reply| matches!(reply, Reply::Power(_)).then_some(()), cx);
            Does::waits(begun, |tab: &mut Self| &mut tab.does, |_, _, _| {}, cx);
        }
    }

    pub(super) fn starts(&mut self, spec: AwakeSpec, cx: &mut Context<Self>) {
        self.asks(Request::PowerKeepAwake { spec }, cx);
    }

    fn state(&self, view: &AwakeView, settings: &KeepAwakeSettings, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let now = data::standing(cx).time();
        let (tone, words) = headline(view, now);
        let off = self.does.now;
        let stop = |kind| {
            Button::new("stop-awake", kind, "Stop keeping awake")
                .off(off)
                .on_click(cx.listener(|tab, _, _, cx| tab.asks(Request::PowerStopKeepAwake, cx)))
        };
        let button = match view {
            AwakeView::Off => None,
            AwakeView::Holding { .. } => Some(stop(Kind::Main)),
            AwakeView::Waiting { .. } => Some(stop(Kind::Ordinary)),
            AwakeView::Ended { .. } => {
                let (spec, words) = again(self.last.read(cx).0.as_ref(), self.display.unwrap_or(settings.display));
                let again = Button::new("again", Kind::Main, words)
                    .off(off || !settings.enabled)
                    .on_click(cx.listener(move |tab, _, _, cx| tab.starts(spec.clone(), cx)));
                Some(again)
            }
        };
        let mut known = facts(view, now, &TimeZone::system(), Region::get(cx));
        let details = match view {
            AwakeView::Holding { os_ref, .. } => {
                if self.details {
                    known.push(("System reference", os_ref.clone()));
                }
                let words = if self.details { "Fewer details" } else { "More details" };
                let turns = cx.listener(|tab: &mut Self, _: &gpui::ClickEvent, _, cx| {
                    tab.details = !tab.details;
                    cx.notify();
                });
                Some(Button::new("details", Kind::Quiet, words).on_click(turns))
            }
            _ => None,
        };
        card(cx)
            .child(note("awake-state", tone, words, cx))
            .child(said(t.text.body, about(view, crate::app::goes_on_after_quit(cx))).text_color(t.colors.text_muted))
            .children((!known.is_empty()).then(|| super::facts(known, cx)))
            .children((button.is_some() || details.is_some()).then(|| row(t.space.s2).children(button).children(details)))
    }

    /// One way to begin: its name, what it needs, its button, and beside that why it is off.
    fn way(name: &'static str, needs: impl IntoIterator<Item = AnyElement>, button: Button, why: Option<&'static str>, cx: &App) -> Div {
        let t = Theme::get(cx);
        let end = row(t.space.s3)
            .flex_wrap()
            .child(button)
            .children(why.map(|why| said(t.text.label, why).text_color(t.colors.text_muted)));
        column(t.space.s2)
            .child(text(t.text.body).font_weight(FontWeight::MEDIUM).child(name))
            .children(needs)
            .child(end)
    }

    /// The button that begins to keep awake. Without `until` something is still missing.
    fn begins(&self, id: &'static str, kind: Kind, words: String, until: Option<AwakeUntil>, form: Form, cx: &Context<Self>) -> Button {
        Button::new(id, kind, words)
            .off(form.off || until.is_none())
            .on_click(cx.listener(move |tab, _, _, cx| {
                if let Some(until) = until.clone() {
                    tab.starts(spec(until, form.display), cx);
                }
            }))
    }

    fn form(&self, view: &AwakeView, settings: &KeepAwakeSettings, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let form = Form {
            off: self.does.now || !settings.enabled,
            display: self.display.unwrap_or(settings.display),
        };
        let runs = matches!(view, AwakeView::Holding { .. } | AwakeView::Waiting { .. });
        let (name, replaces) = if runs {
            // now: it stands only where the state is drawn that says what Dyno does
            let words = "What you begin here takes the place of what Dyno does now.";
            (
                "Keep awake in another way",
                Some(said(t.text.body, words).text_color(t.colors.text_muted)),
            )
        } else {
            ("Keep awake", None)
        };
        let display = cx.listener(|tab: &mut Self, on: &bool, _, cx| {
            tab.display = Some(*on);
            cx.notify();
        });
        card(cx)
            .gap(t.space.s4)
            .child(title(name, cx))
            .children(replaces)
            .child(switch("display-too", "Keep the display on too", "", (form.display, form.off), display, cx).max_w(px(360.0)))
            .child(self.for_a_time(
                if matches!(view, AwakeView::Off) {
                    Kind::Main
                } else {
                    Kind::Ordinary
                },
                form,
                cx,
            ))
            .child(self.until_a_time(form, cx))
            .child(self.while_busy(&limits(settings, view), form, cx))
            .child(self.while_a_program_runs(form, cx))
    }

    fn for_a_time(&self, kind: Kind, form: Form, cx: &Context<Self>) -> Div {
        let lengths = LENGTHS.iter().enumerate().map(|(i, (id, name, _))| {
            Button::new(*id, Kind::Ordinary, *name)
                .chosen(i == self.length)
                .off(form.off)
                .on_click(cx.listener(move |tab, _, _, cx| {
                    tab.length = i;
                    cx.notify();
                }))
        });
        let lengths = row(Theme::get(cx).space.s1).flex_wrap().children(lengths).into_any_element();
        let until = LENGTHS[self.length].2.clone();
        let button = self.begins("begin-length", kind, begin(&until), Some(until), form, cx);
        Self::way("For a time", [lengths], button, None, cx)
    }

    fn until_a_time(&self, form: Form, cx: &Context<Self>) -> Div {
        let at = minute(&self.until.read(cx).value());
        let words = at.map_or_else(|| "Keep awake until a time".into(), |at| format!("Keep awake until {}", clock(at)));
        let until = at.map(|minute_of_day| AwakeUntil::At { minute_of_day });
        let why = at.is_none().then_some("Write a time first, such as 18:30.");
        let field = div().w(px(160.0)).child(Field::text("until", "Until", &self.until, cx));
        let button = self.begins("begin-until", Kind::Ordinary, words, until, form, cx);
        Self::way("Until a time of the day", [field.into_any_element()], button, why, cx)
    }

    fn while_busy(&self, limits: &KeepAwakeSettings, form: Form, cx: &Context<Self>) -> Div {
        let (t, region) = (Theme::get(cx), Region::get(cx));
        let condition = |id: &'static str, words: String, on: bool, of: fn(&mut Busy) -> &mut bool| {
            let change = cx.listener(move |tab: &mut Self, on: &bool, _, cx| {
                *of(&mut tab.busy) = *on;
                cx.notify();
            });
            switch(id, words, "", (on, form.off), change, cx)
                .max_w(px(360.0))
                .into_any_element()
        };
        let (network, disk) = (limits.net_bytes_per_s as f64, limits.disk_bytes_per_s as f64);
        let grace = format!(
            "Dyno lets go when none of these has held for {} seconds. The limits are in Dyno's settings.",
            limits.grace_secs
        );
        let needs = [
            condition(
                "busy-processor",
                format!("Processor above {}\u{a0}%", limits.cpu_pct),
                self.busy.processor,
                |b| &mut b.processor,
            ),
            condition(
                "busy-network",
                format!("Network above {}", rate(network, region)),
                self.busy.network,
                |b| &mut b.network,
            ),
            condition("busy-disk", format!("Disk above {}", rate(disk, region)), self.busy.disk, |b| {
                &mut b.disk
            }),
            said(t.text.label, grace).text_color(t.colors.text_muted).into_any_element(),
        ];
        let until = self.busy.until(limits);
        let why = until.is_none().then_some("Turn on at least one of them first.");
        let button = self.begins("begin-busy", Kind::Ordinary, "Keep awake while busy".into(), until, form, cx);
        Self::way("While the computer is busy", needs, button, why, cx)
    }

    fn while_a_program_runs(&self, form: Form, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let draw = |all: &Vec<ProcessSample>| {
            let chosen = self.program.read(cx).chosen();
            let found = programs(all).0.into_iter().find(|(entry, _)| Some(entry.value.as_str()) == chosen);
            let until = found.map(|(_, process)| AwakeUntil::WhileProcess { process });
            let hidden = (self.left_out > 0).then(|| {
                let why = "Programs whose start time the system does not tell Dyno are not in the list. Dyno could not know them again.";
                said(t.text.label, why).text_color(t.colors.text_muted).into_any_element()
            });
            let field = div()
                .w(px(360.0))
                .child(Field::choice("program", "Program", &self.program, cx))
                .into_any_element();
            let why = until.is_none().then_some("Choose a program first.");
            let button = self.begins("begin-program", Kind::Ordinary, "Keep awake while it runs".into(), until, form, cx);
            Self::way("While a program runs", std::iter::once(field).chain(hidden), button, why, cx)
        };
        div().child(data::all(&self.programs).draw("programs", draw, cx))
    }

    fn both(&self, view: &PowerView, settings: &KeepAwakeSettings, cx: &Context<Self>) -> AnyElement {
        if let Capability::CantTell { reason } = &view.caps.keep_awake {
            let why = format!(
                "Dyno asks the system's power service for it, and that did not answer. On Linux this needs systemd-logind, which most \
                 desktops have. On macOS and Windows nothing extra is needed: restart Dyno and try again. The system says: {reason}"
            );
            return Instead::away("no-awake", "Keep awake is not available on this system", why).into_any_element();
        }
        let off = (!settings.enabled).then(|| off_in_settings("Keep awake is turned off in Dyno's settings.", "keep-awake", cx));
        let problem = self.does.problem.clone().map(|why| note("problem", Tone::Danger, why, cx));
        let inside = column(Theme::get(cx).space.s3)
            .max_w(px(760.0))
            .child(self.state(&view.awake, settings, cx))
            .children(problem)
            .children(off)
            .child(self.form(&view.awake, settings, cx));
        div().size_full().overflow_y_scrollbar().child(inside).into_any_element()
    }
}

/// What holds for every way to begin.
#[derive(Clone, Copy)]
struct Form {
    off: bool,
    display: bool,
}

impl Render for Awake {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let both = data::all((&self.view.read(cx).live, &self.settings.read(cx).live));
        let drawn = both.draw("awake", |(view, settings)| self.both(view, &settings.power.keep_awake, cx), cx);
        div().size_full().flex().flex_col().child(drawn)
    }
}

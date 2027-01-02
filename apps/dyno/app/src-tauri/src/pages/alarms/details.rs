//! One alarm: its times, its notes and what happened to it.

use super::active::lines;
use super::asks::{acknowledging, changed, hears, shelving, Changes, Follows, Open, MOST_OF_ONE};
use super::list::{clock, own_rules, severity, state, SHELVES};
use super::model::{also, change, value, waits, wrong_note};
use crate::data::{self, Asked};
use crate::pages;
use crate::pages::parts::{column, in_place, note, row, said, text, Tone};
use crate::pages::told::{Does, Told};
use dyno_core::alarms::names;
use dyno_core::alarms::{Alarm, AlarmChange, ShelveFor, MAX_NOTES};
use dyno_core::protocol::Request;
use dyno_core::settings::Settings;
use gpui::button::{Button, IconButton, Kind};
use gpui::component::input::{InputEvent, InputState};
use gpui::component::scroll::ScrollableElement;
use gpui::component::IconName;
use gpui::field::Field;
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, App, AppContext, Context, Div, Entity, EventEmitter, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, Styled, Subscription, Window,
};

/// What the person wants of the tab. The list acts, and says what went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Wants {
    Close,
    Acknowledge(u64),
    Shelve(u64, ShelveFor),
    Unshelve(u64),
    Mute(String, bool),
}

/// The panel.
pub(super) struct Details {
    alarm: Alarm,
    pub(super) changes: Entity<Follows<Changes>>,
    pub(super) typed: Entity<InputState>,
    /// A note that the agent hasn't taken yet.
    saves: Does,
    wrong: Option<String>,
    /// The alarm is over. The panel is there only because a note is being written.
    is_over: bool,
    settings: Entity<Told<Settings>>,
    /// It knows what of the alarm is being changed.
    open: Entity<Asked<Open>>,
    pub(super) focus: FocusHandle,
    _hears: Subscription,
    _sees: [Subscription; 4],
}

impl EventEmitter<Wants> for Details {}

impl Details {
    pub fn new(alarm: Alarm, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let typed = cx.new(|cx| InputState::new(window, cx));
        let asked = cx.new(Asked::new);
        let changes = cx.new(|cx| Follows::new(asked, Changes(Some(alarm.id)), cx));
        let settings = Told::<Settings>::kept(cx);
        let open = Asked::<Open>::kept(cx);
        let [came, moved] = hears(&changes, |_, _| {}, cx);
        Self {
            _hears: cx.subscribe_in(&typed, window, |panel, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    panel.wrong = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => panel.adds(window, cx),
                _ => {}
            }),
            _sees: [
                came,
                moved,
                cx.observe(&settings, |_, _, cx| cx.notify()),
                cx.observe(&open, |_, _, cx| cx.notify()),
            ],
            settings,
            open,
            is_over: false,
            focus: cx.focus_handle(),
            changes,
            alarm,
            typed,
            saves: Does::default(),
            wrong: None,
        }
    }

    /// Its number and its title.
    pub fn of(&self) -> (u64, &str) {
        (self.alarm.id, &self.alarm.title)
    }

    /// The same alarm as it is now.
    pub fn hears(&mut self, alarm: Alarm, cx: &mut Context<Self>) {
        if self.alarm != alarm {
            self.alarm = alarm;
            cx.notify();
        }
    }

    /// Its alarm is over.
    pub fn ends(&mut self, cx: &mut Context<Self>) {
        self.is_over = true;
        cx.notify();
    }

    /// What stands in the field for a note.
    pub fn draft(&self, cx: &App) -> SharedString {
        self.typed.read(cx).value()
    }

    /// Puts the cursor into the field for a note.
    pub fn writes(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.typed.update(cx, |typed, cx| typed.focus(window, cx));
    }

    /// Adds the note. The field is empty only when the agent has it.
    fn adds(&mut self, window: &Window, cx: &mut Context<Self>) {
        let typed = self.typed.read(cx).value();
        self.wrong = wrong_note(&typed);
        if typed.trim().is_empty() || self.wrong.is_some() || !self.saves.begins() {
            return cx.notify();
        }
        let window = window.window_handle();
        let request = Request::NoteAlarm {
            id: self.alarm.id,
            text: typed.trim().to_owned(),
        };
        let then = move |panel: &mut Self, _, cx: &mut Context<Self>| {
            if panel.saves.problem.is_some() {
                return;
            }
            let field = panel.typed.clone();
            cx.defer(move |cx| {
                let clears = window.update(cx, |_, window, cx| {
                    field.update(cx, |field, cx| {
                        // What was typed since then is another note.
                        if field.value() == typed {
                            field.set_value("", window, cx);
                        }
                    });
                });
                // conformance: dropped-error — the window is closed, and its field with it
                drop(clears);
            });
        };
        Does::waits(data::act(request, changed, cx), |panel: &mut Self| &mut panel.saves, then, cx);
    }

    fn fact(name: &'static str, words: impl Into<SharedString>, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        row(t.space.s3)
            .items_start()
            .child(
                text(t.text.label)
                    .flex_none()
                    .w(px(104.0))
                    .text_color(t.colors.text_muted)
                    .child(name),
            )
            .child(said(t.text.body, words).flex_1().min_w(px(0.0)))
    }

    fn facts(&self, cx: &Context<Self>) -> Div {
        let (t, clock, alarm) = (Theme::get(cx), clock(cx), &self.alarm);
        let is = alarm.current_value.and_then(|v| value(v, alarm.metric.as_ref(), clock.region));
        let is = match (alarm.not_known_since, is) {
            (Some(since), Some(last)) => Some(format!("Not known since {}. The last one was {last}", clock.at(since))),
            (Some(since), None) => Some(format!("Not known since {}", clock.at(since))),
            (None, is) => is,
        };
        let fact = |name, words: Option<String>| words.map(|words| Self::fact(name, words, cx));
        let count = clock.region.number(alarm.repeat_count.into(), 0);
        column(t.space.s1)
            .child(Self::fact("First seen", clock.at(alarm.first_seen), cx))
            .child(Self::fact("Last seen", clock.at(alarm.last_seen), cx))
            .child(Self::fact("Seen", format!("{count} times"), cx))
            .children(fact("Latest value", is))
            .children(fact("Acknowledged", alarm.acknowledged_at.map(|at| clock.at(at))))
            .children(fact("Returned", alarm.cleared_at.map(|at| clock.at(at))))
            .child(Self::fact("Rule", names::of_rule(&alarm.rule, &own_rules(&self.settings, cx)), cx))
    }

    fn buttons(&self, cx: &Context<Self>) -> Div {
        let (t, alarm) = (Theme::get(cx), &self.alarm);
        let id = alarm.id;
        let is_off = |name: &str| !self.open.read(cx).is_at_rest(name);
        let shelves = is_off(&shelving(id));
        let wants = |wants: Wants| cx.listener(move |_, _, _, cx| cx.emit(wants.clone()));
        let part = |words: &'static str| text(t.text.label).text_color(t.colors.text_muted).child(words);
        let acknowledge = Button::new("details-acknowledge", Kind::Ordinary, "Acknowledge")
            .off(self.is_over || !waits(alarm) || is_off(&acknowledging(id)))
            .on_click(wants(Wants::Acknowledge(id)));
        let until = SHELVES.map(|(name, _, label, until)| {
            Button::new(SharedString::from(format!("details-{name}")), Kind::Ordinary, label)
                .off(self.is_over || shelves)
                .on_click(wants(Wants::Shelve(id, until)))
        });
        let back = (!self.is_over && alarm.is_shelved(data::standing(cx).time())).then(|| {
            Button::new("details-unshelve", Kind::Ordinary, "Unshelve")
                .off(shelves)
                .on_click(wants(Wants::Unshelve(id)))
        });
        let mute = Button::new(
            "details-mute",
            Kind::Ordinary,
            if alarm.muted { "Unmute rule" } else { "Mute rule" },
        )
        .off(is_off(&alarm.rule))
        .on_click(wants(Wants::Mute(alarm.rule.clone(), !alarm.muted)));
        let recorder = Button::new("details-recorder", Kind::Quiet, "Open recorder").on_click(|_, _, cx| pages::go("recorder", cx));
        column(t.space.s2)
            .child(row(t.space.s2).flex_wrap().child(acknowledge).child(mute).child(recorder))
            .child(row(t.space.s2).flex_wrap().child(part("Shelve")).children(until).children(back))
    }

    fn notes(&self, cx: &Context<Self>) -> Div {
        let (t, clock, notes) = (Theme::get(cx), clock(cx), &self.alarm.notes);
        let line = |at: String, words: String| {
            column(px(0.0))
                .child(text(t.text.label).text_color(t.colors.text_muted).child(at))
                .child(said(t.text.body, words))
        };
        let full = notes.len() >= MAX_NOTES;
        let field = Field::text("note", "Note", &self.typed, cx).wrong(self.wrong.clone().or_else(|| self.saves.problem.clone()));
        let field = if full {
            field.about(format!("There are {MAX_NOTES} notes. The next one takes the place of the oldest."))
        } else {
            field
        };
        let words = if self.saves.now { "Adding…" } else { "Add note" };
        let add = Button::new("add-note", Kind::Ordinary, words)
            .off(self.saves.now || self.typed.read(cx).value().trim().is_empty())
            .on_click(cx.listener(|panel, _, window, cx| panel.adds(window, cx)));
        column(t.space.s2)
            .child(part("Notes", cx))
            .children(notes.iter().rev().map(|n| line(clock.at(n.at), n.text.clone())))
            .child(div().pt(t.space.s1).child(field))
            .child(row(t.space.s2).child(add))
    }

    fn log(changes: &[AlarmChange], cx: &Context<Self>) -> Div {
        let (t, clock) = (Theme::get(cx), clock(cx));
        let none = changes.is_empty().then(|| said(t.text.body, "No changes are kept of this alarm."));
        let cut = (changes.len() >= MOST_OF_ONE).then(|| {
            let words = format!("The last {MOST_OF_ONE} changes.");
            said(t.text.label, words).text_color(t.colors.text_muted)
        });
        column(t.space.s1)
            .children(none)
            .children(changes.iter().map(|c| {
                row(t.space.s3)
                    .child(
                        text(t.text.label)
                            .flex_none()
                            .w(px(104.0))
                            .text_color(t.colors.text_muted)
                            .child(clock.at(c.at)),
                    )
                    .child(said(t.text.body, change(c)))
            }))
            .children(cut)
    }
}

/// The title of a part of the panel.
fn part(words: &'static str, cx: &gpui::App) -> Div {
    said(Theme::get(cx).text.body, words).font_weight(FontWeight::SEMIBOLD)
}

impl Render for Details {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let alarm = &self.alarm;
        let also = also(alarm, false, &clock(cx));
        let also = (!also.is_empty()).then(|| said(t.text.label, also).text_color(t.colors.text_muted));
        let over = (self.is_over).then(|| note("details-over", Tone::Info, "This alarm is over. You can still add your note.", cx));
        let detail = (!alarm.detail.is_empty()).then(|| said(t.text.body, alarm.detail.clone()));
        let close =
            IconButton::new("close-details", IconName::Close, "Close details").on_click(cx.listener(|_, _, _, cx| cx.emit(Wants::Close)));
        let head = row(t.space.s2)
            .items_start()
            .child(
                said(t.text.subtitle, alarm.title.clone())
                    .flex_1()
                    .min_w(px(0.0))
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(close);
        let log: AnyElement = self
            .changes
            .read(cx)
            .asked
            .read(cx)
            .draw("alarm-changes", |changes| Self::log(changes, cx), cx);
        let unread = pages::lines::answered(&self.changes.read(cx).asked, cx).is_none();
        let log = in_place(!unread, px(120.0), log);
        let inside = column(t.space.s3)
            .p(t.space.s4)
            .child(head)
            .child(
                column(px(0.0)).child(lines("details-over-line", [over], cx)).child(
                    row(t.space.s4)
                        .flex_wrap()
                        .child(severity(alarm.severity, cx))
                        .child(state(alarm.state, cx)),
                ),
            )
            .children(also)
            .children(detail)
            .child(self.facts(cx))
            .child(self.buttons(cx))
            .child(self.notes(cx))
            .child(part("History", cx))
            .child(log);
        div()
            .track_focus(&self.focus)
            .size_full()
            .rounded(t.radius.card)
            .border_1()
            .border_color(t.colors.hairline)
            .bg(t.colors.surface_1)
            .overflow_hidden()
            .child(div().size_full().overflow_y_scrollbar().child(inside))
    }
}

//! Putting the computer to sleep or shutting it down, when nobody uses it or at a time of day.

use super::awake_model::capital;
use super::sleep_model::{
    add, cannot, comes, name, needs_dyno, put, remove, repeats, state, timed_state, typed, under_way, warning, went, Can, RuleField, State,
    ACTIONS, REPEATS, TYPED,
};
use super::{last_sent, switch, ticks, Does, Newer, Told};
use crate::data;
use crate::pages::clock::{clock, minute};
use crate::pages::parts::{card, column, note, row, said, text, title, Tone};
use crate::pages::saved::{self, Draft};
use dyno_core::power::idle::{IdleAction, IdleSettings};
use dyno_core::power::timed::{TimedAction, TimedSettings, MAX_TIMED};
use dyno_core::power::{Capability, PowerCaps, PowerView};
use dyno_core::protocol::{Reply, Request};
use dyno_core::refused::Refused;
use dyno_core::settings::Settings;
use gpui::button::{Button, Kind};
use gpui::component::input::{InputEvent, InputState, TextareaState};
use gpui::component::scroll::ScrollableElement;
use gpui::field::{self, Choice, Entry, Field};
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, App, AppContext, Context, Div, Entity, FontWeight, IntoElement, ParentElement, Render, SharedString, Styled,
    Subscription, Task, Window,
};
use jiff::tz::TimeZone;
use std::time::Duration;

/// So long "Snooze" puts it off.
const SNOOZE_MINUTES: u32 = 30;

/// The tab.
pub(super) struct Sleep {
    view: Entity<Told<PowerView>>,
    settings: Entity<Told<Settings>>,
    /// The rule that the draft began with. It can change elsewhere meanwhile.
    began_with: Option<IdleSettings>,
    /// What the person has chosen; what they typed stands in the fields.
    draft: IdleSettings,
    lines: [(RuleField, Entity<InputState>); 5],
    programs: Entity<TextareaState>,
    /// Somebody else changed the rule while the person was editing it.
    elsewhere: bool,
    action: IdleAction,
    at: Entity<InputState>,
    repeat: Entity<Choice>,
    /// "Cancel", "Snooze".
    does: Does,
    saves: Does,
    changes: Does,
    _ticks: Task<()>,
    _hears: Vec<Subscription>,
}

impl Sleep {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (view, settings) = (Told::<PowerView>::kept(cx), Told::<Settings>::kept(cx));
        let draft = IdleSettings::default();
        let lines = [
            RuleField::After,
            RuleField::Warn,
            RuleField::Processor,
            RuleField::Disk,
            RuleField::Network,
        ]
        .map(|field| (field, cx.new(|cx| InputState::new(window, cx).default_value(typed(&draft, field)))));
        let programs = field::lines("", window, cx);
        let at = cx.new(|cx| InputState::new(window, cx).placeholder("23:30"));
        let entries = REPEATS.map(|(value, label, _)| Entry {
            value: value.into(),
            label: label.into(),
        });
        let repeat = cx.new(|cx| Choice::new(entries.into(), "daily", cx));
        let mut hears = vec![
            cx.subscribe_in(&settings, window, |tab, _, _: &Newer, window, cx| tab.sees(window, cx)),
            cx.observe(&settings, |_, _, cx| cx.notify()),
            cx.observe(&view, |_, _, cx| cx.notify()),
            cx.observe(&programs, |_, _, cx| cx.notify()),
            cx.subscribe(&at, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        hears.extend(
            lines
                .iter()
                .map(|(_, line)| cx.subscribe(line, |_, _, _: &InputEvent, cx| cx.notify())),
        );
        let mut tab = Self {
            _hears: hears,
            _ticks: ticks(Duration::from_secs(1), cx),
            view,
            settings,
            began_with: None,
            draft,
            lines,
            programs,
            elsewhere: false,
            action: IdleAction::Sleep,
            at,
            repeat,
            does: Does::default(),
            saves: Does::default(),
            changes: Does::default(),
        };
        tab.sees(window, cx);
        tab
    }

    fn typed_in(&self, field: RuleField, cx: &App) -> SharedString {
        match self.lines.iter().find(|(f, _)| *f == field) {
            Some((_, line)) => line.read(cx).value(),
            None => self.programs.read(cx).value(),
        }
    }

    /// The rule as it stands in the form, or everything that is wrong with it.
    pub(super) fn rule(&self, cx: &App) -> Result<IdleSettings, Vec<Refused<RuleField>>> {
        let mut rule = self.draft.clone();
        let mut wrong = Vec::new();
        for field in TYPED {
            if let Err(refused) = put(&mut rule, field, &self.typed_in(field, cx)) {
                wrong.push(refused);
            }
        }
        if wrong.is_empty() {
            Ok(rule)
        } else {
            Err(wrong)
        }
    }

    /// What is chosen in the rule and for a new timed action.
    #[cfg(test)]
    pub(super) fn chosen(&self) -> [IdleAction; 2] {
        [self.draft.action, self.action]
    }

    /// The settings came. What the person is editing stays, and the page says so.
    fn sees(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // at once: the fields of the form
        let known = last_sent(&self.settings.read(cx).live).map(|s| s.power.idle.clone());
        if known.is_none() || known == self.began_with {
            return;
        }
        // A form with something wrong in it is being edited as well.
        let form = self.rule(cx);
        let edits = self.began_with.is_some() && form.as_ref().ok() != self.began_with.as_ref();
        let is_mine = form.as_ref().ok() == known.as_ref();
        self.began_with = known;
        if edits && !is_mine {
            self.elsewhere = true;
            cx.notify();
        } else {
            self.discards(window, cx);
        }
    }

    /// Back to the rule that the agent has.
    fn discards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.elsewhere = false;
        self.saves.problem = None;
        self.draft = self.began_with.clone().unwrap_or_default();
        for (field, line) in &self.lines {
            let words = typed(&self.draft, *field);
            line.update(cx, |line, cx| line.set_value(words, window, cx));
        }
        let words = typed(&self.draft, RuleField::Programs);
        self.programs.update(cx, |programs, cx| programs.set_value(words, window, cx));
        cx.notify();
    }

    fn saves(&mut self, cx: &mut Context<Self>) {
        // A rule of which a part is wrong is not sent at all.
        let (Ok(wanted), Some(seen)) = (self.rule(cx), self.began_with.clone()) else {
            return;
        };
        if self.saves.begins() {
            self.elsewhere = false;
            let draft = Draft {
                part: |settings| &mut settings.power.idle,
                seen,
                wanted,
                changed_elsewhere: "The rule was not saved, because it was changed elsewhere.",
            };
            Does::waits(saved::save_draft(draft, cx), |tab: &mut Self| &mut tab.saves, |_, _, _| {}, cx);
        }
    }

    /// Changes the timed actions at once: each of them is whole when it is added.
    fn changes(&mut self, change: impl Fn(&mut TimedSettings) -> Result<(), String> + Send + 'static, cx: &mut Context<Self>) {
        if self.changes.begins() {
            let begun = saved::change(move |settings| change(&mut settings.power.timed), cx);
            Does::waits(begun, |tab: &mut Self| &mut tab.changes, |_, _, _| {}, cx);
        }
    }

    fn adds(&mut self, cx: &mut Context<Self>) {
        let repeat = REPEATS.iter().find(|(id, _, _)| Some(*id) == self.repeat.read(cx).chosen());
        if let (Some(at), Some((_, _, repeat))) = (minute(&self.at.read(cx).value()), repeat) {
            let (action, repeat) = (self.action, *repeat);
            self.changes(move |timed| add(timed, action, at, repeat), cx);
        }
    }

    fn asks(&mut self, request: Request, cx: &mut Context<Self>) {
        if self.does.begins() {
            let begun = data::act(request, |reply| matches!(reply, Reply::Power(_)).then_some(()), cx);
            Does::waits(begun, |tab: &mut Self| &mut tab.does, |_, _, _| {}, cx);
        }
    }

    /// How it stands, with what the person can do about it.
    fn state(&self, id: &'static str, state: State, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let ask = |id: &'static str, kind, words: String, request: Request| {
            Button::new(id, kind, words)
                .off(self.does.now)
                .on_click(cx.listener(move |tab, _, _, cx| tab.asks(request.clone(), cx)))
        };
        let cancel = |kind, words: String| ask("cancel-idle", kind, words, Request::PowerIdleCancel);
        let cancels = |action: IdleAction| format!("Cancel {}", action.verb());
        let buttons = match state.can {
            Can::Nothing => vec![],
            Can::CancelOrSnooze(action) => {
                let (words, minutes) = (format!("Snooze {SNOOZE_MINUTES} minutes"), SNOOZE_MINUTES);
                vec![
                    cancel(Kind::Main, cancels(action)),
                    ask("snooze", Kind::Ordinary, words, Request::PowerIdleSnooze { minutes }),
                ]
            }
            Can::CancelSnoozed(action) => vec![ask("cancel-snoozed", Kind::Ordinary, cancels(action), Request::PowerIdleCancel)],
            Can::Skip => vec![cancel(Kind::Ordinary, "Not this time".into())],
            Can::StopWaiting => vec![cancel(Kind::Ordinary, "Stop waiting".into())],
        };
        card(cx)
            .child(note(id, state.tone, state.headline, cx))
            .children(state.blockers.into_iter().map(|b| said(t.text.body, b)))
            .child(said(t.text.body, state.about).text_color(t.colors.text_muted))
            .children((!buttons.is_empty()).then(|| row(t.space.s2).children(buttons)))
    }

    /// The rule and, when there is something to say, the timed actions.
    fn states(&self, view: &PowerView, rule: &IdleSettings, cx: &Context<Self>) -> Div {
        let (now, zone, region) = (data::standing(cx).time(), TimeZone::system(), Region::get(cx));
        let timed = timed_state(&view.timed, now, &zone, region);
        column(Theme::get(cx).space.s3)
            .child(self.state("idle-state", state(&view.idle, rule, now, &zone, region), cx))
            .children(timed.map(|timed| self.state("timed-state", timed, cx)))
            .children(self.does.problem.clone().map(|why| note("problem", Tone::Danger, why, cx)))
    }

    /// The three actions. One that the system can't do is off, with its reason below.
    fn actions(&self, id: &'static str, now: IdleAction, caps: &PowerCaps, choose: fn(&mut Self, IdleAction), cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let buttons = ACTIONS.into_iter().enumerate().map(|(i, (action, name))| {
            Button::new((id, i), Kind::Ordinary, name)
                .chosen(action == now)
                .off(cannot(caps, action).is_some())
                .on_click(cx.listener(move |tab, _, _, cx| {
                    choose(tab, action);
                    cx.notify();
                }))
        });
        let why = ACTIONS.into_iter().filter_map(|(action, name)| {
            let why = format!("{name} is not available here: {}", cannot(caps, action)?);
            Some(said(t.text.label, why).text_color(t.colors.text_muted))
        });
        column(t.space.s1)
            .child(row(t.space.s1).flex_wrap().children(buttons))
            .children(why)
    }

    fn idle(&self, caps: &PowerCaps, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let rule = self.rule(cx);
        let wrong = |field| {
            let all = rule.as_ref().err()?;
            all.iter().find(|r| r.field == Some(field)).map(|r| r.why.clone())
        };
        let line = |(field, state): &(RuleField, Entity<InputState>),
                    id: &'static str,
                    label: &'static str,
                    unit: &'static str,
                    about: &'static str| {
            let field = Field::text(id, label, state, cx).end(unit).about(about).wrong(wrong(*field));
            div().w(px(230.0)).child(field)
        };
        let [after, warn, processor, disk, network] = &self.lines;
        let turn = |id: &'static str, label: &'static str, about, on: bool, of: fn(&mut IdleSettings) -> &mut bool| {
            let change = cx.listener(move |tab: &mut Self, on: &bool, _, cx| {
                *of(&mut tab.draft) = *on;
                cx.notify();
            });
            switch(id, label, about, (on, false), change, cx)
        };
        let fields = || row(t.space.s3).items_start().flex_wrap();
        const EMPTY: &str = "Empty: not looked at.";
        let e = &self.draft.exceptions;
        card(cx)
            .child(title("When nobody uses the computer", cx))
            .child(turn("act-when-idle", "Act when idle", "", self.draft.enabled, |r| &mut r.enabled))
            .child(self.actions("idle-action", self.draft.action, caps, |tab, action| tab.draft.action = action, cx))
            .child(said(t.text.label, warning(self.draft.action)).text_color(t.colors.text_muted))
            .child(said(
                t.text.label,
                needs_dyno(self.draft.action, crate::app::goes_on_after_quit(cx)),
            ))
            .child(
                fields()
                    .child(line(after, "idle-after", "After", "min", "Without keyboard and mouse."))
                    .child(line(warn, "idle-warn", "Warn me for", "s", "With \"Cancel\", before it acts.")),
            )
            .child(turn(
                "ac-only",
                "Only when plugged in",
                "Looked at again when the warning ends. A laptop on battery is left alone.",
                self.draft.ac_only,
                |r| &mut r.ac_only,
            ))
            .child(text(t.text.body).font_weight(FontWeight::MEDIUM).child("Not while"))
            .child(turn("not-audio", "Audio is playing", "", e.audio, |r| &mut r.exceptions.audio))
            .child(turn(
                "not-full-screen",
                "An app is full screen or presenting",
                "",
                e.full_screen,
                |r| &mut r.exceptions.full_screen,
            ))
            .child(turn(
                "not-stay-awake",
                "Another program asked the computer to stay awake",
                "It may be working or have unsaved work.",
                e.other_stay_awake,
                |r| &mut r.exceptions.other_stay_awake,
            ))
            .child(
                fields()
                    .child(line(processor, "not-processor", "The processor is above", "%", EMPTY))
                    .child(line(disk, "not-disk", "The disk is above", "MB/s", EMPTY))
                    .child(line(network, "not-network", "The network is above", "KB/s", EMPTY)),
            )
            .child(
                Field::lines("not-programs", "One of these programs runs", &self.programs, cx)
                    .about("File names, one in each line.")
                    .wrong(wrong(RuleField::Programs)),
            )
            .children(self.elsewhere.then(|| {
                let words = "The rule was changed elsewhere while you edited it. \"Discard changes\" takes that one, \"Save rule\" puts \
                             yours in its place.";
                note("changed-elsewhere", Tone::Warning, words, cx)
            }))
            .children(self.saves.problem.clone().map(|why| note("rule-problem", Tone::Danger, why, cx)))
            .child(self.save_or_discard(rule.as_ref().ok() != self.began_with.as_ref(), rule.is_ok(), cx))
    }

    fn save_or_discard(&self, changed: bool, right: bool, cx: &Context<Self>) -> Div {
        let discard = Button::new("discard-rule", Kind::Ordinary, "Discard changes")
            .off(!changed || self.saves.now)
            .on_click(cx.listener(|tab, _, window, cx| tab.discards(window, cx)));
        let save = Button::new("save-rule", Kind::Main, if self.saves.now { "Saving…" } else { "Save rule" })
            .off(!changed || !right || self.saves.now)
            .on_click(cx.listener(|tab, _, _, cx| tab.saves(cx)));
        row(Theme::get(cx).space.s2).child(discard).child(save)
    }

    fn timed_line(&self, entry: &TimedAction, under_way: Option<IdleAction>, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let (now, zone, region) = (data::standing(cx).time(), TimeZone::system(), Region::get(cx));
        let words = |words: String, wide: f32| said(t.text.body, words).w(px(wide)).flex_none();
        let seen = entry.clone();
        let remove = Button::new(
            ("remove-timed", entry.id as usize),
            Kind::Quiet,
            format!("Remove {}", entry.title()),
        )
        .off(self.changes.now)
        .on_click(cx.listener(move |tab, _, _, cx| {
            let seen = seen.clone();
            tab.changes(move |timed| remove(timed, &seen), cx);
        }));
        let line = row(t.space.s3)
            .child(words(clock(entry.at_minute), 60.0))
            .child(words(name(entry.action).into(), 100.0))
            .child(words(repeats(entry), 160.0))
            .child(
                said(t.text.body, comes(entry, now, &zone, region).unwrap_or_default())
                    .flex_1()
                    .min_w(px(0.0)),
            )
            .child(remove);
        let last = went(entry, under_way, now, &zone, region).map(|(tone, words)| {
            let color = if tone == Tone::Warning {
                t.colors.text
            } else {
                t.colors.text_muted
            };
            said(t.text.label, words).text_color(color)
        });
        column(px(0.0)).child(line).children(last)
    }

    fn timed(&self, enabled: bool, view: &PowerView, cx: &Context<Self>) -> Div {
        let (timed, caps, under_way) = (&view.timed, &view.caps, under_way(view));
        let t = Theme::get(cx);
        let typed = self.at.read(cx).value();
        let at = minute(&typed);
        let wrong = (!typed.is_empty() && at.is_none()).then_some("Such as 23:30");
        let why = if timed.entries.len() >= MAX_TIMED {
            Some(format!("At most {MAX_TIMED} timed actions. Remove one first."))
        } else if at.is_none() {
            Some("Write a time first, such as 23:30.".into())
        } else {
            cannot(caps, self.action).map(|why| format!("{} is not available here: {why}", name(self.action)))
        };
        let run = cx.listener(|tab: &mut Self, on: &bool, _, cx| {
            let on = *on;
            let turn = move |timed: &mut TimedSettings| {
                timed.enabled = on;
                Ok(())
            };
            tab.changes(turn, cx);
        });
        let add = Button::new("add-timed", Kind::Ordinary, "Add timed action")
            .off(why.is_some() || self.changes.now)
            .on_click(cx.listener(|tab, _, _, cx| tab.adds(cx)));
        let lines = if timed.entries.is_empty() {
            said(t.text.body, "No timed actions yet.").text_color(t.colors.text_muted)
        } else {
            column(t.space.s1).children(timed.entries.iter().map(|entry| self.timed_line(entry, under_way, cx)))
        };
        card(cx)
            .child(title("At a time of day", cx))
            .child(switch(
                "run-timed",
                "Run timed actions",
                "The same warning comes first. Nothing here wakes the computer again.",
                (enabled, self.changes.now),
                run,
                cx,
            ))
            .child(lines)
            .child(self.actions("timed-action", self.action, caps, |tab, action| tab.action = action, cx))
            .child(said(t.text.label, needs_dyno(self.action, crate::app::goes_on_after_quit(cx))))
            .child(
                row(t.space.s3)
                    .items_start()
                    .flex_wrap()
                    .child(div().w(px(130.0)).child(Field::text("timed-at", "At", &self.at, cx).wrong(wrong)))
                    .child(
                        div()
                            .w(px(220.0))
                            .child(Field::choice("timed-repeat", "How often", &self.repeat, cx)),
                    ),
            )
            .child(
                row(t.space.s3)
                    .flex_wrap()
                    .child(add)
                    .children(why.map(|why| said(t.text.label, why).text_color(t.colors.text_muted))),
            )
            .children(self.changes.problem.clone().map(|why| note("timed-problem", Tone::Danger, why, cx)))
    }

    fn both(&self, view: &PowerView, settings: &Settings, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let foot = match &view.caps.sleep {
            Capability::Known => "Dyno always asks the system the normal way and never forces it.".to_owned(),
            Capability::CantTell { reason } => format!("Dyno can't ask this system to sleep. {}.", capital(reason)),
        };
        let inside = column(t.space.s3)
            .max_w(px(760.0))
            .child(self.states(view, &settings.power.idle, cx))
            .child(self.idle(&view.caps, cx))
            .child(self.timed(settings.power.timed.enabled, view, cx))
            .child(said(t.text.label, foot).text_color(t.colors.text_muted));
        div().size_full().overflow_y_scrollbar().child(inside).into_any_element()
    }
}

impl Render for Sleep {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let both = data::all((&self.view.read(cx).live, &self.settings.read(cx).live));
        let drawn = both.draw("sleep-rules", |(view, settings)| self.both(view, settings, cx), cx);
        div().size_full().flex().flex_col().child(drawn)
    }
}

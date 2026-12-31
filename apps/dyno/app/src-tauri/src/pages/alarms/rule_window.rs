//! The form of an own rule, in a window of its own.

use super::model::{watched, At, Draft, WATCHED};
use crate::data;
use crate::pages::parts::{column, note, row, said, Tone};
use crate::pages::told::{last_sent, switch, Does, Told};
use dyno_core::alarms::custom::{CustomAlertRule, CustomOp};
use dyno_core::health::Severity;
use dyno_core::protocol::{Reply, Request};
use dyno_core::settings::Settings;
use gpui::button::{Button, IconButton, Kind};
use gpui::component::input::{InputEvent, InputState};
use gpui::component::IconName;
use gpui::field::{Choice, Chosen, Entry, Field};
use gpui::theme::Theme;
use gpui::{
    px, App, AppContext, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement, Render, Styled, Subscription, Window,
};
use paddock_desktop::dialogs::{self, Confirm};

/// Opens it over `window`: for this rule, or for a new one.
pub(super) fn show(rule: Option<&CustomAlertRule>, window: &Window, cx: &mut App) {
    let draft = rule.map_or_else(Draft::new, Draft::of);
    let title = if rule.is_some() { "Change a rule" } else { "Add a rule" };
    let closed = dialogs::own(window.window_handle(), title, cx, move |window, cx| {
        cx.new(|cx| Form::new(draft, window, cx))
    });
    cx.spawn(async move |_| {
        if let Err(e) = closed.await {
            log::warn!("the form of a rule could not be shown: {e}");
        }
    })
    .detach();
}

pub(super) struct Form {
    /// What the form began with, with what is chosen by buttons. What is typed stands in the fields.
    draft: Draft,
    name: Entity<InputState>,
    limit: Entity<InputState>,
    hold: Entity<InputState>,
    metric: Entity<Choice>,
    /// The rules that there are, so that a new one gets an id of its own.
    saved: Entity<Told<Settings>>,
    wrong: Option<(At, String)>,
    saves: Does,
    _hears: [Subscription; 5],
}

impl Form {
    pub(super) fn new(draft: Draft, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut line = |text: &str| {
            let text = text.to_owned();
            cx.new(|cx| InputState::new(window, cx).default_value(text))
        };
        let (name, limit, hold) = (line(&draft.name), line(&draft.limit), line(&draft.hold));
        let entries = WATCHED.map(|w| Entry {
            value: w.id.into(),
            label: w.name.into(),
        });
        let metric = cx.new(|cx| Choice::new(entries.into(), watched(draft.metric).id, cx));
        let saved = Told::<Settings>::kept(cx);
        let typed = |field: &Entity<InputState>, cx: &mut Context<Self>| {
            cx.subscribe(field, |form: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    form.changed(cx);
                }
            })
        };
        Self {
            _hears: [
                typed(&name, cx),
                typed(&limit, cx),
                typed(&hold, cx),
                cx.subscribe(&metric, |form, _, Chosen(id), cx| {
                    if let Some(chosen) = WATCHED.iter().find(|w| w.id == id) {
                        form.draft.metric = chosen.metric;
                    }
                    form.changed(cx);
                }),
                cx.observe(&saved, |_, _, cx| cx.notify()),
            ],
            draft,
            name,
            limit,
            hold,
            metric,
            saved,
            wrong: None,
            saves: Does::default(),
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.wrong = None;
        cx.notify();
    }

    fn wanted(&self, cx: &App) -> Draft {
        let typed = |field: &Entity<InputState>| field.read(cx).value().to_string();
        Draft {
            name: typed(&self.name),
            limit: typed(&self.limit),
            hold: typed(&self.hold),
            ..self.draft.clone()
        }
    }

    /// Changes the draft by a button, and puts the numbers back into their fields.
    fn turns(&mut self, change: impl FnOnce(&mut Draft), window: &mut Window, cx: &mut Context<Self>) {
        let mut draft = self.wanted(cx);
        change(&mut draft);
        for (field, text) in [(&self.limit, &draft.limit), (&self.hold, &draft.hold)] {
            if field.read(cx).value() != text.as_str() {
                field.update(cx, |field, cx| field.set_value(text.clone(), window, cx));
            }
        }
        self.draft = draft;
        self.changed(cx);
    }

    /// The window stays open until it is saved, so that nothing typed is lost.
    fn saves(&mut self, window: &Window, cx: &mut Context<Self>) {
        // at once: the id of a new rule. The button is off while the rules aren't known
        let Some(rules) = last_sent(&self.saved.read(cx).live).map(|s| &s.custom_alerts) else {
            return;
        };
        let rule = match self.wanted(cx).rule(rules) {
            Ok(rule) => rule,
            Err(wrong) => {
                self.wrong = Some(wrong);
                return cx.notify();
            }
        };
        if self.saves.begins() {
            let begun = data::act(
                Request::UpsertAlertRule { rule },
                |r| matches!(r, Reply::Settings(_)).then_some(()),
                cx,
            );
            Does::closes(begun, |form: &mut Self| &mut form.saves, window, cx);
        }
    }

    /// A few buttons of which one is chosen.
    fn one_of<T: Copy + PartialEq + 'static>(
        label: &'static str,
        now: T,
        all: &[(&'static str, &'static str, T)],
        chooses: fn(&mut Draft, T),
        cx: &Context<Self>,
    ) -> Div {
        let t = Theme::get(cx);
        let buttons = all.iter().map(|&(id, name, value)| {
            Button::new(id, Kind::Ordinary, name)
                .chosen(now == value)
                .on_click(cx.listener(move |form, _, window, cx| form.turns(|draft| chooses(draft, value), window, cx)))
        });
        row(t.space.s2)
            .child(said(t.text.label, label).w(px(80.0)).flex_none().text_color(t.colors.text_muted))
            .children(buttons)
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let watched = watched(self.draft.metric);
        let wrong = |at| self.wrong.as_ref().filter(|w| w.0 == at).map(|w| w.1.clone());
        let step = |id, icon, name, up| {
            IconButton::new(id, icon, name)
                .on_click(cx.listener(move |form, _, window, cx| form.turns(|draft| draft.steps(up), window, cx)))
        };
        let steps = row(t.space.s1)
            .child(said(t.text.body, watched.unit).text_color(t.colors.text_muted))
            .child(step("limit-down", IconName::Minus, "Lower limit", false))
            .child(step("limit-up", IconName::Plus, "Higher limit", true));
        let sides = [("above", "Above", CustomOp::Above), ("below", "Below", CustomOp::Below)];
        let units = [("in-seconds", "Seconds", false), ("in-minutes", "Minutes", true)];
        let severities = [
            ("info", "Info", Severity::Info),
            ("warning", "Warning", Severity::Warning),
            ("critical", "Critical", Severity::Critical),
        ];
        let enabled = switch(
            "rule-on",
            "On",
            "",
            (self.draft.enabled, false),
            cx.listener(|form: &mut Self, on: &bool, _, cx| {
                form.draft.enabled = *on;
                form.changed(cx);
            }),
            cx,
        );
        // at once: whether the rules are known, and saving looks again
        let known = last_sent(&self.saved.read(cx).live).is_some();
        let waits = (!known).then(|| said(t.text.label, "Dyno's settings are not known yet.").text_color(t.colors.text_muted));
        let words = match (self.saves.now, &self.draft.id) {
            (true, _) => "Saving…",
            (false, None) => "Add rule",
            (false, Some(_)) => "Save changes",
        };
        let save = Button::new("save-rule", Kind::Main, words)
            .off(self.saves.now || !known)
            .on_click(cx.listener(|form, _, window, cx| form.saves(window, cx)));
        column(t.space.s3)
            .on_action(cx.listener(|form, _: &Confirm, window, cx| form.saves(window, cx)))
            .child(Field::text("rule-name", "Name", &self.name, cx).wrong(wrong(At::Name)))
            .child(Field::choice("rule-metric", "Watch", &self.metric, cx).about(watched.about))
            .child(Self::one_of("Alarm when", self.draft.op, &sides, |draft, op| draft.op = op, cx))
            .child(
                Field::text("rule-limit", "Limit", &self.limit, cx)
                    .end(steps)
                    .wrong(wrong(At::Limit)),
            )
            .child(
                Field::text("rule-hold", "For at least", &self.hold, cx)
                    .about("0: at once.")
                    .wrong(wrong(At::Hold)),
            )
            .child(Self::one_of("Counted in", self.draft.minutes, &units, Draft::counts_in, cx))
            .child(Self::one_of(
                "Severity",
                self.draft.severity,
                &severities,
                |draft, s| draft.severity = s,
                cx,
            ))
            .child(enabled)
            .children(self.saves.problem.clone().map(|why| note("rule-problem", Tone::Danger, why, cx)))
            .child(
                row(t.space.s2)
                    .justify_end()
                    .children(waits)
                    .child(Button::new("cancel", Kind::Quiet, "Cancel").on_click(|_, window, _| window.remove_window()))
                    .child(save),
            )
    }
}

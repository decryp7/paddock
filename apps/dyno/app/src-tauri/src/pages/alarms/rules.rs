//! The rules: how they behave, which ones are muted, the person's own ones, and when alarms make themselves heard.

use super::active::unread;
use super::asks::{changed, hears, Follows, Stats};
use super::model::{self, sentence};
use super::rule_window;
use crate::data;
use crate::pages::clock::{clock, minute};
use crate::pages::parts::{badge, card, column, note, row, said, title, Tone};
use crate::pages::saved;
use crate::pages::told::{last_sent, switch, Does, Newer, Told};
use crate::pages::words::duration;
use dyno_core::alarms::custom::{CustomAlertRule, MAX_RULES};
use dyno_core::alarms::{AlarmStats, QuietHours, Suggestion};
use dyno_core::protocol::{Reply, Request};
use dyno_core::settings::Settings;
use gpui::button::{Button, Kind};
use gpui::component::input::{InputEvent, InputState};
use gpui::component::scroll::ScrollableElement;
use gpui::field::Field;
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, App, AppContext, Context, Div, ElementId, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
    Subscription, Window,
};
use paddock_desktop::dialogs::{Choice, Question};

/// The tab.
pub(super) struct Rules {
    stats: Entity<Follows<Stats>>,
    settings: Entity<Told<Settings>>,
    from: Entity<InputState>,
    until: Entity<InputState>,
    /// The hours that are saved, as far as the fields know.
    shown: QuietHours,
    /// Muting, and the person's own rules.
    rules: Does,
    /// Notifications, quiet hours and the network.
    saves: Does,
    _sees: [Subscription; 2],
    _hears: [Subscription; 4],
}

impl Rules {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (stats, settings) = (Follows::shared(Stats, cx), Told::<Settings>::kept(cx));
        let shown = QuietHours::default();
        let mut line = |at| cx.new(|cx| InputState::new(window, cx).default_value(clock(at)));
        let (from, until) = (line(shown.start_minute), line(shown.end_minute));
        let typed = |field: &Entity<InputState>, cx: &mut Context<Self>| {
            cx.subscribe(field, |tab: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    tab.saves_hours(cx);
                    cx.notify();
                }
            })
        };
        let mut tab = Self {
            _sees: hears(&stats, |_, _| {}, cx),
            _hears: [
                typed(&from, cx),
                typed(&until, cx),
                cx.subscribe_in(&settings, window, |tab, _, _: &Newer, window, cx| tab.sees(window, cx)),
                cx.observe(&settings, |_, _, cx| cx.notify()),
            ],
            stats,
            settings,
            from,
            until,
            shown,
            rules: Does::default(),
            saves: Does::default(),
        };
        tab.sees(window, cx);
        tab
    }

    /// Other hours came. A field in which the person typed something else keeps it.
    fn sees(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // at once: the fields of the form
        let Some(quiet) = last_sent(&self.settings.read(cx).live).map(|s| s.alarms.quiet) else {
            return;
        };
        let before = std::mem::replace(&mut self.shown, quiet);
        for (field, before, now) in [
            (&self.from, before.start_minute, quiet.start_minute),
            (&self.until, before.end_minute, quiet.end_minute),
        ] {
            if before != now && minute(&field.read(cx).value()) == Some(before) {
                field.update(cx, |field, cx| field.set_value(clock(now), window, cx));
            }
        }
    }

    /// The hours in the fields, or why they can't be saved.
    fn hours(&self, cx: &App) -> Result<(u16, u16), &'static str> {
        let read = |field: &Entity<InputState>| minute(&field.read(cx).value());
        match (read(&self.from), read(&self.until)) {
            (Some(from), Some(until)) if from == until => Err("From and until are the same, so there would be no quiet hours."),
            (Some(from), Some(until)) => Ok((from, until)),
            _ => Err("Write the time as 22:00."),
        }
    }

    /// Saves the hours once both are whole. What is typed while they are being saved is saved after that.
    fn saves_hours(&mut self, cx: &mut Context<Self>) {
        let Ok((from, until)) = self.hours(cx) else { return };
        if (from, until) == (self.shown.start_minute, self.shown.end_minute) {
            return;
        }
        let change = move |settings: &mut Settings| {
            let quiet = &mut settings.alarms.quiet;
            (quiet.start_minute, quiet.end_minute) = (from, until);
        };
        self.changes(change, cx);
    }

    fn changes(&mut self, change: impl Fn(&mut Settings) + Send + 'static, cx: &mut Context<Self>) {
        if !self.saves.begins() {
            return;
        }
        let change = move |settings: &mut Settings| {
            change(settings);
            Ok(())
        };
        let then = |tab: &mut Self, saved: data::Outcome<Settings>, cx: &mut Context<Self>| {
            // What went wrong stands on the page already.
            if let Ok(settings) = saved.into_result() {
                tab.shown = settings.alarms.quiet;
                tab.saves_hours(cx);
            }
        };
        Does::waits(saved::change(change, cx), |tab: &mut Self| &mut tab.saves, then, cx);
    }

    fn mutes(&mut self, rule: String, muted: bool, cx: &mut Context<Self>) {
        if self.rules.begins() {
            let begun = data::act(Request::MuteRule { rule, muted }, changed, cx);
            // A rule without an open alarm sends no news.
            let then = |tab: &mut Self, _, cx: &mut Context<Self>| tab.stats.update(cx, Follows::again);
            Does::waits(begun, |tab: &mut Self| &mut tab.rules, then, cx);
        }
    }

    fn turns(&mut self, rule: CustomAlertRule, cx: &mut Context<Self>) {
        if self.rules.begins() {
            let begun = data::act(
                Request::UpsertAlertRule { rule },
                |r| matches!(r, Reply::Settings(_)).then_some(()),
                cx,
            );
            Does::waits(begun, |tab: &mut Self| &mut tab.rules, |_, _, _| {}, cx);
        }
    }

    fn quiet_words(words: impl Into<SharedString>, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        said(t.text.body, words).text_color(t.colors.text_muted)
    }

    /// A rule by its name, with what stands behind it.
    fn line(rule: &str, own: &[CustomAlertRule], cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let name = said(t.text.body, name_of(rule, own)).flex_1().min_w(px(0.0)).truncate();
        row(t.space.s3).min_h(px(32.0)).child(name)
    }

    fn mute_button(&self, rule: &str, muted: bool, cx: &Context<Self>) -> Button {
        let (id, label) = if muted { ("unmute", "Unmute") } else { ("mute", "Mute") };
        let name = rule.to_owned();
        Button::new(SharedString::from(format!("{id}-{rule}")), Kind::Quiet, label)
            .off(self.rules.now)
            .on_click(cx.listener(move |tab, _, _, cx| tab.mutes(name.clone(), !muted, cx)))
    }

    /// How fast alarms are acknowledged, and which rules raise the most.
    fn behaviour(&self, stats: &AlarmStats, own: &[CustomAlertRule], cx: &Context<Self>) -> Div {
        let region = Region::get(cx);
        // The engine counts no time below zero.
        let time = |ms: i64| duration(ms.unsigned_abs() / 1000);
        let acknowledged = match (stats.mean_time_to_acknowledge_ms, stats.median_time_to_acknowledge_ms) {
            (Some(mean), Some(median)) => format!(
                "Time until acknowledged: {} on average, {} in the middle.",
                time(mean),
                time(median)
            ),
            _ => "No alarm has been acknowledged yet.".into(),
        };
        let noisy = stats.noisiest.iter().map(|r| {
            let does = if stats.muted.contains(&r.rule) {
                badge("Muted", Tone::Info, cx).into_any_element()
            } else {
                self.mute_button(&r.rule, false, cx).into_any_element()
            };
            Self::line(&r.rule, own, cx)
                .child(Self::quiet_words(format!("×{}", region.number(r.occurrences.into(), 0)), cx))
                .child(does)
        });
        let none = stats.noisiest.is_empty().then(|| Self::quiet_words("No rule has fired yet.", cx));
        card(cx)
            .child(title("Noisiest rules", cx))
            .child(Self::quiet_words(acknowledged, cx))
            .children(none)
            .children(noisy)
    }

    fn muted(&self, stats: &AlarmStats, own: &[CustomAlertRule], cx: &Context<Self>) -> Option<Div> {
        let line = |rule: &String| Self::line(rule, own, cx).child(self.mute_button(rule, true, cx));
        (!stats.muted.is_empty()).then(|| {
            card(cx)
                .child(title("Muted rules", cx))
                .child(Self::quiet_words("Their alarms are listed, but send no notification.", cx))
                .children(stats.muted.iter().map(line))
        })
    }

    fn suggestions(stats: &AlarmStats, own: &[CustomAlertRule], cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let none = stats.suggestions.is_empty().then(|| Self::quiet_words("Nothing to adjust.", cx));
        card(cx)
            .child(title("Suggestions", cx))
            .children(none)
            .children(stats.suggestions.iter().map(|s| said(t.text.body, suggestion(s, own))))
    }

    fn own_line(&self, rule: &CustomAlertRule, cx: &Context<Self>) -> Div {
        let (edits, deletes, turned) = (rule.clone(), rule.clone(), rule.clone());
        let id = |what: &str| ElementId::from(SharedString::from(format!("{what}-{}", rule.id)));
        let words = format!("{}: {}", rule.name, sentence(rule, Region::get(cx)));
        let turn = cx.listener(move |tab: &mut Self, on: &bool, _, cx| {
            let enabled = *on;
            tab.turns(CustomAlertRule { enabled, ..turned.clone() }, cx);
        });
        let edit =
            Button::new(id("edit-rule"), Kind::Quiet, "Edit…").on_click(move |_, window, cx| rule_window::show(Some(&edits), window, cx));
        let delete = Button::new(id("delete-rule"), Kind::Quiet, "Delete…")
            .off(self.rules.now)
            .on_click(cx.listener(move |_, _, window, cx| {
                let question = Question {
                    title: format!("Delete “{}”?", deletes.name).into(),
                    message: "The rule stops raising alarms. Alarms it already raised stay until you acknowledge them.".into(),
                    choices: vec![Choice::new("delete", "Delete rule").destroys()],
                };
                let delete = Request::DeleteAlertRule { id: deletes.id.clone() };
                Does::once_sure(question, delete, |tab: &mut Self| &mut tab.rules, window, cx);
            }));
        let state = (rule.enabled, self.rules.now);
        row(Theme::get(cx).space.s3)
            .min_h(px(32.0))
            .child(switch(id("rule"), words, "", state, turn, cx).flex_1().min_w(px(0.0)))
            .child(badge(model::severity(rule.severity), Tone::Info, cx))
            .child(edit)
            .child(delete)
    }

    fn own(&self, own: &[CustomAlertRule], cx: &Context<Self>) -> Div {
        let full = is_full(own);
        let add = Button::new("add-rule", Kind::Ordinary, "Add rule")
            .off(full)
            .on_click(|_, window, cx| adds(window, cx));
        let why = full.then(|| Self::quiet_words(format!("There can be {MAX_RULES} rules. Delete one first."), cx));
        let none = "No custom rules. Add one to get an alarm when a reading passes a limit of yours.";
        card(cx)
            .child(title("Your rules", cx))
            .children(own.is_empty().then(|| Self::quiet_words(none, cx)))
            .children(own.iter().map(|rule| self.own_line(rule, cx)))
            .child(row(Theme::get(cx).space.s3).child(add).children(why))
    }

    fn heard(&self, settings: &Settings, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let turns = |id: &'static str, label: &'static str, about: &'static str, on: bool, sets: fn(&mut Settings, bool)| {
            let change = cx.listener(move |tab: &mut Self, on: &bool, _, cx| {
                let on = *on;
                tab.changes(move |settings| sets(settings, on), cx);
            });
            switch(id, label, about, (on, self.saves.now), change, cx)
        };
        let quiet = settings.alarms.quiet;
        let hours = quiet.enabled.then(|| {
            let wrong = self.hours(cx).err();
            let field = |id, label, state| div().w(px(140.0)).child(Field::text(id, label, state, cx));
            let fields = row(t.space.s3)
                .child(field("quiet-from", "From", &self.from))
                .child(field("quiet-until", "Until", &self.until));
            column(t.space.s2)
                .pt(t.space.s1)
                .child(fields)
                .children(wrong.map(|why| note("quiet-wrong", Tone::Warning, format!("{why} It is not saved yet."), cx)))
        });
        let network = settings.network_alerts;
        card(cx)
            .child(title("Notifications", cx))
            .children(
                self.saves
                    .problem
                    .clone()
                    .map(|why| note("settings-problem", Tone::Danger, why, cx)),
            )
            .child(turns(
                "notifications",
                "Show desktop notifications",
                "For new alarms that are not muted or shelved.",
                settings.notifications,
                |settings, on| settings.notifications = on,
            ))
            .child(turns(
                "quiet",
                "Quiet hours",
                "No notifications then, except for critical alarms: they always get through.",
                quiet.enabled,
                |settings, on| settings.alarms.quiet.enabled = on,
            ))
            .children(hours)
            .child(title("Network alarms", cx))
            .child(turns(
                "new-listener",
                "A program can be reached from the network",
                "Raises an alarm when a program begins to listen for connections from other computers.",
                network.new_exposed_listener,
                |settings, on| settings.network_alerts.new_exposed_listener = on,
            ))
            .child(turns(
                "new-host",
                "A program talks to a new computer",
                "Raises an alarm when a program connects to a computer for the first time.",
                network.new_remote_host,
                |settings, on| settings.network_alerts.new_remote_host = on,
            ))
    }

    fn body(&self, (stats, settings): (&AlarmStats, &Settings), cx: &Context<Self>) -> AnyElement {
        let own = &settings.custom_alerts;
        let inside = column(Theme::get(cx).space.s3)
            .max_w(px(760.0))
            .children(unread(&stats.not_read, cx))
            .children(self.rules.problem.clone().map(|why| note("rules-problem", Tone::Danger, why, cx)))
            .child(self.own(own, cx))
            .children(self.muted(stats, own, cx))
            .child(self.behaviour(stats, own, cx))
            .child(Self::suggestions(stats, own, cx))
            .child(self.heard(settings, cx));
        div().size_full().overflow_y_scrollbar().child(inside).into_any_element()
    }
}

fn is_full(own: &[CustomAlertRule]) -> bool {
    own.len() >= MAX_RULES
}

/// Opens the form of a new rule. When there is no room for one, the tab says so beside its button.
pub(super) fn adds(window: &Window, cx: &mut App) {
    let settings = Told::<Settings>::kept(cx);
    // at once: whether there is room, and the agent looks again
    let full = last_sent(&settings.read(cx).live).is_some_and(|s| is_full(&s.custom_alerts));
    if !full {
        rule_window::show(None, window, cx);
    }
}

/// The name of a rule: what the person called it, or in words what Dyno calls it.
fn name_of(rule: &str, own: &[CustomAlertRule]) -> String {
    let id = rule.strip_prefix("threshold:");
    let own = own.iter().find(|own| Some(own.id.as_str()) == id);
    own.map_or_else(|| model::rule(rule), |own| own.name.clone())
}

/// The agent's sentence begins with the rule as the program writes it. A person reads its name there.
fn suggestion(s: &Suggestion, own: &[CustomAlertRule]) -> String {
    match s.message.strip_prefix(&format!("\"{}\"", s.rule)) {
        Some(rest) => format!("“{}”{rest}", name_of(&s.rule, own)),
        None => s.message.clone(),
    }
}

impl Render for Rules {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (stats, settings) = (self.stats.read(cx).asked.read(cx), &self.settings.read(cx).live);
        let drawn = data::all((stats, settings)).draw("alarm-rules", |both| self.body(both, cx), cx);
        div().size_full().flex().flex_col().child(drawn)
    }
}

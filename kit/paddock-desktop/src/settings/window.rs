//! The window with the settings.

use super::elsewhere::{self, Others};
use super::{AddedPart, OpenPart, Parts, Started, change, overview, values, waiting};
use crate::dialogs::{Choice as Answer, Question, ask};
use crate::ending::{self, Way};
use crate::frame::Frame;
use crate::state::Shows;
use crate::windows;
use gpui::button::{Button, Kind};
use gpui::component::input::{InputEvent, InputState, TextareaState};
use gpui::component::scroll::ScrollableElement;
use gpui::component::{Icon, IconName};
use gpui::field::{Choice, Chosen, Entry, Field, lines};
use gpui::prelude::FluentBuilder;
use gpui::text::t;
use gpui::theme::{Contrast, Theme};
use gpui::toggle::Switch;
use gpui::{
    AppContext, Context, Div, Entity, FocusHandle, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    PathPromptOptions, Render, SharedString, Styled, Subscription, Task, Window, div, px,
};
use paddock_settings::{FieldKind, SectionView, SettingField, SettingsError, SettingsOverview};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

/// A setting: its section and its key.
type Name = (String, String);

/// What the person changes a setting with.
enum Control {
    /// It shows the stored value and changes it at once.
    Switch,
    Choice(Entity<Choice>),
    Line(Entity<InputState>),
    Lines(Entity<TextareaState>),
}

struct Row {
    kind: FieldKind,
    control: Control,
    wrong: Option<SharedString>,
    /// What could not be stored just now, though it is allowed.
    again: Option<Value>,
    /// The values that are on their way.
    sent: Vec<Value>,
    _heard: Option<Subscription>,
}

impl Row {
    /// What was typed.
    fn text(&self, cx: &gpui::App) -> Option<String> {
        match &self.control {
            Control::Line(state) => Some(state.read(cx).value().to_string()),
            Control::Lines(state) => Some(state.read(cx).value().to_string()),
            Control::Switch | Control::Choice(_) => None,
        }
    }

    fn set(&self, kind: &FieldKind, value: &Value, window: &mut Window, cx: &mut Context<View>) {
        let text = values::typed(kind, value);
        match &self.control {
            Control::Line(state) => state.update(cx, |s, cx| s.set_value(text, window, cx)),
            Control::Lines(state) => state.update(cx, |s, cx| s.set_value(text, window, cx)),
            Control::Choice(state) => state.update(cx, |s, cx| s.set(&text, cx)),
            Control::Switch => {}
        }
    }
}

/// A part of the program's own.
struct OwnPart {
    from: Rc<AddedPart>,
    /// Since the person first saw it.
    open: Option<OpenPart>,
}

impl OwnPart {
    fn is_found(&self, s: &SectionView, asked: &str) -> bool {
        s.section.id == self.from.section && values::finds(&format!("{} {}", s.section.title, self.from.words), asked)
    }
}

pub(super) struct View {
    shown: SettingsOverview,
    rows: HashMap<Name, Row>,
    parts: Vec<OwnPart>,
    /// The id of the section in view.
    section: String,
    advanced: bool,
    search: Entity<InputState>,
    /// The focus of each section's button.
    focus: HashMap<String, FocusHandle>,
    said: SharedString,
    /// Why a change could not be stored.
    failed: Option<SharedString>,
    _heard: [Subscription; 3],
}

impl View {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shown = overview(cx);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t("settings-search")));
        let heard = [
            cx.observe_global_in::<Started>(window, Self::look_again),
            cx.observe_global_in::<Others>(window, Self::look_again),
            cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        let mut view = Self {
            section: String::new(),
            rows: HashMap::new(),
            parts: cx
                .default_global::<Parts>()
                .0
                .iter()
                .map(|p| OwnPart {
                    from: p.clone(),
                    open: None,
                })
                .collect(),
            advanced: false,
            search,
            focus: HashMap::new(),
            said: t("settings-hint"),
            failed: None,
            shown,
            _heard: heard,
        };
        view.make_rows(window, cx);
        view.section = view.places().first().map(|s| s.section.id.clone()).unwrap_or_default();
        view.turn(window, cx);
        let this = cx.weak_entity();
        windows::before_close(window, cx, move |window, cx| {
            // conformance: dropped-error — without the view there is nothing to lose
            this.update(cx, |view, cx| view.finish_all(window, cx)).unwrap_or(None)
        });
        view
    }

    /// Makes what is missing for the sections of now. A choice between other values is another row.
    fn make_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for SectionView { section, values } in self.shown.sections.clone() {
            self.focus.entry(section.id.clone()).or_insert_with(|| cx.focus_handle());
            for field in section.fields {
                let name = (section.id.clone(), field.key.clone());
                if self.rows.get(&name).is_none_or(|row| row.kind != field.kind) {
                    let value = values.get(&field.key).cloned().unwrap_or_default();
                    let row = Self::row(&name, &field, &value, window, cx);
                    self.rows.insert(name, row);
                }
            }
        }
    }

    fn row(name: &Name, field: &SettingField, value: &Value, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let text = values::typed(&field.kind, value);
        let name = name.clone();
        let (control, heard) = match &field.kind {
            FieldKind::Bool => (Control::Switch, None),
            FieldKind::Enum { options } => {
                let entries = options.iter().map(|o| Entry {
                    value: o.value.clone(),
                    label: o.label.clone().into(),
                });
                let state = cx.new(|cx| Choice::new(entries.collect(), &text, cx));
                let heard = cx.subscribe_in(&state, window, move |view, _, Chosen(value), window, cx| {
                    view.store(&name, json!(value), window, cx).detach();
                });
                (Control::Choice(state), Some(heard))
            }
            FieldKind::StringList { .. } => {
                let state = lines(text, window, cx);
                let heard = cx.subscribe_in(&state, window, move |view, _, e, window, cx| view.typed(&name, e, true, window, cx));
                (Control::Lines(state), Some(heard))
            }
            _ => {
                let state = cx.new(|cx| {
                    let mut state = InputState::new(window, cx);
                    state.set_value(text, window, cx);
                    state
                });
                let heard = cx.subscribe_in(&state, window, move |view, _, e, window, cx| {
                    view.typed(&name, e, false, window, cx)
                });
                (Control::Line(state), Some(heard))
            }
        };
        Row {
            kind: field.kind.clone(),
            control,
            wrong: None,
            again: None,
            sent: Vec::new(),
            _heard: heard,
        }
    }

    fn typed(&mut self, name: &Name, e: &InputEvent, lines: bool, window: &mut Window, cx: &mut Context<Self>) {
        match e {
            InputEvent::Change => {
                // The person repairs it.
                if let Some(row) = self.rows.get_mut(name) {
                    row.wrong = None;
                    row.again = None;
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } if lines => {}
            InputEvent::PressEnter { .. } => {
                // The person has read what was wrong, and wants it all the same.
                if let Some(row) = self.rows.get_mut(name) {
                    row.wrong = None;
                }
                self.store_typed(name, window, cx).detach();
            }
            // The press on something else took the keyboard. What comes of storing must not move that away before the release.
            InputEvent::Blur => {
                let name = name.clone();
                gpui::press::after(self, window, cx, move |view, window, cx| {
                    view.store_typed(&name, window, cx).detach()
                });
            }
            InputEvent::Focus => {}
        }
    }

    /// Stores what stands in the field, if it is another value. One that was refused waits for the person: somebody else may have changed the
    /// setting, and whoever only goes on hasn't agreed to overwrite that.
    fn store_typed(&mut self, name: &Name, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        let Some((field, now)) = self.find(name) else {
            return Task::ready(());
        };
        let waits = self.rows.get(name).filter(|r| r.wrong.is_none());
        let Some((row, text)) = waits.and_then(|r| Some((r, r.text(cx)?))) else {
            return Task::ready(());
        };
        let value = values::read(&field.kind, &text);
        if !values::same(&field, &value, &now) {
            return self.store(name, value, window, cx);
        }
        if text != values::typed(&field.kind, &now) {
            // The same value, written another way.
            row.set(&field.kind, &now, window, cx);
        }
        Task::ready(())
    }

    /// Stores a value; `null` is the default. The change is made also when the task is dropped, but its end shows only while it is kept.
    fn store(&mut self, name: &Name, value: Value, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        let (sent, key) = (self.rows.get(name).and_then(|r| r.text(cx)), name.1.clone());
        let wanted = match self.find(name) {
            Some((field, _)) if value.is_null() => field.default,
            _ => value.clone(),
        };
        if let Some(row) = self.rows.get_mut(name) {
            row.sent.push(wanted);
        }
        let changing = change(&name.0, json!({ key: value.clone() }), cx);
        let name = name.clone();
        cx.spawn_in(window, async move |view, cx| {
            let result = changing.await;
            // The window may be closed by now; the change is made all the same.
            gpui::if_there(view.update_in(cx, |view, window, cx| view.stored(&name, value, sent, result, window, cx)));
        })
    }

    fn stored(
        &mut self,
        name: &Name,
        value: Value,
        sent: Option<String>,
        result: Result<paddock_settings::SetResult, SettingsError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.look_again(window, cx);
        let Some((field, now)) = self.find(name) else { return };
        // Without the changes that other settings of the same save caused, there is one error at most; a set as a whole has no key.
        let mut again = None;
        let wrong = match result {
            Ok(result) => {
                let wrong = result.errors.into_iter().next().map(|e| e.message);
                if wrong.is_none() {
                    self.failed = None;
                    self.said = match result.applied {
                        true => t("settings-saved").replace("{name}", &field.label).into(),
                        false => t("settings-hint"),
                    };
                }
                wrong
            }
            // The values hold; only the file is old.
            Err(e @ (SettingsError::Save(_) | SettingsError::Kept(_))) => {
                self.failed = Some(e.to_string().into());
                self.said = SharedString::default();
                None
            }
            Err(SettingsError::Apply { message, .. }) => {
                again = Some(value);
                Some(message)
            }
            Err(e) => Some(e.to_string()),
        };
        let Some(row) = self.rows.get_mut(name) else { return };
        if !row.sent.is_empty() {
            // They end one after the other.
            row.sent.remove(0);
        }
        // The person may have typed on.
        let still = row.text(cx) == sent;
        if let Some(wrong) = wrong {
            if still {
                row.wrong = Some(wrong.into());
                row.again = again;
            }
            if sent.is_none() {
                row.set(&field.kind, &now, window, cx);
            }
        } else {
            row.wrong = None;
            row.again = None;
            if still {
                row.set(&field.kind, &now, window, cx);
            }
        }
        cx.notify();
    }

    /// Takes over what changed, here or elsewhere. What the person is typing stays, and they read that the value is another one now: else they
    /// would save over it without knowing.
    fn look_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let new = overview(cx);
        for SectionView { section, values } in &new.sections {
            for field in &section.fields {
                let name = (section.id.clone(), field.key.clone());
                let (Some((_, old)), Some(value)) = (self.find(&name), values.get(&field.key)) else {
                    continue;
                };
                let Some(row) = self.rows.get_mut(&name).filter(|_| old != *value) else {
                    continue;
                };
                let is_it = |other: &Value| values::same(field, other, value);
                if row.again.as_ref().is_some_and(is_it) {
                    // What was wanted holds after all.
                    (row.wrong, row.again) = (None, None);
                }
                let text = row.text(cx);
                if text.as_ref().is_none_or(|text| *text == values::typed(&field.kind, &old)) {
                    row.set(&field.kind, value, window, cx);
                } else if let Some(text) = text.filter(|text| *text != values::typed(&field.kind, value))
                    && !row.sent.iter().any(is_it)
                {
                    row.again = Some(values::read(&field.kind, &text));
                    let now = values::words(&field.kind, value);
                    row.wrong = Some(t("settings-changed-meanwhile").replace("{value}", &now).into());
                }
            }
        }
        self.shown = new;
        self.make_rows(window, cx);
        self.turn(window, cx);
        cx.notify();
    }

    /// Goes to the section that somebody asked for.
    fn turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = cx.try_global::<Started>().and_then(|s| s.turn_to.borrow_mut().take());
        if let Some(section) = asked.filter(|id| self.places().iter().any(|s| s.section.id == *id)) {
            self.section = section.into();
            // What the search found would stand in its place.
            self.search.update(cx, |s, cx| s.set_value("", window, cx));
        }
    }

    fn find(&self, (section, key): &Name) -> Option<(SettingField, Value)> {
        let view = self.shown.sections.iter().find(|s| s.section.id == *section)?;
        Some((view.section.find(key)?.clone(), view.values.get(key)?.clone()))
    }

    /// The typed values that aren't stored.
    fn unsaved(&self, cx: &gpui::App) -> Vec<(Name, SharedString)> {
        let all = self
            .shown
            .sections
            .iter()
            .flat_map(|s| s.section.fields.iter().map(move |f| (s, f)));
        all.filter_map(|(s, f)| {
            let name = (s.section.id.clone(), f.key.clone());
            let text = self.rows.get(&name)?.text(cx)?;
            (text != values::typed(&f.kind, s.values.get(&f.key)?)).then(|| (name, f.label.clone().into()))
        })
        .collect()
    }

    /// Stores what was typed before the window closes or the program ends. It asks only about what was refused, and stays when a value is
    /// not in the file: that is said once, and the next try closes.
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Task<bool>> {
        let typed = self.unsaved(cx);
        if typed.is_empty() {
            return None;
        }
        let storing: Vec<_> = typed.iter().map(|(name, _)| self.store_typed(name, window, cx)).collect();
        Some(cx.spawn_in(window, async move |view, cx| {
            futures::future::join_all(storing).await;
            let asked = view.update_in(cx, |view, window, cx| {
                let refused = names(view.unsaved(cx).into_iter().map(|u| u.1));
                if refused.is_empty() {
                    if view.failed.is_some() {
                        window.activate_window();
                    }
                    return Err(view.failed.is_none());
                }
                let question = Question {
                    title: t("settings-unsaved-title"),
                    message: t("settings-unsaved").replace("{names}", &refused).into(),
                    choices: vec![Answer::new("discard", t("settings-discard")).destroys()],
                };
                Ok(ask(window.window_handle(), question, cx))
            });
            match asked {
                // Not asked means that a question is open already, which has come to the front.
                // conformance: dropped-error — without an answer nobody agreed
                Ok(Ok(answer)) => matches!(answer.await, Ok(Some(_))),
                Ok(Err(may)) => may,
                // conformance: dropped-error — the window is closed
                Err(_) => true,
            }
        }))
    }

    /// Stores what was typed, and asks nothing.
    pub(super) fn take_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The question about a refused value goes with the task; the changes are made.
        drop(self.finish(window, cx));
        for part in self.parts.iter().filter_map(|p| p.open.as_ref()) {
            (part.take_over)(window, cx);
        }
    }

    /// The same with the parts of the program's own. All of them store what they can, also when one keeps the window open.
    fn finish_all(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Task<bool>> {
        let own = self.finish(window, cx);
        let parts = self.parts.iter().filter_map(|p| p.open.as_ref());
        let parts = parts.filter_map(|part| (part.finish)(window, cx));
        let all: Vec<_> = own.into_iter().chain(parts).collect();
        (!all.is_empty()).then(|| cx.spawn(async move |_, _| futures::future::join_all(all).await.into_iter().all(|may| may)))
    }

    /// The parts of the program's own that are in view with this section.
    fn parts_of(&self, s: &SectionView, asked: &str) -> Vec<usize> {
        let shown = |p: &OwnPart| match asked {
            "" => p.from.section == s.section.id && s.section.id == self.section,
            _ => p.is_found(s, asked),
        };
        let parts = self.parts.iter().enumerate();
        parts.filter(|(_, p)| shown(p)).map(|(i, _)| i).collect()
    }

    /// Makes the parts that come into view for the first time.
    fn open_parts(&mut self, asked: &str, window: &mut Window, cx: &mut Context<Self>) {
        let seen: Vec<_> = self.shown.sections.iter().flat_map(|s| self.parts_of(s, asked)).collect();
        for (_, part) in self.parts.iter_mut().enumerate().filter(|(i, _)| seen.contains(i)) {
            if part.open.is_none() {
                part.open = Some((part.from.open)(window, cx));
            }
        }
    }

    /// The sections with something to show.
    fn places(&self) -> Vec<&SectionView> {
        let own = |s: &SectionView| self.parts.iter().any(|p| p.from.section == s.section.id);
        let shown = |s: &&SectionView| own(s) || s.section.fields.iter().any(|f| self.advanced || !f.advanced);
        self.shown.sections.iter().filter(shown).collect()
    }

    fn go(&mut self, section: String, cx: &mut Context<Self>) {
        self.section = section;
        cx.notify();
    }

    /// The arrow keys go through the sections.
    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let step = match e.keystroke.key.as_str() {
            "down" => 1,
            "up" => -1,
            _ => return,
        };
        let places = self.places();
        let now = places.iter().position(|s| s.section.id == self.section).unwrap_or(0);
        if let Some(next) = now.checked_add_signed(step).and_then(|i| places.get(i)) {
            let next = next.section.id.clone();
            if let Some(focus) = self.focus.get(&next) {
                // The list scrolls to it.
                focus.focus(window, cx);
            }
            self.go(next, cx);
        }
        cx.stop_propagation();
    }

    fn navigation(&self, searching: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = *Theme::get(cx);
        let unsaved = self.unsaved(cx);
        let places = self.places().into_iter().map(|s| {
            let id = s.section.id.clone();
            let waits = unsaved.iter().any(|((section, _), _)| *section == id);
            let (mark, to) = (format!("unsaved-{id}"), id.clone());
            div()
                .flex()
                .items_center()
                .gap(t.space.s2)
                .child(
                    div().flex_1().min_w(px(0.0)).child(
                        Button::new(SharedString::from(id.clone()), Kind::Quiet, s.section.title.clone())
                            .chosen(!searching && id == self.section)
                            .wide()
                            .when_some(self.focus.get(&id), |b, focus| b.track_focus(focus))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.search.update(cx, |s, cx| s.set_value("", window, cx));
                                view.go(to.clone(), cx);
                            })),
                    ),
                )
                .when(waits, |d| {
                    d.child(
                        div()
                            .text_size(t.text.caption.size)
                            .line_height(t.text.caption.line)
                            .debug_selector(move || mark.clone())
                            .flex_none()
                            .text_color(t.colors.warning)
                            .child(gpui::text::t("settings-not-saved")),
                    )
                })
        });
        let escape = cx.listener(|view: &mut Self, e: &KeyDownEvent, window, cx| {
            if e.keystroke.key == "escape" && !view.search.read(cx).value().is_empty() {
                view.search.update(cx, |s, cx| s.set_value("", window, cx));
                cx.stop_propagation();
            }
        });
        let advanced = cx.listener(|view: &mut Self, on: &bool, _, cx| {
            view.advanced = *on;
            if !view.places().iter().any(|s| s.section.id == view.section) {
                view.section = view.places().first().map(|s| s.section.id.clone()).unwrap_or_default();
            }
            cx.notify();
        });
        div()
            .flex_none()
            .w(t.layout.sidebar_width)
            .h_full()
            .flex()
            .flex_col()
            .gap(t.space.s3)
            .p(t.space.s3)
            .bg(t.colors.surface_1)
            .border_r_1()
            .border_color(t.colors.hairline)
            .child(div().capture_key_down(escape).child(Field::text("search", "", &self.search, cx)))
            .child(
                div()
                    .on_key_down(cx.listener(Self::key))
                    .flex_1()
                    .min_h(px(0.0))
                    // Room for the ring of the focus, which the list would cut.
                    .mx(-t.space.s2)
                    .child(
                        div()
                            .size_full()
                            .overflow_y_scrollbar()
                            .child(div().flex().flex_col().gap(t.space.s1).p(t.space.s2).children(places)),
                    ),
            )
            .child(
                Switch::new("advanced")
                    .checked(self.advanced)
                    .label(gpui::text::t("settings-show-advanced"))
                    .on_change(advanced),
            )
    }

    /// The settings in view, by section: those of the chosen one, or what the search finds, the advanced ones too.
    fn found(&self, asked: &str) -> Vec<(&SectionView, Vec<&SettingField>, Vec<usize>)> {
        let sections = self.shown.sections.iter();
        let found = sections.map(|s| {
            let shown = |f: &&SettingField| {
                if asked.is_empty() {
                    s.section.id == self.section && (self.advanced || !f.advanced)
                } else {
                    values::finds(&values::text_of(&s.section.title, f), asked)
                }
            };
            (
                s,
                s.section.fields.iter().filter(shown).collect::<Vec<_>>(),
                self.parts_of(s, asked),
            )
        });
        found.filter(|(_, fields, parts)| !fields.is_empty() || !parts.is_empty()).collect()
    }

    fn page(&self, asked: &str, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let found = self.found(asked);
        let nothing = found.is_empty() && !asked.is_empty();
        // Said once, also when the search finds several such sections.
        let first = found
            .iter()
            .find(|(s, fields, _)| !fields.is_empty() && elsewhere::known(&s.section.id, cx).is_some());
        let first = first.map(|(s, ..)| s.section.id.clone());
        let sections = found.into_iter().map(|(s, fields, parts)| {
            let known = elsewhere::known(&s.section.id, cx);
            let shows = known.map(|k| k.shows());
            let is_now = matches!(shows, None | Some(Shows::Value(()) | Shows::Again(..)));
            let state = known.filter(|_| !is_now && first.as_ref() == Some(&s.section.id));
            let state = state.map(|k| {
                k.draw(
                    "elsewhere",
                    crate::state::Ways::again(|_, _, cx| elsewhere::again(cx)),
                    |()| div(),
                    cx,
                )
            });
            let fields: Vec<_> = match shows {
                _ if is_now => fields.into_iter().map(|f| self.setting(s, f, cx).into_any_element()).collect(),
                Some(Shows::Old(..)) => fields.into_iter().map(|f| Self::only_seen(s, f, cx).into_any_element()).collect(),
                _ => Vec::new(),
            };
            let title = div()
                .text_size(t.text.title.size)
                .line_height(t.text.title.line)
                .font_weight(FontWeight::SEMIBOLD)
                .child(s.section.title.clone());
            let about = Some(s.section.description.clone()).filter(|d| !d.is_empty());
            div()
                .flex()
                .flex_col()
                .gap(t.space.s4)
                .child(div().child(title).children(about.map(|a| {
                    // A test finds it by its words.
                    let seen = a.clone();
                    div().debug_selector(move || seen.clone()).text_color(t.colors.text_muted).child(a)
                })))
                .children(state)
                .children(fields)
                .children(
                    parts
                        .into_iter()
                        .filter_map(|i| Some(self.parts.get(i)?.open.as_ref()?.view.clone())),
                )
        });
        div()
            .max_w(t.layout.form_max)
            .p(t.space.s6)
            .flex()
            .flex_col()
            .gap(t.space.s8)
            .children(nothing.then(|| {
                let text = gpui::text::t("settings-no-match").replace("{text}", asked);
                div()
                    .debug_selector(|| "no-match".into())
                    .text_color(t.colors.text_muted)
                    .child(text)
            }))
            .children(sections)
    }

    /// A setting with a value that may not be the one of now.
    fn only_seen(s: &SectionView, field: &SettingField, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = Theme::get(cx);
        let value = s.values.get(&field.key).cloned().unwrap_or_default();
        let id = format!("seen-{}.{}", s.section.id, field.key);
        div()
            .debug_selector(move || id)
            .flex()
            .gap(t.space.s4)
            .child(div().flex_1().min_w(px(0.0)).child(field.label.clone()))
            .child(div().text_color(t.colors.text_muted).child(values::words(&field.kind, &value)))
    }

    fn setting(&self, s: &SectionView, field: &SettingField, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = Theme::get(cx);
        let c = t.colors;
        let name = (s.section.id.clone(), field.key.clone());
        let value = s.values.get(&field.key).cloned().unwrap_or_default();
        let id = format!("{}.{}", name.0, name.1);
        let row = self.rows.get(&name);
        let wrong = row.and_then(|r| r.wrong.clone());
        let limits = values::limits(&field.kind);
        let about = match limits {
            Some(limits) if field.description.is_empty() => limits,
            Some(limits) => format!("{} ({limits})", field.description),
            None => field.description.clone(),
        };
        let finish = |mut field: Field| {
            if !about.is_empty() {
                field = field.about(about.clone());
            }
            field.on(c.bg).wrong(wrong.clone()).into_any_element()
        };
        let control = match row.map(|r| &r.control) {
            None => div().into_any_element(),
            Some(Control::Switch) => {
                let to = name.clone();
                let change = cx.listener(move |view: &mut Self, on: &bool, window, cx| view.store(&to, json!(on), window, cx).detach());
                let below = |text: SharedString, color: Hsla| div().text_size(t.text.label.size).text_color(color).child(text);
                div()
                    .flex()
                    .items_center()
                    .gap(t.space.s4)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(field.label.clone())
                            .children((!about.is_empty()).then(|| below(about.clone().into(), c.text_muted)))
                            .children(wrong.clone().map(|w| below(w, c.danger))),
                    )
                    .child(
                        Switch::new(SharedString::from(id.clone()))
                            .checked(value == json!(true))
                            .accessibility_label(field.label.clone())
                            .on_change(change),
                    )
                    .into_any_element()
            }
            Some(Control::Choice(state)) => finish(Field::choice(id.clone(), field.label.clone(), state, cx)),
            Some(Control::Lines(state)) => finish(Field::lines(id.clone(), field.label.clone(), state, cx)),
            Some(Control::Line(state)) => {
                let mut line = Field::text(id.clone(), field.label.clone(), state, cx);
                if let Some((_, unit)) = values::unit(&field.kind) {
                    line = line.end(div().text_color(c.text_muted).child(unit));
                }
                if let FieldKind::Path { dir } = field.kind {
                    let to = name.clone();
                    let choose = cx.listener(move |view: &mut Self, _, window, cx| view.choose(&to, dir, window, cx));
                    let label = gpui::text::t("settings-choose");
                    line = line.end(Button::new(SharedString::from(format!("choose-{id}")), Kind::Quiet, label).on_click(choose));
                }
                finish(line)
            }
        };
        let badge = |text: SharedString| {
            div()
                .px(t.space.s1)
                .rounded(t.radius.tag)
                .bg(c.surface_3)
                .when(t.look.contrast == Contrast::More, |d| d.border_1().border_color(c.border_strong))
                .text_size(t.text.caption.size)
                .line_height(t.text.caption.line)
                .text_color(c.text_muted)
                .child(text)
        };
        let badges = [
            (field.restart_required, gpui::text::t("settings-restarts")),
            (field.advanced, gpui::text::t("settings-advanced")),
        ];
        let badges: Vec<_> = badges.into_iter().filter(|b| b.0).map(|b| badge(b.1)).collect();
        let reset = (!values::same(field, &value, &field.default)).then(|| {
            let label = gpui::text::t("settings-reset").replace("{value}", &values::words(&field.kind, &field.default));
            let click = cx.listener(move |view: &mut Self, _, window, cx| view.store(&name, Value::Null, window, cx).detach());
            Button::new(SharedString::from(format!("reset-{id}")), Kind::Quiet, label).on_click(click)
        });
        let again = row.and_then(|r| r.again.clone()).map(|value| {
            let to = (s.section.id.clone(), field.key.clone());
            let click = cx.listener(move |view: &mut Self, _, window, cx| view.store(&to, value.clone(), window, cx).detach());
            Button::new(
                SharedString::from(format!("again-{id}")),
                Kind::Ordinary,
                gpui::text::t("state-again"),
            )
            .on_click(click)
        });
        let more = !badges.is_empty() || reset.is_some() || again.is_some();
        div().flex().flex_col().gap(t.space.s1).child(control).when(more, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(t.space.s2)
                    .children(badges)
                    .children(again)
                    .child(div().flex_1())
                    .children(reset),
            )
        })
    }

    /// Asks the system's own window for a file or folder.
    fn choose(&mut self, name: &Name, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: None,
        });
        let name = name.clone();
        cx.spawn_in(window, async move |view, cx| {
            // conformance: dropped-error — nobody answers when the program ends
            let Ok(chosen) = asked.await else { return };
            // The window may be closed by now, and then the person doesn't want the change any more.
            gpui::if_there(view.update_in(cx, |view, window, cx| view.chosen(&name, chosen, window, cx)));
        })
        .detach();
    }

    /// What the system's window for a path came to. `None`: the person chose nothing.
    fn chosen(&mut self, name: &Name, chosen: gpui::Result<Option<Vec<PathBuf>>>, window: &mut Window, cx: &mut Context<Self>) {
        match chosen.map(|paths| paths.and_then(|p| p.into_iter().next())) {
            Ok(None) => {}
            Ok(Some(path)) => match path.to_str() {
                Some(path) => self.store(name, json!(path), window, cx).detach(),
                None => {
                    self.failed = Some(t("settings-odd-path"));
                    cx.notify();
                }
            },
            Err(e) => {
                log::error!("the system's window for a path did not open: {e:#}");
                self.failed = Some(format!("{e:#}").into());
                cx.notify();
            }
        }
    }

    /// What is wrong, and what waits for a new start, over the page.
    fn banners(&self, cx: &Context<Self>) -> Vec<gpui::AnyElement> {
        let t = Theme::get(cx);
        let c = t.colors;
        let banner = |id: &'static str, icon: IconName, color: Hsla, text: SharedString, button: Option<Button>| {
            div()
                .debug_selector(move || id.into())
                .flex_none()
                .flex()
                .items_center()
                .gap(t.space.s2)
                .px(t.space.s4)
                .py(t.space.s2)
                .bg(c.surface_2)
                .border_b_1()
                .border_color(c.hairline)
                .child(Icon::new(icon).size(px(16.0)).flex_none().text_color(color))
                .child(div().flex_1().min_w(px(0.0)).child(text))
                .children(button)
                .into_any_element()
        };
        let mut banners = Vec::new();
        if let Some(problem) = &self.shown.problem {
            let text = problem.message.clone().into();
            banners.push(banner("problem", IconName::TriangleAlert, c.warning, text, None));
        }
        if let Some(failed) = &self.failed {
            let dismiss = cx.listener(|view: &mut Self, _, _, cx| {
                view.failed = None;
                cx.notify();
            });
            let button = Button::new("dismiss", Kind::Quiet, gpui::text::t("settings-dismiss")).on_click(dismiss);
            banners.push(banner("failed", IconName::CircleX, c.danger, failed.clone(), Some(button)));
        }
        let waiting = waiting(&self.shown, cx);
        if !waiting.is_empty() {
            let text = if waiting.len() == 1 {
                gpui::text::t("settings-changed-one")
            } else {
                gpui::text::t("settings-changed-some")
            };
            let count = waiting.len().to_string();
            let text = text.replace("{count}", &count).replace("{names}", &names(waiting));
            let restart = |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                let restart = cx.global::<Started>().restart.clone();
                ending::end_as(Way::Restart, cx, move |cx| restart(cx));
            };
            let button = Button::new("restart", Kind::Ordinary, gpui::text::t("settings-restart")).on_click(restart);
            banners.push(banner("waiting", IconName::Info, c.info, text.into(), Some(button)));
        }
        banners
    }
}

fn names(names: impl IntoIterator<Item = SharedString>) -> String {
    names.into_iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ")
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let asked = self.search.read(cx).value().trim().to_owned();
        self.open_parts(&asked, window, cx);
        let page = self.page(&asked, cx);
        let said = self.said.clone();
        let section = SharedString::from(format!("page-{}", self.section));
        let content = div()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .flex()
            .flex_col()
            .children(self.banners(cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    // Each section begins at its top.
                    .child(div().size_full().overflow_y_scrollbar().id(section).child(page)),
            );
        let shown = if asked.is_empty() { self.section.clone() } else { "search".into() };
        Frame::new(t("settings-title"))
            .page(shown)
            .status(div().debug_selector(move || said.to_string()).child(self.said.clone()), div())
            .child(
                div()
                    .size_full()
                    .flex()
                    .child(self.navigation(!asked.is_empty(), cx))
                    .child(content),
            )
    }
}

#[cfg(all(test, feature = "test-support"))]
#[expect(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use gpui::test_support::{Page, start};
    use gpui::theme::{Accent, Look};
    use std::sync::Arc;

    /// GPUI's system in memory has no window that fails, so its answer is given here.
    #[gpui::test]
    fn a_path_window_that_fails_says_so(cx: &mut TestAppContext) {
        let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| {
            let settings = Arc::new(crate::settings::store::Settings::in_memory());
            settings.register(Arc::new(crate::settings::appearance())).unwrap();
            crate::settings::start(settings, |_| {}, cx);
            drop(crate::windows::show(
                "settings",
                crate::frame::window_options(),
                cx,
                |window, cx| {
                    let view = cx.new(|cx| View::new(window, cx));
                    view.update(cx, |view, cx| {
                        let failed = Err(anyhow::anyhow!("no portal"));
                        view.chosen(&("scan".into(), "folder".into()), failed, window, cx);
                    });
                    view
                },
            ));
        });
        cx.run_until_parked();
        let window = cx.read(|cx| crate::windows::get("settings", cx)).unwrap();
        assert!(Page::new("settings", window, &cx).shows("failed"));
    }
}

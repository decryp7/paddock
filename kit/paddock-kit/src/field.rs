//! A field of a form: its label sits in the notch of its edge and stays there; below it stands what it is about, or what is wrong with it
//! (design guide, "Forms"). The control inside is GPUI Kit's, without an edge of its own.

use crate::menu::{self, At};
use crate::theme::Theme;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Render, RenderOnce, SharedString, StatefulInteractiveElement, Styled,
    Window, accesskit, canvas, div, px,
};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{Icon, IconName};
use std::cell::Cell;
use std::rc::Rc;

pub mod when;

/// The fewest and the most lines that a field of several lines shows; more of them scroll.
const LINES: (usize, usize) = (3, 12);

/// One of the entries of a [`Choice`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// What it is known by.
    pub value: String,
    /// What the person reads.
    pub label: SharedString,
}

/// The person chose the entry with this value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen(pub String);

/// The state of a list that opens and gives one of its entries. For a few: they all stand in one menu, and nothing searches them.
pub struct Choice {
    entries: Vec<Entry>,
    now: Option<usize>,
    focus: FocusHandle,
    menu: menu::Open,
    /// Where its field stands.
    field: Rc<Cell<Bounds<Pixels>>>,
}

impl EventEmitter<Chosen> for Choice {}

impl Focusable for Choice {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Choice {
    /// A choice of these entries; `now` is the value of the chosen one.
    pub fn new(entries: Vec<Entry>, now: &str, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            entries,
            now: None,
            focus: cx.focus_handle().tab_stop(true),
            menu: None,
            field: Rc::default(),
        };
        this.set(now, cx);
        this
    }

    /// Shows the entry with this value as the chosen one, or none.
    pub fn set(&mut self, value: &str, cx: &mut Context<Self>) {
        self.now = self.entries.iter().position(|e| e.value == value);
        cx.notify();
    }

    /// Offers other entries. The chosen one stays when it is among them; else none is chosen. A menu that is open keeps the entries that the
    /// person is reading.
    pub fn offer(&mut self, entries: Vec<Entry>, cx: &mut Context<Self>) {
        let now = self.now.map(|i| self.entries[i].value.clone());
        self.entries = entries;
        self.now = now.and_then(|now| self.entries.iter().position(|e| e.value == now));
        cx.notify();
    }

    /// The value that is chosen.
    pub fn chosen(&self) -> Option<&str> {
        self.now.map(|i| self.entries[i].value.as_str())
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let this = cx.weak_entity();
        let entries = self.entries.iter().enumerate().map(|(i, entry)| {
            let (this, value) = (this.clone(), entry.value.clone());
            let choose = move |_: &mut Window, cx: &mut App| {
                // Without its field nobody waits for the answer.
                crate::if_there(this.update(cx, |choice, cx| {
                    choice.set(&value, cx);
                    cx.emit(Chosen(value.clone()));
                }));
            };
            menu::Entry::new(entry.label.clone(), choose)
                .id(format!("entry-{}", entry.value))
                .checked(self.now == Some(i))
        });
        let (entries, at): (Vec<_>, _) = (entries.collect(), At::Under(self.field.get()));
        menu::open(entries, at, self.now, |choice: &mut Self| &mut choice.menu, self, window, cx);
    }

    /// A press in the field. Without the last line GPUI would give the keyboard to the field after that.
    fn press(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open(window, cx);
        window.prevent_default();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let held = event.keystroke.modifiers;
        let opens = matches!(event.keystroke.key.as_str(), "enter" | "space" | "down" | "up");
        if opens && !(held.control || held.platform || held.shift || held.function) {
            self.open(window, cx);
            cx.stop_propagation();
        }
    }
}

impl Render for Choice {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = self.now.map(|i| self.entries[i].clone());
        let label = now.as_ref().map(|e| e.label.clone()).unwrap_or_default();
        div()
            .id("choice")
            .role(accesskit::Role::ComboBox)
            .aria_label(label.clone())
            .aria_expanded(self.menu.is_some())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(|choice, _, window, cx| choice.press(window, cx)))
            .flex()
            .items_center()
            .gap(Theme::get(cx).space.s2)
            .child(
                div()
                    .when_some(now, |d, now| d.debug_selector(move || format!("chosen-{}", now.value)))
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .child(label),
            )
            .child(
                Icon::new(IconName::ChevronDown)
                    .size(px(16.0))
                    .flex_none()
                    .text_color(Theme::get(cx).colors.text_muted),
            )
            .children(menu::shown(&self.menu))
    }
}

/// The state of [`Field::lines`].
pub fn lines(text: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> Entity<TextareaState> {
    let text = text.into();
    cx.new(|cx| {
        let mut state = TextareaState::new(window, cx).auto_grow(LINES.0, LINES.1);
        state.set_value(text, window, cx);
        state
    })
}

/// A field with a label. With an empty one it has none, for a search that says in its field what it is.
#[derive(IntoElement)]
pub struct Field {
    id: SharedString,
    label: SharedString,
    focus: FocusHandle,
    control: AnyElement,
    /// A press anywhere in the field opens it.
    choice: Option<Entity<Choice>>,
    /// It is as high as its lines.
    grows: bool,
    end: Option<AnyElement>,
    about: Option<SharedString>,
    also: Option<SharedString>,
    wrong: Option<SharedString>,
    on: Option<Hsla>,
}

impl Field {
    /// Around a control of the kit's own.
    pub(crate) fn around(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        focus: FocusHandle,
        control: impl IntoElement,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            focus,
            control: control.into_any_element(),
            choice: None,
            grows: false,
            end: None,
            about: None,
            also: None,
            wrong: None,
            on: None,
        }
    }

    /// A line of text.
    pub fn text(id: impl Into<SharedString>, label: impl Into<SharedString>, state: &Entity<InputState>, cx: &App) -> Self {
        // GPUI Kit's own padding and text size go: the field has those of the design guide.
        Self::around(
            id,
            label,
            state.focus_handle(cx),
            Input::new(state).appearance(false).p_0().text_size(Theme::get(cx).text.body.size),
        )
    }

    /// Several lines of text.
    pub fn lines(id: impl Into<SharedString>, label: impl Into<SharedString>, state: &Entity<TextareaState>, cx: &App) -> Self {
        let control = Textarea::new(state)
            .appearance(false)
            .p_0()
            .text_size(Theme::get(cx).text.body.size);
        Self {
            grows: true,
            ..Self::around(id, label, state.focus_handle(cx), control)
        }
    }

    /// One of a few entries.
    pub fn choice(id: impl Into<SharedString>, label: impl Into<SharedString>, state: &Entity<Choice>, cx: &App) -> Self {
        Self {
            choice: Some(state.clone()),
            ..Self::around(id, label, state.focus_handle(cx), state.clone())
        }
    }

    /// What stands at its end, such as the unit of a number or a button.
    pub fn end(mut self, element: impl IntoElement) -> Self {
        self.end = Some(element.into_any_element());
        self
    }

    /// What it is about, below it.
    pub fn about(mut self, text: impl Into<SharedString>) -> Self {
        self.about = Some(text.into());
        self
    }

    /// What is wrong with its value. It takes the place of what the field is about.
    pub fn wrong(mut self, text: Option<impl Into<SharedString>>) -> Self {
        self.wrong = text.map(Into::into);
        self
    }

    /// What is said in any case, above what is wrong: the reason of a button at its end.
    pub(crate) fn also(mut self, text: impl Into<SharedString>) -> Self {
        self.also = Some(text.into());
        self
    }

    /// The colour of the surface it stands on, when that isn't a card's.
    pub fn on(mut self, surface: Hsla) -> Self {
        self.on = Some(surface);
        self
    }
}

/// A sentence below a field. A test finds it by its words.
pub(crate) fn sentence(text: SharedString) -> gpui::Div {
    let words = text.clone();
    div().debug_selector(move || words.into()).child(text)
}

impl RenderOnce for Field {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *Theme::get(cx);
        let c = t.colors;
        let edge = match &self.wrong {
            Some(_) => c.danger,
            None if self.focus.contains_focused(window, cx) => t.accent.text,
            None => c.border_control,
        };
        let (line, focus) = (t.text.label.line, self.focus.clone());
        let named = |part: &'static str| {
            let id = self.id.clone();
            move || format!("{id}{part}")
        };
        // Of its own and before the label: GPUI draws an element's edge over what it holds, and it would go through the label.
        let edge = div().absolute().inset_0().rounded(t.radius.input).border_1().border_color(edge);
        let has_label = !self.label.is_empty();
        let label = div()
            .debug_selector(named("-label"))
            .absolute()
            .top(-line / 2.0)
            .left(t.space.s2)
            .max_w_full()
            .px(t.space.s1)
            .bg(self.on.unwrap_or(c.surface_1))
            .text_size(t.text.label.size)
            .line_height(line)
            .font_weight(FontWeight::MEDIUM)
            .text_color(c.text_muted)
            .truncate()
            .child(self.label);
        let frame = div()
            .debug_selector(named(""))
            .relative()
            .w_full()
            .flex()
            .items_center()
            .gap(t.space.s2)
            .px(t.space.s3)
            .text_size(t.text.body.size)
            .line_height(t.text.body.line)
            // The frame looks like the field, so a click beside the text is one on the field. What takes the focus itself has done so by now.
            .on_mouse_down(MouseButton::Left, {
                let choice = self.choice.clone();
                move |_, window, cx| {
                    if !window.default_prevented() {
                        match &choice {
                            Some(choice) => choice.update(cx, |choice, cx| choice.open(window, cx)),
                            None => focus.focus(window, cx),
                        }
                        window.prevent_default();
                    }
                }
            })
            .when_some(self.choice, |d, choice| {
                let field = choice.read(cx).field.clone();
                d.child(canvas(move |bounds, _, _| field.set(bounds), |_, (), _, _| {}).absolute().inset_0())
            });
        let frame = if self.grows {
            frame.py(t.space.s3)
        } else {
            frame.h(t.density.field_height)
        };
        let below = || {
            div()
                .px(t.space.s3)
                .text_size(t.text.label.size)
                .line_height(line)
                .text_color(c.text_muted)
        };
        let also = self.also.map(|text| below().child(sentence(text)));
        let below = match self.wrong {
            Some(wrong) => Some(
                below()
                    .debug_selector(named("-wrong"))
                    .flex()
                    .gap(t.space.s1)
                    .text_color(c.danger)
                    .child(Icon::new(IconName::CircleX).size(px(14.0)).flex_none())
                    .child(sentence(wrong).min_w(px(0.0))),
            ),
            None => self.about.map(|text| below().child(sentence(text))),
        };
        div()
            .w_full()
            // The label reaches over the upper edge by half of its line.
            .pt(if has_label { line / 2.0 } else { px(0.0) })
            .flex()
            .flex_col()
            .gap(t.space.s1)
            .child(
                frame
                    .child(edge)
                    .child(div().flex_1().min_w(px(0.0)).child(self.control))
                    .children(self.end)
                    .children(has_label.then_some(label)),
            )
            .children(also)
            .children(below)
    }
}

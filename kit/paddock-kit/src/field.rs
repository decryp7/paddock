//! A field of a form: its label sits in the notch of its edge and stays there; below it stands what it is about, or what is wrong with it
//! (design guide, "Forms"). The control inside is GPUI Kit's, without an edge of its own.

use crate::theme::Theme;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    ParentElement, RenderOnce, SharedString, Styled, Window, div, px,
};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::{Icon, IconName, IndexPath};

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

impl SearchableListItem for Entry {
    type Value = String;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn display_title(&self) -> Option<AnyElement> {
        let value = self.value.clone();
        let title = div().debug_selector(move || format!("chosen-{value}")).child(self.label.clone());
        Some(title.into_any_element())
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let value = self.value.clone();
        div().debug_selector(move || format!("entry-{value}")).child(self.label.clone())
    }

    fn value(&self) -> &String {
        &self.value
    }
}

/// The state of a list that opens and gives one of its entries. It emits `SelectEvent::Confirm` when the person chose.
pub type Choice = SelectState<SearchableVec<Entry>>;

/// A [`Choice`] of these entries; `now` is the chosen one.
pub fn choice(entries: Vec<Entry>, now: &str, window: &mut Window, cx: &mut Context<Choice>) -> Choice {
    let at = entries.iter().position(|e| e.value == now);
    SelectState::new(SearchableVec::new(entries), at.map(|row| IndexPath::default().row(row)), window, cx)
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
    /// It is as high as its lines.
    grows: bool,
    end: Option<AnyElement>,
    about: Option<SharedString>,
    wrong: Option<SharedString>,
    on: Option<Hsla>,
}

impl Field {
    fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, focus: FocusHandle, control: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            focus,
            control: control.into_any_element(),
            grows: false,
            end: None,
            about: None,
            wrong: None,
            on: None,
        }
    }

    /// A line of text.
    pub fn text(id: impl Into<SharedString>, label: impl Into<SharedString>, state: &Entity<InputState>, cx: &App) -> Self {
        // GPUI Kit's own padding and text size go: the field has those of the design guide.
        Self::new(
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
            ..Self::new(id, label, state.focus_handle(cx), control)
        }
    }

    /// One of a few entries.
    pub fn choice(id: impl Into<SharedString>, label: impl Into<SharedString>, state: &Entity<Choice>, cx: &App) -> Self {
        Self::new(
            id,
            label,
            state.focus_handle(cx),
            Select::new(state).appearance(false).p_0().text_size(Theme::get(cx).text.body.size),
        )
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

    /// The colour of the surface it stands on, when that isn't a card's.
    pub fn on(mut self, surface: Hsla) -> Self {
        self.on = Some(surface);
        self
    }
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
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                if !window.default_prevented() {
                    focus.focus(window, cx);
                    window.prevent_default();
                }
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
        let below = match self.wrong {
            Some(wrong) => Some(
                below()
                    .debug_selector(named("-wrong"))
                    .flex()
                    .gap(t.space.s1)
                    .text_color(c.danger)
                    .child(Icon::new(IconName::CircleX).size(px(14.0)).flex_none())
                    .child(div().min_w(px(0.0)).child(wrong)),
            ),
            None => self.about.map(|text| below().child(text)),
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
            .children(below)
    }
}

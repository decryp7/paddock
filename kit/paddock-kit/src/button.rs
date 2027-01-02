//! The button. `clippy.toml` refuses GPUI Kit's own, so that every page has the one of the design guide (section 8).

use crate::press::{Clicks, Still};
use crate::theme::Theme;
use crate::tip::tip;
use gpui::prelude::FluentBuilder;
use gpui::{
    App, ClickEvent, ElementId, FocusHandle, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, accesskit, div, px, transparent_black,
};
use gpui_kit::base::Button as Plain;
use gpui_kit::component::{Icon, IconName};

/// What a button is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The one main action of a part of the window.
    Main,
    /// Any other action.
    Ordinary,
    /// One that stays in the background, such as "Cancel" or an action in a row.
    Quiet,
    /// One that destroys something, or asks before it does.
    Danger,
    /// The one main action of a question before something is destroyed. Nowhere else.
    Destroy,
}

/// How a button is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// It can be clicked.
    On,
    /// It can be clicked, and it is the chosen one of a few.
    Chosen,
    /// It can't be clicked.
    Off,
}

/// The colours and the weight of a button at rest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Face {
    /// What fills it.
    pub fill: Hsla,
    /// Its text.
    pub text: Hsla,
    /// Its edge of one pixel.
    pub edge: Hsla,
    /// The weight of its text.
    pub weight: FontWeight,
}

impl Face {
    /// The face of the design guide.
    pub fn of(kind: Kind, state: State, t: &Theme) -> Self {
        let (c, none) = (&t.colors, transparent_black());
        let (fill, text, edge) = match kind {
            Kind::Main => (t.accent.fill, t.accent.on_fill, none),
            Kind::Ordinary => (c.surface_2, c.text, c.border_strong),
            Kind::Quiet => (none, c.text_muted, none),
            Kind::Danger => (c.surface_2, c.danger, c.border_strong),
            Kind::Destroy => (c.danger_fill, c.on_danger, none),
        };
        let face = Self {
            fill,
            text,
            edge,
            weight: FontWeight::MEDIUM,
        };
        match (state, kind) {
            (State::On, _) => face,
            (State::Chosen, _) => Self {
                fill: t.accent.tint,
                text: c.text,
                edge: t.accent.text,
                weight: FontWeight::SEMIBOLD,
            },
            // Half of a strong colour would still look like a button that works.
            (State::Off, Kind::Main | Kind::Destroy) => Self {
                fill: none,
                text: c.text_subtle.opacity(0.75),
                edge: c.border_strong,
                ..face
            },
            (State::Off, _) => Self {
                fill: fill.opacity(0.5),
                text: text.opacity(0.5),
                edge: edge.opacity(0.5),
                ..face
            },
        }
    }
}

/// The ring of the focus and its distance from what has it.
const RING: f32 = 2.0;
const RING_GAP: f32 = 2.0;

/// The focus that an element of this name keeps, for a part that gets none from its caller.
pub fn own_focus(id: &ElementId, window: &mut Window, cx: &mut App) -> FocusHandle {
    window.use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle()).read(cx).clone()
}

/// The ring around what has the focus, `outside` its edge (less than nothing: inside), while the person uses the keyboard. The element that
/// takes it is `relative`.
pub fn focus_ring(focus: &FocusHandle, outside: Pixels, window: &Window, cx: &App) -> Option<impl IntoElement + use<>> {
    let t = Theme::get(cx);
    (focus.is_focused(window) && window.last_input_was_keyboard()).then(|| {
        div()
            .debug_selector(|| "focus-ring".into())
            .absolute()
            .top(-outside)
            .right(-outside)
            .bottom(-outside)
            .left(-outside)
            .rounded(t.radius.control + outside.max(px(0.0)))
            .border(px(RING))
            .border_color(t.accent.text)
    })
}

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A button with a text.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    kind: Kind,
    chosen: Option<bool>,
    off: bool,
    wide: bool,
    focus: Option<FocusHandle>,
    on_click: Option<OnClick>,
}

impl Button {
    /// A button. Its label is a verb and what it acts on: "Save changes".
    pub fn new(id: impl Into<ElementId>, kind: Kind, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind,
            chosen: None,
            off: false,
            wide: false,
            focus: None,
            on_click: None,
        }
    }

    /// For one of a few that exclude each other: whether it is the chosen one.
    pub fn chosen(mut self, chosen: bool) -> Self {
        self.chosen = Some(chosen);
        self
    }

    /// Whether it can't be clicked now.
    pub fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }

    /// As wide as its place, with the text at the start, such as a place in a list of them.
    pub fn wide(mut self) -> Self {
        self.wide = true;
        self
    }

    /// A focus of the caller's own.
    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// What a click, Enter or the space bar does.
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = self.focus.unwrap_or_else(|| own_focus(&self.id, window, cx));
        // Outside the button's own edge of one pixel.
        let ring = focus_ring(&focus, px(RING_GAP + RING + 1.0), window, cx);
        let t = Theme::get(cx);
        let c = &t.colors;
        let state = match (self.off, self.chosen) {
            (true, _) => State::Off,
            (false, Some(true)) => State::Chosen,
            (false, _) => State::On,
        };
        let face = Face::of(self.kind, state, t);
        let (hover, pressed) = match (state, self.kind) {
            (State::Chosen, _) => (face.fill, face.fill),
            (_, Kind::Main) => (t.accent.fill_hover, t.accent.fill_hover),
            (_, Kind::Destroy) => [c.danger_fill.blend(c.on_danger.opacity(0.08)); 2].into(),
            (_, Kind::Quiet) => (c.hover, c.pressed),
            _ => (c.surface_2.blend(c.text.opacity(0.07)), c.surface_2.blend(c.pressed)),
        };
        let hover_text = if self.kind == Kind::Quiet { c.text } else { face.text };
        let button = Plain::new(self.id.clone())
            .accessibility_label(self.label.clone())
            .disabled(self.off)
            .flex_none()
            .h(t.density.button_height)
            .px(t.space.s3)
            .rounded(t.radius.control)
            .border_1()
            .border_color(face.edge)
            .bg(face.fill)
            .text_color(face.text)
            .text_size(t.text.body.size)
            .font_weight(face.weight)
            .whitespace_nowrap()
            .hover(|s| s.bg(hover).text_color(hover_text))
            .active(|s| s.bg(pressed))
            .when(self.wide, |b| b.w_full().justify_start())
            .when(self.off, |b| b.cursor_not_allowed())
            .when_some(self.chosen, |b, chosen| b.aria_toggled(accesskit::Toggled::from(chosen)))
            .track_focus(&focus)
            .relative()
            .when_some(self.on_click.filter(|_| !self.off), |b, f| {
                b.clicks_with_edge(px(1.0), format!("{} {:?}", self.label, self.chosen), f)
            })
            .child(self.label)
            .children(ring);
        // Other words during a press, such as "Saving...", don't move the button beside it. A wide one has the width of its place.
        match self.wide {
            true => button.into_any_element(),
            false => Still::new(self.id, button).into_any_element(),
        }
    }
}

/// A small button with an icon, such as one in a title. What it does stands in its tooltip.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: IconName,
    name: SharedString,
    small: bool,
    chosen: bool,
    off: bool,
    on_click: Option<OnClick>,
}

impl IconButton {
    /// `name` says what a click does: "Close panel".
    pub fn new(id: impl Into<ElementId>, icon: IconName, name: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            name: name.into(),
            small: false,
            chosen: false,
            off: false,
            on_click: None,
        }
    }

    /// As big as GPUI Kit's own smallest buttons, for a place beside them.
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    /// Whether what it shows is shown now.
    pub fn chosen(mut self, chosen: bool) -> Self {
        self.chosen = chosen;
        self
    }

    /// Whether it can't be clicked now.
    pub fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }

    /// What a click, Enter or the space bar does.
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = own_focus(&self.id, window, cx);
        let ring = focus_ring(&focus, px(0.0), window, cx);
        let t = Theme::get(cx);
        let (c, name) = (t.colors, self.name);
        let state = match (self.off, self.chosen) {
            (true, _) => State::Off,
            (false, true) => State::Chosen,
            (false, false) => State::On,
        };
        let face = Face::of(Kind::Quiet, state, t);
        Plain::new(self.id)
            .accessibility_label(name.clone())
            .disabled(self.off)
            .flex_none()
            .map(|b| if self.small { b.size_5() } else { b.size(px(24.0)) })
            .rounded(t.radius.control)
            .bg(face.fill)
            .text_color(face.text)
            .when(state == State::On, |b| {
                b.hover(|s| s.bg(c.hover).text_color(c.text)).active(|s| s.bg(c.pressed))
            })
            .when(self.off, |b| b.cursor_not_allowed())
            .track_focus(&focus)
            .relative()
            .when_some(self.on_click.filter(|_| !self.off), |b, f| {
                // A title around it would take the press for the start of a drag.
                b.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .clicks(format!("{name} {}", self.chosen), f)
            })
            .child(Icon::new(self.icon).map(|i| if self.small { i.size_3() } else { i.size(px(16.0)) }))
            .children(ring)
            .tooltip(tip(name))
    }
}

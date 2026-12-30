//! The button. `clippy.toml` refuses GPUI Kit's own, so that every page has the one of the design guide (section 8).

use crate::theme::Theme;
use gpui::prelude::FluentBuilder;
use gpui::{
    App, BoxShadow, ClickEvent, ElementId, FocusHandle, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, accesskit, point, px, transparent_black,
};
use gpui_kit::base::Button as Plain;

/// What a button is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The one main action of a part of the window.
    Main,
    /// Any other action.
    Ordinary,
    /// One that stays in the background, such as "Cancel" or an action in a row.
    Quiet,
    /// One that destroys something.
    Danger,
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
            // Half of an accent would still look like a button that works.
            (State::Off, Kind::Main) => Self {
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

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A button with a text.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    kind: Kind,
    chosen: Option<bool>,
    off: bool,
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
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = Theme::get(cx);
        let (c, ring) = (&t.colors, t.accent.text);
        let state = match (self.off, self.chosen) {
            (true, _) => State::Off,
            (false, Some(true)) => State::Chosen,
            (false, _) => State::On,
        };
        let face = Face::of(self.kind, state, t);
        let (hover, pressed) = match (state, self.kind) {
            (State::Chosen, _) => (face.fill, face.fill),
            (_, Kind::Main) => (t.accent.fill_hover, t.accent.fill_hover),
            (_, Kind::Quiet) => (c.hover, c.pressed),
            _ => (c.surface_2.blend(c.text.opacity(0.07)), c.surface_2.blend(c.pressed)),
        };
        let hover_text = if self.kind == Kind::Quiet { c.text } else { face.text };
        Plain::new(self.id)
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
            .focus_visible(|s| {
                s.border_color(ring).shadow(vec![BoxShadow {
                    color: ring,
                    offset: point(px(0.0), px(0.0)),
                    blur_radius: px(0.0),
                    spread_radius: px(1.0),
                    inset: false,
                }])
            })
            .when(self.off, |b| b.cursor_not_allowed())
            .when_some(self.chosen, |b, chosen| b.aria_toggled(accesskit::Toggled::from(chosen)))
            .when_some(self.focus, |b, focus| b.track_focus(&focus))
            .when_some(self.on_click, |b, f| b.on_click(f))
            .child(self.label)
    }
}

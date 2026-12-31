//! What is on or off: a switch for what holds at once, and a box to tick for one of several choices. `clippy.toml` refuses GPUI Kit's own,
//! because a click belongs to the one that was pressed ([`crate::press::click`]).

use crate::press;
use gpui::prelude::FluentBuilder;
use gpui::{App, ClickEvent, ElementId, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div, px};
use gpui_kit::component::Disableable;
use std::rc::Rc;

type OnChange = Rc<dyn Fn(&bool, &mut Window, &mut App)>;

/// A switch: it holds as soon as it is moved.
pub type Switch = Toggle<false>;
/// A box to tick.
pub type Checkbox = Toggle<true>;

/// A [`Switch`] or a [`Checkbox`].
#[derive(IntoElement)]
pub struct Toggle<const BOX: bool> {
    id: ElementId,
    checked: bool,
    off: bool,
    label: Option<SharedString>,
    name: Option<SharedString>,
    on_change: Option<OnChange>,
}

impl<const BOX: bool> Toggle<BOX> {
    /// One that is off, without words.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            checked: false,
            off: false,
            label: None,
            name: None,
            on_change: None,
        }
    }

    /// Whether it is on.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// The words beside it, which can be clicked too.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// What a screen reader says for one without a label.
    pub fn accessibility_label(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// The person wants it to be on, or off. It shows that once whoever draws it says so.
    pub fn on_change(mut self, f: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

impl<const BOX: bool> Disableable for Toggle<BOX> {
    /// Whether it can't be changed now.
    fn disabled(mut self, off: bool) -> Self {
        self.off = off;
        self
    }
}

impl<const BOX: bool> RenderOnce for Toggle<BOX> {
    #[expect(clippy::disallowed_types, reason = "this is the one place that draws them")]
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        use gpui_kit::component::{checkbox::Checkbox, switch::Switch};
        let to = !self.checked;
        let heard = self.on_change.filter(|_| !self.off).map(|f| {
            let means = format!("{:?} {:?} {}", self.label, self.name, self.checked);
            press::click(means, move |_, window, cx| f(&to, window, cx))
        });
        let (others, ear) = heard.unzip();
        let others = others.map(|f| move |_: &bool, window: &mut Window, cx: &mut App| f(&ClickEvent::default(), window, cx));
        let drawn = if BOX {
            Checkbox::new(self.id.clone())
                .checked(self.checked)
                .disabled(self.off)
                .when_some(self.label, Checkbox::label)
                .when_some(self.name, Checkbox::accessibility_label)
                .when_some(others, |b, f| b.on_change(f))
                .into_any_element()
        } else {
            Switch::new(self.id.clone())
                .checked(self.checked)
                .disabled(self.off)
                .when_some(self.label, Switch::label)
                .when_some(self.name, Switch::accessibility_label)
                .when_some(others, |s, f| s.on_change(f))
                .into_any_element()
        };
        // As large as what can be clicked, however wide its place is. The ear comes last, so it hears the mouse first.
        let inside = gpui::InteractiveElement::id(div(), (self.id, "toggle"))
            .min_w(px(0.0))
            .child(drawn)
            .children(ear);
        div().flex().child(inside)
    }
}

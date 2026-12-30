//! What stands in the place of something that isn't there: it is on its way, there is none, it could not be read, or it is not available now.
//!
//! A [`Reading`] knows what was read last and what became of the newest try, and decides what is seen. An old value stays in sight, with a line
//! that says from when it is and why there is no newer one. [`Instead`] is the text alone, for a list without entries or a page to come.

use gpui::button::{Button, Kind};
use gpui::component::scroll::ScrollableElement;
use gpui::component::{Icon, IconName};
use gpui::number::Region;
use gpui::text::t;
use gpui::theme::Theme;
use gpui::{
    AnyElement, App, ClickEvent, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, accesskit::Role, div, px, relative,
};
use jiff::civil::DateTime;

/// Lines of text are no wider than this.
const WIDTH: Pixels = px(480.0);

/// Why the newest try gave nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// It could not be read, and why.
    Failed(SharedString),
    /// Nobody can give it now, such as when the program that measures is away, and why. No fault of what was asked.
    Away(SharedString),
}

/// What is seen of a [`Reading`].
#[derive(Debug, PartialEq, Eq)]
pub enum Shows<'a, V> {
    /// That it is on its way.
    Waiting,
    /// Why there is nothing.
    Trouble(&'a Trouble),
    /// The value.
    Value(&'a V),
    /// The last value, from when it is, and why there is no newer one.
    Old(&'a V, DateTime, &'a Trouble),
}

/// Something that is read now and then.
#[derive(Debug, Clone)]
pub struct Reading<V> {
    last: Option<(V, DateTime)>,
    trouble: Option<Trouble>,
    asking: bool,
}

impl<V> Default for Reading<V> {
    fn default() -> Self {
        Self {
            last: None,
            trouble: None,
            asking: false,
        }
    }
}

impl<V> Reading<V> {
    /// It is being read. What is seen stays until the answer is there.
    pub fn asks(&mut self) {
        self.asking = true;
    }

    /// It was read at this moment, in the person's time zone.
    pub fn came(&mut self, value: V, at: DateTime) {
        *self = Self {
            last: Some((value, at)),
            trouble: None,
            asking: false,
        };
    }

    /// The newest try gave nothing. The last value stays.
    pub fn troubled(&mut self, why: Trouble) {
        self.trouble = Some(why);
        self.asking = false;
    }

    /// Whether an answer is on its way.
    pub fn is_asking(&self) -> bool {
        self.asking
    }

    /// The last value, also an old one.
    pub fn last(&self) -> Option<&V> {
        self.last.as_ref().map(|(value, _)| value)
    }

    /// What is seen now.
    pub fn shows(&self) -> Shows<'_, V> {
        match (&self.last, &self.trouble) {
            (None, None) => Shows::Waiting,
            (None, Some(why)) => Shows::Trouble(why),
            (Some((value, _)), None) => Shows::Value(value),
            (Some((value, at)), Some(why)) => Shows::Old(value, *at, why),
        }
    }

    /// Draws it: the value with `draw`, and "Try again" with `again` where the newest try gave nothing. `id` names it in the window.
    pub fn draw<E: IntoElement>(
        &self,
        id: &'static str,
        again: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        draw: impl FnOnce(&V) -> E,
        cx: &App,
    ) -> AnyElement {
        let again = Button::new(SharedString::from(format!("{id}-again")), Kind::Ordinary, t("state-again"))
            .off(self.asking)
            .on_click(again);
        let (old, inside) = match self.shows() {
            Shows::Waiting => (None, Instead::waiting(id).into_any_element()),
            Shows::Trouble(why) => (None, Instead::of(id, why).button(again).into_any_element()),
            Shows::Value(value) => (None, draw(value).into_any_element()),
            Shows::Old(value, at, why) => (Some(old(id, at, why, again, cx)), draw(value).into_any_element()),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(Theme::get(cx).space.s2)
            .children(old)
            .child(div().flex_1().min_h(px(0.0)).child(inside))
            .into_any_element()
    }
}

/// Above an old value: from when it is, and why.
fn old(id: &'static str, at: DateTime, why: &Trouble, again: Button, cx: &App) -> impl IntoElement + use<> {
    let theme = Theme::get(cx);
    let (Trouble::Failed(reason) | Trouble::Away(reason)) = why;
    let when = t("state-old").replace("{when}", &Region::get(cx).date_time(at));
    div()
        .id("state-old")
        .debug_selector(move || format!("{id}-old"))
        .role(Role::Status)
        .aria_label(format!("{when} {reason}"))
        .flex()
        .flex_none()
        .items_center()
        .gap(theme.space.s2)
        .p(theme.space.s2)
        .rounded(theme.radius.control)
        .bg(theme.colors.warning_tint)
        .text_size(theme.text.body.size)
        .line_height(theme.text.body.line)
        .child(
            Icon::new(IconName::TriangleAlert)
                .flex_none()
                .size(px(16.0))
                .text_color(theme.colors.warning),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .child(div().child(when))
                .child(div().text_color(theme.colors.text_muted).child(reason.clone())),
        )
        .child(again)
}

/// What an [`Instead`] is about.
enum What {
    Waiting,
    Words {
        icon: Option<(IconName, Tone)>,
        title: SharedString,
        more: SharedString,
    },
}

/// The colour of an icon.
#[derive(Clone, Copy)]
enum Tone {
    Danger,
    Muted,
}

/// A text in the middle of the place where something else would be.
#[derive(IntoElement)]
pub struct Instead {
    id: &'static str,
    what: What,
    button: Option<Button>,
}

impl Instead {
    fn new(id: &'static str, what: What) -> Self {
        Self { id, what, button: None }
    }

    /// It is on its way: a shape in the place of the text.
    pub fn waiting(id: &'static str) -> Self {
        Self::new(id, What::Waiting)
    }

    /// There is none: "No reports yet", and how one comes to be.
    pub fn nothing(id: &'static str, title: impl Into<SharedString>, more: impl Into<SharedString>) -> Self {
        let (title, more) = (title.into(), more.into());
        Self::new(id, What::Words { icon: None, title, more })
    }

    /// Why the newest try gave nothing.
    pub fn of(id: &'static str, why: &Trouble) -> Self {
        match why {
            Trouble::Failed(why) => Self::failed(id, t("state-failed"), why.clone()),
            Trouble::Away(why) => Self::away(id, t("state-away"), why.clone()),
        }
    }

    /// Something went wrong: what, and why.
    pub fn failed(id: &'static str, title: impl Into<SharedString>, why: impl Into<SharedString>) -> Self {
        Self::with(id, IconName::CircleX, Tone::Danger, title.into(), why.into())
    }

    /// It isn't available here or now, and why.
    pub fn away(id: &'static str, title: impl Into<SharedString>, why: impl Into<SharedString>) -> Self {
        Self::with(id, IconName::Info, Tone::Muted, title.into(), why.into())
    }

    fn with(id: &'static str, icon: IconName, tone: Tone, title: SharedString, more: SharedString) -> Self {
        let icon = Some((icon, tone));
        Self::new(id, What::Words { icon, title, more })
    }

    /// What the person can do about it.
    pub fn button(mut self, button: impl Into<Option<Button>>) -> Self {
        self.button = button.into();
        self
    }
}

impl RenderOnce for Instead {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (theme, id) = (*Theme::get(cx), self.id);
        let c = theme.colors;
        let (label, inside) = match self.what {
            What::Waiting => {
                let bar = |width: f32| {
                    div()
                        .h(theme.text.body.size)
                        .w(relative(width))
                        .rounded(theme.radius.control)
                        .bg(c.skeleton_raised)
                };
                let shape = div()
                    .debug_selector(move || format!("{id}-waiting"))
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(theme.space.s3)
                    .children([0.4, 0.9, 0.7].map(bar));
                (t("state-waiting"), shape)
            }
            What::Words { icon, title, more } => {
                let said = format!("{title}. {more}").into();
                let icon = icon.map(|(icon, tone)| {
                    let color = match tone {
                        Tone::Danger => c.danger,
                        Tone::Muted => c.text_muted,
                    };
                    Icon::new(icon).size(px(20.0)).text_color(color)
                });
                // The margins let a text stand in the middle, and begin at the top when there is too much of it.
                let words = div()
                    .m_auto()
                    .max_w(WIDTH)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(theme.space.s2)
                    .text_center()
                    .children(icon)
                    .child(div().w_full().child(title))
                    .child(div().w_full().text_color(c.text_muted).child(more))
                    .children(self.button);
                (said, words)
            }
        };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .role(Role::Status)
            .aria_label(label)
            .size_full()
            .text_size(theme.text.body.size)
            .line_height(theme.text.body.line)
            .child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .p(theme.space.s4)
                    .overflow_y_scrollbar()
                    .child(inside),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    #[test]
    fn what_is_seen_follows_from_the_last_value_and_the_newest_try() {
        let at = date(2026, 12, 30).at(14, 28, 0, 0);
        let (failed, away) = (Trouble::Failed("no answer".into()), Trouble::Away("it is off".into()));
        let mut reading = Reading::default();
        assert_eq!(reading.shows(), Shows::Waiting, "nothing was asked yet, and nothing is claimed");
        reading.asks();
        assert_eq!(reading.shows(), Shows::Waiting);
        reading.troubled(failed.clone());
        assert_eq!(reading.shows(), Shows::Trouble(&failed));
        reading.asks();
        assert_eq!(
            reading.shows(),
            Shows::Trouble(&failed),
            "the reason stays until there is an answer"
        );
        assert!(reading.is_asking());
        reading.came(1, at);
        assert_eq!((reading.shows(), reading.is_asking()), (Shows::Value(&1), false));
        reading.asks();
        assert_eq!(reading.shows(), Shows::Value(&1), "a value that is read again doesn't go away");
        reading.troubled(away.clone());
        assert_eq!((reading.shows(), reading.is_asking()), (Shows::Old(&1, at, &away), false));
        reading.troubled(failed.clone());
        assert_eq!(reading.shows(), Shows::Old(&1, at, &failed), "the time is that of the value");
        assert_eq!(reading.last(), Some(&1));
        reading.came(2, at);
        assert_eq!(reading.shows(), Shows::Value(&2));
    }
}

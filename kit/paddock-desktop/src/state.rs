//! What stands in the place of something that isn't there: it is on its way, there is none, it could not be read, or it is not available now.
//!
//! A [`Reading`] knows what was read last and what became of the newest try, and decides what is seen. An old value stays in sight, with a line
//! that says from when it is and why there is no newer one. [`Instead`] is the text alone, for a list without entries or a page to come.

use gpui::button::{Button, Kind};
use gpui::component::scroll::ScrollableElement;
use gpui::component::{Icon, IconName};
use gpui::number::Region;
use gpui::press::Still;
use gpui::select::selectable;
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
    /// This computer doesn't have it, such as a battery, and why. Trying again doesn't help, so nobody is asked to.
    Never(SharedString),
}

impl Trouble {
    fn reason(&self) -> &SharedString {
        let (Self::Failed(why) | Self::Away(why) | Self::Never(why)) = self;
        why
    }
}

/// What is seen of a [`Reading`].
#[derive(Debug, PartialEq, Eq)]
pub enum Shows<'a, V> {
    /// Nothing at all, because nobody has asked yet.
    Unasked,
    /// That it is on its way.
    Waiting,
    /// Why there is nothing.
    Trouble(&'a Trouble),
    /// The value.
    Value(&'a V),
    /// The last value and from when it is, while a newer one is read.
    Again(&'a V, DateTime),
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
    /// It is being read. What is seen stays until the answer is there, and words say that one is on its way.
    /// A page calls it when it opens, also when it only waits for the first number, and then for a read that takes a while: numbers that
    /// come by themselves each second need only [`Reading::came`].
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
            (None, None) if self.asking => Shows::Waiting,
            (None, None) => Shows::Unasked,
            (None, Some(why)) => Shows::Trouble(why),
            (Some((value, at)), None) if self.asking => Shows::Again(value, *at),
            (Some((value, _)), None) => Shows::Value(value),
            (Some((value, at)), Some(why)) => Shows::Old(value, *at, why),
        }
    }

    /// Draws it: the value with `draw`, and "Try again" with `again` where the newest try gave nothing. `help` is
    /// one more button for that case, such as one that opens the settings of the system. `id` names it in the window.
    pub fn draw<E: IntoElement>(
        &self,
        id: &'static str,
        again: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        help: Option<Button>,
        draw: impl FnOnce(&V) -> E,
        cx: &App,
    ) -> AnyElement {
        let buttons = |why: &Trouble| {
            let text = if self.asking { t("state-waiting") } else { t("state-again") };
            let button = Button::new(SharedString::from(format!("{id}-again")), Kind::Ordinary, text);
            let button = (!matches!(why, Trouble::Never(_))).then(|| button.off(self.asking).on_click(again));
            button.into_iter().chain(help).collect::<Vec<_>>()
        };
        let (above, below, inside) = match self.shows() {
            Shows::Unasked => (None, None, div().into_any_element()),
            Shows::Waiting => (None, None, Instead::waiting(id).into_any_element()),
            Shows::Trouble(why) => (
                None,
                None,
                Instead {
                    buttons: buttons(why),
                    ..Instead::of(id, why)
                }
                .into_any_element(),
            ),
            Shows::Value(value) => (None, None, draw(value).into_any_element()),
            Shows::Again(value, at) => (None, Some(age(id, at, None, Vec::new(), cx)), draw(value).into_any_element()),
            Shows::Old(value, at, why) => (Some(age(id, at, Some(why), buttons(why), cx)), None, draw(value).into_any_element()),
        };
        let apart = Theme::get(cx).space.s2;
        // Always there, also when it is empty: a line that comes while a button is down has no room until the release.
        let line = div().flex_none().children(above.map(|above| div().pb(apart).child(above)));
        let whole = div()
            .size_full()
            .flex()
            .flex_col()
            .child(Still::new(format!("{id}-line"), line))
            .child(div().flex_1().min_h(px(0.0)).child(inside))
            .children(below.map(|below| div().flex_none().pt(apart).child(below)));
        Still::new(format!("{id}-block"), whole).into_any_element()
    }
}

/// Beside a value that isn't the newest: from when it is, and why, or that a newer one is read. The second stands below the value, because
/// it comes and goes within milliseconds when a page opens: above, it would push the value down and up again, and a click in between would
/// hit nothing.
fn age(id: &'static str, at: DateTime, why: Option<&Trouble>, buttons: Vec<Button>, cx: &App) -> impl IntoElement + use<> {
    let theme = Theme::get(cx);
    let c = theme.colors;
    let (text, icon, color, back) = match why {
        Some(_) => (t("state-old"), IconName::TriangleAlert, c.warning, c.warning_tint),
        None => (t("state-newer"), IconName::RefreshCw, c.text_muted, c.surface_2),
    };
    let when = SharedString::from(text.replace("{when}", &Region::get(cx).date_time(at)));
    let reason = why.map(Trouble::reason).cloned();
    let said = [Some(when.clone()), reason.clone()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    let line = theme.text.body.line;
    // A long reason scrolls, so that the value below it stays in sight. Half a line says that there is more.
    let reason = reason.map(|reason| {
        let text = div()
            .debug_selector(move || format!("{id}-reason-text"))
            .child(selectable(id, reason));
        div()
            .debug_selector(move || format!("{id}-reason"))
            .text_color(c.text_muted)
            .child(div().max_h(line * 3.5).overflow_y_scrollbar().child(text))
    });
    let words = div().flex_1().min_w(px(200.0)).child(div().child(when)).children(reason);
    div()
        .id(SharedString::from(format!("{id}-above")))
        .debug_selector(move || format!("{id}-above"))
        .role(Role::Status)
        .aria_label(said)
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(theme.space.s2)
        .p(theme.space.s2)
        .rounded(theme.radius.control)
        .bg(back)
        .text_size(theme.text.body.size)
        .line_height(line)
        .child(Icon::new(icon).flex_none().size(px(16.0)).text_color(color))
        .child(words)
        .children(buttons)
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
    buttons: Vec<Button>,
}

impl Instead {
    fn new(id: &'static str, what: What) -> Self {
        Self {
            id,
            what,
            buttons: Vec::new(),
        }
    }

    /// It is on its way: the words, and a shape in the place of the text.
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
            Trouble::Never(why) => Self::away(id, t("state-never"), why.clone()),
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

    /// One more thing that the person can do about it.
    pub fn button(mut self, button: impl Into<Option<Button>>) -> Self {
        self.buttons.extend(button.into());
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
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(theme.space.s3)
                    .child(
                        div()
                            .debug_selector(move || format!("{id}-waiting"))
                            .text_color(c.text_muted)
                            .child(t("state-waiting")),
                    )
                    .children([0.9, 0.7].map(bar));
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
                // A person who asks for help can send the reason.
                let more = match &icon {
                    Some(_) => selectable(id, more).into_any_element(),
                    None => more.into_any_element(),
                };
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
                    .child(
                        div().w_full().child(title).child(
                            div()
                                .debug_selector(move || format!("{id}-reason-text"))
                                .text_color(c.text_muted)
                                .child(more),
                        ),
                    )
                    .children(
                        (!self.buttons.is_empty())
                            .then(|| div().flex().flex_wrap().justify_center().gap(theme.space.s2).children(self.buttons)),
                    );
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
        assert_eq!(reading.shows(), Shows::Unasked, "nobody has asked, and nothing is claimed");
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
        assert_eq!(
            reading.shows(),
            Shows::Again(&1, at),
            "a value that is read again stays, and is no new one"
        );
        reading.troubled(away.clone());
        assert_eq!((reading.shows(), reading.is_asking()), (Shows::Old(&1, at, &away), false));
        reading.troubled(failed.clone());
        assert_eq!(reading.shows(), Shows::Old(&1, at, &failed), "the time is that of the value");
        assert_eq!(reading.last(), Some(&1));
        reading.came(2, at);
        assert_eq!(reading.shows(), Shows::Value(&2));
    }
}

//! A button over a list that opens the choices for it, each with a box to tick: the list shows those that are ticked, or all when none is.

use crate::above::Above;
use gpui::button::{Button, Kind};
use gpui::component::{Icon, IconName};
use gpui::theme::Theme;
use gpui::toggle::Checkbox;
use gpui::{
    App, Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use std::collections::BTreeSet;

/// One choice: what it stands for, its words, and how many the list has of it.
pub(crate) struct Offer {
    pub value: SharedString,
    pub words: SharedString,
    pub count: usize,
}

/// What the person chose.
pub(crate) struct Pick {
    id: &'static str,
    chosen: BTreeSet<SharedString>,
    above: Above,
}

impl Pick {
    pub fn new(id: &'static str, cx: &App) -> Self {
        Self {
            id,
            chosen: BTreeSet::new(),
            above: Above::below(id, cx),
        }
    }

    /// Whether the list shows what stands for this.
    pub fn has(&self, value: &str) -> bool {
        self.is_empty() || self.chosen.contains(value)
    }

    /// Whether nothing is chosen, so that the list shows all.
    pub fn is_empty(&self) -> bool {
        self.chosen.is_empty()
    }

    /// The same question, for whoever asks later.
    pub fn filter(&self) -> impl Fn(&str) -> bool + 'static {
        let chosen = self.chosen.clone();
        move |value| chosen.is_empty() || chosen.contains(value)
    }

    /// All again.
    pub fn clear(&mut self) {
        self.chosen.clear();
    }

    fn turn(&mut self, value: &SharedString) {
        if !self.chosen.remove(value) {
            self.chosen.insert(value.clone());
        }
    }

    /// The button, and the choices when it is open. It says `all` while nothing is chosen. `mine` finds this in the view.
    pub fn draw<V: 'static>(
        &self,
        all: SharedString,
        offers: &[Offer],
        mine: fn(&mut V) -> &mut Self,
        above: fn(&mut V) -> &mut Above,
        window: &Window,
        cx: &Context<V>,
    ) -> impl IntoElement + use<V> {
        let theme = *Theme::get(cx);
        let chosen: Vec<&str> = self
            .chosen
            .iter()
            .map(|value| {
                offers
                    .iter()
                    .find(|o| o.value == *value)
                    .map_or(value.as_ref(), |o| o.words.as_ref())
            })
            .collect();
        let says = if chosen.is_empty() { all.clone() } else { chosen.join(", ").into() };
        let shown = says.to_string();
        let face = div()
            .flex()
            .items_center()
            .gap(theme.space.s2)
            .child(div().debug_selector(move || shown).max_w(px(200.0)).truncate().child(says.clone()))
            .child(Icon::new(IconName::ChevronDown).size(px(14.0)));
        let boxes = offers.iter().map(|offer| {
            let (value, id) = (offer.value.clone(), self.id);
            let words = format!("{} ({})", offer.words, offer.count);
            let ticks = Checkbox::new(SharedString::from(format!("{id}-{value}"))).label(words);
            let ticks = ticks.checked(self.chosen.contains(&offer.value)).on_change(cx.listener({
                let value = value.clone();
                move |view, _, _, cx| {
                    mine(view).turn(&value);
                    cx.notify();
                }
            }));
            div().flex_none().debug_selector(move || format!("{id}-{value}")).child(ticks)
        });
        let none = Button::new(SharedString::from(format!("{}-all", self.id)), Kind::Quiet, all);
        let none = none.off(self.chosen.is_empty()).on_click(cx.listener(move |view, _, _, cx| {
            mine(view).clear();
            cx.notify();
        }));
        let inside = self.above.is_open().then(|| {
            // A low window has no room for all of them. The way back to all stands outside of what scrolls.
            let rows = div().id("rows").flex().flex_col().flex_1().min_h(px(0.0)).overflow_y_scroll();
            let rows = rows.gap(theme.space.s2).children(boxes);
            let column = div().flex().flex_col().min_h(px(0.0)).gap(theme.space.s2).child(rows);
            column
                .child(div().flex().flex_none().ml(-theme.space.s3).child(none))
                .into_any_element()
        });
        self.above.draw(face, says, inside, above, window, cx)
    }

    /// Where its panel stands, for [`Pick::draw`].
    pub fn above(&mut self) -> &mut Above {
        &mut self.above
    }
}

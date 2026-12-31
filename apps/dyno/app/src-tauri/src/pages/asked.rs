//! A question whose words change with what the person chose: its newest answer, and whether one is on its way. For a question that stays the
//! same there is [`Live::asked`].

use crate::data::{self, Answer, Asker, Live, Outcome, Shows, Standing};
use dyno_core::protocol::{Reply, Request};
use gpui::{div, px, AnyElement, App, ClickEvent, Context, IntoElement, ParentElement, Pixels, Styled, Task, Window};

/// An answer of the agent, for as long as the page is there.
pub(crate) struct Asked<T> {
    live: Live<T>,
    /// A new question ends the one before it, so an old answer never replaces a newer one.
    question: Option<Task<()>>,
    waiting: bool,
}

impl<T> Default for Asked<T> {
    fn default() -> Self {
        Self {
            live: Live::default(),
            question: None,
            waiting: false,
        }
    }
}

impl<T: Send + 'static> Asked<T> {
    /// The next answer is one that the person waits for: the page says that it is on its way.
    pub fn waits(&mut self) -> &mut Self {
        self.live.asks();
        self
    }

    /// Asks. `place` is where the page keeps this, and `then` hears that an answer or an error came.
    pub fn ask<V: 'static>(
        &mut self,
        asker: &Asker,
        (request, read): (Request, fn(Reply) -> Option<T>),
        place: fn(&mut V) -> &mut Self,
        then: impl FnOnce(&mut V, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) {
        let answer = asker.ask(request, read, cx);
        self.waiting = true;
        self.question = Some(cx.spawn(async move |page, cx| {
            let answer = answer.await;
            // A page that was left needs no answer.
            gpui::if_there(page.update(cx, |page, cx| {
                place(page).came(answer);
                then(page, cx);
                cx.notify();
            }));
        }));
        cx.notify();
    }

    fn came(&mut self, answer: Answer<T>) {
        self.waiting = false;
        self.live.came(answer);
    }

    /// The person changed the value: `change` puts in what they got. False when that didn't work, or nothing is there to change.
    pub fn takes<U>(&mut self, outcome: Outcome<U>, change: impl FnOnce(&mut T, U)) -> bool {
        self.live.takes(outcome, change).is_some()
    }

    /// The question is another one now: what was there doesn't answer it.
    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// Whether an answer is on its way. What asks again and again waits for it, so that a slow agent answers at all.
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// The last answer, however old. Only for what is drawn inside of [`Asked::draw`] or [`Asked::fill`], which say how old it is.
    pub fn last(&self) -> Option<&T> {
        seen(self.live.shows(&Standing::default()))
    }

    /// The answer, when it is what the agent knows now.
    pub fn now(&self, cx: &App) -> Option<&T> {
        self.live.current(&data::standing(cx)).ok()
    }

    /// Whether the last answer is one, and not an error.
    pub fn is_good(&self, cx: &App) -> bool {
        matches!(self.live.shows(&data::standing(cx)), Shows::Now(_) | Shows::Renews(..))
    }

    /// Why there is no answer, in words. None while there is one, or while nobody knows yet.
    pub fn why_not(&self, cx: &App) -> Option<String> {
        let standing = data::standing(cx);
        match self.live.shows(&standing) {
            Shows::Unknown(_) => self.live.current(&standing).err().map(|why| why.to_string()),
            _ => None,
        }
    }

    /// The answer as `draw` draws it, in all the room there is.
    pub fn fill<E: IntoElement>(
        &self,
        id: &'static str,
        again: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        draw: impl FnOnce(&T) -> E,
        cx: &App,
    ) -> AnyElement {
        let again = move |event: &ClickEvent, window: &mut Window, cx: &mut App| {
            // Nobody answers a question without a connection.
            if data::standing(cx).away().is_some() {
                data::again(cx);
            } else {
                again(event, window, cx);
            }
        };
        self.live.draw_or(id, again, draw, cx)
    }

    /// The answer as `draw` draws it. What stands in its place is `high`.
    pub fn draw<E: IntoElement>(
        &self,
        id: &'static str,
        high: Pixels,
        again: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        draw: impl FnOnce(&T) -> E,
        cx: &App,
    ) -> AnyElement {
        in_place(&self.live, high, self.fill(id, again, draw, cx))
    }
}

fn seen<V>(shows: Shows<V>) -> Option<V> {
    match shows {
        Shows::Now(v) | Shows::Renews(v, _) | Shows::Old(v, ..) => Some(v),
        Shows::Unasked | Shows::Waiting | Shows::Unknown(_) => None,
    }
}

/// The last value, however old. Only for what is drawn inside of [`Live::draw`], which says how old it is.
pub(crate) fn last<T>(live: &Live<T>) -> Option<&T> {
    seen(live.shows(&Standing::default()))
}

/// `drawn` as high as its value, or `high` as long as something stands in the place of the value.
pub(crate) fn in_place<T>(live: &Live<T>, high: Pixels, drawn: AnyElement) -> AnyElement {
    let body = div().flex_none().w_full().min_h(px(0.0)).child(drawn);
    let body = if last(live).is_some() { body } else { body.h(high) };
    body.into_any_element()
}

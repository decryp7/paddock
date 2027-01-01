//! What the page asks the agent.

use super::view::HITS;
use crate::data::{all, standing, All, Answer, Asker, Counts, From, How, Live, Question, Shows};
use dyno_core::counters::{CounterHit, CounterObject, CounterObjectList};
use dyno_core::protocol::{Reply, Request};
use dyno_core::read_at::ReadAt;
use dyno_core::settings::Settings;
use gpui::number::Region;
use gpui::{Context, Task};
use std::time::Duration;

/// The objects of the system. After its start the agent answers with the list it saved, and reads the new one.
#[derive(Clone, PartialEq)]
pub(super) struct Objects;

impl Question for Objects {
    type Answer = ReadAt<CounterObjectList>;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<ReadAt<CounterObjectList>> {
        let read = |reply| match reply {
            Reply::CounterObjects(x) => Some(*x),
            _ => None,
        };
        How::Ask(Request::CounterObjects, read)
    }

    fn words(&self, _: &Region) -> String {
        "this computer".into()
    }

    fn from(list: &ReadAt<CounterObjectList>) -> From {
        From::of(list)
    }
}

/// The counters and instances of one object.
#[derive(Clone, PartialEq)]
pub(super) struct Inside {
    pub name: String,
}

impl Question for Inside {
    type Answer = ReadAt<CounterObject>;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<ReadAt<CounterObject>> {
        let read = |reply| match reply {
            Reply::CounterObject(x) => Some(*x),
            _ => None,
        };
        How::Ask(Request::CounterObject { name: self.name.clone() }, read)
    }

    fn words(&self, _: &Region) -> String {
        self.name.clone()
    }

    fn from(object: &ReadAt<CounterObject>) -> From {
        From::of(object)
    }
}

/// The counters whose names have these words.
#[derive(Clone, PartialEq)]
pub(super) struct Found {
    pub words: String,
}

impl Question for Found {
    type Answer = ReadAt<Vec<CounterHit>>;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<ReadAt<Vec<CounterHit>>> {
        let read = |reply| match reply {
            Reply::CounterHits(x) => Some(x),
            _ => None,
        };
        let query = self.words.clone();
        How::Ask(Request::CounterSearch { query, limit: HITS }, read)
    }

    fn words(&self, _: &Region) -> String {
        format!("“{}”", self.words)
    }

    fn from(hits: &ReadAt<Vec<CounterHit>>) -> From {
        From::of(hits)
    }
}

/// The settings are read again so often, because another window can change them.
pub(super) const SETTINGS: Duration = Duration::from_secs(10);

/// The settings, for the pins and the sets.
#[derive(Clone, PartialEq)]
pub(super) struct Saved;

impl Question for Saved {
    type Answer = Settings;
    const COUNTS: Counts = Counts::each(SETTINGS);

    fn how(&self) -> How<Settings> {
        let read = |reply| match reply {
            Reply::Settings(x) => Some(*x),
            _ => None,
        };
        How::Ask(Request::Settings, read)
    }

    fn words(&self, _: &Region) -> String {
        "this computer".into()
    }

    fn from(_: &Settings) -> From {
        From::Asked
    }
}

/// What is read of the charted counters every few seconds. It is no [`Question`]: one counter more would be another one, and what was read of
/// the others would be called an earlier result.
pub(super) struct Polled<T> {
    live: Live<T>,
    /// A new question ends the one before it, so an old answer never replaces a newer one.
    waits: Option<Task<()>>,
}

impl<T: Send + 'static> Polled<T> {
    pub fn each(often: Duration) -> Self {
        Self {
            live: Live::counting(Counts::each(often)),
            waits: None,
        }
    }

    /// Asks. `place` is where the page keeps this, and `then` hears that an answer or an error came. `waits`: the person waits for it, so the
    /// page says that it is on its way, unless what is there is still so.
    pub fn ask<V: 'static>(
        &mut self,
        waits: bool,
        asker: &Asker,
        (request, read): (Request, fn(Reply) -> Option<T>),
        place: fn(&mut V) -> &mut Self,
        then: impl FnOnce(&mut V, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) {
        if waits && !matches!(self.value().shows(&standing(cx)), Shows::Now(_)) {
            self.live.asks();
        } else {
            self.live.asks_quietly();
        }
        let answer = asker.ask(request, read, cx);
        self.waits = Some(cx.spawn(async move |page, cx| {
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
        self.waits = None;
        self.live.came(answer);
    }

    /// Whether an answer is on its way. What asks again and again waits for it, so that a slow agent answers at all.
    pub fn is_asking(&self) -> bool {
        self.waits.is_some()
    }

    pub fn forgets(&mut self) {
        self.waits = None;
        self.live.forgets();
    }

    pub fn value(&self) -> All<&Live<T>> {
        all(&self.live)
    }

    /// The last value, however old. Only for a model's decision, as [`Live::last_known`].
    pub fn last_known(&self) -> Option<&T> {
        self.live.last_known()
    }
}

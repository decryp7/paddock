//! Which messages stand in the windows now, and for how long. No clock and no window: it is told the time and who holds a message.

use gpui::{SharedString, WindowId};
use paddock_health::notify::centre::NoticeId;
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// The most messages that stand in a window at once: the newest ones.
const MOST: usize = 3;
/// How long a message stays that goes by itself.
const STAYS: Duration = Duration::from_secs(5);

/// What keeps a message from going while the person reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Holds {
    /// The pointer is on it in this window.
    Pointer(WindowId),
    /// The focus is in it in this window.
    Focus(WindowId),
}

impl Holds {
    fn window(self) -> WindowId {
        match self {
            Self::Pointer(window) | Self::Focus(window) => window,
        }
    }
}

/// A message in the windows.
#[derive(Debug)]
pub struct Shown {
    pub id: NoticeId,
    /// Whether its whole text shows.
    pub whole: bool,
    /// Why its last button did nothing.
    pub failed: Option<SharedString>,
    /// It goes by itself.
    goes: bool,
    /// When it goes; `None` while somebody reads it or newer ones cover it.
    until: Option<Instant>,
    holds: HashSet<Holds>,
}

/// The messages in the windows, oldest first.
#[derive(Debug, Default)]
pub struct Showing(Vec<Shown>);

impl Showing {
    /// Shows a message as the newest one. One that stands there already starts over, and whoever reads it still holds it.
    pub fn show(&mut self, id: NoticeId, goes: bool) {
        let holds = self.close(id).map(|s| s.holds).unwrap_or_default();
        self.0.push(Shown {
            id,
            whole: false,
            failed: None,
            goes,
            until: None,
            holds,
        });
    }

    /// Its button did nothing, and `why` stays until the person closes it.
    pub fn fail(&mut self, id: NoticeId, why: SharedString) {
        if self.get(id).is_none() {
            self.show(id, false);
        }
        if let Some(shown) = self.get(id) {
            shown.goes = false;
            shown.failed = Some(why);
        }
    }

    /// Takes a message away.
    pub fn close(&mut self, id: NoticeId) -> Option<Shown> {
        let place = self.0.iter().position(|s| s.id == id)?;
        Some(self.0.remove(place))
    }

    /// The message, to change how it shows.
    pub fn get(&mut self, id: NoticeId) -> Option<&mut Shown> {
        self.0.iter_mut().find(|s| s.id == id)
    }

    /// Somebody begins or ends to read a message.
    pub fn hold(&mut self, id: NoticeId, who: Holds, on: bool) {
        if let Some(shown) = self.get(id) {
            if on {
                shown.holds.insert(who);
            } else {
                shown.holds.remove(&who);
            }
        }
    }

    /// Whether this holds the message now.
    pub fn is_held(&self, id: NoticeId, by: Holds) -> bool {
        self.0.iter().any(|s| s.id == id && s.holds.contains(&by))
    }

    /// Lets go of what windows held that are closed, and of messages that are gone.
    pub fn keep(&mut self, window: impl Fn(WindowId) -> bool, message: impl Fn(NoticeId) -> bool) {
        self.0.retain(|s| message(s.id));
        for shown in &mut self.0 {
            shown.holds.retain(|h| window(h.window()));
        }
    }

    /// Takes away the messages whose time is over, and says when the next one goes. The time of a message runs only while it is seen and
    /// nobody reads it, and then from its start.
    pub fn settle(&mut self, now: Instant) -> Option<Instant> {
        loop {
            let covered = self.covered();
            for (place, shown) in self.0.iter_mut().enumerate() {
                if shown.goes && place >= covered && shown.holds.is_empty() {
                    shown.until.get_or_insert(now + STAYS);
                } else {
                    shown.until = None;
                }
            }
            let before = self.0.len();
            self.0.retain(|s| s.until.is_none_or(|until| until > now));
            // One that was covered may be seen now, and its time begins.
            if self.0.len() == before {
                return self.0.iter().filter_map(|s| s.until).min();
            }
        }
    }

    /// The messages that are seen, oldest first.
    pub fn seen(&self) -> &[Shown] {
        &self.0[self.covered()..]
    }

    /// How many older ones wait behind them.
    pub fn covered(&self) -> usize {
        self.0.len().saturating_sub(MOST)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(showing: &Showing) -> Vec<u64> {
        showing.seen().iter().map(|s| s.id.0).collect()
    }

    fn after(start: Instant, millis: u64) -> Instant {
        start + Duration::from_millis(millis)
    }

    #[test]
    fn the_newest_are_seen_and_the_time_of_the_others_waits() {
        let (start, mut showing) = (Instant::now(), Showing::default());
        assert_eq!(showing.settle(start), None);
        for id in 1..=5 {
            showing.show(NoticeId(id), true);
        }
        assert_eq!(showing.settle(start), Some(after(start, 5000)));
        assert_eq!((seen(&showing), showing.covered()), (vec![3, 4, 5], 2));
        showing.settle(after(start, 4999));
        assert_eq!(seen(&showing), [3, 4, 5]);
        // The others were never seen until now, so each still has its whole time.
        assert_eq!(showing.settle(after(start, 5000)), Some(after(start, 10_000)));
        assert_eq!((seen(&showing), showing.covered()), (vec![1, 2], 0));
        assert_eq!(showing.settle(after(start, 10_000)), None);
        assert!(showing.seen().is_empty());
    }

    #[test]
    fn one_that_stays_is_covered_and_comes_back() {
        let (start, mut showing) = (Instant::now(), Showing::default());
        showing.show(NoticeId(1), false);
        for id in 2..=4 {
            showing.show(NoticeId(id), true);
        }
        showing.settle(start);
        assert_eq!(seen(&showing), [2, 3, 4]);
        assert_eq!(showing.settle(after(start, 5000)), None);
        assert_eq!(seen(&showing), [1]);
    }

    #[test]
    fn who_reads_a_message_holds_it_until_all_have_left() {
        let (start, mut showing) = (Instant::now(), Showing::default());
        let (one, other) = (WindowId::from(1), WindowId::from(2));
        let id = NoticeId(1);
        showing.show(id, true);
        showing.settle(start);
        for who in [Holds::Pointer(one), Holds::Focus(one), Holds::Pointer(other)] {
            showing.hold(id, who, true);
        }
        assert_eq!(showing.settle(after(start, 4000)), None);
        showing.hold(id, Holds::Pointer(one), false);
        showing.hold(id, Holds::Focus(one), false);
        assert_eq!(showing.settle(after(start, 60_000)), None);
        // Posted again it is still being read.
        showing.show(id, true);
        assert_eq!(showing.settle(after(start, 60_000)), None);
        assert!(showing.is_held(id, Holds::Pointer(other)));
        // The other window closed. The time begins again.
        showing.keep(|window| window == one, |_| true);
        assert_eq!(showing.settle(after(start, 60_000)), Some(after(start, 65_000)));
        // The message itself is gone.
        showing.keep(|_| true, |_| false);
        assert!(showing.seen().is_empty());
    }

    #[test]
    fn a_message_that_comes_again_starts_over_as_the_newest() {
        let (start, mut showing) = (Instant::now(), Showing::default());
        for id in [1, 2] {
            showing.show(NoticeId(id), true);
        }
        showing.settle(start);
        let shown = showing.get(NoticeId(1)).map(|s| {
            s.failed = Some("no".into());
            s.whole = true;
        });
        assert!(shown.is_some());
        showing.show(NoticeId(1), true);
        assert_eq!(showing.settle(after(start, 3000)), Some(after(start, 5000)));
        assert_eq!(seen(&showing), [2, 1]);
        assert!(!showing.seen()[1].whole && showing.seen()[1].failed.is_none());
        assert_eq!(showing.settle(after(start, 5000)), Some(after(start, 8000)));
        assert_eq!(seen(&showing), [1]);
    }
}

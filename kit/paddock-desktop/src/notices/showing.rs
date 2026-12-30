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
    /// It is one of those that stand in the windows; the others wait behind them.
    in_front: bool,
    /// When it goes; `None` while somebody reads it, newer ones cover it or nobody looks.
    until: Option<Instant>,
    holds: HashSet<Holds>,
}

/// The messages in the windows, oldest first. The newest stands on top, so what comes or goes above a message doesn't move it.
#[derive(Debug, Default)]
pub struct Showing {
    all: Vec<Shown>,
    /// Errors that went unread because there were too many messages, since the windows were empty last.
    pub lost: usize,
}

impl Showing {
    /// Shows a message as the newest one. One that stands there already starts over. While somebody reads it, or one above it, it stays in
    /// its place, and as open as it is.
    pub fn show(&mut self, id: NoticeId, goes: bool) {
        let place = self.all.iter().position(|s| s.id == id);
        if let Some(shown) = place.filter(|p| *p < self.fixed()).map(|p| &mut self.all[p]) {
            shown.failed = None;
            shown.goes = goes;
            shown.until = None;
            return;
        }
        self.close(id);
        self.all.push(Shown {
            id,
            whole: false,
            failed: None,
            goes,
            in_front: false,
            until: None,
            holds: HashSet::new(),
        });
    }

    /// So many of the oldest must not move: up to the newest one that somebody reads.
    fn fixed(&self) -> usize {
        self.all.iter().rposition(|s| !s.holds.is_empty()).map_or(0, |p| p + 1)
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
        let place = self.all.iter().position(|s| s.id == id)?;
        Some(self.all.remove(place))
    }

    /// The message, to change how it shows.
    pub fn get(&mut self, id: NoticeId) -> Option<&mut Shown> {
        self.all.iter_mut().find(|s| s.id == id)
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

    /// Whether this one holds the message now.
    pub fn holds(&self, id: NoticeId, by: Holds) -> bool {
        self.all.iter().any(|s| s.id == id && s.holds.contains(&by))
    }

    /// Lets go of what windows held that are closed, and of messages that are gone.
    pub fn keep(&mut self, window: impl Fn(WindowId) -> bool, message: impl Fn(NoticeId) -> bool) {
        self.all.retain(|s| message(s.id));
        for shown in &mut self.all {
            shown.holds.retain(|h| window(h.window()));
        }
    }

    /// Takes away the messages whose time is over, and says which went and when the next one goes. The time of a message runs only while it
    /// can be seen, somebody `looks` and nobody reads it or one above it, and then from its start.
    pub fn settle(&mut self, now: Instant, looks: bool) -> (Vec<NoticeId>, Option<Instant>) {
        let mut gone = Vec::new();
        loop {
            self.arrange();
            let fixed = self.fixed();
            for (place, shown) in self.all.iter_mut().enumerate() {
                if looks && shown.goes && shown.in_front && place >= fixed {
                    shown.until.get_or_insert(now + STAYS);
                } else {
                    shown.until = None;
                }
            }
            let before = gone.len();
            let over = |s: &Shown| s.until.is_some_and(|until| until <= now);
            gone.extend(self.all.iter().filter(|s| over(s)).map(|s| s.id));
            self.all.retain(|s| !over(s));
            // One that was covered may be seen now, and its time begins.
            if gone.len() == before {
                if self.all.is_empty() {
                    self.lost = 0;
                }
                return (gone, self.all.iter().filter_map(|s| s.until).min());
            }
        }
    }

    /// Says which messages stand in front: those that must not move, then the newest. One that waits below them waits on.
    fn arrange(&mut self) {
        let fixed = self.fixed();
        let mut room = MOST;
        for shown in &mut self.all[..fixed] {
            shown.in_front &= room > 0;
            room -= usize::from(shown.in_front);
        }
        for shown in self.all[fixed..].iter_mut().rev() {
            shown.in_front = room > 0;
            room = room.saturating_sub(1);
        }
    }

    /// The messages that stand in the windows, newest first.
    pub fn seen(&self) -> impl Iterator<Item = &Shown> {
        self.all.iter().rev().filter(|s| s.in_front)
    }

    /// How many wait behind them.
    pub fn covered(&self) -> usize {
        self.all.iter().filter(|s| !s.in_front).count()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;

    fn seen(showing: &Showing) -> Vec<u64> {
        let mut seen: Vec<_> = showing.seen().map(|s| s.id.0).collect();
        seen.reverse();
        seen
    }

    /// Somebody looks. Says when the next one goes.
    fn settle(showing: &mut Showing, now: Instant) -> Option<Instant> {
        showing.settle(now, true).1
    }

    fn after(start: Instant, millis: u64) -> Instant {
        // clock: data — a moment that the test makes up; nothing waits for it
        start + Duration::from_millis(millis)
    }

    #[test]
    fn the_newest_are_seen_and_the_time_of_the_others_waits() {
        let (start, mut showing) = (Instant::now(), Showing::default());
        assert_eq!(settle(&mut showing, start), None);
        for id in 1..=5 {
            showing.show(NoticeId(id), true);
        }
        assert_eq!(settle(&mut showing, start), Some(after(start, 5000)));
        assert_eq!((seen(&showing), showing.covered()), (vec![3, 4, 5], 2));
        settle(&mut showing, after(start, 4999));
        assert_eq!(seen(&showing), [3, 4, 5]);
        // The others were never seen until now, so each still has its whole time.
        assert_eq!(settle(&mut showing, after(start, 5000)), Some(after(start, 10_000)));
        assert_eq!((seen(&showing), showing.covered()), (vec![1, 2], 0));
        assert_eq!(settle(&mut showing, after(start, 10_000)), None);
        assert!(seen(&showing).is_empty());
    }

    #[test]
    fn one_that_stays_is_covered_and_comes_back() {
        let (start, mut showing) = (Instant::now(), Showing::default());
        showing.show(NoticeId(1), false);
        for id in 2..=4 {
            showing.show(NoticeId(id), true);
        }
        settle(&mut showing, start);
        assert_eq!(seen(&showing), [2, 3, 4]);
        assert_eq!(settle(&mut showing, after(start, 5000)), None);
        assert_eq!(seen(&showing), [1]);
    }

    #[test]
    fn who_reads_a_message_holds_it_until_all_have_left() {
        let (start, mut showing) = (Instant::now(), Showing::default());
        let (one, other) = (WindowId::from(1), WindowId::from(2));
        let id = NoticeId(1);
        showing.show(id, true);
        settle(&mut showing, start);
        for who in [Holds::Pointer(one), Holds::Focus(one), Holds::Pointer(other)] {
            showing.hold(id, who, true);
        }
        assert_eq!(settle(&mut showing, after(start, 4000)), None);
        showing.hold(id, Holds::Pointer(one), false);
        showing.hold(id, Holds::Focus(one), false);
        assert_eq!(settle(&mut showing, after(start, 60_000)), None);
        // Posted again it is still being read.
        showing.show(id, true);
        assert_eq!(settle(&mut showing, after(start, 60_000)), None);
        assert!(showing.holds(id, Holds::Pointer(other)));
        // The other window closed. The time begins again.
        showing.keep(|window| window == one, |_| true);
        assert_eq!(settle(&mut showing, after(start, 60_000)), Some(after(start, 65_000)));
        // The message itself is gone.
        showing.keep(|_| true, |_| false);
        assert!(seen(&showing).is_empty());
    }

    #[test]
    fn a_message_that_comes_again_starts_over_as_the_newest() {
        let (start, mut showing) = (Instant::now(), Showing::default());
        for id in [1, 2] {
            showing.show(NoticeId(id), true);
        }
        settle(&mut showing, start);
        let shown = showing.get(NoticeId(1)).map(|s| {
            s.failed = Some("no".into());
            s.whole = true;
        });
        assert!(shown.is_some());
        showing.show(NoticeId(1), true);
        assert_eq!(settle(&mut showing, after(start, 3000)), Some(after(start, 5000)));
        assert_eq!(seen(&showing), [2, 1]);
        assert!(showing.seen().next().is_some_and(|s| !s.whole && s.failed.is_none()));
        assert_eq!(settle(&mut showing, after(start, 5000)), Some(after(start, 8000)));
        assert_eq!(seen(&showing), [1]);
    }

    #[test]
    fn what_somebody_reads_stays_in_its_place_and_open() {
        let (start, mut showing) = (Instant::now(), Showing::default());
        let who = Holds::Pointer(WindowId::from(1));
        for id in 1..=4 {
            showing.show(NoticeId(id), true);
        }
        settle(&mut showing, start);
        showing.hold(NoticeId(3), who, true);
        showing.get(NoticeId(3)).unwrap().whole = true;
        // New ones come above it, itself and the one below come again, and time passes.
        for id in [5, 6, 3, 2] {
            showing.show(NoticeId(id), true);
            settle(&mut showing, start);
        }
        assert_eq!((seen(&showing), showing.covered()), (vec![2, 3, 6], 3));
        assert!(showing.get(NoticeId(3)).unwrap().whole);
        settle(&mut showing, after(start, 5000));
        assert_eq!(seen(&showing), [2, 3, 5], "the one above went");
        showing.hold(NoticeId(3), who, false);
        settle(&mut showing, after(start, 6000));
        assert_eq!(seen(&showing), [3, 4, 5]);
    }

    #[test]
    fn time_runs_only_while_somebody_looks() {
        let (start, mut showing) = (Instant::now(), Showing::default());
        showing.show(NoticeId(1), true);
        assert_eq!(showing.settle(start, false), (vec![], None));
        assert_eq!(showing.settle(after(start, 60_000), true), (vec![], Some(after(start, 65_000))));
        // Gone for a moment: the time begins again.
        showing.settle(after(start, 64_000), false);
        assert_eq!(showing.settle(after(start, 66_000), true), (vec![], Some(after(start, 71_000))));
        showing.lost = 2;
        assert_eq!(showing.settle(after(start, 71_000), true), (vec![NoticeId(1)], None));
        assert_eq!(showing.lost, 0, "the windows are empty");
    }
}

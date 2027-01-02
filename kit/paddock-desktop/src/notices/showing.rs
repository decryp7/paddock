//! Which messages stand in the windows now, and for how long. No clock and no window: it is told the time and who holds a message.

use gpui::{SharedString, WindowId};
use paddock_health::notify::centre::NoticeId;
use std::collections::{HashMap, HashSet};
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
    /// The window that it is for, by [`crate::windows::Opening::key`]. Empty: each window shows it.
    window: SharedString,
    /// Whether its whole text shows.
    pub whole: bool,
    /// Why its last button did nothing.
    pub failed: Option<SharedString>,
    /// It goes by itself.
    goes: bool,
    /// The windows in which it is one of those that stand there; in the others it waits behind them. The empty one stands for each window
    /// without messages of its own.
    in_front: HashSet<SharedString>,
    /// When it goes; `None` while somebody reads it, newer ones cover it or nobody looks.
    until: Option<Instant>,
    holds: HashSet<Holds>,
}

impl Shown {
    /// Whether this view has it, in front or behind.
    fn is_in(&self, view: &str) -> bool {
        self.window.is_empty() || self.window == view
    }
}

/// The messages in the windows, oldest first. The newest stands on top, so what comes or goes above a message doesn't move it.
#[derive(Debug, Default)]
pub struct Showing {
    all: Vec<Shown>,
    /// Errors that went unread because there were too many messages, since the windows were empty last.
    /// By the window that they were for.
    lost: HashMap<SharedString, usize>,
}

impl Showing {
    /// Shows a message as the newest one. One that stands there already starts over. While somebody reads it, or one above it, it stays in
    /// its place, and as open as it is.
    pub fn show(&mut self, id: NoticeId, window: SharedString, goes: bool) {
        let place = self.all.iter().position(|s| s.id == id);
        if let Some(shown) = place.filter(|p| *p < self.fixed(None)).map(|p| &mut self.all[p]) {
            shown.failed = None;
            shown.goes = goes;
            shown.until = None;
            return;
        }
        self.close(id);
        if self.view(&window).is_empty() {
            // Its first own message. What stands in it goes on standing there.
            for shown in self.all.iter_mut().filter(|s| s.in_front.contains("")) {
                shown.in_front.insert(window.clone());
            }
        }
        self.all.push(Shown {
            id,
            window,
            whole: false,
            failed: None,
            goes,
            in_front: HashSet::new(),
            until: None,
            holds: HashSet::new(),
        });
    }

    /// How this window is told from others here: by itself when a message is for it alone, else by the empty one.
    fn view<'a>(&self, window: &'a str) -> &'a str {
        if self.all.iter().any(|s| s.window == window) { window } else { "" }
    }

    /// So many of the oldest must not move: up to the newest one that somebody reads, in this view or in any.
    fn fixed(&self, view: Option<&str>) -> usize {
        let held = |s: &Shown| !s.holds.is_empty() && view.is_none_or(|view| s.is_in(view));
        self.all.iter().rposition(held).map_or(0, |p| p + 1)
    }

    /// So many errors for this window went unread because there were too many.
    pub fn lose(&mut self, window: SharedString, count: usize) {
        if count > 0 {
            *self.lost.entry(window).or_default() += count;
        }
    }

    /// How many errors went unread that this window would have shown, since the windows were empty last.
    pub fn lost(&self, window: &str) -> usize {
        let of = |name: &str| self.lost.get(name).copied().unwrap_or_default();
        of("") + if window.is_empty() { 0 } else { of(window) }
    }

    /// Its button did nothing, and `why` stays until the person closes it.
    pub fn fail(&mut self, id: NoticeId, window: SharedString, why: SharedString) {
        if self.get(id).is_none() {
            self.show(id, window, false);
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
    /// can be seen in the window that somebody `looks` at and nobody reads it or one above it, and then from its start.
    pub fn settle(&mut self, now: Instant, looks: Option<&str>) -> (Vec<NoticeId>, Option<Instant>) {
        let mut gone = Vec::new();
        loop {
            self.arrange();
            let view = looks.map(|window| self.view(window));
            let fixed = self.fixed(view);
            for (place, shown) in self.all.iter_mut().enumerate() {
                let seen = view.is_some_and(|view| shown.in_front.contains(view));
                if seen && shown.goes && place >= fixed {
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
                    self.lost.clear();
                }
                return (gone, self.all.iter().filter_map(|s| s.until).min());
            }
        }
    }

    /// Says for each view which messages stand in front: those that must not move, then the newest. One that waits below them waits on.
    fn arrange(&mut self) {
        let views: HashSet<SharedString> = self.all.iter().map(|s| s.window.clone()).chain([SharedString::default()]).collect();
        for shown in &mut self.all {
            shown.in_front.retain(|view| views.contains(view));
        }
        for view in views {
            let fixed = self.fixed(Some(&view));
            let (held, free) = self.all.split_at_mut(fixed);
            let held = held.iter_mut().filter(|s| s.in_front.contains(&view));
            // A held one keeps its place only while there is room.
            let free = free.iter_mut().rev().filter(|s| s.is_in(&view));
            for (place, shown) in held.chain(free).enumerate() {
                if place < MOST {
                    shown.in_front.insert(view.clone());
                } else {
                    shown.in_front.remove(&view);
                }
            }
        }
    }

    /// The messages that stand in this window, newest first.
    pub fn seen(&self, window: &str) -> impl Iterator<Item = &Shown> {
        let view = self.view(window);
        self.all.iter().rev().filter(move |s| s.in_front.contains(view))
    }

    /// How many wait behind them.
    pub fn covered(&self, window: &str) -> usize {
        let view = self.view(window);
        self.all.iter().filter(|s| s.is_in(view) && !s.in_front.contains(view)).count()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;

    fn seen(showing: &Showing) -> Vec<u64> {
        let mut seen: Vec<_> = showing.seen("").map(|s| s.id.0).collect();
        seen.reverse();
        seen
    }

    /// Somebody looks. Says when the next one goes.
    fn settle(showing: &mut Showing, now: Instant) -> Option<Instant> {
        showing.settle(now, Some("")).1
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
            showing.show(NoticeId(id), "".into(), true);
        }
        assert_eq!(settle(&mut showing, start), Some(after(start, 5000)));
        assert_eq!((seen(&showing), showing.covered("")), (vec![3, 4, 5], 2));
        settle(&mut showing, after(start, 4999));
        assert_eq!(seen(&showing), [3, 4, 5]);
        // The others were never seen until now, so each still has its whole time.
        assert_eq!(settle(&mut showing, after(start, 5000)), Some(after(start, 10_000)));
        assert_eq!((seen(&showing), showing.covered("")), (vec![1, 2], 0));
        assert_eq!(settle(&mut showing, after(start, 10_000)), None);
        assert!(seen(&showing).is_empty());
    }

    #[test]
    fn one_that_stays_is_covered_and_comes_back() {
        let (start, mut showing) = (Instant::now(), Showing::default());
        showing.show(NoticeId(1), "".into(), false);
        for id in 2..=4 {
            showing.show(NoticeId(id), "".into(), true);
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
        showing.show(id, "".into(), true);
        settle(&mut showing, start);
        for who in [Holds::Pointer(one), Holds::Focus(one), Holds::Pointer(other)] {
            showing.hold(id, who, true);
        }
        assert_eq!(settle(&mut showing, after(start, 4000)), None);
        showing.hold(id, Holds::Pointer(one), false);
        showing.hold(id, Holds::Focus(one), false);
        assert_eq!(settle(&mut showing, after(start, 60_000)), None);
        // Posted again it is still being read.
        showing.show(id, "".into(), true);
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
            showing.show(NoticeId(id), "".into(), true);
        }
        settle(&mut showing, start);
        let shown = showing.get(NoticeId(1)).map(|s| {
            s.failed = Some("no".into());
            s.whole = true;
        });
        assert!(shown.is_some());
        showing.show(NoticeId(1), "".into(), true);
        assert_eq!(settle(&mut showing, after(start, 3000)), Some(after(start, 5000)));
        assert_eq!(seen(&showing), [2, 1]);
        assert!(showing.seen("").next().is_some_and(|s| !s.whole && s.failed.is_none()));
        assert_eq!(settle(&mut showing, after(start, 5000)), Some(after(start, 8000)));
        assert_eq!(seen(&showing), [1]);
    }

    #[test]
    fn what_somebody_reads_stays_in_its_place_and_open() {
        let (start, mut showing) = (Instant::now(), Showing::default());
        let who = Holds::Pointer(WindowId::from(1));
        for id in 1..=4 {
            showing.show(NoticeId(id), "".into(), true);
        }
        settle(&mut showing, start);
        showing.hold(NoticeId(3), who, true);
        showing.get(NoticeId(3)).unwrap().whole = true;
        // New ones come above it, itself and the one below come again, and time passes.
        for id in [5, 6, 3, 2] {
            showing.show(NoticeId(id), "".into(), true);
            settle(&mut showing, start);
        }
        assert_eq!((seen(&showing), showing.covered("")), (vec![2, 3, 6], 3));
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
        showing.show(NoticeId(1), "".into(), true);
        assert_eq!(showing.settle(start, None), (vec![], None));
        assert_eq!(showing.settle(after(start, 60_000), Some("")), (vec![], Some(after(start, 65_000))));
        // Gone for a moment: the time begins again.
        showing.settle(after(start, 64_000), None);
        assert_eq!(showing.settle(after(start, 66_000), Some("")), (vec![], Some(after(start, 71_000))));
        showing.lose("".into(), 2);
        assert_eq!(showing.settle(after(start, 71_000), Some("")), (vec![NoticeId(1)], None));
        assert_eq!(showing.lost(""), 0, "the windows are empty");
    }

    fn ids(showing: &Showing, window: &str) -> Vec<u64> {
        showing.seen(window).map(|s| s.id.0).collect()
    }

    #[test]
    fn each_window_has_its_own_messages_and_those_for_all() {
        let (start, mut showing) = (Instant::now(), Showing::default());
        showing.show(NoticeId(1), "".into(), false);
        for id in 2..=5 {
            showing.show(NoticeId(id), "a".into(), false);
        }
        settle(&mut showing, start);
        // Those of the one window take no room in another.
        assert_eq!((ids(&showing, "a"), showing.covered("a")), (vec![5, 4, 3], 2));
        assert_eq!((ids(&showing, "b"), showing.covered("b")), (vec![1], 0));
        assert_eq!(ids(&showing, ""), [1]);
        showing.show(NoticeId(6), "".into(), false);
        settle(&mut showing, start);
        assert_eq!((ids(&showing, "a"), ids(&showing, "b")), (vec![6, 5, 4], vec![6, 1]));
        showing.lose("".into(), 1);
        showing.lose("a".into(), 2);
        assert_eq!([showing.lost("a"), showing.lost("b"), showing.lost("")], [3, 1, 1]);
    }

    #[test]
    fn the_time_of_a_message_runs_only_while_somebody_looks_at_its_window() {
        let (start, mut showing) = (Instant::now(), Showing::default());
        showing.show(NoticeId(1), "a".into(), true);
        assert_eq!(showing.settle(start, Some("b")), (vec![], None));
        assert_eq!(showing.settle(start, Some("")), (vec![], None));
        assert_eq!(
            showing.settle(after(start, 60_000), Some("a")),
            (vec![], Some(after(start, 65_000)))
        );
        assert_eq!(showing.settle(after(start, 65_000), Some("a")), (vec![NoticeId(1)], None));
    }

    #[test]
    fn what_somebody_reads_stays_when_its_window_gets_its_first_own_message() {
        let (start, mut showing) = (Instant::now(), Showing::default());
        showing.show(NoticeId(1), "".into(), true);
        settle(&mut showing, start);
        showing.hold(NoticeId(1), Holds::Pointer(WindowId::from(1)), true);
        showing.show(NoticeId(2), "a".into(), true);
        settle(&mut showing, start);
        assert_eq!(ids(&showing, "a"), [2, 1]);
    }
}

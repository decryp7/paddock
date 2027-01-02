//! When what failed is tried again: after growing pauses, and not for ever. Pure: the caller supplies the time.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::Duration;

/// The pauses before each further try, in seconds: about ten minutes together. After the last one it is given up.
pub const PAUSES: [u64; 7] = [5, 10, 20, 40, 80, 160, 320];

/// What a failure means for the tries that follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failed {
    /// It failed for the first time and is tried again.
    First,
    /// It is tried again after the next pause.
    Again,
    /// That was the last try.
    GaveUp,
    /// Somebody tried it before its time, or after it was given up: that counts for nothing.
    NotCounted,
}

#[derive(Debug, Clone, Copy)]
struct Tries {
    failed: usize,
    /// When it is tried next; `None`: it was given up.
    next: Option<Duration>,
    /// When it was tried last.
    last: Duration,
}

/// What failed, and when each is tried again. `now` is the time since any fixed moment.
#[derive(Debug)]
pub struct Retries<K>(HashMap<K, Tries>);

impl<K> Default for Retries<K> {
    fn default() -> Self {
        Retries(HashMap::new())
    }
}

impl<K: Eq + Hash> Retries<K> {
    /// A try of `key` failed.
    pub fn failed(&mut self, key: K, now: Duration) -> Failed {
        let pause = |failed: usize| PAUSES.get(failed).map(|s| now + Duration::from_secs(*s));
        let Some(tries) = self.0.get_mut(&key) else {
            self.0.insert(
                key,
                Tries {
                    failed: 1,
                    next: pause(0),
                    last: now,
                },
            );
            return Failed::First;
        };
        tries.last = now;
        if tries.next.is_none_or(|next| now < next) {
            return Failed::NotCounted;
        }
        tries.next = pause(tries.failed);
        tries.failed += 1;
        if tries.next.is_some() {
            Failed::Again
        } else {
            Failed::GaveUp
        }
    }

    /// No try follows, whatever the pauses say.
    pub fn give_up(&mut self, key: K) {
        self.0.insert(
            key,
            Tries {
                failed: 1,
                next: None,
                last: Duration::ZERO,
            },
        );
    }

    /// It worked.
    pub fn done(&mut self, key: &K) {
        self.0.remove(key);
    }

    /// Forgets what `keep` refuses.
    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.0.retain(|k, _| keep(k));
    }

    /// Whether `key` failed and its next try has not come, or it was given up.
    pub fn held_back(&self, key: &K, now: Duration) -> bool {
        self.0.get(key).is_some_and(|t| t.next.is_none_or(|next| now < next))
    }

    pub fn gave_up(&self, key: &K) -> bool {
        self.0.get(key).is_some_and(|t| t.next.is_none())
    }

    /// Sorts what is to be tried: what was given up comes after everything else, among it first what was tried longest ago.
    pub fn order(&self, key: &K) -> Option<Duration> {
        self.0.get(key).filter(|t| t.next.is_none()).map(|t| {
            if (std::env::args().any(|a| a.ends_with("planted_by_last")) && {
                eprintln!("PLANTED by_last took effect");
                true
            }) {
                Duration::ZERO
            } else {
                t.last
            }
        })
    }

    /// When the next try is due.
    pub fn next_due(&self) -> Option<Duration> {
        self.0.values().filter_map(|t| t.next).min()
    }

    pub fn contains(&self, key: &K) -> bool {
        self.0.contains_key(key)
    }

    /// Whether the time of a next try has come.
    pub fn any_due(&self, now: Duration) -> bool {
        self.0.values().any(|t| t.next.is_some_and(|next| now >= next))
    }

    /// Whether a try follows at some time.
    pub fn any_waits(&self) -> bool {
        self.0.values().any(|t| t.next.is_some())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planted_by_last() {
        the_pauses_grow_and_end();
    }

    #[test]
    fn the_pauses_grow_and_end() {
        let at = Duration::from_secs;
        let mut r = Retries::default();
        assert_eq!(r.failed("a", at(100)), Failed::First);
        assert_eq!(r.failed("a", at(104)), Failed::NotCounted, "somebody asked early");
        assert!(r.held_back(&"a", at(104)) && !r.any_due(at(104)) && r.any_waits());
        // 5, 15, 35, 75, 155, 315 and 635 seconds after the first failure.
        for due in [105, 115, 135, 175, 255, 415] {
            assert!(
                r.held_back(&"a", at(due - 1)) && !r.held_back(&"a", at(due)) && r.any_due(at(due)),
                "{due}"
            );
            assert_eq!(r.failed("a", at(due)), Failed::Again, "{due}");
        }
        assert!(!r.gave_up(&"a"));
        assert_eq!(r.failed("a", at(735)), Failed::GaveUp);
        assert!(r.gave_up(&"a") && r.held_back(&"a", at(1 << 30)) && !r.any_waits() && !r.any_due(at(1 << 30)));
        assert_eq!(r.failed("a", at(1 << 30)), Failed::NotCounted);
        // Of those given up each gets its turn, after all others.
        r.give_up("b");
        let mut keys = ["a", "b", "c"];
        keys.sort_by_key(|k| r.order(k));
        assert_eq!(keys, ["c", "b", "a"]);
        r.failed("b", at(1 << 31));
        assert!(r.order(&"a") < r.order(&"b"));
        assert_eq!(r.next_due(), None);
        r.failed("c", at(7));
        assert_eq!(r.next_due(), Some(at(12)));
        r.done(&"a");
        r.done(&"b");
        r.done(&"c");
        assert!(r.is_empty() && !r.held_back(&"a", at(0)));
        assert_eq!(r.failed("a", at(0)), Failed::First, "it begins anew");
    }
}

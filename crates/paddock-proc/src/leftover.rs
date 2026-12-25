//! Who still runs of something that was ended. An end that sent its signals has not proven that it worked, so the answer is looked for
//! afterwards and handed to whoever asked for the end.

use crate::tree::{LOOKS, pause_of};
use crate::{Presence, ProcessId};

/// Who still runs of what was ended.
#[must_use = "whoever ended something has to know whether it is over"]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leftover {
    /// Nobody: it is over.
    Nobody,
    /// These programs, at least.
    Programs(Vec<ProcessId>),
    /// It could not be found out, and why.
    NotKnown(String),
}

impl Leftover {
    /// Those of `ids` that still run. An ended program stays for a moment, so each look waits a little longer than the one before.
    /// One that cannot be looked at is not known, and named.
    pub fn of(ids: &[ProcessId]) -> Leftover {
        // A zombie has ended, whatever the table says of it.
        Leftover::of_looked(ids, |id| match id.presence() {
            Presence::Running if crate::own::has_ended(id) => Presence::Gone,
            seen => seen,
        })
    }

    /// [`Leftover::of`] over what looks at one.
    fn of_looked(ids: &[ProcessId], look_at: impl Fn(ProcessId) -> Presence) -> Leftover {
        let mut still: Vec<_> = ids.iter().map(|id| (*id, Presence::Unknown)).collect();
        for look in 0..LOOKS {
            // per-item: the programs of one ended step, and only those that have not ended yet
            still.retain_mut(|(id, seen)| {
                *seen = look_at(*id);
                *seen != Presence::Gone
            });
            if still.is_empty() {
                return Leftover::Nobody;
            }
            // pace: an ended process leaves within a moment; LOOKS bounds the wait
            std::thread::sleep(pause_of(look));
        }
        let of = |how| still.iter().filter(move |s| s.1 == how).map(|s| s.0);
        let running: Vec<ProcessId> = of(Presence::Running).collect();
        if !running.is_empty() {
            return Leftover::Programs(running);
        }
        let ids: Vec<String> = of(Presence::Unknown).map(|id| id.to_string()).collect();
        Leftover::NotKnown(format!("{} could not be looked at", ids.join(", ")))
    }

    /// Both together: a program that is named weighs more than "not known", and that more than "nobody".
    pub fn and(self, other: Leftover) -> Leftover {
        match (self, other) {
            (Leftover::Programs(mut a), Leftover::Programs(b)) => {
                a.extend(b);
                a.sort_unstable();
                a.dedup();
                Leftover::Programs(a)
            }
            (some @ Leftover::Programs(_), _) | (_, some @ Leftover::Programs(_)) => some,
            (why @ Leftover::NotKnown(_), _) | (_, why @ Leftover::NotKnown(_)) => why,
            (Leftover::Nobody, Leftover::Nobody) => Leftover::Nobody,
        }
    }

    /// Writes a warning when it is not over, or not known to be: for a caller with nobody to tell. `what` is what was ended.
    pub fn logged(self, what: &str) {
        match self {
            Leftover::Nobody => {}
            Leftover::Programs(ids) => {
                let ids: Vec<String> = ids.iter().map(ToString::to_string).collect();
                log::warn!(
                    "{what} was ended, and these of its programs still run: {}",
                    ids.join(", ")
                );
            }
            Leftover::NotKnown(why) => {
                log::warn!(
                    "{what} was ended; whether one of its programs still runs is not known: {why}"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testchild::{Mode, child};

    #[test]
    fn what_is_named_weighs_more_than_what_is_not_known_and_that_more_than_nobody() {
        let id = |n| ProcessId::new(n, crate::StartTime::from_micros(1));
        let some = |ids: &[u32]| Leftover::Programs(ids.iter().map(|n| id(*n)).collect());
        let unknown = || Leftover::NotKnown("why".into());
        for (a, b, both) in [
            (Leftover::Nobody, Leftover::Nobody, Leftover::Nobody),
            (Leftover::Nobody, unknown(), unknown()),
            (unknown(), some(&[2]), some(&[2])),
            (Leftover::Nobody, some(&[2]), some(&[2])),
            (some(&[2, 3]), some(&[1, 2]), some(&[1, 2, 3])),
        ] {
            assert_eq!(a.clone().and(b.clone()), both, "{a:?} and {b:?}");
            assert_eq!(b.clone().and(a.clone()), both, "{b:?} and {a:?}");
        }
    }

    #[test]
    fn a_program_that_cannot_be_looked_at_is_not_known_and_named() {
        let ids = [1, 2, 3].map(|n| ProcessId::new(n, crate::StartTime::from_micros(1)));
        let seen = |how: [Presence; 3]| {
            Leftover::of_looked(&ids, |id| how[usize::try_from(id.pid()).unwrap() - 1])
        };
        use Presence::{Gone, Running, Unknown};
        assert_eq!(seen([Gone, Gone, Gone]), Leftover::Nobody);
        let unread = seen([Gone, Unknown, Gone]);
        let named = |why: &String| why.contains("pid 2 ") && !why.contains("pid 1 ");
        assert!(
            matches!(&unread, Leftover::NotKnown(why) if named(why)),
            "{unread:?}"
        );
        assert_eq!(
            seen([Running, Unknown, Gone]),
            Leftover::Programs(vec![ids[0]])
        );
    }

    #[test]
    fn a_program_that_still_runs_is_named_and_one_that_ended_is_not() {
        let mut runs = crate::Supervised::spawn(child(Mode::Sleep)).unwrap();
        let mut ended = crate::Supervised::spawn(child(Mode::Sleep)).unwrap();
        let ids = [runs.process().unwrap(), ended.process().unwrap()];
        assert_eq!(ended.kill(), Leftover::Nobody);
        assert_eq!(Leftover::of(&ids), Leftover::Programs(vec![ids[0]]));
        assert_eq!(runs.kill(), Leftover::Nobody);
        assert_eq!(Leftover::of(&ids), Leftover::Nobody);
    }
}

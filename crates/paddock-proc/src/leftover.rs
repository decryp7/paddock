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
    /// These programs, at least, and why it is not known of others, if there are such.
    Programs(Vec<ProcessId>, Option<String>),
    /// It could not be found out, and why.
    NotKnown(String),
}

impl Leftover {
    /// These run (`ids`), and of others it is not known (`others`).
    pub(crate) fn made(ids: Vec<ProcessId>, others: Option<String>) -> Leftover {
        match others {
            others if !ids.is_empty() => Leftover::Programs(ids, others),
            Some(why) => Leftover::NotKnown(why),
            None => Leftover::Nobody,
        }
    }

    /// The two parts of [`Leftover::made`].
    fn parts(self) -> (Vec<ProcessId>, Option<String>) {
        match self {
            Leftover::Nobody => (Vec::new(), None),
            Leftover::Programs(ids, others) => (ids, others),
            Leftover::NotKnown(why) => (Vec::new(), Some(why)),
        }
    }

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
        let ids: Vec<String> = of(Presence::Unknown).map(|id| id.to_string()).collect();
        let others = format!("{} could not be looked at", ids.join(", "));
        Leftover::made(
            of(Presence::Running).collect(),
            (!ids.is_empty()).then_some(others),
        )
    }

    /// The answer by a new look at those it names. What was not known stays so.
    pub fn again(self) -> Leftover {
        let (ids, others) = self.parts();
        Leftover::of(&ids).and(Leftover::made(Vec::new(), others))
    }

    /// The answer about all but `one`.
    pub(crate) fn without(self, one: Option<ProcessId>) -> Leftover {
        let (mut ids, others) = self.parts();
        ids.retain(|id| Some(*id) != one);
        Leftover::made(ids, others)
    }

    /// Both together: nobody who is named in one of them is left out, and no reason why something is not known.
    pub fn and(self, other: Leftover) -> Leftover {
        let ((mut ids, one), (more, two)) = (self.parts(), other.parts());
        ids.extend(more);
        ids.sort_unstable();
        ids.dedup();
        let others = match (one, two) {
            (Some(one), Some(two)) if one != two => Some(format!("{one}; {two}")),
            (one, two) => one.or(two),
        };
        Leftover::made(ids, others)
    }

    /// Writes a warning when it is not over, or not known to be: for a caller with nobody to tell. `what` is what was ended. A program
    /// is named by its file name only: its folder and its arguments can hold what nobody but the user should read.
    pub fn logged(self, what: &str) {
        match self {
            Leftover::Nobody => {}
            Leftover::Programs(ids, others) => {
                // per-item: the few programs that one end left behind
                let ids: Vec<String> = ids.iter().map(|id| named(*id)).collect();
                let others = others.map(|why| format!("; of others it is not known: {why}"));
                log::warn!(
                    "{what} was ended, and these of its programs still run: {}{}",
                    ids.join(", "),
                    others.unwrap_or_default()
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

/// `id` with the program it runs, for a log.
fn named(id: ProcessId) -> String {
    let name = crate::program_name(id);
    format!("{id} ({})", name.as_deref().unwrap_or("name not known"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testchild::{Mode, child};

    #[test]
    fn two_answers_together_leave_out_nobody_and_no_reason() {
        let id = |n| ProcessId::new(n, crate::StartTime::from_micros(1));
        let some = |ids: &[u32]| Leftover::Programs(ids.iter().map(|n| id(*n)).collect(), None);
        let unknown = || Leftover::NotKnown("why".into());
        let beside = |ids: &[u32]| {
            Leftover::Programs(ids.iter().map(|n| id(*n)).collect(), Some("why".into()))
        };
        for (a, b, both) in [
            (Leftover::Nobody, Leftover::Nobody, Leftover::Nobody),
            (Leftover::Nobody, unknown(), unknown()),
            (unknown(), unknown(), unknown()),
            (unknown(), some(&[2]), beside(&[2])),
            (beside(&[2]), some(&[1]), beside(&[1, 2])),
            (Leftover::Nobody, some(&[2]), some(&[2])),
            (some(&[2, 3]), some(&[1, 2]), some(&[1, 2, 3])),
        ] {
            assert_eq!(a.clone().and(b.clone()), both, "{a:?} and {b:?}");
            assert_eq!(b.clone().and(a.clone()), both, "{b:?} and {a:?}");
        }
        let two = unknown().and(Leftover::NotKnown("too".into()));
        assert_eq!(two, Leftover::NotKnown("why; too".into()));
    }

    /// Whoever leaves one out, or writes the warning, keeps why it is not known of others.
    #[test]
    fn what_is_not_known_of_others_is_neither_dropped_nor_kept_from_the_warning() {
        let [one, two] = [1, 2].map(|n| ProcessId::new(n, crate::StartTime::from_micros(1)));
        let left = |ids: &[ProcessId]| Leftover::Programs(ids.into(), Some("no answer".into()));
        assert_eq!(left(&[one, two]).without(Some(one)), left(&[two]));
        assert_eq!(left(&[two]).without(None), left(&[two]));
        let unknown = Leftover::NotKnown("no answer".into());
        assert_eq!(left(&[one]).without(Some(one)), unknown);
        let alone = Leftover::Programs(vec![one], None);
        assert_eq!(alone.without(Some(one)), Leftover::Nobody);
        crate::testchild::log_lines();
        left(&[two]).logged("the step");
        let said = crate::testchild::log_lines().join("\n");
        assert!(
            said.contains("pid 2") && said.contains("no answer"),
            "{said}"
        );
    }

    #[test]
    fn the_warning_names_each_program_without_its_folder() {
        let mut runs = crate::Supervised::spawn(child(Mode::Sleep)).unwrap();
        let gone = ProcessId::new(1, crate::StartTime::from_micros(1));
        crate::testchild::log_lines();
        Leftover::Programs(vec![runs.process().unwrap(), gone], None).logged("the step");
        let said = crate::testchild::log_lines().join("\n");
        assert_eq!(runs.kill(), Leftover::Nobody);
        let exe = std::env::current_exe().unwrap();
        let (folder, name) = (exe.parent().unwrap(), exe.file_name().unwrap());
        let name = format!("({})", name.to_string_lossy());
        assert!(
            said.contains(&name) && said.contains("(name not known)"),
            "{said}"
        );
        assert!(!said.contains(&*folder.to_string_lossy()), "{said}");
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
        let both = seen([Running, Unknown, Gone]);
        assert!(
            matches!(&both, Leftover::Programs(run, Some(why)) if *run == [ids[0]] && named(why)),
            "{both:?}"
        );
    }

    #[test]
    fn a_program_that_still_runs_is_named_and_one_that_ended_is_not() {
        let mut runs = crate::Supervised::spawn(child(Mode::Sleep)).unwrap();
        let mut ended = crate::Supervised::spawn(child(Mode::Sleep)).unwrap();
        let ids = [runs.process().unwrap(), ended.process().unwrap()];
        assert_eq!(ended.kill(), Leftover::Nobody);
        assert_eq!(Leftover::of(&ids), Leftover::Programs(vec![ids[0]], None));
        assert_eq!(runs.kill(), Leftover::Nobody);
        assert_eq!(Leftover::of(&ids), Leftover::Nobody);
    }
}

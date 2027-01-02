//! Who still needs a process of a plugin. One list holds everything that a process does ([`Does`]): the calls that run in it, and what it
//! holds, with the one for whom it does ([`WorkFor`]). Only that list decides what a Cancel ends: the call of whoever cancelled, never the
//! call, the recording or the file of somebody else.

use debrief_plugin_api::protocol::WorkFor;

/// Pieces of work remembered for a plugin. A plugin that reports without end fills nothing: that its process is needed is known by then.
const MAX_HELD: usize = 1024;

/// What a process holds while it works, and loses when it ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Held {
    /// Work that Jobs shows.
    Task { tool: String, task: String },
    /// A file that Debrief writes from the stream with this number.
    Output(u64),
}

/// What becomes of the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Process {
    Stays,
    /// It is taken out of use: the next call gets a fresh one, and this one ends with the last call on it.
    Leaves,
}

/// How a call ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ended {
    /// The process answered, whether somebody had cancelled or not.
    Answered,
    /// The process did not answer, and may still work on it.
    GivenUp,
    /// The process crashed or stood still, so it ends whatever else it does.
    Broken,
}

/// Why a call gets no elevated operation, and no work of it is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotWanted {
    Cancelled,
    /// It was answered or given up.
    Over,
}

/// For whom a process holds something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    /// The call with this number, which still runs.
    Call(u64),
    /// The plugin's own work: nobody waits for it, and Jobs shows it.
    Background,
    /// The call was cancelled and is over. The work goes on only because the process does.
    Nobody,
}

/// Everything that is known about what a process does.
#[derive(Debug, PartialEq, Eq)]
enum Does {
    /// It runs the call with the number `id`.
    Call {
        id: u64,
        cancelled: bool,
        /// The elevated operations that run for it: meanwhile the process only waits.
        elevated: usize,
    },
    Holds(Owner, Held),
    /// It did not stop a call that was cancelled, and may still work on it.
    WentOn,
    /// It was taken out of use: no call begins in it any more.
    Left,
}

impl Does {
    /// Whether somebody still needs the process for this. A new kind has to answer here.
    fn needed(&self) -> bool {
        match self {
            Does::Call { .. } | Does::Holds(Owner::Call(_) | Owner::Background, _) => true,
            Does::Holds(Owner::Nobody, _) | Does::WentOn | Does::Left => false,
        }
    }

    /// Whether the process should end as soon as nobody needs it. A new kind has to answer here too.
    fn unwanted(&self) -> bool {
        match self {
            Does::Holds(Owner::Nobody, _) | Does::WentOn => true,
            Does::Call { .. } | Does::Holds(Owner::Call(_) | Owner::Background, _) | Does::Left => false,
        }
    }
}

/// What a plugin's processes do; `C` is the connection to one of them.
pub(crate) struct Needs<C>(Vec<(C, Does)>);

impl<C> Default for Needs<C> {
    fn default() -> Needs<C> {
        Needs(Vec::new())
    }
}

impl<C: PartialEq + Clone> Needs<C> {
    fn of<'a>(&'a self, conn: &'a C) -> impl Iterator<Item = &'a Does> {
        self.0.iter().filter(move |(c, _)| c == conn).map(|(_, does)| does)
    }

    /// The call with the number `id`: whether it was cancelled, and how many elevated operations run for it.
    fn call(&mut self, conn: &C, id: u64) -> Option<(&mut bool, &mut usize)> {
        self.0.iter_mut().find_map(|(c, does)| match does {
            Does::Call {
                id: its,
                cancelled,
                elevated,
            } if *its == id && c == conn => Some((cancelled, elevated)),
            _ => None,
        })
    }

    /// Whether the process was taken out of use.
    fn has_left(&self, conn: &C) -> bool {
        self.of(conn).any(|does| *does == Does::Left)
    }

    /// A call begins: `send` sends it, and gives its number and what its caller needs. `None`, and nothing is sent, when the process was
    /// taken out of use.
    pub fn begins<T, E>(&mut self, conn: &C, send: impl FnOnce() -> Result<(u64, T), E>) -> Result<Option<T>, E> {
        if self.has_left(conn) && !(debrief_ipc::planted("a_process_that_did_not_stop_a_call_leaves")) {
            return Ok(None);
        }
        let (id, sent) = send()?;
        let call = Does::Call {
            id,
            cancelled: false,
            elevated: 0,
        };
        self.0.push((conn.clone(), call));
        Ok(Some(sent))
    }

    pub fn cancelled(&mut self, conn: &C, id: u64) {
        if let Some((cancelled, _)) = self.call(conn, id) {
            *cancelled = true;
        }
    }

    /// Whether anybody still waits for what the process does for `of`. Work for no call is always wanted.
    pub fn wanted(&mut self, conn: &C, of: WorkFor) -> Result<(), NotWanted> {
        match of {
            WorkFor::NoCall => Ok(()),
            WorkFor::Call(id) => match self.call(conn, id) {
                None => Err(NotWanted::Over),
                Some((true, _)) => Err(NotWanted::Cancelled),
                Some((false, _)) => Ok(()),
            },
        }
    }

    /// An elevated operation begins for `of`, if that is still wanted.
    pub fn elevated_begins(&mut self, conn: &C, of: WorkFor) -> Result<(), NotWanted> {
        self.wanted(conn, of)?;
        self.count(conn, of, |n| n + 1);
        Ok(())
    }

    pub fn elevated_ends(&mut self, conn: &C, of: WorkFor) {
        self.count(conn, of, |n| n - 1);
    }

    fn count(&mut self, conn: &C, of: WorkFor, change: impl Fn(usize) -> usize) {
        if let WorkFor::Call(id) = of {
            if let Some((_, elevated)) = self.call(conn, id) {
                *elevated = change(*elevated);
            }
        }
    }

    /// Whether the call waits for an elevated operation, so that its process does nothing for it.
    pub fn waits_for_elevated(&mut self, conn: &C, id: u64) -> bool {
        if (debrief_ipc::planted("another_call_that_stands_still")) {
            return self
                .0
                .iter()
                .any(|(_, does)| matches!(does, Does::Call { elevated, .. } if *elevated > 0));
        }
        self.call(conn, id).is_some_and(|(_, elevated)| *elevated > 0)
            && !(debrief_ipc::planted("a_plugin_that_waits_for_its_elevated_process")
                || debrief_ipc::planted("a_kept_way_to_the_elevated_process"))
    }

    /// The process holds `held` from now on. What begins after its call is over is not kept: nobody hears of it.
    pub fn holds(&mut self, conn: &C, of: WorkFor, held: Held) -> Result<(), NotWanted> {
        match self.wanted(conn, of) {
            Err(NotWanted::Over) => return Err(NotWanted::Over),
            // A cancelled call is still asked to stop, and its work counts for nobody else.
            Ok(()) | Err(NotWanted::Cancelled) => {}
        }
        self.no_longer(conn, &held);
        if self.0.iter().filter(|(_, does)| matches!(does, Does::Holds(..))).count() < MAX_HELD {
            let owner = match of {
                WorkFor::NoCall => Owner::Background,
                WorkFor::Call(id) => Owner::Call(id),
            };
            self.0.push((conn.clone(), Does::Holds(owner, held)));
        }
        Ok(())
    }

    fn no_longer(&mut self, conn: &C, held: &Held) {
        self.0
            .retain(|(c, does)| !(c == conn && matches!(does, Does::Holds(_, its) if its == held)));
    }

    /// The process no longer holds `held`: what becomes of it, and what it loses by that.
    pub fn releases(&mut self, conn: &C, held: &Held) -> (Process, Vec<Held>) {
        self.no_longer(conn, held);
        self.settled(conn)
    }

    /// The call is over: what becomes of its process, and what the process loses by that.
    pub fn ends(&mut self, conn: &C, id: u64, how: Ended) -> (Process, Vec<Held>) {
        let cancelled = self.wanted(conn, WorkFor::Call(id)).is_err();
        self.0
            .retain(|(c, does)| !(c == conn && matches!(does, Does::Call { id: its, .. } if *its == id)));
        let owner = match how {
            Ended::Broken => return (Process::Leaves, self.forget(|c| c == conn)),
            Ended::GivenUp => {
                self.0.push((conn.clone(), Does::WentOn));
                Owner::Nobody
            }
            Ended::Answered if cancelled => Owner::Nobody,
            Ended::Answered => Owner::Background,
        };
        for (_, does) in self.0.iter_mut().filter(|(c, _)| c == conn) {
            if let Does::Holds(its, _) = does {
                if *its == Owner::Call(id) {
                    *its = owner;
                }
            }
        }
        self.settled(conn)
    }

    /// A process that should end is taken out of use as soon as nobody needs it, and once.
    fn settled(&mut self, conn: &C) -> (Process, Vec<Held>) {
        let running =
            (debrief_ipc::planted("a_cancel_leaves_the_call_that_begins") || debrief_ipc::planted("a_call_that_still_runs_keeps"));
        if self.of(conn).any(|d| d.needed() && !(running && matches!(d, Does::Call { .. }))) || !self.of(conn).any(Does::unwanted) {
            return (Process::Stays, Vec::new());
        }
        let lost = self.forget(|c| c == conn);
        self.0.push((conn.clone(), Does::Left));
        (Process::Leaves, lost)
    }

    /// Forgets the processes that have ended, and says what they held.
    pub fn forget(&mut self, ended: impl Fn(&C) -> bool) -> Vec<Held> {
        self.0
            .extract_if(.., |(c, _)| ended(c))
            .filter_map(|(_, does)| match does {
                Does::Holds(_, held) => Some(held),
                Does::Call { .. } | Does::WentOn | Does::Left => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINE: WorkFor = WorkFor::Call(1);
    const OTHER: WorkFor = WorkFor::Call(2);

    fn task(name: &str) -> Held {
        Held::Task {
            tool: "t".into(),
            task: name.into(),
        }
    }

    fn begins(n: &mut Needs<u32>, process: u32, call: u64) {
        assert_eq!(n.begins(&process, || Ok::<_, ()>((call, ()))), Ok(Some(())));
    }

    /// Call 1 runs in process 7, which works for each of `work`, and so does call 2 when it has work there.
    fn needs(work: &[WorkFor]) -> Needs<u32> {
        let mut n = Needs::default();
        begins(&mut n, 7, 1);
        begins(&mut n, 7, 2);
        for (i, of) in work.iter().enumerate() {
            n.holds(&7, *of, task(&i.to_string())).unwrap();
        }
        if !work.contains(&OTHER) {
            n.ends(&7, 2, Ended::Answered);
        }
        n
    }

    /// What a Cancel or the end of call 1 does to its process, and what is lost with it.
    #[test]
    fn a_call_ends_with_its_own_work_and_nothing_else() {
        use Ended::{Answered, Broken, GivenUp};
        use Process::{Leaves, Stays};
        const BACKGROUND: WorkFor = WorkFor::NoCall;
        // (what the process holds, whether call 1 was cancelled, how it ended) → (the process, how much of its work is lost)
        let table: [(&[WorkFor], bool, Ended, Process, usize); 16] = [
            (&[], false, Answered, Stays, 0),
            (&[MINE], false, Answered, Stays, 0),
            (&[BACKGROUND], false, Answered, Stays, 0),
            (&[], true, Answered, Stays, 0),
            (&[OTHER], true, Answered, Stays, 0),
            (&[BACKGROUND], true, Answered, Stays, 0),
            (&[MINE], true, Answered, Leaves, 1),
            (&[MINE, BACKGROUND], true, Answered, Stays, 0),
            (&[], true, GivenUp, Leaves, 0),
            (&[MINE], true, GivenUp, Leaves, 1),
            (&[MINE, OTHER], true, GivenUp, Stays, 0),
            (&[MINE, BACKGROUND], true, GivenUp, Stays, 0),
            (&[BACKGROUND], true, GivenUp, Stays, 0),
            (&[MINE, MINE], true, GivenUp, Leaves, 2),
            (&[], false, Broken, Leaves, 0),
            (&[MINE, OTHER, BACKGROUND], false, Broken, Leaves, 3),
        ];
        for (work, cancelled, how, process, lost) in table {
            let mut n = needs(work);
            if cancelled {
                n.cancelled(&7, 1);
            }
            let (what, its) = n.ends(&7, 1, how);
            assert_eq!((what, its.len()), (process, lost), "{work:?}, cancelled: {cancelled}, {how:?}");
        }
    }

    /// Call 1 was cancelled and reported work of its own. Call 2 runs in the same process, and has reported nothing yet.
    #[test]
    fn a_call_that_still_runs_keeps_its_process() {
        use Process::{Leaves, Stays};
        for how in [Ended::GivenUp, Ended::Answered] {
            let after_the_cancel = || {
                let mut n = Needs::default();
                begins(&mut n, 7, 1);
                begins(&mut n, 7, 2);
                n.holds(&7, MINE, task("mine")).unwrap();
                n.cancelled(&7, 1);
                assert_eq!(
                    n.ends(&7, 1, how),
                    (Stays, vec![]),
                    "{how:?}: nothing is said to be over that goes on"
                );
                n
            };
            let mut n = after_the_cancel();
            assert_eq!(
                n.ends(&7, 2, Ended::Answered),
                (Leaves, vec![task("mine")]),
                "{how:?}: call 2 was the last"
            );
            let mut n = after_the_cancel();
            n.holds(&7, OTHER, task("recording")).unwrap();
            assert_eq!(n.ends(&7, 2, Ended::Answered), (Stays, vec![]), "{how:?}: the recording goes on");
            assert_eq!(n.releases(&7, &task("recording")), (Leaves, vec![task("mine")]), "{how:?}");
        }
    }

    #[test]
    fn a_process_that_did_not_stop_a_call_leaves_when_nobody_needs_it() {
        use Process::{Leaves, Stays};
        let mut n = needs(&[MINE, WorkFor::NoCall, WorkFor::NoCall]);
        n.cancelled(&7, 1);
        assert_eq!(n.ends(&7, 1, Ended::GivenUp).0, Stays);
        assert_eq!(n.releases(&7, &task("1")).0, Stays, "another work in the background goes on");
        begins(&mut n, 7, 3);
        n.ends(&7, 3, Ended::Answered);
        assert_eq!(n.releases(&7, &task("2")), (Leaves, vec![task("0")]));
        let begun = n.begins(&7, || -> Result<(u64, ()), ()> {
            panic!("a call is sent to a process that was taken out of use")
        });
        assert_eq!(begun, Ok(None));
        assert_eq!(n.releases(&7, &task("2")).0, Stays, "once");
        n.forget(|c| *c == 7);
        begins(&mut n, 7, 4);
        let mut n = needs(&[MINE]);
        n.ends(&7, 1, Ended::Answered);
        assert_eq!(n.releases(&7, &task("0")).0, Stays, "a process that answered is kept");
        let mut n = needs(&[MINE, WorkFor::NoCall]);
        n.cancelled(&7, 1);
        n.ends(&7, 1, Ended::Answered);
        n.releases(&7, &task("0"));
        assert_eq!(
            n.releases(&7, &task("1")).0,
            Stays,
            "and one whose cancelled work has ended by itself"
        );
    }

    /// Only a call that runs and was not cancelled opens an administrator prompt, and what it waits for is counted for it alone.
    #[test]
    fn an_elevated_operation_runs_for_a_call_that_is_still_wanted() {
        let mut n = Needs::default();
        begins(&mut n, 7, 1);
        begins(&mut n, 7, 2);
        assert_eq!(n.elevated_begins(&7, MINE), Ok(()));
        assert!(n.waits_for_elevated(&7, 1) && !n.waits_for_elevated(&7, 2));
        n.cancelled(&7, 1);
        assert_eq!(n.wanted(&7, MINE), Err(NotWanted::Cancelled));
        assert_eq!(n.elevated_begins(&7, MINE), Err(NotWanted::Cancelled));
        n.elevated_ends(&7, MINE);
        assert!(!n.waits_for_elevated(&7, 1));
        assert_eq!(n.elevated_begins(&7, WorkFor::Call(3)), Err(NotWanted::Over), "never sent");
        assert_eq!(
            n.elevated_begins(&8, OTHER),
            Err(NotWanted::Over),
            "the number of a call in another process"
        );
        n.ends(&7, 2, Ended::GivenUp);
        assert_eq!(n.elevated_begins(&7, OTHER), Err(NotWanted::Over));
        assert_eq!(n.holds(&7, OTHER, task("late")), Err(NotWanted::Over));
        assert_eq!(n.elevated_begins(&7, WorkFor::NoCall), Ok(()));
    }

    #[test]
    fn each_process_has_work_of_its_own_and_takes_it_along() {
        let mut n = needs(&[WorkFor::NoCall]);
        begins(&mut n, 8, 1);
        n.cancelled(&8, 1);
        assert_eq!(
            n.ends(&8, 1, Ended::GivenUp).0,
            Process::Leaves,
            "the recording runs in the other process"
        );
        assert_eq!(n.forget(|c| *c == 7), [task("0")]);
        assert_eq!(n.wanted(&7, OTHER), Err(NotWanted::Over));
    }

    #[test]
    fn what_a_plugin_reports_has_a_limit() {
        let mut n = needs(&[]);
        for i in 0..MAX_HELD + 5 {
            n.holds(&7, WorkFor::NoCall, task(&i.to_string())).unwrap();
            n.holds(&7, WorkFor::NoCall, task("same")).unwrap();
        }
        assert_eq!(n.forget(|_| true).len(), MAX_HELD);
    }
}

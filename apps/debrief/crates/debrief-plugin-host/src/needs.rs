//! Who still needs a process of a plugin. The process says for whom it works ([`WorkFor`]) and what it holds ([`Held`]), and only that
//! decides what a Cancel ends: the call of whoever cancelled, never the call, the recording or the file of somebody else.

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

struct Call<C> {
    conn: C,
    id: u64,
    cancelled: bool,
    /// The elevated operations that run for it: meanwhile the process only waits.
    elevated: usize,
}

struct Work<C> {
    conn: C,
    of: WorkFor,
    held: Held,
}

/// The calls and the work of a plugin's processes; `C` is the connection to one of them.
pub(crate) struct Needs<C> {
    calls: Vec<Call<C>>,
    work: Vec<Work<C>>,
    /// Processes that did not stop a call that was cancelled. Each is taken out of use when its last work is over.
    leaving: Vec<C>,
}

impl<C> Default for Needs<C> {
    fn default() -> Needs<C> {
        Needs {
            calls: Vec::new(),
            work: Vec::new(),
            leaving: Vec::new(),
        }
    }
}

impl<C: PartialEq + Clone> Needs<C> {
    fn of(&mut self, conn: &C, id: u64) -> Option<&mut Call<C>> {
        self.calls.iter_mut().find(|c| c.id == id && c.conn == *conn)
    }

    pub fn begins(&mut self, conn: &C, id: u64) {
        self.calls.push(Call {
            conn: conn.clone(),
            id,
            cancelled: false,
            elevated: 0,
        });
    }

    pub fn cancelled(&mut self, conn: &C, id: u64) {
        if let Some(c) = self.of(conn, id) {
            c.cancelled = true;
        }
    }

    /// Whether anybody still waits for what the process does for `of`. Work for no call is always wanted.
    pub fn wanted(&mut self, conn: &C, of: WorkFor) -> Result<(), NotWanted> {
        match of {
            WorkFor::NoCall => Ok(()),
            WorkFor::Call(id) => match self.of(conn, id) {
                None => Err(NotWanted::Over),
                Some(c) if c.cancelled => Err(NotWanted::Cancelled),
                Some(_) => Ok(()),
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
            if let Some(c) = self.of(conn, id) {
                c.elevated = change(c.elevated);
            }
        }
    }

    /// Whether the call waits for an elevated operation, so that its process does nothing for it.
    pub fn waits_for_elevated(&mut self, conn: &C, id: u64) -> bool {
        self.of(conn, id).is_some_and(|c| c.elevated > 0)
    }

    /// The process holds `held` from now on. What begins after its call is over is not kept: nobody hears of it.
    pub fn holds(&mut self, conn: &C, of: WorkFor, held: Held) -> Result<(), NotWanted> {
        match self.wanted(conn, of) {
            Err(NotWanted::Over) => return Err(NotWanted::Over),
            // A cancelled call is still asked to stop, and its work counts for nobody else.
            Ok(()) | Err(NotWanted::Cancelled) => {}
        }
        self.work.retain(|w| !(w.conn == *conn && w.held == held));
        if self.work.len() < MAX_HELD {
            self.work.push(Work {
                conn: conn.clone(),
                of,
                held,
            });
        }
        Ok(())
    }

    /// The process no longer holds `held`.
    pub fn releases(&mut self, conn: &C, held: &Held) -> Process {
        self.work.retain(|w| !(w.conn == *conn && w.held == *held));
        if !self.leaving.contains(conn) || self.work.iter().any(|w| w.conn == *conn) {
            return Process::Stays;
        }
        self.leaving.retain(|c| c != conn);
        Process::Leaves
    }

    /// The call is over: what becomes of its process, and what the process loses by that.
    pub fn ends(&mut self, conn: &C, id: u64, how: Ended) -> (Process, Vec<Held>) {
        if how == Ended::Broken {
            return (Process::Leaves, self.forget(|c| c == conn));
        }
        let cancelled = self.wanted(conn, WorkFor::Call(id)).is_err();
        self.calls.retain(|c| !(c.id == id && c.conn == *conn));
        let its = |w: &Work<C>| w.conn == *conn && w.of == WorkFor::Call(id);
        let any_of_its_own = self.work.iter().any(its);
        let any_of_others = self.work.iter().any(|w| w.conn == *conn && !its(w));
        let stops = match how {
            Ended::Answered => cancelled && any_of_its_own,
            Ended::GivenUp | Ended::Broken => true,
        };
        if stops && !any_of_others {
            self.leaving.retain(|c| c != conn);
            let lost = self.work.extract_if(.., |w| its(w)).map(|w| w.held).collect();
            return (Process::Leaves, lost);
        }
        if how == Ended::GivenUp && !self.leaving.contains(conn) {
            self.leaving.push(conn.clone());
        }
        // What goes on is in Jobs, where the person can stop it.
        for w in self.work.iter_mut().filter(|w| w.conn == *conn && w.of == WorkFor::Call(id)) {
            w.of = WorkFor::NoCall;
        }
        (Process::Stays, Vec::new())
    }

    /// Forgets the processes that have ended, and says what they held.
    pub fn forget(&mut self, ended: impl Fn(&C) -> bool) -> Vec<Held> {
        self.calls.retain(|c| !ended(&c.conn));
        self.leaving.retain(|c| !ended(c));
        self.work.extract_if(.., |w| ended(&w.conn)).map(|w| w.held).collect()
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

    /// Call 1 and call 2 run in process 7, which works for each of `work`.
    fn needs(work: &[WorkFor]) -> Needs<u32> {
        let mut n = Needs::default();
        n.begins(&7, 1);
        n.begins(&7, 2);
        for (i, of) in work.iter().enumerate() {
            n.holds(&7, *of, task(&i.to_string())).unwrap();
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

    #[test]
    fn a_process_that_did_not_stop_a_call_leaves_when_its_last_work_is_over() {
        let mut n = needs(&[MINE, WorkFor::NoCall]);
        n.cancelled(&7, 1);
        assert_eq!(n.ends(&7, 1, Ended::GivenUp).0, Process::Stays);
        assert_eq!(
            n.releases(&7, &task("1")),
            Process::Stays,
            "the work of the cancelled call goes on, and Jobs shows it"
        );
        assert_eq!(n.releases(&7, &task("0")), Process::Leaves);
        assert_eq!(n.releases(&7, &task("0")), Process::Stays, "once");
        let mut n = needs(&[MINE]);
        n.ends(&7, 1, Ended::Answered);
        assert_eq!(n.releases(&7, &task("0")), Process::Stays, "a process that answered is kept");
    }

    /// Only a call that runs and was not cancelled opens an administrator prompt, and what it waits for is counted for it alone.
    #[test]
    fn an_elevated_operation_runs_for_a_call_that_is_still_wanted() {
        let mut n = needs(&[]);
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
        n.begins(&8, 1);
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
        assert_eq!(n.work.len(), MAX_HELD);
    }
}

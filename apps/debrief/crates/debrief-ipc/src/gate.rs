//! The gate that every program of Debrief's own passes on its way in ([`crate::launch::launch_until`], the one launcher), and the list of those
//! whose end nobody has seen yet.
//!
//! Before an update takes the place of Debrief's files, nothing may run from them. [`shut`] lets nobody start any more, and [`Shut::wait`] takes
//! every child out of use and says that all have ended only when the system confirms it for each of them. While one of them works, nobody is
//! ended, so somebody who stays after all has lost nothing. Once they have ended, the next call starts a new child.

use crate::IpcError;
use paddock_proc::ProcessId;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

/// Whoever holds children and can take them out of use.
pub(crate) trait Owner: Send + Sync {
    /// Takes the child out of reach if no call runs on it.
    fn set_aside(&self) -> Child;
}

/// An owner's child.
pub(crate) enum Child {
    None,
    /// A call runs on it.
    Works,
    /// No call runs on it, and none can begin.
    Aside(Box<dyn Aside>),
}

/// A child that was set aside. Dropped, it ends.
pub(crate) trait Aside: Send {
    fn pid(&self) -> Option<u32>;
    /// It goes on as before, unless its owner has given it up meanwhile.
    fn put_back(self: Box<Self>);
}

/// What is known of one child.
enum Runs {
    /// It is being started.
    Starts,
    Known(ProcessId),
    /// It was started, and the system didn't say when, so nobody can tell it from another process later. True: Debrief has seen its end.
    Unnamed(Arc<AtomicBool>),
}

struct Entry {
    number: u64,
    label: String,
    pid: Option<u32>,
    runs: Runs,
}

struct Gate {
    /// How many [`Shut`] there are.
    shut: usize,
    /// How often it was shut or opened.
    turn: u64,
    last: u64,
    children: Vec<Entry>,
    owners: Vec<Weak<dyn Owner>>,
}

static GATE: Mutex<Gate> = Mutex::new(Gate {
    shut: 0,
    turn: 0,
    last: 0,
    children: Vec::new(),
    owners: Vec::new(),
});

/// So often the list is rid of those that have ended, counted in starts.
const TIDIES: u64 = 32;
/// So often [`Shut::wait`] looks.
const LOOK: Duration = Duration::from_millis(100);

fn gate() -> MutexGuard<'static, Gate> {
    GATE.lock().unwrap_or_else(|p| p.into_inner())
}

/// From now on `owner` is asked before an update.
pub(crate) fn owns(owner: Weak<dyn Owner>) {
    let mut gate = gate();
    gate.owners.retain(|o| o.strong_count() > 0);
    gate.owners.push(owner);
}

/// A child on its way in. Dropped before [`Starting::runs`], no program was started.
pub(crate) struct Starting {
    number: u64,
}

/// Lets the child with this name in.
///
/// # Errors
/// The gate is shut.
pub(crate) fn enter(label: &str) -> Result<Starting, IpcError> {
    let mut gate = gate();
    if gate.shut > 0 {
        return Err(IpcError::NotNow(format!(
            "{label} isn't started now, because Debrief gets ready for an update. Try again in a moment"
        )));
    }
    gate.last += 1;
    let number = gate.last;
    if number.is_multiple_of(TIDIES) {
        tidy(&mut gate);
    }
    gate.children.push(Entry {
        number,
        label: label.to_string(),
        pid: None,
        runs: Runs::Starts,
    });
    Ok(Starting { number })
}

impl Starting {
    /// The program was started as `pid`, and the system calls it `id`. `ended` becomes true when Debrief itself has seen its end.
    pub(crate) fn runs(self, pid: u32, id: Option<ProcessId>, ended: Arc<AtomicBool>) {
        let mut gate = gate();
        if let Some(entry) = gate.children.iter_mut().find(|c| c.number == self.number) {
            entry.pid = Some(pid);
            entry.runs = id.map_or(Runs::Unnamed(ended), Runs::Known);
        }
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        gate()
            .children
            .retain(|c| c.number != self.number || !matches!(c.runs, Runs::Starts));
    }
}

fn known(gate: &Gate) -> Vec<ProcessId> {
    let of = |c: &Entry| if let Runs::Known(id) = c.runs { Some(id) } else { None };
    gate.children.iter().filter_map(of).collect()
}

/// Forgets whose end is confirmed.
fn tidy(gate: &mut Gate) {
    let ended = paddock_proc::ended_among(&known(gate));
    gate.children.retain(|c| match &c.runs {
        Runs::Starts => true,
        Runs::Known(id) => !ended.contains(id),
        Runs::Unnamed(seen) => !seen.load(Ordering::SeqCst),
    });
}

/// Why an update can't be installed now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotEnded {
    /// This is under way. Nobody was ended. Its text is the person's (a title, a question), so it stands in no log.
    UnderWay(String),
    /// These may still run from Debrief's files.
    StillRuns {
        /// Their names, for the log.
        who: Vec<String>,
        /// True: the others were ended. False: one of them works, so nobody was ended.
        others_ended: bool,
    },
}

impl std::fmt::Display for NotEnded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotEnded::UnderWay(_) => f.write_str("work is under way"),
            NotEnded::StillRuns { who, .. } => write!(f, "this may still run: {}", who.join(", ")),
        }
    }
}

/// While this is there, no child of Debrief starts.
pub struct Shut(());

/// Shuts the gate until the answer is dropped.
#[must_use = "the gate opens again when this is dropped"]
pub fn shut() -> Shut {
    let mut gate = gate();
    gate.shut += 1;
    gate.turn += 1;
    drop(gate);
    log::info!("No program of Debrief's own starts from here on");
    Shut(())
}

impl Drop for Shut {
    fn drop(&mut self) {
        let mut gate = gate();
        gate.shut -= 1;
        gate.turn += 1;
        drop(gate);
        log::info!("The programs of Debrief's own may start again");
    }
}

/// A moment to ask [`Since::was_shut`] about later.
#[derive(Debug, Clone, Copy)]
pub struct Since(u64);

/// Now.
pub fn now() -> Since {
    Since(gate().turn)
}

impl Since {
    /// Whether the gate was shut at any time since then. So whoever failed meanwhile may have failed because of it.
    pub fn was_shut(self) -> bool {
        let gate = gate();
        gate.shut > 0 || gate.turn != self.0
    }
}

impl Shut {
    /// Ends every child and waits until the system confirms it for each of them, and for everything that they have started. Nobody is ended
    /// while one of them works. Once none does, all are set aside, where no call reaches them, and `under_way` is asked for work that a child
    /// does without a call on it, such as a recording that a call has just begun. Only without any they end; else all go on as they were.
    /// It blocks, and not longer than `limit` and one look: ending a child happens beside it.
    ///
    /// # Errors
    /// Why an update can't be installed.
    pub fn wait(&self, limit: Duration, under_way: &dyn Fn() -> Option<String>) -> Result<(), NotEnded> {
        let (until, mut below, mut others_ended) = (Instant::now() + limit, BTreeSet::new(), false);
        loop {
            // First the look: who ends leaves no trace of what it has started.
            let who = look(&mut below);
            if others_ended && who.is_empty() {
                return Ok(());
            }
            if !others_ended {
                others_ended = end_all(under_way)?;
            }
            if Instant::now() >= until {
                return Err(NotEnded::StillRuns { who, others_ended });
            }
            std::thread::sleep(LOOK);
        }
    }
}

/// Ends all children, each on a thread of its own, or none: false when one of them works.
fn end_all(under_way: &dyn Fn() -> Option<String>) -> Result<bool, NotEnded> {
    // Then nobody has to stand aside, and no call has to wait.
    if let Some(what) = under_way() {
        return Err(NotEnded::UnderWay(what));
    }
    let owners: Vec<_> = gate().owners.iter().filter_map(Weak::upgrade).collect();
    let (mut aside, mut works) = (Vec::new(), false);
    for owner in owners {
        match owner.set_aside() {
            Child::None => {}
            Child::Works => works = true,
            Child::Aside(child) => aside.push(child),
        }
    }
    {
        // Who still starts, and who was taken out of use before and hasn't ended yet, stands aside for nobody.
        let mut gate = gate();
        tidy(&mut gate);
        works |= gate
            .children
            .iter()
            .any(|c| !aside.iter().any(|a| a.pid().is_some() && a.pid() == c.pid));
    }
    // Asked last, and while nobody can call them: what the last call began is there before its answer.
    let under_way = under_way();
    if works || under_way.is_some() {
        aside.into_iter().for_each(Aside::put_back);
        return under_way.map_or(Ok(false), |what| Err(NotEnded::UnderWay(what)));
    }
    for child in aside {
        // Dropped with its thread when there is none, and then it ends here.
        let ends = std::thread::Builder::new().name("debrief-child-ends".into());
        if let Err(e) = ends.spawn(move || drop(child)) {
            log::warn!("A child was ended without a thread of its own: {e}");
        }
    }
    Ok(true)
}

/// Who may still run. `below` collects what the children have started.
fn look(below: &mut BTreeSet<ProcessId>) -> Vec<String> {
    let (ids, mut left) = {
        let mut gate = gate();
        tidy(&mut gate);
        let left: Vec<_> = gate.children.iter().map(|c| c.label.clone()).collect();
        (known(&gate), left)
    };
    match paddock_proc::descendants_of_all(&ids) {
        Some(found) => below.extend(found),
        None => left.push("what Debrief's programs have started (the list of running programs can't be read)".into()),
    }
    let now: Vec<_> = below.iter().copied().collect();
    for ended in paddock_proc::ended_among(&now) {
        below.remove(&ended);
    }
    left.extend(
        below
            .iter()
            .map(|id| format!("a program that one of them has started (process {})", id.pid())),
    );
    left
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The list belongs to the whole process, and cargo's own runner has all tests in one.
    fn names() -> Vec<String> {
        look(&mut BTreeSet::new())
    }

    #[test]
    fn who_starts_or_has_not_been_seen_to_end_is_still_there() {
        let starts = enter("one that starts").unwrap();
        assert!(names().contains(&"one that starts".to_string()));
        drop(starts);
        assert!(!names().contains(&"one that starts".to_string()), "no program was started");
        let seen = Arc::<AtomicBool>::default();
        enter("one without a start time").unwrap().runs(u32::MAX, None, seen.clone());
        assert!(names().contains(&"one without a start time".to_string()));
        seen.store(true, Ordering::SeqCst);
        assert!(!names().contains(&"one without a start time".to_string()));
    }

    #[test]
    fn what_a_child_has_started_counts_until_it_has_ended_too() {
        let me = ProcessId::of(std::process::id()).unwrap();
        let mut below = BTreeSet::from([me]);
        let left = look(&mut below);
        assert!(left.join(", ").contains(&format!("process {}", me.pid())), "{left:?}");
        assert!(below.contains(&me));
    }

    /// Ending it takes as long as it takes, and here for ever: the system can't always end a program.
    struct Undying(u32);

    impl Aside for Undying {
        fn pid(&self) -> Option<u32> {
            Some(self.0)
        }
        fn put_back(self: Box<Self>) {
            panic!("nobody works, so it ends");
        }
    }

    impl Drop for Undying {
        fn drop(&mut self) {
            loop {
                std::thread::park();
            }
        }
    }

    struct OwnsUndying(u32);

    impl Owner for OwnsUndying {
        fn set_aside(&self) -> Child {
            Child::Aside(Box::new(Undying(self.0)))
        }
    }

    #[test]
    fn while_a_child_has_not_ended_the_wait_looks_again_and_says_at_its_limit_who_still_runs() {
        let me = ProcessId::of(std::process::id()).unwrap();
        enter("one that stays").unwrap().runs(me.pid(), Some(me), Arc::default());
        let owner: Arc<dyn Owner> = Arc::new(OwnsUndying(me.pid()));
        owns(Arc::downgrade(&owner));
        // clock: expires — the child never ends, so the time has to run out, and only after a second look
        let said = shut().wait(LOOK * 3, &|| None).unwrap_err();
        let NotEnded::StillRuns { who, others_ended: true } = said else {
            panic!("{said:?}");
        };
        assert!(who.contains(&"one that stays".to_string()), "{who:?}");
        gate().children.retain(|c| c.pid != Some(me.pid()));
    }

    #[test]
    fn whoever_fails_hears_whether_the_gate_was_shut_meanwhile() {
        let before = now();
        drop(shut());
        assert!(before.was_shut(), "it is open again, and was shut");
        let shut = shut();
        assert!(now().was_shut(), "it is shut now");
        drop(shut);
    }
}

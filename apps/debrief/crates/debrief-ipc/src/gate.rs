//! The gate that every program of Debrief's own passes on its way in ([`crate::launch::launch_until`], the one launcher), and the list of those
//! whose end nobody has seen yet.
//!
//! Before an update takes the place of Debrief's files, nothing may run from them. [`shut`] lets nobody start any more, and [`Shut::wait`] takes
//! every child out of use and says that all have ended only when the system confirms it for each of them. Work in progress goes on: a child
//! ends with the last call on it, so somebody who stays after all has lost nothing. The next call then starts a new child.

use crate::IpcError;
use paddock_proc::ProcessId;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

/// Whoever holds children and can take them out of use.
pub(crate) trait Owner: Send + Sync {
    /// A child is in use now.
    fn has_child(&self) -> bool;
    /// The child that is in use now gets no new call and ends with its last one. Nothing happens when none runs.
    fn take_out_of_use(&self);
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
    runs: Runs,
}

struct Gate {
    /// How many [`Shut`] there are.
    shut: usize,
    last: u64,
    children: Vec<Entry>,
    owners: Vec<Weak<dyn Owner>>,
}

static GATE: Mutex<Gate> = Mutex::new(Gate {
    shut: 0,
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
        return Err(IpcError::Denied(format!(
            "Debrief gets ready for an update, so {label} isn't started now. Try again when Debrief has started again"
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
        runs: Runs::Starts,
    });
    Ok(Starting { number })
}

impl Starting {
    /// The program was started, and the system calls it `id`. `ended` becomes true when Debrief itself has seen its end.
    pub(crate) fn runs(self, id: Option<ProcessId>, ended: Arc<AtomicBool>) {
        let mut gate = gate();
        if let Some(entry) = gate.children.iter_mut().find(|c| c.number == self.number) {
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

/// Who may still run from Debrief's files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StillRuns(
    /// Their names, for the log.
    pub Vec<String>,
);

impl std::fmt::Display for StillRuns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.join(", "))
    }
}

/// While this is there, no child of Debrief starts.
pub struct Shut(());

/// Shuts the gate until the answer is dropped.
#[must_use = "the gate opens again when this is dropped"]
pub fn shut() -> Shut {
    gate().shut += 1;
    log::info!("No program of Debrief's own starts from here on");
    Shut(())
}

impl Drop for Shut {
    fn drop(&mut self) {
        gate().shut -= 1;
        log::info!("The programs of Debrief's own may start again");
    }
}

impl Shut {
    /// Takes every child out of use and waits until all of them have ended, with everything that they have started. It blocks.
    ///
    /// # Errors
    /// Who may still run after `limit`: one that still works, or one of which the system doesn't say.
    pub fn wait(&self, limit: Duration) -> Result<(), StillRuns> {
        let (until, mut below) = (Instant::now() + limit, BTreeSet::new());
        loop {
            // First the look: who ends leaves no trace of what it has started.
            let left = look(&mut below);
            if left.0.is_empty() {
                return Ok(());
            }
            if Instant::now() >= until {
                return Err(left);
            }
            let owners: Vec<_> = gate().owners.iter().filter_map(Weak::upgrade).collect();
            let owners: Vec<_> = owners.iter().filter(|o| o.has_child()).collect();
            // Together: each may wait for its child, and a start that was under way has one now.
            std::thread::scope(|scope| {
                for owner in &owners {
                    scope.spawn(|| owner.take_out_of_use());
                }
            });
            std::thread::sleep(LOOK);
        }
    }
}

/// Who may still run. `below` collects what the children have started.
fn look(below: &mut BTreeSet<ProcessId>) -> StillRuns {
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
    StillRuns(left)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The list belongs to the whole process, and cargo's own runner has all tests in one.
    fn names() -> Vec<String> {
        look(&mut BTreeSet::new()).0
    }

    #[test]
    fn who_starts_or_has_not_been_seen_to_end_is_still_there() {
        let starts = enter("one that starts").unwrap();
        assert!(names().contains(&"one that starts".to_string()));
        drop(starts);
        assert!(!names().contains(&"one that starts".to_string()), "no program was started");
        let seen = Arc::<AtomicBool>::default();
        enter("one without a start time").unwrap().runs(None, seen.clone());
        assert!(names().contains(&"one without a start time".to_string()));
        seen.store(true, Ordering::SeqCst);
        assert!(!names().contains(&"one without a start time".to_string()));
    }

    #[test]
    fn what_a_child_has_started_counts_until_it_has_ended_too() {
        let me = ProcessId::of(std::process::id()).unwrap();
        let mut below = BTreeSet::from([me]);
        let left = look(&mut below);
        assert!(left.to_string().contains(&format!("process {}", me.pid())), "{left}");
        assert!(below.contains(&me));
    }
}

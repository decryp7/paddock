//! Looks at a child that is starting, from its start until its handshake is done, and judges it by its progress (rule 134): a child
//! that is slow because the computer is busy is waited for, and one that does nothing is not.

use crate::launch::Process;
use paddock_env::hang_guard::HANG_GUARD;
use paddock_proc::{liveness_of, tree_cpu, Cpu, Liveness, Patience, ProcessId, Reading, StartJudge, StartState};
use std::time::Duration;

/// How often a starting child is looked at.
pub(crate) const TICK: Duration = Duration::from_millis(25);
/// Its processor time and whether it is paused are read every this many looks.
const READ_EVERY: u32 = 10;

/// Why a start is over before its handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StartFailed {
    /// The child exited.
    Exited(String),
    /// It lives and gets nowhere.
    Stuck(String),
}

/// The judge of one start.
pub(crate) struct StartLook {
    judge: StartJudge,
    label: String,
    looks: u32,
    liveness: Liveness,
    /// However the child looks: a paused one holds up whoever waits for it no longer than this.
    at_most: Duration,
}

impl StartLook {
    /// `idle`: how long the child may do nothing ([`crate::process::UNTIL_CONNECTED`]: for ever).
    pub(crate) fn new(label: &str, idle: Duration) -> StartLook {
        let at_most = idle.max(HANG_GUARD);
        let patience = Patience {
            idle,
            // Processor time of all its threads together.
            spin: idle.saturating_mul(2).max(Duration::from_secs(60)),
            hang_guard: at_most,
            note_after: 0,
            tick: TICK,
            cpu_every: READ_EVERY,
        };
        StartLook {
            judge: StartJudge::new(patience, label),
            label: label.to_string(),
            looks: 0,
            liveness: Liveness::Running,
            at_most,
        }
    }

    /// One look. `read` tells whether the child is paused and its processor time; it is asked on the cadence only.
    pub(crate) fn look(&mut self, read: impl FnOnce() -> (Liveness, Cpu)) -> Result<(), StartFailed> {
        let cpu = match self.looks.is_multiple_of(READ_EVERY) {
            true => {
                let (liveness, cpu) = read();
                self.liveness = liveness;
                cpu
            }
            false => Cpu::NotRead,
        };
        self.looks = self.looks.saturating_add(1);
        if TICK.saturating_mul(self.looks) >= self.at_most {
            return Err(StartFailed::Stuck(format!(
                "{} is not ready after {} s",
                self.label,
                self.at_most.as_secs()
            )));
        }
        let reading = Reading {
            liveness: self.liveness.clone(),
            ready: false,
            progress: 0,
            cpu,
        };
        match self.judge.observe(&reading) {
            StartState::Stalled(report) if report.cause.is_stuck() && self.looks == 0 => {
                log::warn!(Child = self.label.as_str(); "A start stands still: {:?}: {}", report.cause, report.message);
                Err(StartFailed::Stuck(report.message))
            }
            _ => Ok(()),
        }
    }
}

/// The look at the child `process` named `label` for [`crate::link::Listener::accept`].
pub(crate) fn look_at(process: &Process, label: &str, idle: Duration) -> Box<dyn FnMut() -> Result<(), StartFailed> + Send> {
    let exited: Box<dyn Fn() -> Option<String> + Send> = match process {
        Process::Spawned(p) => {
            let p = p.clone();
            Box::new(move || p.try_exit().map(|status| status.to_string()))
        }
        Process::Elevated(p) => p.probe(),
    };
    let pid = match process {
        Process::Spawned(p) => p.pid(),
        Process::Elevated(p) => p.pid(),
    };
    // Held by `process`, so the number is still the child's.
    let id = ProcessId::of(pid);
    let mut look = StartLook::new(label, idle);
    let label = label.to_string();
    Box::new(move || {
        if let Some(how) = exited() {
            return Err(StartFailed::Exited(format!("{label} exited while starting ({how})")));
        }
        look.look(|| match id {
            Some(id) => (liveness_of(id, None), tree_cpu(id)),
            None => (Liveness::Running, Cpu::Unavailable),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many looks until the start is over, and why; none within `looks`.
    fn judged(idle: Duration, looks: u32, read: impl Fn(u32) -> (Liveness, Cpu)) -> Option<(u32, String)> {
        let mut look = StartLook::new("the child", idle);
        (0..looks).find_map(|n| match look.look(|| read(n)) {
            Err(StartFailed::Stuck(why)) => Some((n, why)),
            _ => None,
        })
    }

    #[test]
    fn a_start_is_judged_by_what_the_child_does() {
        let second = 40;
        let idle = Duration::new(15, 0);
        let busy = |n: u32| (Liveness::Running, Cpu::Used(Duration::new(0, n * 1_000)));
        assert_eq!(judged(idle, 200 * second, busy), None, "slow is not stuck");
        let (at, why) = judged(idle, 400 * second, |_| (Liveness::Running, Cpu::Used(Duration::ZERO))).unwrap();
        assert!(
            (15 * second..16 * second).contains(&at) && why.contains("has done nothing"),
            "{at} {why}"
        );
        let spins = |n: u32| (Liveness::Running, Cpu::Used(TICK * n));
        let (at, why) = judged(idle, 400 * second, spins).unwrap();
        assert!(
            (60 * second..61 * second).contains(&at) && why.contains("has been busy"),
            "{at} {why}"
        );
        for (what, read) in [
            ("paused", (Liveness::Paused, Cpu::Used(Duration::ZERO))),
            ("not seen", (Liveness::Running, Cpu::Unavailable)),
        ] {
            let (at, why) = judged(idle, 400 * second, |_| read.clone()).unwrap();
            assert!((299 * second..301 * second).contains(&at), "{what}: {at} {why}");
        }
        let never = crate::process::UNTIL_CONNECTED;
        assert_eq!(judged(never, 400 * second, |_| (Liveness::Paused, Cpu::Unavailable)), None);
    }
}

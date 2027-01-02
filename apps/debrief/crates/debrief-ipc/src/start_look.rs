//! Looks at a child that is starting, from its start until its handshake is done, and judges it by its progress (rule 134): a child
//! that is slow because the computer is busy is waited for. One that uses no processor time and reads and writes nothing for
//! [`paddock_proc::STALL`], or only computes for [`paddock_proc::SPIN`], is not. One that nobody can look at is waited for: whoever waits
//! can stop waiting.

use crate::launch::Process;
use crate::supervisor::Stop;
use paddock_proc::{tree_progress, Cpu, Liveness, Patience, ProcessId, Progress, Reading, StallCause, StartJudge, StartState, SPIN};
use std::time::Duration;

/// How often a starting child is looked at.
pub(crate) const TICK: Duration = Duration::from_millis(25);
/// What it has used is read every this many looks.
const READ_EVERY: u32 = 10;

/// Why a start is over before its handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StartFailed {
    /// The child exited.
    Exited(String),
    /// It lives and gets nowhere.
    Stuck(String),
    /// Nobody wants it any more.
    Stopped,
}

/// The judge of one start.
pub(crate) struct StartLook {
    judge: StartJudge,
    label: String,
    looks: u32,
    io_bytes: u64,
}

impl StartLook {
    /// `idle`: how long the child may do nothing ([`crate::process::UNTIL_CONNECTED`]: for ever).
    pub(crate) fn new(label: &str, idle: Duration) -> StartLook {
        let patience = Patience {
            idle,
            spin: SPIN,
            hang_guard: idle,
            note_after: 0,
            tick: TICK,
            cpu_every: READ_EVERY,
        };
        StartLook {
            judge: StartJudge::new(patience, label),
            label: label.to_string(),
            looks: 0,
            io_bytes: 0,
        }
    }

    /// One look. `read` tells what the child has used so far, when somebody can see it; it is asked on the cadence only.
    pub(crate) fn look(&mut self, read: impl FnOnce() -> Option<Progress>) -> Result<(), StartFailed> {
        let cpu = match self.looks.is_multiple_of(READ_EVERY) {
            true => match read() {
                Some(used) => {
                    self.io_bytes = used.io_bytes;
                    Cpu::Used(Duration::from_micros(used.cpu_micros))
                }
                None => Cpu::Unavailable,
            },
            false => Cpu::NotRead,
        };
        self.looks = self.looks.wrapping_add(1);
        let reading = Reading {
            // A paused child uses no processor time, and that is what counts.
            liveness: Liveness::Running,
            ready: false,
            progress: self.io_bytes,
            cpu,
        };
        match self.judge.observe(&reading) {
            StartState::Stalled(report) => {
                log::warn!(Child = self.label.as_str(); "A start: {:?}: {}", report.cause, report.message);
                match report.cause {
                    // Not known is no reason to end it.
                    StallCause::Hung(_) => Ok(()),
                    _ => Err(StartFailed::Stuck(report.message)),
                }
            }
            _ => Ok(()),
        }
    }
}

/// The look at the child `process` named `label` for [`crate::link::Listener::accept`].
pub(crate) fn look_at(process: &Process, label: &str, idle: Duration, stop: Stop) -> Box<dyn FnMut() -> Result<(), StartFailed> + Send> {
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
        if stop.asked() {
            return Err(StartFailed::Stopped);
        }
        if let Some(how) = exited() {
            return Err(StartFailed::Exited(format!("{label} exited while starting ({how})")));
        }
        look.look(|| id.and_then(tree_progress))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: u32 = 40;

    /// The second in which the start is over, and why; none within two hours. `used`: processor time in microseconds, and bytes.
    fn judged(idle: Duration, used: impl Fn(u32) -> Option<(u64, u64)>) -> Option<(u32, String)> {
        let mut look = StartLook::new("the child", idle);
        (0..7_200 * SECOND).find_map(|n| {
            let seen = used(n).map(|(cpu_micros, io_bytes)| Progress { cpu_micros, io_bytes });
            match look.look(|| seen) {
                Err(StartFailed::Stuck(why)) => Some((n / SECOND, why)),
                _ => None,
            }
        })
    }

    #[test]
    fn a_start_is_judged_by_what_the_child_does() {
        let idle = paddock_proc::STALL;
        let every_4_minutes = |n: u32| u64::from(n / SECOND / 240);
        assert_eq!(judged(idle, |n| Some((every_4_minutes(n), 7))), None, "hardly any processor time");
        assert_eq!(
            judged(idle, |n| Some((7, every_4_minutes(n)))),
            None,
            "it reads something now and then"
        );
        assert_eq!(judged(idle, |_| None), None, "nobody can look: not known is not stuck");
        let (at, why) = judged(idle, |_| Some((7, 7))).unwrap();
        assert!((299..=301).contains(&at) && why.contains("has done nothing"), "{at} {why}");
        let (at, why) = judged(idle, |n| Some((u64::from(n) * 25_000, 7))).unwrap();
        assert!((899..=901).contains(&at) && why.contains("has been busy"), "{at} {why}");
        assert_eq!(judged(crate::process::UNTIL_CONNECTED, |_| Some((7, 7))), None);
    }
}

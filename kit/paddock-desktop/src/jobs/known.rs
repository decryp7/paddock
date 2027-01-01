//! What the window knows of one job. Progress never goes backwards, whatever comes in.

use crate::windows::Opening;
use gpui::SharedString;
use paddock_jobs::{JobId, JobSnapshot, JobState, PhaseProgress};
use std::time::{Duration, Instant};

/// One job. The numbers of an owner begin at the start in each of its runs, so a number alone names no job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct Key {
    /// When this program began to hear of the run, in microseconds: later ones are larger, over a restart of this program too.
    pub run: i64,
    pub id: JobId,
}

/// Whether the person wants the job to stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Cancel {
    No,
    /// It was told to stop and has not ended yet.
    Asked,
    /// It could not be told, and why.
    Refused(SharedString),
}

pub(super) struct Known {
    pub job: JobSnapshot,
    /// When news of it came last.
    pub heard: Instant,
    /// The last phase, kept after the end: it says how far the job came.
    pub last: Option<PhaseProgress>,
    /// The part of the phase that is done, once it was known.
    pub part: Option<f32>,
    pub cancel: Cancel,
    /// Why nobody can say how it ended.
    pub lost: Option<Lost>,
    /// The window whose work it is. None: the whole program's.
    pub window: Option<Opening>,
    /// It ended, and the person has not seen that yet.
    pub unseen: bool,
    /// Why a button that the person pressed on it did nothing.
    pub trouble: Option<SharedString>,
}

/// Why the end of a job is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Lost {
    /// Its owner answers and doesn't know it any more.
    Forgotten,
    /// Its owner began anew.
    BeganAnew,
    /// The program ended before the job did.
    CutOff,
}

fn phase(job: &JobSnapshot) -> Option<&PhaseProgress> {
    match &job.state {
        JobState::Running { phase } => phase.as_ref(),
        _ => None,
    }
}

impl Known {
    pub fn new(job: JobSnapshot, now: Instant) -> Self {
        let last = phase(&job).cloned();
        Self {
            heard: now,
            part: last.as_ref().and_then(part),
            last,
            cancel: Cancel::No,
            lost: None,
            window: None,
            unseen: false,
            trouble: None,
            job,
        }
    }

    /// Takes news in. False when it is older than what is known.
    pub fn hear(&mut self, job: JobSnapshot, now: Instant) -> bool {
        if job.seq <= self.job.seq {
            return false;
        }
        if let Some(new) = phase(&job) {
            let mut new = new.clone();
            let before = self.last.as_ref().filter(|old| old.phase.id == new.phase.id);
            let shown = before.and(self.part);
            new.done = new.done.max(before.map_or(0, |old| old.done));
            // The whole may turn out larger than it was thought: the bar waits then.
            self.part = match (part(&new), shown) {
                (Some(now), Some(before)) => Some(now.max(before)),
                (now, before) => now.or(before),
            };
            self.last = Some(new);
        }
        // What the person tried then is over: it runs now, or has ended.
        if std::mem::discriminant(&job.state) != std::mem::discriminant(&self.job.state) {
            self.trouble = None;
        }
        self.job = job;
        self.heard = now;
        self.lost = None;
        true
    }

    /// Whether this window lists it.
    pub fn is_in(&self, window: Option<Opening>) -> bool {
        self.window.is_none() || self.window == window
    }

    pub fn is_running(&self) -> bool {
        self.lost.is_none() && matches!(self.job.state, JobState::Running { .. })
    }

    /// Running, or waiting for its turn.
    pub fn is_active(&self) -> bool {
        self.lost.is_none() && !self.job.state.is_terminal()
    }

    /// How long it has been at work.
    pub fn elapsed(&self, now: Instant) -> Duration {
        let since = if self.is_active() { self.quiet(now) } else { Duration::ZERO };
        Duration::from_millis(self.job.elapsed_ms) + since
    }

    /// How long nothing was heard of it.
    pub fn quiet(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.heard)
    }
}

fn part(phase: &PhaseProgress) -> Option<f32> {
    #[expect(clippy::cast_possible_truncation, reason = "a part of a bar")]
    phase.fraction().map(|f| f as f32)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
pub(super) mod tests {
    use super::*;
    use paddock_jobs::{JobId, JobKind, Phase};

    pub fn job(seq: u64, state: JobState) -> JobSnapshot {
        JobSnapshot {
            id: JobId(1),
            kind: JobKind::new("copy"),
            title: "Copy recordings".into(),
            subject: None,
            state,
            seq,
            elapsed_ms: 14_000,
            eta_ms: None,
            cancellable: true,
            not_cancellable_reason: None,
        }
    }

    pub fn at(phase: Phase, done: u64) -> JobState {
        JobState::Running {
            phase: Some(PhaseProgress { phase, done }),
        }
    }

    #[test]
    fn progress_never_goes_backwards_within_a_phase() {
        let now = Instant::now();
        let mut known = Known::new(job(1, at(Phase::items("copy", "Copying", 40), 20)), now);
        let mut hear = |seq, state| {
            let new = known.hear(job(seq, state), now);
            (new, known.last.as_ref().unwrap().done, known.part)
        };
        assert_eq!(hear(2, at(Phase::items("copy", "Copying", 40), 30)), (true, 30, Some(0.75)));
        // Older news, a smaller count, a larger whole.
        assert_eq!(hear(1, at(Phase::items("copy", "Copying", 40), 39)), (false, 30, Some(0.75)));
        assert_eq!(hear(3, at(Phase::items("copy", "Copying", 40), 10)), (true, 30, Some(0.75)));
        assert_eq!(hear(4, at(Phase::items("copy", "Copying", 100), 31)), (true, 31, Some(0.75)));
        assert_eq!(hear(5, at(Phase::items("copy", "Copying", 100), 80)), (true, 80, Some(0.8)));
        // The next phase has a scale of its own, and an unknown whole is no part of anything.
        assert_eq!(hear(6, at(Phase::discovering("check", "Checking"), 3)), (true, 3, None));
        // How far it came is still known after the end.
        assert_eq!(hear(7, JobState::Done), (true, 3, None));
    }

    #[test]
    fn time_goes_on_between_two_news_until_the_job_ends() {
        let now = Instant::now();
        // clock: data — a moment that the test makes up; nothing waits for it
        let later = now + Duration::from_secs(6);
        let mut known = Known::new(job(1, JobState::Running { phase: None }), now);
        assert_eq!(known.elapsed(later), Duration::from_secs(20));
        known.hear(job(2, JobState::Done), now);
        assert_eq!(known.elapsed(later), Duration::from_secs(14));
    }
}

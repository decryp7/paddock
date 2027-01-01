//! What is said of a job.

use super::known::{Cancel, Known, Lost};
use gpui::SharedString;
use gpui::number::{Region, Thousand};
use gpui::text::t;
use paddock_jobs::{CancelReason, JobState, PhaseProgress, Unit};
use std::time::{Duration, Instant};

/// A running job of which nothing was heard for so long is said to be still at work. It is never ended for that.
pub(super) const QUIET: Duration = Duration::from_secs(10);

/// How a job stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tone {
    Waits,
    Runs,
    /// It runs, and nothing was heard of it for a while.
    Quiet,
    Done,
    Failed,
    Stopped,
    /// Nobody can say how it ended.
    Unknown,
}

/// Everything that is said of a job.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Said {
    pub tone: Tone,
    /// The phase, or how it ended.
    pub phase: SharedString,
    /// "3 of 40, about 2 min left".
    pub far: String,
    /// The length of the bar.
    pub part: Option<f32>,
    /// One sentence more: why it failed, where it stopped, what "Cancel" does now.
    pub more: Option<SharedString>,
}

/// A length of time: "8 s", "3 min", "1 h 5 min".
pub(super) fn long(time: Duration) -> String {
    let (s, m) = (time.as_secs(), time.as_secs() / 60);
    let of = |text: SharedString, h: u64, m: u64| text.replace("{h}", &h.to_string()).replace("{m}", &m.to_string());
    match (m / 60, m % 60) {
        (0, 0) => t("job-seconds").replace("{s}", &s.to_string()),
        (0, m) => of(t("job-minutes"), 0, m),
        (h, 0) => of(t("job-hours"), h, 0),
        (h, m) => of(t("job-hours-minutes"), h, m),
    }
}

/// "3 of 40", "1,240 so far". Empty when nothing was counted yet.
fn count(phase: &PhaseProgress, region: &Region) -> String {
    let number = |n: u64| match phase.phase.unit {
        Unit::Items => region.number(n as f64, 0),
        Unit::Bytes => region.size(n, Thousand::Storage),
    };
    match phase.phase.total.filter(|total| *total > 0) {
        Some(total) => t("job-of")
            .replace("{done}", &number(phase.done.min(total)))
            .replace("{total}", &number(total)),
        None if phase.done > 0 => t("job-so-far").replace("{done}", &number(phase.done)),
        None => String::new(),
    }
}

/// Where a job ended: "Copying, 12 of 40".
fn place(phase: &PhaseProgress, region: &Region) -> String {
    match count(phase, region) {
        far if far.is_empty() => phase.phase.label.clone(),
        far => format!("{}, {far}", phase.phase.label),
    }
}

/// Why nobody can say how a job ended.
pub(super) fn why(lost: Lost) -> SharedString {
    match lost {
        Lost::Forgotten => t("job-lost-forgotten"),
        Lost::BeganAnew => t("job-lost-anew"),
        Lost::CutOff => t("job-lost-cut-off"),
    }
}

/// What the person is told of a job at `now`. `left` says what stays of one of its kind that was stopped.
pub(super) fn say(known: &Known, left: Option<&SharedString>, now: Instant, region: &Region) -> Said {
    let mut said = Said {
        tone: Tone::Runs,
        phase: SharedString::default(),
        far: String::new(),
        part: None,
        more: None,
    };
    let last = known.last.as_ref();
    let came = |text: SharedString| last.map(|p| text.replace("{place}", &place(p, region)));
    if let Some(lost) = known.lost {
        said.tone = Tone::Unknown;
        said.phase = match lost {
            Lost::CutOff => t("job-cut-off"),
            Lost::Forgotten | Lost::BeganAnew => t("job-lost"),
        };
        let more = [Some(why(lost).to_string()), came(t("job-last-seen-at"))];
        said.more = Some(more.into_iter().flatten().collect::<Vec<_>>().join(" ").into());
        return said;
    }
    let came = came(t("job-stopped-at"));
    match &known.job.state {
        JobState::Queued => {
            said.tone = Tone::Waits;
            said.phase = t("job-waits");
        }
        JobState::Running { phase } => {
            said.phase = last.map_or_else(|| t("job-starts"), |p| p.phase.label.clone().into());
            said.part = known.part;
            let counted = last.map(|p| count(p, region)).unwrap_or_default();
            // Something moves on the screen as long as the job is at work.
            let time = || long(known.elapsed(now));
            let eta = known.job.eta_ms.filter(|_| phase.is_some() && known.part.is_some());
            let left = eta.map(|ms| t("job-left").replace("{time}", &long(Duration::from_millis(ms))));
            let far = [Some(counted), left.or_else(|| known.part.is_none().then(time))];
            said.far = far.into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
            if known.quiet(now) >= QUIET {
                said.tone = Tone::Quiet;
                said.more = Some(t("job-quiet"));
            }
            if !known.job.cancellable {
                said.more = Some(match &known.job.not_cancellable_reason {
                    Some(why) => t("job-cancel-later-why").replace("{why}", why).into(),
                    None => t("job-cancel-later"),
                });
            }
        }
        JobState::Done => {
            said.tone = Tone::Done;
            said.phase = t("job-done");
            said.far = long(known.elapsed(now));
        }
        JobState::Failed { message, .. } => {
            said.tone = Tone::Failed;
            said.phase = t("job-failed");
            said.more = Some(
                [Some(message.clone()), came]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .into(),
            );
        }
        JobState::Cancelled { reason } => {
            said.tone = Tone::Stopped;
            said.phase = match reason {
                CancelReason::User => t("job-cancelled"),
                CancelReason::Deadline => t("job-deadline"),
            };
            let more: Vec<String> = [came, left.map(ToString::to_string)].into_iter().flatten().collect();
            said.more = (!more.is_empty()).then(|| more.join(" ").into());
        }
    }
    match &known.cancel {
        Cancel::Asked if known.is_active() => said.phase = t("job-cancelling"),
        Cancel::Refused(why) if known.is_active() => said.more = Some(t("job-not-cancelled").replace("{why}", why).into()),
        _ => {}
    }
    said
}

/// The jobs in one line: "Copy recordings: Copying, 50 %", "3 jobs: ...", or "No jobs".
pub(super) fn line<'a>(active: impl Iterator<Item = &'a Known> + Clone, region: &Region) -> String {
    let count = active.clone().count();
    let Some(first) = active.clone().find(|k| k.is_running()).or_else(|| active.clone().next()) else {
        return t("job-none").into();
    };
    let title = &first.job.title;
    let doing = match (&first.last, first.part) {
        _ if first.cancel == Cancel::Asked => t("job-cancelling").into(),
        _ if !first.is_running() => t("job-waits").into(),
        (Some(p), Some(part)) => format!("{}, {} %", p.phase.label, region.number(f64::from((part * 100.0).floor()), 0)),
        (Some(p), None) => place(p, region),
        (None, _) => t("job-starts").into(),
    };
    let first = format!("{title}: {doing}");
    match count {
        1 => first,
        n => t("job-many")
            .replace("{count}", &region.number(n as f64, 0))
            .replace("{first}", &first),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::super::known::tests::{at, job};
    use super::*;
    use paddock_jobs::{JobSnapshot, Phase};

    fn said(job: JobSnapshot, after: u64) -> (Tone, String, String, Option<f32>, String) {
        let now = Instant::now();
        let left = SharedString::from("What was copied stays.");
        let s = say(
            &Known::new(job, now),
            Some(&left),
            // clock: data — a moment that the test makes up; nothing waits for it
            now + Duration::from_secs(after),
            &Region::new("en-GB").unwrap(),
        );
        (s.tone, s.phase.into(), s.far, s.part, s.more.unwrap_or_default().into())
    }

    #[test]
    fn a_running_job_says_its_phase_and_something_that_grows() {
        let of = |tone, phase: &str, far: &str, part, more: &str| (tone, phase.into(), far.into(), part, more.into());
        assert_eq!(
            said(job(1, JobState::Queued), 0),
            of(Tone::Waits, "Waiting for its turn", "", None, "")
        );
        let starts = job(1, JobState::Running { phase: None });
        assert_eq!(said(starts, 2), of(Tone::Runs, "Starting", "16 s", None, ""));
        let finds = job(1, at(Phase::discovering("find", "Finding files"), 1240));
        assert_eq!(
            said(finds.clone(), 0),
            of(Tone::Runs, "Finding files", "1,240 so far, 14 s", None, "")
        );
        assert_eq!(
            said(finds, 10),
            of(
                Tone::Quiet,
                "Finding files",
                "1,240 so far, 24 s",
                None,
                "Still working. This step takes longer than usual."
            )
        );
        let copies = JobSnapshot {
            eta_ms: Some(185_000),
            ..job(1, at(Phase::items("copy", "Copying", 40), 10))
        };
        assert_eq!(
            said(copies, 0),
            of(Tone::Runs, "Copying", "10 of 40, about 3 min left", Some(0.25), "")
        );
        let loads = job(1, at(Phase::bytes("load", "Downloading", Some(118_000_000)), 42_000_000));
        assert_eq!(said(loads, 0).2, "42\u{a0}MB of 118\u{a0}MB");
        // Nothing to do is no part of a whole.
        assert_eq!(said(job(1, at(Phase::items("copy", "Copying", 0), 0)), 0).3, None);
    }

    #[test]
    fn a_step_that_cannot_stop_says_when_cancel_works() {
        let closed = |why: Option<&str>| JobSnapshot {
            cancellable: false,
            not_cancellable_reason: why.map(Into::into),
            ..job(1, at(Phase::items("write", "Writing", 4), 1))
        };
        assert_eq!(
            said(closed(Some("The index is being written")), 0).4,
            "The index is being written. Cancel stops the job after this step."
        );
        assert_eq!(
            said(closed(None), 0).4,
            "This step can't be interrupted. Cancel stops the job after it."
        );
    }

    #[test]
    fn an_end_says_how_far_the_job_came_and_what_is_left() {
        let now = Instant::now();
        let end = |state| {
            let mut known = Known::new(job(1, at(Phase::items("copy", "Copying", 40), 12)), now);
            known.cancel = Cancel::Asked;
            known.hear(job(2, state), now);
            let left = SharedString::from("What was copied stays.");
            let s = say(&known, Some(&left), now, &Region::new("en-GB").unwrap());
            (s.tone, s.phase.to_string(), s.more.unwrap_or_default().to_string())
        };
        assert_eq!(end(JobState::Done), (Tone::Done, "Done".into(), String::new()));
        let stopped = "It stopped at: Copying, 12 of 40.";
        assert_eq!(
            end(JobState::Cancelled {
                reason: CancelReason::User
            }),
            (Tone::Stopped, "Cancelled".into(), format!("{stopped} What was copied stays."))
        );
        assert_eq!(
            end(JobState::Cancelled {
                reason: CancelReason::Deadline
            })
            .1,
            "Stopped, its time was over"
        );
        let failed = JobState::Failed {
            message: "The disk is full.".into(),
            limit: None,
        };
        assert_eq!(end(failed), (Tone::Failed, "Failed".into(), format!("The disk is full. {stopped}")));
    }

    #[test]
    fn an_end_that_nobody_knows_says_why() {
        let now = Instant::now();
        let mut known = Known::new(job(1, at(Phase::items("copy", "Copying", 40), 12)), now);
        known.cancel = Cancel::Asked;
        known.lost = Some(Lost::Forgotten);
        let of = |known: &Known| say(known, None, now, &Region::new("en-GB").unwrap());
        let s = of(&known);
        assert_eq!(
            (s.tone, s.phase.as_ref(), s.far.as_str(), s.part),
            (Tone::Unknown, "Not known how it ended", "", None)
        );
        assert_eq!(
            s.more.unwrap(),
            "The part of the program that did this work answers, and doesn't know the job any more. It was last seen at: Copying, 12 of 40."
        );
        // It is heard of after all.
        assert!(known.hear(job(2, JobState::Done), now));
        assert_eq!(of(&known).tone, Tone::Done);
    }

    #[test]
    fn the_line_names_the_job_that_runs() {
        let now = Instant::now();
        let known = |state| Known::new(job(1, state), now);
        let line = |all: &[Known]| line(all.iter(), &Region::new("en-GB").unwrap());
        assert_eq!(line(&[]), "No jobs");
        assert_eq!(line(&[known(JobState::Queued)]), "Copy recordings: Waiting for its turn");
        let half = || known(at(Phase::items("copy", "Copying", 40), 20));
        assert_eq!(line(&[half()]), "Copy recordings: Copying, 50 %");
        assert_eq!(line(&[known(JobState::Queued), half()]), "2 jobs. Copy recordings: Copying, 50 %");
        let finds = known(at(Phase::discovering("find", "Finding files"), 7));
        assert_eq!(line(&[finds]), "Copy recordings: Finding files, 7 so far");
    }

    #[test]
    fn a_length_of_time_has_at_most_two_parts() {
        let of = [0, 59, 60, 3599, 3600, 3900, 90_000].map(|s| long(Duration::from_secs(s)));
        assert_eq!(of, ["0 s", "59 s", "1 min", "59 min", "1 h", "1 h 5 min", "25 h"]);
    }
}

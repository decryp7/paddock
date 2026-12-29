//! What a landing on this machine did for a run, from its event file: the steps that the run itself can't see. Pure.

use super::landing_events::{self, LandingSpan, Standing};
use super::report::{Gap, Here, LandingEnd, Outcome, Step};
use crate::shown::{Shown, safe};
use paddock_run::mask::Secrets;

/// `found` is the text of the event file that names `run`, `None` when every file was read and none does. `now` is the id of the landing that
/// works on this machine now.
pub fn of(found: Result<Option<&str>, String>, now: Result<Option<String>, String>, run: u64, secrets: &Secrets) -> Here {
    let safe = |text: &str| safe(secrets, text);
    let text = match found {
        Ok(Some(text)) => text,
        Ok(None) => return Here::NoLanding,
        Err(why) => return Here::NotKnown(safe(&why)),
    };
    let mut of_run = landing_events::for_run(text, run);
    let id = landing_events::id(text);
    let runs = now.map(|now| now.is_some() && now == id);
    let branch = landing_events::branch_of_run(text, run);
    let standing = landing_events::standings(&of_run, &[], runs.as_ref().map(|r| *r).map_err(String::as_str));
    let standing = standing.into_iter().find(|(b, _)| branch.as_ref() == Some(b)).map(|(_, s)| s);
    let moved = landing_events::moved(&of_run.spans);
    let end = match (moved, standing) {
        (Some(at), _) => LandingEnd::Landed(at),
        (None, Some(Standing::Over(how))) if how == "landed" => {
            // says-none: its end was read, and the step that moves main was not there
            LandingEnd::NotKnown("it landed, and its events have no step that moved main".into())
        }
        (None, Some(Standing::Over(how))) => LandingEnd::DidNotLand(safe(&why_not(&how, &of_run.spans))),
        (None, Some(Standing::NotStarted)) => LandingEnd::DidNotLand("its queue stopped before it".into()),
        (None, Some(Standing::Runs)) => LandingEnd::Goes,
        // says-none: every line of its events was read, and it does not run now
        (None, Some(Standing::NoEnd)) => LandingEnd::NotKnown("it was cut off: its events have no end".into()),
        (None, Some(Standing::NotKnown(why))) => LandingEnd::NotKnown(safe(&why)),
        (None, None) => LandingEnd::NotKnown("its events name no step of this branch".into()), // says-none: they were read
    };
    let goes = end == LandingEnd::Goes;
    // Only the last run that the landing named before it moved main decided about it. What it did from then on belongs to that one.
    let mut runs = landing_events::runs(text);
    runs.retain(|(_, b, at)| branch.as_ref() == Some(b) && moved.is_none_or(|moved| *at <= moved));
    let last = runs.last().filter(|(id, ..)| *id != run);
    let end = match last {
        Some((next, _, at)) => {
            of_run.spans.retain(|s| s.start < *at);
            LandingEnd::WentOn(*next)
        }
        None => end,
    };
    let gap = (of_run.damaged > 0).then(|| Gap {
        what: "other steps of the landing".into(),
        why: safe(&landing_events::did_more(of_run.damaged)),
    });
    Here::Landing {
        end,
        steps: of_run.spans.iter().map(|s| step(s, goes, &safe)).collect(),
        gaps: gap.into_iter().collect(),
    }
}

/// The word for how it ended, and what the last step said.
fn why_not(how: &str, steps: &[LandingSpan]) -> String {
    let last = steps.iter().filter(|s| s.end.is_some()).max_by_key(|s| s.end);
    match last.and_then(|s| Some((s, s.detail.as_ref()?))) {
        // That step says it in words for programs, and the page has the run's own.
        Some((s, _)) if s.step == landing_events::VERDICT && s.outcome.as_deref() == Some("ok") => {
            format!("{how} after it had read how the run ended")
        }
        Some((s, said)) => format!("{how} in {}: {said}", s.step),
        None => how.to_string(),
    }
}

fn step(s: &LandingSpan, goes: bool, safe: &impl Fn(&str) -> Shown) -> Step {
    let said = || s.detail.as_deref().map(safe);
    let outcome = match s.outcome.as_deref() {
        Some("ok") => Outcome::Passed,
        Some("failed") => Outcome::Failed,
        Some("skipped") => Outcome::DidNotRun(said().ok_or_else(|| "its events give no reason".into())), // says-none: they were read
        Some(other) => Outcome::NotKnown(safe(&format!("its events call it {other:?}"))),
        None if goes => Outcome::Open,
        None => Outcome::NotKnown("its events have no end of it".into()), // says-none: they were read
    };
    Step {
        name: safe(&s.step),
        started: Ok(Some(s.start)),
        ended: match s.end {
            None if !goes => Err("its events have no end of it".into()), // says-none: they were read
            end => Ok(end),
        },
        outcome,
    }
}

#[cfg(test)]
#[path = "here_tests.rs"]
mod tests;

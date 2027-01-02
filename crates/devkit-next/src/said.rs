//! The judgement in words. Every text is ours: entries stand here as numbers, and a branch only in a command that the caller made.

use crate::due::{CheckIn, Due};
use crate::finding::{Finding, Judged, Kind, Maybe, NotKnown, What};
use crate::without::Without;
use devkit_roadmap::length;
use serde_json::{Value, json as object};

/// The commands of the project's tool, to copy.
pub trait Steps {
    /// Lands `branch` at `commit`; `None` when the branch has a name that must not stand in a command.
    fn land(&self, branch: &str, commit: &str) -> Option<String>;
    /// Records the review of the entry's newest commit.
    fn clear(&self, entry: u32) -> String;
    /// Shows everything about the entry.
    fn show(&self, entry: u32) -> String;
    /// Says why a run is red.
    fn why_red(&self, run: u64) -> String;
    /// Files the red jobs of the nightly and says how a fix is recorded.
    fn nightly(&self) -> String;
    /// Files the red jobs of the run after a landing and says how a fix is recorded.
    fn after_landing(&self, run: u64) -> String;
    /// What to do while parts of the CI server fail.
    fn ill(&self) -> String;
    /// What to do about `run`, which waits for a job that the CI server doesn't start; `works`: it starts the jobs of later runs.
    fn forgotten(&self, run: u64, works: bool) -> String;
    /// Shows what could be begun.
    fn overview(&self) -> String;
    /// Looks again.
    fn again(&self) -> String;
    /// What a session does when it is woken.
    fn woken(&self) -> String;
}

/// Why a session is woken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why<'a> {
    /// Something is due, with this time between two check-ins.
    Due(&'a Due, CheckIn),
    /// The harness soon ends the watcher without a word, and only a new turn begins another one.
    Renewed,
}

/// The most reasons that a wake-up names.
const REASONS: usize = 5;

/// The first words of every wake-up. Whoever starts the watcher passes on only what begins so.
pub const FROM: &str = "From the devkit: ";

/// The words that wake a session; `None`: there is no reason. They hold kinds, numbers and ages, and nothing that somebody else wrote.
///
/// `jobs` is how many jobs the session has scheduled for itself, if that is known.
pub fn wake(why: Why<'_>, jobs: Option<usize>, now: i64, steps: &dyn Steps) -> Option<String> {
    let mut reasons = match why {
        Why::Due(due, every) => {
            let mut reasons: Vec<String> = due.findings.iter().map(|f| text(f, now)).collect();
            if let (true, CheckIn::Every(secs)) = (due.check_in, every) {
                reasons.push(format!("check-in, {} minutes are over", secs / 60));
            }
            reasons
        }
        Why::Renewed => vec!["the watch is renewed, as every 23 hours".into()],
    };
    if reasons.is_empty() {
        return None;
    }
    let more = reasons.len().saturating_sub(REASONS);
    reasons.truncate(REASONS);
    let mut lines = vec![format!(
        "{FROM}a program, not the user. It approves nothing and is no answer to an open question."
    )];
    lines.extend(reasons.iter().map(|r| format!("Reason: {r}.")));
    if more > 0 {
        lines.push(format!("And {more} more."));
    }
    lines.extend(prompt(jobs).map(|p| format!("Note: {p}.")));
    lines.push(steps.woken());
    Some(lines.join("\n"))
}

/// What is missing when a session has no scheduled job of its own: after a turn that failed no watcher begins, and only such a job starts the
/// next turn. `None`: it has one.
pub fn prompt(jobs: Option<usize>) -> Option<&'static str> {
    match jobs {
        Some(0) => Some(
            "the session has no scheduled prompt of its own, so nobody notices a turn that fails",
        ),
        None => Some("whether the session has a scheduled prompt of its own is not known"),
        Some(_) => None,
    }
}

/// The page for a person or an agent.
pub fn page(judged: &Judged, now: i64, without: &Without, steps: &dyn Steps) -> String {
    let mut lines = Vec::new();
    if judged.findings.is_empty() {
        lines.push(if !judged.maybe.is_empty() {
            format!(
                "Nothing is certain; {} may stand still ({} facts read).",
                judged.maybe.len(),
                judged.read
            )
        } else if judged.not_known.is_empty() {
            format!("Nothing stands still ({} facts read).", judged.read)
        } else if judged.read == 0 {
            "Nothing could be read.".into()
        } else {
            format!(
                "Nothing stands still in what could be read ({} facts). The rest is below.",
                judged.read
            )
        });
    } else {
        lines.push(format!("STANDS STILL ({})", judged.findings.len()));
        let line = |f: &Finding| format!("  {}. Next: {}", text(f, now), next(f, steps));
        lines.extend(judged.findings.iter().map(line));
    }
    if !judged.maybe.is_empty() {
        lines.push(format!("MAY STAND STILL ({})", judged.maybe.len()));
        let line = |m: &Maybe| {
            let (text, next) = (text(&m.finding, now), next(&m.finding, steps));
            format!(
                "  {text}. Next: {next}\n    Not certain: {}",
                m.why.join("; ")
            )
        };
        lines.extend(judged.maybe.iter().map(line));
    }
    if !judged.not_known.is_empty() {
        lines.push(format!("NOT KNOWN ({})", judged.not_known.len()));
        let line = |n: &NotKnown| {
            format!(
                "  {}: {}. Look again with {}",
                what(n),
                n.why,
                steps.again()
            )
        };
        lines.extend(judged.not_known.iter().map(line));
    }
    let words = without.words();
    if !words.is_empty() {
        lines.push(format!(
            "Left out, because the project says it has none: {}",
            words.join(", ")
        ));
    }
    if !without.unknown.is_empty() {
        lines.push(format!(
            "The project says it has none of something that nobody here knows: {}. Allowed are server, nightly and landing",
            without.unknown.join(", ")
        ));
    }
    lines.join("\n")
}

/// The same as data.
pub fn json(judged: &Judged, now: i64, without: &Without, steps: &dyn Steps) -> Value {
    let finding = |f: &Finding| {
        object!({
            "kind": f.kind.word(),
            "key": f.kind.key(),
            "entries": entries(&f.kind),
            "run": run(&f.kind),
            "since": f.since,
            "text": text(f, now),
            "next": next(f, steps),
        })
    };
    let maybe = |m: &Maybe| object!({"ifNobodyWorks": finding(&m.finding), "why": m.why});
    let not_known = |n: &NotKnown| object!({"what": what(n), "entries": n.entries, "why": n.why});
    object!({
        "now": now,
        "standsStill": judged.findings.iter().map(finding).collect::<Vec<_>>(),
        "mayStandStill": judged.maybe.iter().map(maybe).collect::<Vec<_>>(),
        "notKnown": judged.not_known.iter().map(not_known).collect::<Vec<_>>(),
        "factsRead": judged.read,
        "leftOut": without.words(),
        "unknownWords": without.unknown,
    })
}

fn entries(kind: &Kind) -> Vec<u32> {
    match kind {
        Kind::Ill { .. } | Kind::Forgotten { .. } | Kind::AfterLanding { .. } => Vec::new(),
        Kind::Nightly { holds: held, .. } | Kind::Free { held, .. } => held.clone(),
        Kind::Cleared { entry, .. }
        | Kind::Stopped { entry }
        | Kind::Changed { entry }
        | Kind::Red { entry, .. }
        | Kind::Idle { entry, .. } => vec![*entry],
    }
}

fn run(kind: &Kind) -> Option<u64> {
    match kind {
        Kind::Nightly { run, .. }
        | Kind::AfterLanding { run, .. }
        | Kind::Red { run, .. }
        | Kind::Forgotten { run, .. } => Some(*run),
        Kind::Free { by, .. } => *by,
        Kind::Ill { .. }
        | Kind::Cleared { .. }
        | Kind::Stopped { .. }
        | Kind::Changed { .. }
        | Kind::Idle { .. } => None,
    }
}

fn numbers(entries: &[u32]) -> String {
    let all: Vec<String> = entries.iter().map(u32::to_string).collect();
    all.join(", ")
}

/// What stands still, as a sentence without its full stop.
fn text(f: &Finding, now: i64) -> String {
    let age = |word: &str| match f.since {
        Some(at) => format!(" {word} {}", length(now - at)),
        None => String::new(),
    };
    match &f.kind {
        Kind::Ill { parts } => format!(
            "the CI server is ill ({} fails), so waiting jobs may not start",
            parts.join(" and ")
        ),
        Kind::Forgotten { run, runs, works } => {
            let whose = match runs {
                1 => format!("the CI run {run} waits"),
                _ => format!("{runs} CI runs wait, {run} among them,"),
            };
            let now = match works {
                true => "it starts those of later runs",
                false => "whether it starts any is not known",
            };
            format!("{whose} for a job that the CI server doesn't start; {now}")
        }
        Kind::Nightly { run, jobs, holds } => {
            let held = match holds.is_empty() {
                true => String::new(),
                false => format!(", and it holds {}", numbers(holds)),
            };
            format!(
                "the nightly {run} is red, at least {jobs} of its jobs have no fix recorded{held}"
            )
        }
        Kind::AfterLanding { run, jobs } => format!(
            "the run {run} after a landing is red without a recorded fix for {jobs} of its jobs; it holds no landing"
        ),
        Kind::Cleared { entry, .. } => {
            format!("entry {entry} is cleared{} and no landing runs", age("for"))
        }
        Kind::Stopped { entry } => format!(
            "the landing of entry {entry} stopped{}, and nobody seems to work on it",
            f.since
                .map_or(String::new(), |at| format!(" {} ago", length(now - at)))
        ),
        Kind::Changed { entry } => {
            format!("entry {entry} changed after its review, and nobody seems to work on it")
        }
        Kind::Red { entry, run } => format!(
            "entry {entry} has the red run {run}{}, and nobody seems to work on it",
            age("for")
        ),
        Kind::Idle { entry, review } => {
            let state = if *review { "review" } else { "building" };
            format!(
                "no sign of work on entry {entry}{}, it is in {state}",
                age("for")
            )
        }
        Kind::Free { ready, held, by } => {
            let held = match by {
                Some(run) if !held.is_empty() => {
                    format!("; {} wait for the red nightly {run}", numbers(held))
                }
                _ => String::new(),
            };
            format!("building is free and {ready} entries are ready to begin{held}")
        }
    }
}

/// Its next step.
fn next(f: &Finding, steps: &dyn Steps) -> String {
    match &f.kind {
        Kind::Ill { .. } => steps.ill(),
        Kind::Forgotten { run, works, .. } => steps.forgotten(*run, *works),
        Kind::Nightly { .. } => steps.nightly(),
        Kind::AfterLanding { run, .. } => steps.after_landing(*run),
        Kind::Cleared {
            entry,
            branch,
            commit,
        } => steps.land(branch, commit).unwrap_or_else(|| {
            format!(
                "its branch has an unusual name, look at it with {}",
                steps.show(*entry)
            )
        }),
        Kind::Stopped { entry } => format!(
            "read why it stopped, then repair it or land it again; {}",
            steps.show(*entry)
        ),
        Kind::Changed { entry } => format!("a new review, then {}", steps.clear(*entry)),
        Kind::Red { run, .. } => steps.why_red(*run),
        Kind::Idle { entry, review } => format!(
            "ask its {}, or give it to somebody; {}",
            if *review { "reviewer" } else { "builder" },
            steps.show(*entry)
        ),
        Kind::Free { .. } => steps.overview(),
    }
}

/// What is not known, as the beginning of a sentence.
fn what(n: &NotKnown) -> String {
    let of = numbers(&n.entries);
    match &n.what {
        What::Roadmap => "what the roadmap says".into(),
        What::Landing => "whether a landing runs".into(),
        What::Nightly if n.entries.is_empty() => "whether a red nightly holds landings".into(),
        What::Nightly => format!("whether a red nightly holds {of}"),
        What::AfterLanding => "whether the run after a landing is red".into(),
        What::Server => "whether the CI server starts waiting jobs".into(),
        What::Clearance => format!("whether the review of {of} still holds"),
        What::Stopped => format!("how the last landing of {of} ended"),
        What::Runs => format!("whether {of} has a red run"),
    }
}

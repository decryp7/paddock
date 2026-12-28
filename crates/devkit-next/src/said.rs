//! The judgement in words. Every text is ours: entries stand here as numbers, and a branch only in a command that the caller made.

use crate::finding::{Finding, Judged, Kind, NotKnown, What};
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
    /// Shows what could be begun.
    fn overview(&self) -> String;
    /// Looks again.
    fn again(&self) -> String;
}

/// The page for a person or an agent.
pub fn page(judged: &Judged, now: i64, without: &Without, steps: &dyn Steps) -> String {
    let mut lines = Vec::new();
    if judged.findings.is_empty() {
        lines.push(if judged.not_known.is_empty() {
            format!("Nothing stands still ({} facts read).", judged.read)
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
    if !judged.not_known.is_empty() {
        lines.push(format!("NOT KNOWN ({})", judged.not_known.len()));
        let line = |n: &NotKnown| format!("  {}: {}. {}", what(n), n.why, after(n, now, steps));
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
            "kind": word(&f.kind),
            "entries": entries(&f.kind),
            "run": run(&f.kind),
            "since": f.since,
            "text": text(f, now),
            "next": next(f, steps),
        })
    };
    let not_known = |n: &NotKnown| {
        object!({
            "what": what(n),
            "entries": n.entries,
            "why": n.why,
            "ifNobodyWorks": match &n.what {
                What::Work(f) => finding(f),
                _ => Value::Null,
            },
        })
    };
    object!({
        "now": now,
        "standsStill": judged.findings.iter().map(finding).collect::<Vec<_>>(),
        "notKnown": judged.not_known.iter().map(not_known).collect::<Vec<_>>(),
        "factsRead": judged.read,
        "leftOut": without.words(),
        "unknownWords": without.unknown,
    })
}

fn word(kind: &Kind) -> &'static str {
    match kind {
        Kind::Nightly { .. } => "nightly",
        Kind::Cleared { .. } => "cleared",
        Kind::Stopped { .. } => "stopped",
        Kind::Changed { .. } => "changed",
        Kind::Red { .. } => "red",
        Kind::Idle { .. } => "idle",
        Kind::Free { .. } => "free",
    }
}

fn entries(kind: &Kind) -> Vec<u32> {
    match kind {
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
        Kind::Nightly { run, .. } | Kind::Red { run, .. } => Some(*run),
        Kind::Free { by, .. } => *by,
        Kind::Cleared { .. } | Kind::Stopped { .. } | Kind::Changed { .. } | Kind::Idle { .. } => {
            None
        }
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
        Kind::Nightly { run, jobs, holds } => {
            let held = match holds.is_empty() {
                true => String::new(),
                false => format!(", and it holds {}", numbers(holds)),
            };
            format!("the nightly {run} is red, {jobs} of its jobs have no fix recorded{held}")
        }
        Kind::Cleared { entry, .. } => {
            format!("{entry} is cleared{} and no landing runs", age("for"))
        }
        Kind::Stopped { entry } => format!(
            "the landing of {entry} stopped{}, and nobody works on it",
            f.since
                .map_or(String::new(), |at| format!(" {} ago", length(now - at)))
        ),
        Kind::Changed { entry } => {
            format!("{entry} changed after its review, and nobody works on it")
        }
        Kind::Red { entry, run } => format!(
            "{entry} has the red run {run}{}, and nobody works on it",
            age("for")
        ),
        Kind::Idle { entry, review } => {
            let state = if *review { "review" } else { "building" };
            format!("{entry} is in {state} and nobody works on it")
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
        Kind::Nightly { .. } => steps.nightly(),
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
        Kind::Idle { entry, .. } => format!(
            "give it to somebody or take it back; {}",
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
        What::Nightly => "whether a red nightly holds landings".into(),
        What::Clearance => format!("whether the review of {of} still holds"),
        What::Stopped => format!("how the last landing of {of} ended"),
        What::Runs => format!("whether {of} has a red run"),
        What::Work(_) => format!("whether somebody works on {of}"),
    }
}

/// What to do about something that is not known.
fn after(n: &NotKnown, now: i64, steps: &dyn Steps) -> String {
    match &n.what {
        What::Work(f) => format!("If nobody does: {}. Next: {}", text(f, now), next(f, steps)),
        _ => format!("Look again with {}", steps.again()),
    }
}

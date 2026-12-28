//! What a session of Claude Code says about itself: the input of its hooks (<https://code.claude.com/docs/en/hooks>, "Stop input",
//! "StopFailure input" and "Interrupt input", read on 29 December 2026, and the names of the fields in a real window on that day), and the list
//! that `claude agents --json` prints.
//!
//! The inputs also hold the last answer, the texts of the tasks and of the scheduled jobs, and the place of the conversation. None of them is
//! read, and an error names the field and never what stood in it.

use devkit_next::{Fact, Pause, Session, TurnEnd};
use serde_json::Value;
use std::path::Path;

/// The kinds of task that are a helper at work while their status says so.
const HELPERS: [&str; 3] = ["subagent", "workflow", "cloud session"];
/// The status of a helper at work. An ended helper is not in the list any more; the official page names no other status.
const AT_WORK: &str = "running";
/// Those that are a program or a wait. A command in a checkout is seen there.
const PROGRAMS: [&str; 3] = ["shell", "monitor", "MCP task"];

/// What a hook tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
    /// The number of the session.
    pub session: String,
    /// What happened in it.
    pub what: Happened,
}

/// What happened in a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Happened {
    /// A turn ended normally.
    TurnEnded {
        /// How many helpers were at work then.
        helpers: Fact<usize>,
        /// How many jobs the session has scheduled for itself, which may wake it too.
        jobs: Fact<usize>,
    },
    /// Nobody may be woken now.
    Paused(Pause),
    /// Something that changes nothing here: another error of the service, or a program that stopped the turn.
    Nothing,
}

/// Reads the input of the hooks `Stop`, `StopFailure` and `Interrupt`.
///
/// # Errors
/// What is missing or has another form.
pub fn heard(input: &str) -> Result<Heard, String> {
    let input: Value =
        serde_json::from_str(input).map_err(|e| format!("the input is not JSON: {:?} at line {}", e.classify(), e.line()))?;
    let session = input["session_id"].as_str().filter(|id| !id.is_empty());
    let session = session.ok_or("`session_id` is not a text")?.to_string();
    let what = match input["hook_event_name"].as_str() {
        Some("Stop") => Happened::TurnEnded {
            helpers: helpers(&input["background_tasks"]),
            jobs: match input["session_crons"].as_array() {
                Some(jobs) => Fact::Is(jobs.len()),
                // says-none: the reason why it is not known.
                None => Fact::NotKnown("the session gave no list of its scheduled jobs"),
            },
        },
        // The harness goes on by itself after the limit; every other error may be over at the next look.
        Some("StopFailure") => match input["error"].as_str().ok_or("`error` is not a text")? {
            "rate_limit" => Happened::Paused(Pause::Limit),
            _ => Happened::Nothing,
        },
        // A pause ends with the next normal turn, and only a person who stopped this one is sure to begin another.
        Some("Interrupt") => match input["source"].as_str() {
            Some("user") => Happened::Paused(Pause::Stopped),
            Some("session" | "system") => Happened::Nothing,
            _ => return Err("`source` is not user, session or system".into()),
        },
        _ => return Err("`hook_event_name` is not Stop, StopFailure or Interrupt".into()),
    };
    Ok(Heard { session, what })
}

/// The list is missing when the harness could not reach it, and a kind of task that is new here may be a helper.
fn helpers(tasks: &Value) -> Fact<usize> {
    let Some(tasks) = tasks.as_array() else {
        // says-none: the reason why it is not known.
        return Fact::NotKnown("the session gave no list of its tasks");
    };
    let (mut count, mut unsure) = (0, None);
    for task in tasks {
        match task["type"].as_str() {
            Some(kind) if HELPERS.contains(&kind) => {
                if task["status"] == AT_WORK {
                    count += 1;
                } else {
                    unsure = Some("a helper of the session has a status that nobody here knows");
                }
            }
            // It stays in the list while it waits for a message.
            Some("teammate") => unsure = Some("a teammate of the session may work or wait for a message"),
            Some(kind) if PROGRAMS.contains(&kind) => {}
            _ => return Fact::NotKnown("the session has a task of a kind that nobody here knows"),
        }
    }
    match unsure {
        Some(why) if count == 0 => Fact::NotKnown(why),
        _ => Fact::Is(count),
    }
}

/// What `claude agents --json` prints, or why there is nothing.
#[derive(Debug, Clone)]
pub struct Sessions(Result<Vec<Value>, &'static str>);

impl Sessions {
    /// Reads the list; `Err` when the harness gave none.
    pub fn parse(list: Result<&str, &'static str>) -> Sessions {
        Sessions(list.and_then(|text| match serde_json::from_str(text) {
            Ok(Value::Array(list)) => Ok(list),
            // conformance: dropped-error — it is said as not known; the parser's words could repeat what stands in the list
            _ => Err("the list of the sessions can't be read"),
        }))
    }

    fn one(&self, session: &str) -> Result<&Value, &'static str> {
        let list = self.0.as_ref().map_err(|why| *why)?;
        let mine = list.iter().find(|s| s["sessionId"] == session);
        mine.ok_or("the session is not in the list of the sessions")
    }

    fn status(&self, session: &str) -> Result<Status, &'static str> {
        match self.one(session)?["status"].as_str() {
            Some("idle") => Ok(Status::Idle),
            Some("busy") => Ok(Status::Busy),
            Some("waiting") => Ok(Status::Waiting),
            _ => Err("the session has a status that nobody here knows"),
        }
    }

    /// Whether `session` may be woken now: not while a question or a permission is open in it. A busy one may, because the harness also says
    /// `busy` while only helpers work.
    pub fn may_wake(&self, session: &str) -> Fact<bool> {
        match self.status(session) {
            Ok(Status::Idle | Status::Busy) => Fact::Is(true),
            Ok(Status::Waiting) => Fact::Is(false),
            Err(why) => Fact::NotKnown(why),
        }
    }

    /// Whether `session` may be watched: a person sits before it, and it began in the project's main checkout, which `main` says of a folder.
    pub fn may_be_watched(&self, session: &str, main: impl Fn(&Path) -> Fact<bool>) -> Fact<bool> {
        let mine = match self.one(session) {
            Ok(mine) => mine,
            Err(why) => return Fact::NotKnown(why),
        };
        match (mine["kind"].as_str(), mine["cwd"].as_str()) {
            (Some("interactive"), Some(folder)) => main(Path::new(folder)),
            (Some("interactive"), None) => Fact::NotKnown("the list of the sessions doesn't say in which folder it works"),
            (Some(_), _) => Fact::Is(false),
            (None, _) => Fact::NotKnown("the list of the sessions doesn't say of which kind it is"),
        }
    }
}

enum Status {
    Idle,
    Busy,
    /// It waits for an answer of the person, in the middle of a turn.
    Waiting,
}

/// A session, from what its last `Stop` said and what the list says now.
pub struct Claude<'a> {
    /// Its number.
    pub session: &'a str,
    /// The end of its last turn.
    pub end: Fact<TurnEnd>,
    /// The list of the sessions.
    pub list: &'a Sessions,
}

impl Session for Claude<'_> {
    fn turn_end(&self) -> Fact<TurnEnd> {
        self.end.clone()
    }

    /// `busy` also stands there while only helpers work, which is why this is asked only when there were none.
    fn turn_runs(&self) -> Fact<bool> {
        match self.list.status(self.session) {
            Ok(Status::Idle) => Fact::Is(false),
            Ok(Status::Busy | Status::Waiting) => Fact::Is(true),
            Err(why) => Fact::NotKnown(why),
        }
    }
}

#[cfg(test)]
#[path = "claude_tests.rs"]
mod tests;

//! What a session of Claude Code says about itself: the input of its hooks (<https://code.claude.com/docs/en/hooks>, "Stop input",
//! "StopFailure input" and "Interrupt input", read on 29 December 2026, and the names of the fields in a real window on that day), and the list
//! that `claude agents --json` prints.
//!
//! The inputs also hold the last answer, the texts of the tasks and of the scheduled jobs, and the place of the conversation; the list holds the
//! titles and folders of every session. The types here have no field for any of that, so it is never kept, and an error says in our words
//! what is wrong: the parser's words can repeat what stood there.

use devkit_next::{Fact, Pause, Session, TurnEnd};
use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer};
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
    /// A turn ended with an error of the service, or a program stopped it. The harness runs no `Stop` then and ignores how this hook ends, so
    /// no watcher can begin: whoever looks later has to hear of it.
    Failed,
    /// It happened to a helper inside the session.
    Nothing,
}

/// A value, or one of another form, whose content is not kept.
#[derive(Deserialize)]
#[serde(untagged)]
enum Part<T> {
    Is(T),
    Odd(IgnoredAny),
}

/// Reads a field so that one of another form spoils only itself.
fn part<'de, D: Deserializer<'de>, T: Deserialize<'de>>(field: D) -> Result<Option<T>, D::Error> {
    Ok(match Part::deserialize(field)? {
        Part::Is(value) => Some(value),
        Part::Odd(_) => None,
    })
}

/// The fields that are read of every input.
#[derive(Deserialize)]
struct Input {
    session_id: String,
    hook_event_name: String,
    /// Only a helper or a teammate inside the session has one.
    agent_id: Option<IgnoredAny>,
    #[serde(default, deserialize_with = "part")]
    error: Option<String>,
    #[serde(default, deserialize_with = "part")]
    source: Option<String>,
    /// The lists of a `Stop`. When they have another form, the turn still ended.
    #[serde(default, deserialize_with = "part")]
    background_tasks: Option<Vec<Part<Task>>>,
    #[serde(default, deserialize_with = "part")]
    session_crons: Option<Vec<IgnoredAny>>,
}

#[derive(Deserialize)]
struct Task {
    #[serde(rename = "type", default, deserialize_with = "part")]
    kind: Option<String>,
    #[serde(default, deserialize_with = "part")]
    status: Option<String>,
}

/// Where the parser stopped, without its words.
fn odd(what: &str, e: &serde_json::Error) -> String {
    format!(
        "{what} has another form than the one known here ({:?}, line {})",
        e.classify(),
        e.line()
    )
}

/// Reads the input of the hooks `Stop`, `StopFailure` and `Interrupt`.
///
/// # Errors
/// What is missing or has another form.
pub fn heard(text: &str) -> Result<Heard, String> {
    let input: Input = serde_json::from_str(text).map_err(|e| odd("the input", &e))?;
    let session = Some(input.session_id).filter(|id| !id.is_empty()).ok_or("`session_id` is empty")?;
    let what = match (input.hook_event_name.as_str(), input.agent_id) {
        ("Stop" | "StopFailure" | "Interrupt", Some(_)) => Happened::Nothing,
        ("Stop", None) => ended(input.background_tasks, input.session_crons),
        // The harness goes on by itself after the limit. Whatever else stands there, or nothing: the turn has ended.
        ("StopFailure", None) => match input.error.as_deref() {
            Some("rate_limit") => Happened::Paused(Pause::Limit),
            _ => Happened::Failed,
        },
        // A pause ends with the next normal turn, and only a person who stopped this one is sure to begin another.
        ("Interrupt", None) => match input.source.as_deref() {
            Some("session" | "system") => Happened::Failed,
            // Something new may be the person too.
            _ => Happened::Paused(Pause::Stopped),
        },
        _ => return Err("`hook_event_name` is not Stop, StopFailure or Interrupt".into()),
    };
    Ok(Heard { session, what })
}

/// The lists are missing when the harness could not reach them.
fn ended(tasks: Option<Vec<Part<Task>>>, jobs: Option<Vec<IgnoredAny>>) -> Happened {
    Happened::TurnEnded {
        // says-none: the reason why it is not known.
        helpers: tasks.map_or(Fact::NotKnown("the session gave no list of its tasks that can be read"), |t| {
            helpers(&t)
        }),
        // says-none: the reason why it is not known.
        jobs: jobs.map_or(
            Fact::NotKnown("the session gave no list of its scheduled jobs that can be read"),
            |j| Fact::Is(j.len()),
        ),
    }
}

/// A kind of task that is new here may be a helper.
fn helpers(tasks: &[Part<Task>]) -> Fact<usize> {
    let (mut count, mut unsure) = (0, None);
    for task in tasks {
        let Part::Is(task) = task else {
            return Fact::NotKnown("the session has a task that can't be read");
        };
        match task.kind.as_deref() {
            Some(kind) if HELPERS.contains(&kind) => {
                if task.status.as_deref() == Some(AT_WORK) {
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

/// A session in what `claude agents --json` prints. It is found by its process: one conversation can be open in two windows, and after
/// `/clear` the same window has a new number.
#[derive(Debug, Clone)]
pub struct Window(Result<Row, &'static str>);

/// The fields that are read. The session's own folder is the only text in it that a person chose.
#[derive(Debug, Clone, Deserialize)]
struct Row {
    #[serde(default, deserialize_with = "part")]
    pid: Option<u32>,
    #[serde(default, deserialize_with = "part")]
    kind: Option<String>,
    #[serde(default, deserialize_with = "part")]
    cwd: Option<String>,
    #[serde(default, deserialize_with = "part")]
    status: Option<String>,
}

impl Window {
    /// Finds the one with the process `pid` in the list; `Err` when the harness gave none.
    pub fn of(list: Result<&str, &'static str>, pid: u32) -> Window {
        Window(list.and_then(|text| {
            // The parser's words could repeat what stands in the list.
            let all: Vec<Part<Row>> = serde_json::from_str(text).map_err(|_| "the list of the sessions can't be read")?;
            // One without a process that can be read may be ours, but it matters only when ours isn't there.
            let mut odd = false;
            let mut mine = Vec::new();
            for row in all {
                match row {
                    Part::Is(row) if row.pid == Some(pid) => mine.push(row),
                    Part::Is(row) => odd |= row.pid.is_none(),
                    Part::Odd(_) => odd = true,
                }
            }
            let mut mine = mine.into_iter();
            match (mine.next(), mine.next()) {
                (Some(one), None) => Ok(one),
                (Some(_), Some(_)) => Err("the session stands in the list of the sessions twice"),
                (None, _) if odd => Err("the session is not in the list of the sessions, and one entry there can't be read"),
                (None, _) => Err("the session is not in the list of the sessions"),
            }
        }))
    }

    fn status(&self) -> Result<Status, &'static str> {
        match self.0.as_ref().map_err(|why| *why)?.status.as_deref() {
            Some("idle") => Ok(Status::Idle),
            Some("busy") => Ok(Status::Busy),
            Some("waiting") => Ok(Status::Waiting),
            _ => Err("the session has a status that nobody here knows"),
        }
    }

    /// Whether it may be woken now: not while a question or a permission is open in it. A busy one may, because the harness also says `busy`
    /// while only helpers work.
    pub fn may_wake(&self) -> Fact<bool> {
        match self.status() {
            Ok(Status::Idle | Status::Busy) => Fact::Is(true),
            Ok(Status::Waiting) => Fact::Is(false),
            Err(why) => Fact::NotKnown(why),
        }
    }

    /// Whether it may be watched: a person sits before it, and it began in the project's main checkout, which `main` says of a folder.
    pub fn may_be_watched(&self, main: impl Fn(&Path) -> Fact<bool>) -> Fact<bool> {
        let mine = match &self.0 {
            Ok(mine) => mine,
            Err(why) => return Fact::NotKnown(why),
        };
        match (mine.kind.as_deref(), mine.cwd.as_deref()) {
            (Some("interactive"), Some(folder)) => main(Path::new(folder)),
            (Some("interactive"), None) => Fact::NotKnown("the list of the sessions doesn't say in which folder it works"),
            (Some("background"), _) => Fact::Is(false),
            _ => Fact::NotKnown("the session is of a kind that nobody here knows"),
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
    /// The end of its last turn.
    pub end: Fact<TurnEnd>,
    /// Its row in the list.
    pub window: &'a Window,
}

impl Session for Claude<'_> {
    fn turn_end(&self) -> Fact<TurnEnd> {
        self.end.clone()
    }

    /// `busy` also stands there while only helpers work, which is why this is asked only when there were none.
    fn turn_runs(&self) -> Fact<bool> {
        match self.window.status() {
            Ok(Status::Idle) => Fact::Is(false),
            Ok(Status::Busy | Status::Waiting) => Fact::Is(true),
            Err(why) => Fact::NotKnown(why),
        }
    }
}

#[cfg(test)]
#[path = "claude_tests.rs"]
mod tests;

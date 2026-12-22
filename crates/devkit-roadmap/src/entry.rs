//! One entry: a decision or a piece of work.

use serde::{Deserialize, Serialize};
use toml::Value;
use toml::value::Datetime;

/// Where an entry stands. The states are fixed; a folder can only show another word for one ([`crate::Settings`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Written down, not looked at yet.
    Inbox,
    /// Wanted; its place in the file is its turn.
    Next,
    /// Someone works on it.
    Building,
    /// Handed back, under review.
    Review,
    /// A review cleared one exact commit; it waits for its landing or lands.
    Landing,
    /// Finished.
    Done,
    /// Put aside.
    Parked,
    /// Will not be done.
    Dropped,
}

impl State {
    /// Every state, in the order a card goes through them.
    pub const ALL: [State; 8] = [
        State::Inbox,
        State::Next,
        State::Building,
        State::Review,
        State::Landing,
        State::Done,
        State::Parked,
        State::Dropped,
    ];

    /// The word in the files.
    pub fn word(self) -> &'static str {
        match self {
            State::Inbox => "inbox",
            State::Next => "next",
            State::Building => "building",
            State::Review => "review",
            State::Landing => "landing",
            State::Done => "done",
            State::Parked => "parked",
            State::Dropped => "dropped",
        }
    }

    /// The state a word names.
    pub fn parse(word: &str) -> Option<State> {
        State::ALL.into_iter().find(|s| s.word() == word)
    }

    /// Nothing is left to do: the entry stands in the file of finished ones.
    pub fn finished(self) -> bool {
        matches!(self, State::Done | State::Dropped)
    }

    /// Work that has begun and has not ended.
    pub fn active(self) -> bool {
        matches!(self, State::Building | State::Review | State::Landing)
    }
}

/// What an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Something to do.
    #[default]
    Work,
    /// Something a person decided; it names its source.
    Decision,
}

impl Kind {
    /// The word in the files.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Work => "work",
            Kind::Decision => "decision",
        }
    }

    /// The kind a word names.
    pub fn parse(word: &str) -> Option<Kind> {
        [Kind::Work, Kind::Decision]
            .into_iter()
            .find(|k| k.word() == word)
    }
}

/// The one commit a review cleared.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cleared {
    /// The commit, at least 7 hex digits.
    pub head: String,
    /// The file or link of the review.
    pub review: String,
    /// When it was cleared.
    pub at: Datetime,
}

/// One entry. Only number, title, state and the day it was added are required.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// The number people say.
    pub id: u32,
    /// What it is, on one line.
    pub title: String,
    /// Where it stands.
    pub state: State,
    /// Work or a decision.
    #[serde(default)]
    pub kind: Kind,
    /// The entries it is for.
    #[serde(default)]
    pub serves: Vec<u32>,
    /// The entries that must be finished before it can start.
    #[serde(default)]
    pub needs: Vec<u32>,
    /// Who acts next.
    pub owner: Option<String>,
    /// Its branches; `name:branch` is a branch of another repository.
    #[serde(default)]
    pub branch: Vec<String>,
    /// The decision records it is about.
    #[serde(default)]
    pub adr: Vec<String>,
    /// Handed back while review was taken: it waits for the free place.
    #[serde(default)]
    pub ready: bool,
    /// The commit a review cleared.
    pub cleared: Option<Cleared>,
    /// Why it may pass the limit.
    pub urgent: Option<String>,
    /// The estimate.
    pub hours: Option<f64>,
    /// A real date from outside.
    pub due: Option<Datetime>,
    /// Where it comes from: a person's words with their time, a report, a review.
    pub source: Option<String>,
    /// How one sees that it is finished.
    pub done_when: Option<String>,
    /// The commit, run or file that proves it.
    pub evidence: Option<String>,
    /// The next step, short.
    pub note: Option<String>,
    /// Words to filter by.
    #[serde(default)]
    pub tags: Vec<String>,
    /// The day it was written down.
    pub added: Datetime,
    /// When work on it began.
    pub started: Option<Datetime>,
    /// When its state last changed.
    pub moved: Option<Datetime>,
}

impl Entry {
    /// An entry with the required fields only.
    pub fn new(id: u32, title: impl Into<String>, state: State, added: Datetime) -> Entry {
        Entry {
            id,
            title: title.into(),
            state,
            kind: Kind::Work,
            serves: Vec::new(),
            needs: Vec::new(),
            owner: None,
            branch: Vec::new(),
            adr: Vec::new(),
            ready: false,
            cleared: None,
            urgent: None,
            hours: None,
            due: None,
            source: None,
            done_when: None,
            evidence: None,
            note: None,
            tags: Vec::new(),
            added,
            started: None,
            moved: None,
        }
    }

    /// The fields that are set, in the one order they are written, shown and exported.
    pub fn fields(&self) -> Vec<(&'static str, Value)> {
        let text = |t: &Option<String>| t.clone().map(Value::String);
        let words = |l: &[String]| {
            (!l.is_empty()).then(|| Value::Array(l.iter().cloned().map(Value::String).collect()))
        };
        let numbers = |l: &[u32]| {
            (!l.is_empty())
                .then(|| Value::Array(l.iter().map(|n| Value::Integer(i64::from(*n))).collect()))
        };
        let all = [
            ("id", Some(Value::Integer(i64::from(self.id)))),
            (
                "kind",
                (self.kind != Kind::Work).then(|| Value::String(self.kind.word().into())),
            ),
            ("title", Some(Value::String(self.title.clone()))),
            ("state", Some(Value::String(self.state.word().into()))),
            ("serves", numbers(&self.serves)),
            ("needs", numbers(&self.needs)),
            ("owner", text(&self.owner)),
            ("branch", words(&self.branch)),
            ("adr", words(&self.adr)),
            ("ready", self.ready.then_some(Value::Boolean(true))),
            ("cleared", self.cleared.as_ref().map(cleared_value)),
            ("urgent", text(&self.urgent)),
            ("hours", self.hours.map(hours_value)),
            ("due", self.due.map(Value::Datetime)),
            ("source", text(&self.source)),
            ("done_when", text(&self.done_when)),
            ("evidence", text(&self.evidence)),
            ("note", text(&self.note)),
            ("tags", words(&self.tags)),
            ("added", Some(Value::Datetime(self.added))),
            ("started", self.started.map(Value::Datetime)),
            ("moved", self.moved.map(Value::Datetime)),
        ];
        all.into_iter()
            .filter_map(|(key, value)| Some((key, value?)))
            .collect()
    }

    /// The fields as JSON, dates as text.
    pub fn json(&self) -> serde_json::Value {
        serde_json::Value::Object(
            self.fields()
                .into_iter()
                .map(|(key, value)| (key.to_string(), json_of(&value)))
                .collect(),
        )
    }

    /// The names of the fields in which two versions of an entry differ.
    pub fn differs(&self, other: &Entry) -> Vec<&'static str> {
        let (mine, theirs) = (self.fields(), other.fields());
        let missing_in = |a: &[(&'static str, Value)], b: &[(&'static str, Value)]| {
            a.iter()
                .filter(|(key, value)| !b.iter().any(|(k, v)| k == key && v == value))
                .map(|(key, _)| *key)
                .collect::<Vec<_>>()
        };
        let mut names = missing_in(&mine, &theirs);
        for key in missing_in(&theirs, &mine) {
            if !names.contains(&key) {
                names.push(key);
            }
        }
        names
    }
}

fn cleared_value(c: &Cleared) -> Value {
    let mut table = toml::Table::new();
    table.insert("head".into(), Value::String(c.head.clone()));
    table.insert("review".into(), Value::String(c.review.clone()));
    table.insert("at".into(), Value::Datetime(c.at));
    Value::Table(table)
}

/// Whole hours are written without a point.
fn hours_value(hours: f64) -> Value {
    if hours.fract() == 0.0 && hours.abs() < 1e9 {
        return Value::Integer(hours as i64);
    }
    Value::Float(hours)
}

fn json_of(value: &Value) -> serde_json::Value {
    match value {
        Value::String(s) => serde_json::Value::from(s.as_str()),
        Value::Integer(n) => serde_json::Value::from(*n),
        Value::Float(f) => serde_json::Value::from(*f),
        Value::Boolean(b) => serde_json::Value::from(*b),
        Value::Datetime(d) => serde_json::Value::from(d.to_string()),
        Value::Array(a) => a.iter().map(json_of).collect(),
        Value::Table(t) => {
            serde_json::Value::Object(t.iter().map(|(k, v)| (k.clone(), json_of(v))).collect())
        }
    }
}

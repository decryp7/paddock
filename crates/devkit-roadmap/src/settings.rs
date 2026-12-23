//! The settings of a folder: everything a project may want another way. A missing file means the defaults.

use crate::entry::State;
use crate::format::{Problem, unreadable, version};
use serde::Deserialize;
use std::collections::BTreeMap;
use toml::value::Datetime;

/// How many entries with a branch may stand in a state at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    /// In building.
    pub building: usize,
    /// In review.
    pub review: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            building: 1,
            review: 1,
        }
    }
}

impl Limits {
    /// The limit of `state`; the others have none.
    pub fn of(&self, state: State) -> Option<usize> {
        match state {
            State::Building => Some(self.building),
            State::Review => Some(self.review),
            _ => None,
        }
    }
}

/// After how many days something is a warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Days {
    /// A branch without an entry, counted from its last commit.
    pub branch: u32,
    /// So long before an end date.
    pub date: u32,
    /// In building without a commit or a change.
    pub building: u32,
    /// In review.
    pub review: u32,
    /// In the inbox.
    pub inbox: u32,
    /// Among the wanted ones.
    pub next: u32,
}

impl Default for Days {
    fn default() -> Days {
        Days {
            branch: 2,
            date: 14,
            building: 2,
            review: 1,
            inbox: 7,
            next: 30,
        }
    }
}

/// Which end dates in the project's files are looked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Dates {
    /// The words before a date that make it an end; a space stands for a dash, an underline or nothing as well.
    pub words: Vec<String>,
    /// Paths, or patterns of paths, whose dates mean nothing (examples, tests).
    pub not_in: Vec<String>,
}

impl Default for Dates {
    fn default() -> Dates {
        Dates {
            words: [
                "review date",
                "review by",
                "end date",
                "ends on",
                "expires",
                "expires on",
                "delete by",
            ]
            .map(String::from)
            .to_vec(),
            not_in: Vec::new(),
        }
    }
}

/// `settings.toml` of a roadmap folder.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    #[serde(rename = "format")]
    _format: i64,
    /// The person the overview speaks to: entries with this owner wait for them. Without it, git's `user.name`.
    pub me: Option<String>,
    /// The day the roadmap began to count: no branch, end date or age from before it is a warning.
    pub from: Option<Datetime>,
    /// The words an entry may be tagged with.
    pub tags: Vec<String>,
    /// The limits.
    pub limits: Limits,
    /// After how many days something is a warning.
    pub days: Days,
    /// The folders of the decision records, from the top of the project, each under the name its records have: `site = "docs/adr"`
    /// makes `site/0012` of `docs/adr/0012-a-title.md`. A project without records says `adr = {}`.
    pub adr: BTreeMap<String, String>,
    /// The folders whose texts are searched too, from the roadmap's own folder.
    pub notes: Vec<String>,
    /// The files of the project, or folders of it, whose texts are searched too, from the top of the project.
    pub texts: Vec<String>,
    /// The end dates in the project's files.
    pub dates: Dates,
    /// Another word shown for a state.
    pub names: BTreeMap<State, String>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            _format: 0,
            me: None,
            from: None,
            tags: Vec::new(),
            limits: Limits::default(),
            days: Days::default(),
            adr: BTreeMap::from([("adr".into(), "docs/adr".into())]),
            notes: Vec::new(),
            texts: Vec::new(),
            dates: Dates::default(),
            names: BTreeMap::new(),
        }
    }
}

impl Settings {
    /// The settings in `text`; `file` is the name used in a problem.
    ///
    /// # Errors
    ///
    /// Text that is no TOML, another format, an unknown key or state, a `from` that is no day.
    pub fn parse(file: &str, text: &str) -> Result<Settings, Problem> {
        version(file, text)?;
        let settings: Settings = toml::from_str(text).map_err(|e| unreadable(file, text, &e))?;
        let day = |at: &Datetime| at.date.is_some() && at.time.is_none();
        if settings.from.as_ref().is_some_and(|at| !day(at)) {
            return Err(Problem {
                file: file.into(),
                line: None,
                what: "`from` is no day".into(),
                next: "Write it like 2026-03-02.".into(),
            });
        }
        Ok(settings)
    }

    /// The word shown for `state`.
    pub fn name(&self, state: State) -> &str {
        self.names.get(&state).map_or(state.word(), String::as_str)
    }
}

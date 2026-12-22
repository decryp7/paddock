//! The settings of a folder: everything a project may want another way. A missing file means the defaults.

use crate::entry::State;
use crate::format::{Problem, unreadable, version};
use serde::Deserialize;
use std::collections::BTreeMap;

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

/// `settings.toml` of a roadmap folder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    #[serde(default, rename = "format")]
    _format: i64,
    /// The person the overview speaks to: entries with this owner wait for them. Without it, git's `user.name`.
    pub me: Option<String>,
    /// The words an entry may be tagged with.
    #[serde(default)]
    pub tags: Vec<String>,
    /// The limits.
    #[serde(default)]
    pub limits: Limits,
    /// Another word shown for a state.
    #[serde(default)]
    pub names: BTreeMap<State, String>,
}

impl Settings {
    /// The settings in `text`; `file` is the name used in a problem.
    ///
    /// # Errors
    ///
    /// Text that is no TOML, another format, an unknown key or state.
    pub fn parse(file: &str, text: &str) -> Result<Settings, Problem> {
        version(file, text)?;
        toml::from_str(text).map_err(|e| unreadable(file, text, &e))
    }

    /// The word shown for `state`.
    pub fn name(&self, state: State) -> &str {
        self.names.get(&state).map_or(state.word(), String::as_str)
    }
}

//! A value of the agent with the time when it was read. What the agent keeps for a while goes out as this, so nobody can take a kept
//! value for one of now.

use crate::time::Timestamp;
use serde::{Deserialize, Serialize};

/// What the asker wants. It stands beside the request ([`crate::protocol::Message::Request`]), so whoever looks at the request, such as
/// for its rights, sees the same one either way.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Wants {
    /// A kept answer is good enough, with its time.
    #[default]
    WhatIsKept,
    /// A person said "Read again": it is read now.
    Anew,
}

/// Whether a newer value comes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Newer {
    /// Nobody reads one.
    #[default]
    None,
    /// It is being read. Whoever asks again in a moment gets it.
    IsRead,
    /// It could not be read, and why.
    Failed(String),
}

/// A value and when it was read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadAt<T> {
    at: Timestamp,
    newer: Newer,
    value: T,
}

impl<T> ReadAt<T> {
    /// `value` as it was at `at`: the moment when the reading began, so that the value is never older than it says.
    pub fn new(value: T, at: Timestamp) -> Self {
        ReadAt {
            at,
            newer: Newer::None,
            value,
        }
    }

    /// The same, with what is known of a newer one.
    pub fn with_newer(self, newer: Newer) -> Self {
        ReadAt { newer, ..self }
    }

    /// When it was read.
    pub fn at(&self) -> Timestamp {
        self.at
    }

    /// Whether a newer one comes.
    pub fn newer(&self) -> &Newer {
        &self.newer
    }

    /// The value. Whoever shows it shows [`ReadAt::at`] too.
    pub fn value(&self) -> &T {
        &self.value
    }

    /// The value for a decision that needs no time.
    pub fn into_value(self) -> T {
        self.value
    }

    /// Something made of the value. It is from the same time.
    pub fn map<U>(self, make: impl FnOnce(T) -> U) -> ReadAt<U> {
        ReadAt {
            at: self.at,
            newer: self.newer,
            value: make(self.value),
        }
    }
}

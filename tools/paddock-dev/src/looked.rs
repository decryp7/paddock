//! What a view may say when it found nothing. "None" is a claim about what was read, so it is made here only: from how many things were read and
//! which ones could not be. With nothing read it is no "none" but "not measured" (ER-33, ER-21: a sentence that claims more than was read was
//! written in six views). `tests/it/says_none.rs` refuses such a sentence that is written beside it.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

/// How many unread things are named; the rest are counted.
const NAMED: usize = 5;

/// What was read to answer a question.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Looked {
    one: &'static str,
    many: &'static str,
    read: usize,
    unread: Vec<String>,
}

impl Looked {
    /// What was read, itself and not a number somebody wrote: a list of things called `one` and `many`, or the `Result` or `Option` of one.
    pub fn at(read: impl IntoIterator, one: &'static str, many: &'static str) -> Looked {
        Looked {
            one,
            many,
            read: read.into_iter().count(),
            unread: Vec::new(),
        }
    }

    /// The same, and `unread` could not be: each with its name, and why when that is known.
    pub fn without(mut self, unread: impl IntoIterator<Item = String>) -> Looked {
        self.unread.extend(unread);
        self
    }

    /// How many were read.
    pub fn read(&self) -> usize {
        self.read
    }

    /// That there is no `what` in it: a thing that would have been found, in the singular or the plural.
    pub fn none(&self, what: &str) -> String {
        match self.read {
            0 => format!(
                "not measured whether there is any {what}: no {} was read{}",
                self.one,
                self.missed()
            ),
            _ => format!("no {what} in {}", self.those()),
        }
    }

    /// What was read and what was not, to stand behind a sentence about what was found in it.
    pub fn those(&self) -> String {
        let missed = self.missed();
        match self.read {
            1 => format!("the 1 {} that was read{missed}", self.one),
            n => format!("the {n} {} that were read{missed}", self.many),
        }
    }

    /// The ones that could not be read, to stand behind any sentence about the others; empty when all were.
    pub fn missed(&self) -> String {
        if self.unread.is_empty() {
            return String::new();
        }
        let named = self.unread[..self.unread.len().min(NAMED)].join("; ");
        let more = match self.unread.len().saturating_sub(NAMED) {
            0 => String::new(),
            n => format!("; and {n} more"),
        };
        format!("; not read: {} ({named}{more})", self.unread.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn none_is_said_only_of_what_was_read() {
        let logs = |n| Looked::at(0..n, "log", "logs");
        assert_eq!(logs(3).none("warning"), "no warning in the 3 logs that were read");
        assert_eq!(
            logs(1).without(["b: gone".to_string()]).none("warning"),
            "no warning in the 1 log that was read; not read: 1 (b: gone)"
        );
        let nothing = logs(0).without((0..7).map(|n| n.to_string())).none("warning");
        assert_eq!(
            nothing,
            "not measured whether there is any warning: no log was read; not read: 7 (0; 1; 2; 3; 4; and 2 more)"
        );
        let folder = |read: Result<(), &str>| Looked::at(read, "folder", "folders").none("file");
        assert_eq!(folder(Ok(())), "no file in the 1 folder that was read");
        assert!(folder(Err("gone")).starts_with("not measured"));
    }
}

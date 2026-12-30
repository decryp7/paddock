//! What our tools tell the launcher about their own work ([`paddock_run::programs::tell`]): whether a result was reused or made again, and
//! what a service outside answered. Below no launcher nothing is written.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_run::programs::{Answer, AnswerWord, Fact, Id, Key, MissReason, Reuse, ReuseAnswer, Service, Slug};
use std::time::Duration;

/// Tells the launcher `facts`. When they cannot be written, a line in the step's log says it: its record is without them, which looks as if
/// there were none.
pub fn tell(facts: impl IntoIterator<Item = Fact>) {
    if let Some(line) = not_whole(paddock_run::programs::tell(facts)) {
        eprintln!("{line}");
    }
}

/// The line for facts that could not be written.
fn not_whole(told: std::io::Result<()>) -> Option<String> {
    let e = told.err()?;
    Some(format!(
        "facts: the record of this step is not whole, what this tool did could not be written into it: {e}"
    ))
}

/// A result that was asked for under `key`: taken over (from this run when it is known), or made again and why. `None` for a key or kind that
/// cannot stand in a record.
pub fn reuse(kind: &str, key: &str, answer: Result<Option<&str>, MissReason>) -> Option<Fact> {
    Some(Fact::Reuse(Reuse {
        key: Key::new(key)?,
        kind: Slug::new(kind)?,
        answer: match answer {
            Ok(from) => ReuseAnswer::Hit(from.and_then(Id::new)),
            Err(why) => ReuseAnswer::Miss(why),
        },
    }))
}

/// One piece of work of a service outside, its tries together.
pub fn service(name: &str, tries: usize, took: Duration, answered: bool) -> Option<Fact> {
    Some(Fact::Service(Service {
        service: Slug::new(name)?,
        tries: u32::try_from(tries).unwrap_or(u32::MAX),
        duration_ms: u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
        answer: Answer::Word(if answered { AnswerWord::Ok } else { AnswerWord::Unreachable }),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facts_that_cannot_be_written_are_said() {
        let dir = tempfile::tempdir().unwrap();
        let write = |file: &str| not_whole(std::fs::write(dir.path().join(file), "x"));
        assert_eq!(write("facts.clef"), None);
        let said = write("no such folder/facts.clef").unwrap();
        assert!(
            said.starts_with("facts: the record of this step is not whole") && said.contains("os error"),
            "{said}"
        );
    }
}

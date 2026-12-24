//! What our tools tell the launcher about their own work ([`paddock_throttle::programs::tell`]): whether a result was reused or made again, and
//! what a service outside answered. Below no launcher nothing is written.

use paddock_throttle::programs::{Answer, AnswerWord, Fact, Id, Key, MissReason, Reuse, ReuseAnswer, Service, Slug};
use std::time::Duration;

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

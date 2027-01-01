//! Exact counts of calls and objects in a .NET program (roadmap 1051, 1599).
//!
//! Debrief starts the program with this library inside it. .NET then tells the library about each call, each new object and each collection.
//! The library adds them up and writes one small NetTrace file, again and again, so that the results survive a hard end of the program.
//!
//! **Deciding stands in pure modules, without .NET, clock, files or unsafe code:**
//!
//! | Module | Takes | Gives |
//! |---|---|---|
//! | [`settings`] | the variables of this start | typed settings, or a refusal with its reason |
//! | [`signature`] | the bytes that describe a method's parameters | their types, or why they can't be read |
//! | [`names`] | type, outer types, arguments, method | one name, cut at a limit |
//! | [`who`] | numbers of methods and types | the cases "outside", "not known" and "free" as types, never as numbers |
//! | [`stack`] | enter and end of calls, with a time | the finished call with its total and own time |
//! | [`counts`] | one call, caller or object | sums for each thread, added up; a full table says how much is missing |
//! | [`recorder`] | what .NET reports on one thread | `stack` and `counts` put together |
//! | [`small`] | .NET's question "may I melt this method?" | the answer, and the note "at least N" |
//! | [`heap`] | objects, references and roots | counts, sizes, growth, what holds an object, moved objects |
//! | [`request`] | the text in which Debrief asks for a picture | the label and the types, or why not |
//! | [`report`] | all of that | events of Debrief's own in NetTrace, and back |
//!
//! `runtime` is the only module that talks to .NET, and the only one with unsafe code.

#![cfg_attr(
    test,
    allow(clippy::unwrap_used, clippy::expect_used, reason = "a test may stop at the first surprise")
)]

pub mod counts;
pub mod heap;
pub mod limits;
pub mod names;
pub mod recorder;
pub mod report;
pub mod request;
pub mod settings;
pub mod signature;
pub mod small;
pub mod stack;
pub mod who;

#[cfg(feature = "runtime")]
pub mod runtime;

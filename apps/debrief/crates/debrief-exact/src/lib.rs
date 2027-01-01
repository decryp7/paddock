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
//!
//! **Always ship it with Debrief's profile `dist`.** Measured on a Mac with .NET 10 on 2 January 2027, what one call costs: 8.5 ns when calls are
//! only counted and 13.1 ns with times there; 10.3 and 15.3 ns with Cargo's ordinary release settings. A panic has to unwind: the library catches
//! its own faults, and with `panic = "abort"` one of them would end the program it sits in.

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

#[cfg(test)]
mod tests {
    /// The settings that the speed was measured with, and nothing that ends a program of somebody else.
    #[test]
    fn debrief_ships_with_the_settings_that_this_library_needs() {
        let all: toml::Table = include_str!("../../../Cargo.toml").parse().unwrap();
        let of = |profile: &str| {
            all["profile"]
                .get(profile)
                .cloned()
                .unwrap_or(toml::Value::Table(toml::Table::new()))
        };
        let (dist, release) = (of("dist"), of("release"));
        assert_eq!(dist["lto"].as_str(), Some("thin"));
        assert_eq!(dist["codegen-units"].as_integer(), Some(1));
        assert!(
            dist.get("panic").is_none() && release.get("panic").is_none(),
            "a caught fault needs unwinding"
        );
    }
}

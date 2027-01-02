//! The timeline: thousands of lanes over any length of time. What is drawn depends on the picture and not on the store, and no frame waits for
//! an answer: it shows what is there, stretched or added up, and marks it as rough.
//!
//! `page` is the window's side, and `source` is where the counts come from. All others are pure: they know neither the kit nor a clock.

pub mod ask;
pub mod counts;
pub mod draw;
pub mod frames;
pub mod hold;
pub mod known;
pub mod lanes;
pub mod notes;
pub mod page;
#[cfg(feature = "test-support")]
pub mod prepared;
pub mod rows;
pub mod runs;
pub mod several;
pub mod source;
pub mod step;
pub mod tiles;
pub mod view;
pub mod words;

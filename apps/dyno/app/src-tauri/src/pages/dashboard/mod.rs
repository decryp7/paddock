//! The first page: how the computer stands now, in widgets that the person arranges.
//!
//! [`facts`] is what is known, [`model`] puts it into words, [`source`] asks the engine, and the rest draws.

mod charts;
mod facts;
mod keeper;
mod model;
mod options;
mod source;
mod tiles;
mod view;

pub(crate) use model::score;
pub(crate) use tiles::draw_score;
pub use view::Dashboard;

/// How well the computer does, in a colour and a word.
pub(crate) fn grade(grade: dyno_core::health::Grade) -> (crate::pages::parts::Tone, &'static str) {
    let (tone, word) = model::grade(grade);
    (tone.into(), word)
}

#[cfg(test)]
mod tests;

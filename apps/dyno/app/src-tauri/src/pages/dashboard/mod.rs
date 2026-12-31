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

pub use view::Dashboard;

#[cfg(test)]
mod tests;

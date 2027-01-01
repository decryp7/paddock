//! How long the drives and the battery will last, from how they have worn so far. The agent forecasts; the page draws it.

mod model;
#[cfg(test)]
mod tests;
mod view;

pub use view::Lifespan;

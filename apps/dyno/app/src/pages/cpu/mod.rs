//! The processor: each core now, the hottest apps, and the load of each core over time.

mod model;
#[cfg(test)]
mod tests;
mod view;

pub use view::Processor;

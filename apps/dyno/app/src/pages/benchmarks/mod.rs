//! Benchmarks: measures the processor, the memory, the drives and the graphics when the person asks for it, and compares two runs.

mod art;
mod asks;
mod card;
mod choice;
mod form;
mod results;
mod tables;
#[cfg(test)]
mod tests;
mod view;

pub use view::Benchmarks;

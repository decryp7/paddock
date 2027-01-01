//! Why the computer is slow: the likeliest causes with their numbers. A check only reads.

pub(crate) mod checks;
mod model;
#[cfg(test)]
mod tests;
mod view;

pub(crate) use checks::checks;
pub use view::WhySlow;

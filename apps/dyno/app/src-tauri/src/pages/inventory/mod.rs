//! What is installed in the computer, drawn from what the agent reads: the memory in its slots, the processor and the drives.

pub(super) mod art;
mod chip;
mod model;
#[cfg(test)]
mod tests;
mod view;

pub(super) use model::Drive;
pub use view::Inventory;

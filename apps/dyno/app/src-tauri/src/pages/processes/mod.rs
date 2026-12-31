//! Every app and process, with what each one uses, and the details of one. Nothing here changes a process.

mod details;
mod facts;
mod list;
mod model;
#[cfg(test)]
mod tests;
mod view;

pub use view::{find, Processes};

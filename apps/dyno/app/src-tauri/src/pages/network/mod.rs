//! Which programs are connected to what, and which ports others can reach. The page only looks: nothing here closes a connection or changes
//! a firewall.

mod details;
mod facts;
mod list;
mod model;
mod ports;
#[cfg(test)]
mod tests;
mod view;

pub use view::{show_country, Network};

/// What opens an address on the lookup site. The settings name it too.
pub(crate) const LOOK_UP: &str = "Look up address in the browser";

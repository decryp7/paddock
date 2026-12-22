//! See Cargo.toml.

pub const MAX_PATH: usize = 200;
#[path = "../../../../../../../apps/dyno/crates/dyno-core/src/counters/path.rs"]
mod path;
pub use path::{CounterError, CounterPath};

pub struct CounterReading {
    pub path: String,
}
impl CounterReading {
    pub fn with_thresholds(self, _: &crate::widgets::Thresholds) -> Self {
        self
    }
}

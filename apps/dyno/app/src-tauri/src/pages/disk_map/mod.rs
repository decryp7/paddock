//! The disk map: what takes the space on a volume or in a folder. It only reads; nothing is deleted, moved or renamed.

mod draw;
mod list;
mod model;
mod rings;
mod view;
mod words;

pub use view::DiskMap;

/// The button that scans the map once more. The settings name it too.
pub(crate) const SCAN_AGAIN: &str = "Scan again";

#[cfg(test)]
mod tests;
#[cfg(test)]
mod window_tests;

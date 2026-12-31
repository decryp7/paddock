//! The disk map: what takes the space on a volume or in a folder. It only reads; nothing is deleted, moved or renamed.

mod draw;
mod list;
mod model;
mod rings;
mod view;
mod words;

pub use view::DiskMap;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod window_tests;

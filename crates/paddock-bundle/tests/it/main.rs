//! The integration tests of this crate, one binary.

mod exe;
mod hashes;
mod icon;
#[cfg(windows)]
mod installer;
mod linked;
#[cfg(target_os = "macos")]
mod mac;
mod manifest;
mod start;
mod support;
mod template;
mod tree;
mod windows;

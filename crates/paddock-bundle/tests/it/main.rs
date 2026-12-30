//! The integration tests of this crate, one binary.

mod hashes;
mod icon;
mod linked;
#[cfg(target_os = "macos")]
mod mac;
mod manifest;
mod support;
mod tree;

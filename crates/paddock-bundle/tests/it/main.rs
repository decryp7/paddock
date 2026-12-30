//! The integration tests of this crate, one binary.

mod appimage;
mod deb;
mod exe;
mod hashes;
mod icon;
#[cfg(windows)]
mod installer;
mod linked;
mod linux_app;
#[cfg(target_os = "macos")]
mod mac;
mod manifest;
mod support;
mod tree;
mod windows;

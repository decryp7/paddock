//! The integration tests of this crate, one binary.

mod appimage;
mod deb;
mod exe;
mod hashes;
mod icon;
#[cfg(windows)]
mod installer;
#[cfg(unix)]
mod judged;
mod linked;
mod linux_app;
#[cfg(target_os = "macos")]
mod mac;
mod manifest;
mod packages;
mod release;
mod start;
mod support;
mod template;
mod tree;
mod updates;
mod windows;

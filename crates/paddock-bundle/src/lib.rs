//! Packs an app. One file per app, `bundle.toml`, says what is in it, and everything here works from that file.
//!
//! 1. [`Manifest::parse`] reads `bundle.toml`. An unknown field is refused, so that a misspelt one can't be overlooked.
//! 2. [`macos::items`] says what the finished app consists of: the [`Item`]s. Nothing is written yet.
//! 3. [`stage::write`] writes them into a new folder, and [`macos::seal`] seals the app.
//! 4. [`check::app`] compares a finished app with `bundle.toml`: every file, the seal, the libraries, and whether each program starts.
//!
//! For Windows [`windows::folder`] compares the folder, and [`installer::make`] packs it.
//! For Linux [`deb`] and [`appimage`] each have their own `items`, `pack` and `check`.
//!
//! The program `paddock-bundle` does all of it for one app: [`programs`] builds, [`packages`] packs and compares.
//!
//! [`Hashes`] go from one step to the next, because the steps run in different jobs: a file that was changed in between is found.
//!
//! A package is made for a [`Purpose`]: a release is built with the public key for updates and, on a Mac, sealed as [`Signer::Identity`]. The
//! secret half of that key is not needed and never read here.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod appimage;
pub mod check;
pub mod deb;
pub mod elf;
pub mod exe;
mod hashes;
pub mod icon;
pub mod installer;
pub mod linked;
pub mod linux;
pub mod mac_packages;
pub mod macos;
pub mod manifest;
pub mod packages;
mod pinned;
pub mod programs;
mod ran;
pub mod release;
pub mod stage;
pub mod updates;
pub mod windows;

pub use hashes::Hashes;
pub use manifest::{Manifest, ManifestError, SETUP};
pub use paddock_codesign::{Certificate, Signer};
pub use stage::{BundleError, Content, Item, Purpose, Source};

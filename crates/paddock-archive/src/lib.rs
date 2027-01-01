//! Safe archive unpacking (plan X24): zip, tar, tar.gz and tar.xz from the network or a user, into a folder, without trusting a
//! single byte of it.
//!
//! - [`extract`] unpacks all or nothing: into a staging folder beside the destination, then a rename swaps it in. A failure, a
//!   limit or a cancel removes the staging folder and leaves the old destination as it was.
//! - Every name is parsed once ([`Limits`], `..`, absolute paths, drive letters, backslashes, control characters, Windows device
//!   names and case-only duplicates are refused); files are created with `create_new`, so nothing is overwritten.
//! - [`Limits`] cap entries, file size, total size, the expansion ratio against the archive's size (a zip bomb), depth and path
//!   length; the caps are checked while writing, not after.
//! - [`Links`] says what happens to symbolic and hard links: refused, skipped, copied (target resolved inside the tree) or kept as
//!   relative links that cannot point out of the tree. Devices, fifos and sockets are never created.
//! - [`Layout`] keeps, strips or flattens the tree; a name filter picks the wanted entries (the runtimes unpack only their
//!   programs and libraries).
//! - [`expand_xz`] unpacks a single file that was packed as `.xz`, with the same limits.
//! - Progress and cancel go through [`Control`]; [`extract_job`] runs it as a `paddock-jobs` job.
//!
//! Formats are recognised from the content ([`Format::sniff`]). Zstd is not supported (no app needs it yet). The readers
//! never panic on any input (a fuzz target lives in `fuzz/`).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

mod control;
mod error;
mod job;
pub mod limits;
mod name;
mod options;
mod readers;
mod stage;
#[cfg(feature = "xz")]
mod unxz;
mod writer;

pub use control::{Control, NoControl};
pub use error::{ArchiveError, Result};
pub use job::extract_job;
pub use options::{
    DEFAULT_MAX_DEPTH, DEFAULT_MAX_ENTRIES, DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_PATH_LEN,
    DEFAULT_MAX_RATIO, DEFAULT_MAX_TOTAL_BYTES, Filter, Layout, Limits, Links, Modes, Options,
};
pub use readers::Format;
#[cfg(feature = "xz")]
pub use stage::expand_xz;
pub use stage::extract;
pub use writer::Report;

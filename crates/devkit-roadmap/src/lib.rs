//! One place for decisions, work and todos.
//!
//! - [`Entry`]: one type for a decision and for work; what git, a CI server or a landing already records is not in it.
//! - [`Roadmap`]: the open and the finished entries. The order of the open ones is the order of work. [`Roadmap::check`] judges the
//!   whole of it; the state changes ([`Roadmap::start`], [`Roadmap::hand_back`], [`Roadmap::cleared`], ...) hold the limits.
//! - [`Stand`]: one table of where an entry can stand and what brings it on, so that no state is a dead end.
//! - [`Store`]: the folder with the two files. A write takes one lock, reads, makes one change, checks everything, replaces the files,
//!   commits, lets go and then pushes. A hand edit is committed first, by itself; a broken one is named and nothing is written.
//! - [`find`] and [`Roadmap::ask`]: the search before a question goes to a person, and the question.
//! - [`Sight`]: what the machine and the repository know (live worktrees, branches, files, a landing that runs, a commit that still holds). Every
//!   question is optional: one that nobody answers is printed as "not measured", never taken as "all is well".
//! - [`overview`] and [`warnings`]: the one page and what is wrong on it; [`board`]: every entry as a card in one HTML file, with what a
//!   caller knows [`Beside`] the entries.
//! - [`Frame`] and [`Html`]: what every page of ours is put together with, here and in a caller.
//!
//! The crate names no repository, server, host or person: those are settings of the folder ([`Settings`]) or answers of the caller.
//! The format of the files is described in `FORMAT.md` beside this crate's manifest.

#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

mod beside;
mod board;
mod cards;
mod changes;
mod ends;
mod entry;
mod find;
mod format;
mod landing_times;
mod links;
mod merges;
mod page;
mod roadmap;
mod settings;
mod sight;
mod still;
mod store;
mod time;
mod view;
mod watch;
mod ways;

pub use beside::{Beside, Change, Links, Main, MainState, Mask, Merge, Repository, Run, Shelf};
pub use board::{BOARD_MARK, Board, board};
pub use cards::{Card, Link, LongNote, LongNotes, Place};
pub use changes::{Clearance, Fields, Landing, StartAs};
pub use entry::{Cleared, Entry, Kind, State};
pub use find::{Found, Hit, about_record, find};
pub use format::{FORMAT, Problem, parse, parse_new, render};
pub use landing_times::edit_says;
pub use page::{Attribute, Frame, Html, Script, folded, jump, list};
pub use roadmap::{Fault, NOTE_MAX, Refusal, Roadmap};
pub use settings::{Dates, Days, Limits, Settings};
pub use sight::{Blind, Branch, Line, Record, Seen, Sight, Text};
pub use still::idle;
pub use store::{
    DONE_FILE, Error, MERGES_FILE, NOTES_FOLDER, OPEN_FILE, Push, SETTINGS_FILE, Snapshot, Store,
    Written,
};
pub use time::{Now, length, moment};
/// A date or a moment as the files hold it.
pub use toml::value::Datetime;
pub use view::{Filter, Overview, Warning, overview, show, warnings};
pub use ways::{Stand, Way};

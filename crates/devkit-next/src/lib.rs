//! What stands still, and what its next step is.
//!
//! - [`Eyes`]: the port to the machine, the repository and the server. Each answer is a [`Fact`]: a value, "not known" with a reason, or
//!   "this project has none".
//! - [`Facts::read`]: asks the eyes about every entry that somebody has begun.
//! - [`judge`]: decides, and does nothing else. A [`Finding`] needs all its facts; what is not known stands in [`Judged::not_known`].
//! - [`due`]: what somebody is woken for now, with every brake, and [`Record`]: what was seen and said, which the caller keeps.
//! - [`step`]: which session is watched ([`Place`]), after each thing that a session says about itself.
//! - [`Watcher`]: what the program does next that watches over a session, and [`Quiet`]: when it wakes nobody.
//! - [`page`] and [`json`]: the same for a person and for a program. The commands on it are the caller's ([`Steps`]).
//! - [`wake`]: the few lines that wake a session.
//! - [`Session`] and [`helpers`]: how many helpers work in a session of agents. The adapter of a harness is the caller's.
//! - [`Without`]: what a project says it doesn't have.
//!
//! The crate names no project, server, person or tool.

#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

mod due;
mod fact;
mod finding;
mod kept;
mod place;
mod quiet;
mod record;
mod said;
mod sign;
mod watch;
mod without;

pub use due::{CheckIn, Due, due};
pub use fact::{
    Active, AfterLanding, CiServer, Clearance, Eyes, Fact, Facts, Landing, Nightly, RedRun, Stage,
    Work,
};
pub use finding::{Finding, Judged, Kind, Maybe, NotKnown, What, judge};
pub use kept::Unread;
pub use place::{Answer, Asker, Event, Idle, Pause, Place, Process, Watching, step, watching};
pub use quiet::Quiet;
pub use record::Record;
pub use said::{FROM, Steps, Why, json, page, prompt, wake};
pub use sign::{Run, Session, Silence, TurnEnd, helpers};
pub use watch::{Around, End, Next, WATCH_LASTS, Watcher};
pub use without::Without;

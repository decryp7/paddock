//! `run`: runs one command (a build, a test run, a typed tool) and says what became of it. The command keeps its output, its exit code
//! and its signals; beside it there are a run log, a record of the programs it started, a limit when it was given one, and a troubleshooting
//! log in CLEF (rule 56). Nothing queues here; the first compile or test step of a run waits while the machine is full ([`room`]).
//!
//! Every read tolerates the file vanishing, deletions name exact paths, commands are masked before they are kept, and a process is known by
//! its pid and its start (rule 53).

#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod boot;
pub mod capture;
mod cli;
pub use cli::{knows_option, of_the_earlier_name};
pub mod clock;
pub mod config;
mod disk;
pub mod exit;
pub mod front;
mod guard;
pub use guard::build_dirs;
use paddock_proc::hang;
pub mod history;
pub mod launch;
mod log;
pub mod machine;
pub mod mask;
mod places;
pub mod program;
pub mod programs;
mod quiet;
pub mod room;
pub mod rules;
pub mod runner;
mod running;
pub mod safe;
pub mod session;
pub mod timefmt;
mod userdb;
pub mod warnings;

/// What the tests in `tests/` need beyond what a user of this crate may name (rule 99).
#[cfg(any(test, feature = "test-support"))]
pub mod testing {
    pub use crate::front::{settings::FILE as FRONT_SETTINGS, shim::NOT_RECORDED};
    pub use crate::guard::{config_target_dirs, target_dir_in, violation};
    pub use crate::log::Logger;
    pub use crate::places::Host;
}

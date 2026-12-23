//! `run`: runs one command (a build, a test run, a typed tool) and says what became of it. The command keeps its output, its exit code
//! and its signals; beside it there are a run log, a record of the programs it started, a limit when it was given one, and a troubleshooting
//! log in CLEF (rule 56). Every step starts at once: nothing queues here (decision 584 of 2026-12-17).
//!
//! Every read tolerates the file vanishing, deletions name exact paths, commands are masked before they are kept, and a process is known by
//! its pid and its start (rule 53).

pub mod boot;
pub mod capture;
pub mod cli;
pub mod clock;
pub mod config;
pub mod exit;
pub mod front;
pub mod guard;
pub use paddock_proc::hang;
pub mod history;
pub mod launch;
pub mod log;
pub mod machine;
pub mod mask;
pub mod places;
pub mod probe;
pub mod procs;
pub mod program;
pub mod programs;
pub mod quiet;
pub mod runner;
pub mod safe;
pub mod session;
pub mod status;
pub mod timefmt;
pub mod userdb;

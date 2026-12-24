//! `run`: runs one command (a build, a test run, a typed tool) and says what became of it. The command keeps its output, its exit code
//! and its signals; beside it there are a run log, a record of the programs it started, a limit when it was given one, and a troubleshooting
//! log in CLEF (rule 56). Nothing queues here; the first compile or test step of a run waits while the machine is full ([`room`]).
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
pub mod room;
pub mod runner;
pub mod running;
pub mod safe;
pub mod session;
pub mod timefmt;
pub mod userdb;

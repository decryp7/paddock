//! Run timelines (decision 834 of 2026-12-20, package 1 of the run-visibility plan, section 1): one run, drawn as a timeline from data we
//! already have, written as a trace file that Perfetto opens.
//!
//! - [`model`] and [`trace`] are the generic core: spans on groups and lanes, "not measured" as a kind of span, and the trace writer.
//!   They name no project, host, server or CI product and use nothing from outside this folder, so the folder moves into a crate as
//!   a file move (package 2). A test reads them and [`crate::run_settings`] for such names.
//! - [`adapt_ci`] turns what the CI server and the landing's own event file say into the model; it is the only place that knows them.
//! - [`landing_events`] reads the CLEF event file of `./dev land` for one run.
//! - [`schedule`] and [`worklog`] are core too: the chain of jobs that set a run's length, what a run would have taken with less work,
//!   and what a job did when, by its log. [`why`] feeds them from the server and the landing files, and [`why_text`] writes the answer.
//! - [`log`] is what a run printed, why it is red and what its steps started; [`programs`] reads the launcher's records for it, and
//!   `machines` puts all machines of a run side by side at the time a test failed.
//! - [`watch`] is what runs now, on this machine and in the CI.
//! - [`report`] is what a run's page and its file for programs say: the types only, one for each section. [`page`] draws it, and
//!   [`report_file`] is the file.
//! - [`crate::run_settings`] reads `docs/runs.toml`: what is recorded of the programs a step runs, the judge's limits and each program's kind and
//!   what [`why`] needs to know of the CI's jobs and logs.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod adapt_ci;
pub mod advice;
mod before;
pub mod compare;
#[cfg(test)]
mod compare_tests;
pub mod dev_waits;
mod earlier_pages;
mod facts;
pub mod here;
pub mod landing_events;
mod load;
pub mod log;
#[cfg(test)]
mod log_tests;
mod machines;
pub mod model;
pub mod needs;
pub mod page;
pub mod programs;
pub mod read;
#[cfg(test)]
pub(crate) mod read_tests;
#[cfg(test)]
pub(crate) use read_tests::PAGE_SHAPES;
mod repeat;
pub mod report;
pub mod report_file;
pub mod reused;
#[cfg(test)]
mod sample_tests;
pub mod schedule;
pub mod seen;
mod step_begin;
pub mod test_times;
#[cfg(test)]
mod test_times_tests;
pub mod trace;
pub mod warnings;
pub mod watch;
#[cfg(test)]
mod watch_tests;
pub mod why;
#[cfg(test)]
mod why_tests;
pub mod why_text;
pub mod worklog;

#[cfg(test)]
mod tests;

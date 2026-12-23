//! Run timelines (decision 834 of 2026-12-20, package 1 of the run-visibility plan, section 1): one run, drawn as a timeline from data we
//! already have, written as a trace file that Perfetto opens.
//!
//! - [`model`] and [`trace`] are the generic core: spans on groups and lanes, "not measured" as a kind of span, and the trace writer.
//!   They name no project, host, server or CI product and use nothing from outside this folder, so the folder moves into a crate as
//!   a file move (package 2). A test reads them and [`settings`] for such names.
//! - [`adapt_ci`] turns what the CI server and the landing's own event file say into the model; it is the only place that knows them.
//! - [`landing_events`] reads the CLEF event file of `./dev land` for one run.
//! - [`settings`] reads `docs/runs.toml`: what is recorded of the programs a step runs, the judge's limits and each program's kind.

pub mod adapt_ci;
pub mod landing_events;
pub mod model;
pub mod settings;
pub mod trace;

#[cfg(test)]
mod tests;

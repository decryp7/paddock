//! The plan job's edge of the plan record ([`crate::escape`]): the file the plan job writes and the scope line it adds ([`cmd`]); the
//! artifact that carries it is read by [`crate::ci_runs::artifact`]. It calls the planner's command, so it lives in the ci layer.

pub mod cmd;
#[cfg(test)]
mod tests;

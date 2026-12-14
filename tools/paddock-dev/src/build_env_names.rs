//! The two names `dev ci build-env` sets for the steps after it, in order: commit, date. One definition: `ci_build_env` writes them and
//! conformance check C56 holds every app to reading exactly them (ER-22). A module of its own so the check's layer need not reach the
//! CI host (layers.toml).

use paddock_ci_config::settings::{PADDOCK_BUILD_COMMIT, PADDOCK_BUILD_DATE};

/// The commit a build was made from.
pub const COMMIT: &str = PADDOCK_BUILD_COMMIT.name;
/// The UTC date of a build.
pub const DATE: &str = PADDOCK_BUILD_DATE.name;

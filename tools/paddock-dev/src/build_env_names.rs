//! The two names `dev ci build-env` sets for the steps after it, in order: commit, date, read from their one declaration in
//! `paddock_ci_config::settings`, which `ci_build_env` writes too; conformance check C56 holds every app to reading exactly them
//! (ER-22). A module of its own so the check's layer need not reach the CI host (layers.toml).

/// The commit a build was made from.
pub const COMMIT: &str = paddock_ci_config::settings::PADDOCK_BUILD_COMMIT.name;
/// The UTC date of a build.
pub const DATE: &str = paddock_ci_config::settings::PADDOCK_BUILD_DATE.name;

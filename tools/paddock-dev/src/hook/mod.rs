//! `dev hooks`: puts git's pre-push hook and the tool of main beside it in place ([`install`]), and the launcher of scripts
//! ([`launcher`]). What a coding agent's command may not do is judged by `run` (`.agent-commands.toml`, `paddock_run::rules`).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod install;
pub mod launcher;

//! The machine behind [`See`]: what a rule asks about the shell, the files and the processes here.

use super::See;

/// This machine, as the asking program sees it. An agent's hook has the environment of the shell that will run the command.
pub struct Machine;

impl See for Machine {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
}

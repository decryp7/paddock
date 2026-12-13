//! The typed errors of the runtime. The edge turns them into `paddock_cli::CliError` with a next step.

use paddock_cli::CliError;

/// Why the runtime could not do what a command asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolError {
    /// `devkit.toml` (or a pack list in it) could not be read or is not valid.
    Config(String),
    /// A contract version text is not `<major>.<minor>`.
    ContractText(String),
    /// A plugin speaks another contract major, or a newer minor than this host.
    ContractMismatch {
        /// The plugin (command name).
        name: String,
        /// The plugin's declared contract.
        plugin: String,
        /// The host's contract.
        host: String,
    },
    /// No built-in, configured or `PATH` command has this name.
    UnknownCommand(String),
    /// A configured plugin file or `PATH` binary cannot be started.
    Spawn(String),
    /// A plugin printed something other than the one JSON object the contract demands.
    BadOutput(String),
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ToolError::Config(w) => write!(f, "the project config is not usable: {w}"),
            ToolError::ContractText(t) => write!(
                f,
                "{t:?} is not a contract version (write <major>.<minor>, for example 1.0)"
            ),
            ToolError::ContractMismatch { name, plugin, host } => {
                write!(
                    f,
                    "plugin {name} speaks contract {plugin}, this tool speaks {host}"
                )
            }
            ToolError::UnknownCommand(n) => write!(f, "no command named {n:?}"),
            ToolError::Spawn(w) => write!(f, "{w}"),
            ToolError::BadOutput(w) => write!(f, "{w}"),
        }
    }
}

impl std::error::Error for ToolError {}

impl From<ToolError> for CliError {
    /// The error with its next step and exit code: a usage error for a name or version the user wrote, a failure otherwise.
    fn from(e: ToolError) -> CliError {
        let text = e.to_string();
        match e {
            ToolError::Config(_) => CliError::usage(text)
                .with_hint("fix devkit.toml, or run the command from a folder without one"),
            ToolError::ContractText(_) => CliError::usage(text),
            ToolError::ContractMismatch { .. } => CliError::refused(text).with_hint(
                "update the older side so both speak the same major contract (CONTRACT.md)",
            ),
            ToolError::UnknownCommand(_) => CliError::usage(text)
                .with_hint("run `help` to list the commands and where each comes from"),
            ToolError::Spawn(_) => CliError::failure(text).with_hint(
                "install the plugin (the tool never installs one), or fix its path in devkit.toml",
            ),
            ToolError::BadOutput(_) => CliError::failure(text)
                .with_hint("the plugin breaks the contract: report it to its owner"),
        }
    }
}

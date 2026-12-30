use crate::cmd::{Flow, Io};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 320;

/// The arguments of CI's conformance line (`--app paddock ... --only ...`, after `node conformance/bin/paddock-conformance.mjs`... as
/// one line), read from .gitea/workflows/ci.yml by the one reader the push gate uses (ADR 0098 WP-2). Exit 6 when the
/// workflow has no single such line.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// Whose line: `js` (default, the arguments of `node conformance/bin/paddock-conformance.mjs`) or `rust` (the arguments of
    /// `./dev conformance`, the checks ported in pair P3).
    #[arg(long, default_value = "js", value_parser = ["js", "rust"])]
    host: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    Flow::Report(crate::repo_root::repo_root(a.root.as_deref()).and_then(|root| {
            // The one reader is the contract, `conformance/paddock.ci.json` (ADR 0038 section 1), which replaced the line in ci.yml.
            let read = if a.host == "rust" {
                crate::ci_run::contract::conformance_rust_args_at(&root)
            } else {
                crate::ci_run::contract::conformance_args_at(&root).and_then(|a| {
                    a.ok_or_else(|| "`conformance.only` is empty, so no check runs in the JavaScript host; ask with --host rust".to_string())
                })
            };
            let args = read.map_err(|why| {
                paddock_cli::CliError::new(
                    paddock_cli::Exit::NotMeasured,
                    format!(
                        "::error::conformance args NOT MEASURED: {why}. Next step: run it with --host rust, or fix the `conformance` field of conformance/paddock.ci.json, as the reason says."
                    ),
                )
            })?;
            Ok(paddock_cli::Report::new(serde_json::json!({ "args": args }), args.join(" ")))
        }))
}

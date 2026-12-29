use crate::cmd::{Flow, Io};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 152;

/// The cargo build flags of every nextest run of a Cargo workspace's tests (its contract's `nextestArgs`, for example `--all-features`
/// in `crates`), on one line for a workflow to splice: CI's test legs and `run-test.yml` take them from here, so a test builds one way
/// everywhere (ER-62, ER-22; `ci_run::contract::nextest_args`). An empty line when no contract names the workspace. Exit 1 with an
/// `::error::` when the contract cannot be read or holds a value that is not one flag word.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The Cargo workspace folder, relative to the repository root (crates, tools/paddock-dev, apps/<app>).
    #[arg(long)]
    workspace: String,
    /// Also print the contract's `nextestConfig` as `--config-file <path>`, relative to the workspace folder (for a caller the plan
    /// does not give it to: `run-test.yml`).
    #[arg(long)]
    with_config: bool,
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let root = match crate::repo_root::repo_root(args.root.as_deref()) {
        Ok(r) => r,
        Err(e) => return Flow::Report(Err(e)),
    };
    match crate::ci_run::contract::nextest_args(&root, &args.workspace, args.with_config) {
        Ok(flags) => {
            let shown = if flags.is_empty() {
                "no build flags".to_string()
            } else {
                flags.join(" ")
            };
            paddock_cli::note(io.err, &format!("nextest-args: {}: {shown}", args.workspace));
            // The caller builds with what it reads here: without the line it would build something else, so that is a failure.
            match crate::log_text::write_line(io.out, &flags.join(" ")) {
                Ok(()) => Flow::Exit(0),
                Err(e) => {
                    paddock_cli::note(
                        io.err,
                        &format!(
                            "::error::ci nextest-args: the flags could not be written to standard output: {e}. Next step: look at what reads them."
                        ),
                    );
                    Flow::Exit(1)
                }
            }
        }
        Err(why) => {
            paddock_cli::note(
                io.err,
                &format!(
                    "::error::ci nextest-args: {why}. Next step: fix the workspace's paddock.ci.json (`nextestArgs`, `nextestConfig`) or the --workspace value."
                ),
            );
            Flow::Exit(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pipe that nobody reads any more.
    struct Closed;
    impl std::io::Write for Closed {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The caller builds with what it reads: without the flags it would build something else.
    #[test]
    fn flags_that_could_not_be_written_are_a_failure() {
        let ask = |out: &mut dyn std::io::Write| {
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let mut err = Vec::new();
            let args = Args {
                workspace: "crates".into(),
                with_config: false,
                root: Some(root),
            };
            let flow = run(
                args,
                &mut Io {
                    out,
                    err: &mut err,
                    json: false,
                    args: &[],
                },
            );
            let Flow::Exit(code) = flow else { panic!("a report") };
            (code, String::from_utf8(err).unwrap())
        };
        let mut read = Vec::new();
        assert_eq!(ask(&mut read).0, 0);
        assert!(read.starts_with(b"--all-features"));
        let (code, said) = ask(&mut Closed);
        assert!(
            code == 1 && said.contains("::error::ci nextest-args: the flags could not be written"),
            "{said}"
        );
    }
}

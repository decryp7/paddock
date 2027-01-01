use crate::clippy_forms::{self, Packages, System};
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 153;

/// The looks of Clippy at a workspace, one on a line for `run-test.yml`: the look's name, then cargo's arguments. They are the push check's own
/// (`clippy_forms`), with the findings as messages for a program and with `--keep-going`, which goes on after the first package with a
/// finding. What the look for Windows needs is not there on Linux yet, so it is not among them.
/// Exit 2 when the packages can't be read.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The Cargo workspace folder, relative to the repository root (crates, tools/paddock-dev, apps/<app>).
    #[arg(long)]
    workspace: String,
    /// The packages, with a space between two, or `*` for the whole workspace.
    #[arg(long)]
    packages: String,
}

/// The lines for `packages` of `ws`.
fn lines(ws: &str, packages: &Packages) -> String {
    let of = |f: clippy_forms::Form| {
        let mut args = clippy_forms::arguments(f.every_feature, packages, System::Here);
        args.splice(1..1, ["--message-format=json", "--keep-going"].map(String::from));
        format!("{} {}", f.name, args.join(" "))
    };
    clippy_forms::of(ws).into_iter().map(of).collect::<Vec<_>>().join("\n")
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let packages = match Packages::parse(&args.packages) {
        Ok(p) => p,
        Err(why) => return Flow::Report(Err(paddock_cli::CliError::usage(format!("--packages: {why}.")))),
    };
    // The caller looks only at what it reads here, so a line that got lost is a failure.
    match crate::log_text::write_line(io.out, &lines(&args.workspace, &packages)) {
        Ok(()) => Flow::Exit(0),
        Err(e) => {
            paddock_cli::note(
                io.err,
                &format!(
                    "::error::ci clippy-args: the looks could not be written to standard output: {e}. Next step: look at what reads them."
                ),
            );
            Flow::Exit(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_look_is_the_push_checks_with_findings_for_a_program() {
        assert_eq!(
            lines("kit", &Packages::All),
            "clippy clippy --message-format=json --keep-going --workspace --all-targets --all-features --locked -- -D warnings\n\
             clippy-default clippy --message-format=json --keep-going --workspace --all-targets --locked -- -D warnings"
        );
        assert_eq!(
            lines("apps/dyno", &Packages::Named(vec!["a".into(), "b".into()])),
            "clippy clippy --message-format=json --keep-going -p a -p b --all-targets --locked -- -D warnings"
        );
    }
}

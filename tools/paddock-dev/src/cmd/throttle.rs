use crate::cmd::{Flow, Io};
use paddock_cli::CliError;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 41;

/// The earlier name of `./dev run`.
#[derive(clap::Args)]
#[command(hide = true, disable_help_flag = true, aliases = ["heavy", "heavy-install", "throttle-install"])]
pub(crate) struct Args {
    /// What `./dev run` takes; the command may follow without `--`.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    line: Vec<String>,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let name = |a: &String| ["throttle", "heavy", "heavy-install", "throttle-install"].contains(&a.as_str());
    let (called, typed) = match io.args.iter().position(name) {
        Some(at) => (io.args[at].as_str(), &io.args[at + 1..]),
        None => ("throttle", args.line.as_slice()),
    };
    if called != "throttle" {
        return Flow::Report(Err(CliError::usage(format!("`./dev {called}` is gone.")).with_hint(
            "`./dev run -- <command>` runs a command; it is a part of ./dev, so there is nothing to install.",
        )));
    }
    eprintln!("::warning::`./dev throttle` is now `./dev run -- <command>`; the old name still works for now");
    super::run::line(&line_of(typed))
}

/// The line `./dev throttle` took as one of `./dev run`: `run` before the options is left out, and `--` stands before the command.
fn line_of(typed: &[String]) -> Vec<String> {
    let (options, command) = paddock_run::of_the_earlier_name(typed);
    [&typed[options], &["--".to_string()], &typed[command..]].concat()
}

#[cfg(test)]
mod tests {
    use super::line_of;

    #[test]
    fn a_line_of_the_old_command_is_one_of_the_new() {
        for (old, new) in [
            ("-- cargo test -- x", "-- cargo test -- x"),
            ("cargo test --all", "-- cargo test --all"),
            ("--stall 60 --no-copy cargo test", "--stall 60 --no-copy -- cargo test"),
            ("--name a --run-max 9 cargo test", "--name a --run-max 9 -- cargo test"),
            ("--stall=60 cargo test", "--stall=60 -- cargo test"),
            ("cargo test -- --nocapture", "-- cargo test -- --nocapture"),
            ("run --high a -- cargo test", "--high a -- cargo test"),
            ("--stall", "--stall --"),
        ] {
            let words = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
            assert_eq!(line_of(&words(old)), words(new), "{old}");
        }
    }
}

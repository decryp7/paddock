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
    // `run [options] <name> -- <command>`, as the installed tool took it.
    if let Some(rest) = typed.strip_prefix(&["run".to_string()])
        && rest.iter().any(|a| a == "--")
    {
        return rest.to_vec();
    }
    let mut at = 0;
    while let Some(option) = typed.get(at).filter(|a| a.starts_with('-') && *a != "--") {
        at += if option == "--stall" { 2 } else { 1 };
    }
    let (options, command) = typed.split_at(at.min(typed.len()));
    let command = command.strip_prefix(&["--".to_string()]).unwrap_or(command);
    [options, &["--".to_string()], command].concat()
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

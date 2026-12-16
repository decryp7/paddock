use crate::cmd::{Command, Flow, Io};
use clap::Parser;
use paddock_cli::{CliError, Exit, Format, finish};
use std::io::Write;

/// `./dev`: the Paddock developer and CI tool.
#[derive(Parser)]
#[command(name = "dev", version, disable_help_subcommand = true)]
pub(crate) struct Cli {
    /// Write exactly one JSON object to standard output (errors included).
    #[arg(long, global = true)]
    json: bool,
    /// The command: one module of `src/cmd/` each, written into [`Command`] by build.rs (user decision 417).
    #[command(subcommand)]
    command: Command,
}

/// Runs the tool: `args` are the command line without the program name. Returns the exit code.
pub fn run(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    // What `./dev --print-binary` answers (the wrapper prints its cached binary): this binary's own path, so the CI kit can pin
    // whichever of the two `PADDOCK_DEV` names.
    if args == ["--print-binary"] {
        return match std::env::current_exe() {
            Ok(p) => {
                let _ = writeln!(out, "{}", p.display());
                Exit::Ok.code()
            }
            Err(e) => finish(
                Format::Text,
                Err(CliError::failure(format!("the program's own path is unknown: {e}."))),
                out,
                err,
            )
            .code(),
        };
    }
    let format = if args.iter().any(|a| a == "--json") {
        Format::Json
    } else {
        Format::Text
    };
    let argv = std::iter::once("dev".to_string()).chain(args.iter().cloned());
    let cli = match Cli::try_parse_from(argv) {
        Ok(cli) => cli,
        Err(e) if !e.use_stderr() => {
            let _ = write!(out, "{e}");
            return Exit::Ok.code();
        }
        Err(e) => {
            let message = e.render().to_string();
            let first = message.lines().next().unwrap_or("").trim_start_matches("error: ").to_string();
            let hint = "Run `./dev --help` for the commands.";
            return finish(format, Err(CliError::usage(first).with_hint(hint)), out, err).code();
        }
    };
    // The worktree root must be readable before anything touches it (user decision 421).
    if !skips_the_root_check(&cli)
        && let Err(e) = crate::root_access::check_at_start(&std::env::current_dir().unwrap_or_default(), &|k| std::env::var(k).ok())
    {
        return finish(if cli.json { Format::Json } else { Format::Text }, Err(e), out, err).code();
    }
    let json = cli.json;
    let flow = cli.command.run(&mut Io {
        out: &mut *out,
        err: &mut *err,
        json,
    });
    match flow {
        Flow::Exit(code) => code,
        Flow::Report(result) => finish(if json { Format::Json } else { Format::Text }, result, out, err).code(),
    }
}

/// The commands that run without the start check of the worktree root (`root_access`, user decision 421): the ones the original member
/// answered before the check, which has its place after them (review br-ports-review-2026-12-16, P1 1). They have an output contract of
/// their own that one `::error::` line and exit 6 would break, and for the PreToolUse hook that is the guard itself: Claude Code reads
/// any exit code but 0 as a non-blocking error and runs the tool call, so a hook stopped by the check lets through what it guards. The
/// groups say which of their commands (`cmd::ci::Args`, `cmd::disk::Args`); `ci runner-health` is the program that reports a lost disk.
/// Every other command runs the check, so a new command is checked unless it is named here (a blind spot: a new command with a contract
/// of its own must be added here; `only_the_commands_with_a_contract_of_their_own_skip_the_start_check` lists today's).
fn skips_the_root_check(cli: &Cli) -> bool {
    match &cli.command {
        // The conformance host's contract: its own text or JSON on standard output, `::error::` lines, its own exit codes.
        Command::ConformanceCmd(_) => true,
        // The hook's answer is its own JSON on standard output, and its exit code is always 0.
        Command::HookCmd(_) => true,
        // `dev plan --json` is refused as a usage error before anything reads the disk.
        Command::PlanCmd(_) => cli.json,
        Command::CiCmd(ci) => ci.skips_the_root_check(),
        Command::DiskCmd(disk) => disk.skips_the_root_check(),
        _ => false,
    }
}

/// Every visible subcommand path of `./dev` (`ci run`, `gates check`, ...), read from the command tree this module defines: what the gate
/// register's `dev` rows are checked against. It lives here because only `cli` may name `Cli` without importing every command
/// the other way round (`gates::command` is handed the set, so conformance C155 sees no edge from it to `cli`).
pub(crate) fn dev_command_paths() -> std::collections::BTreeSet<String> {
    use clap::CommandFactory;
    fn walk(c: &clap::Command, prefix: &str, out: &mut std::collections::BTreeSet<String>) {
        for s in c.get_subcommands().filter(|s| !s.is_hide_set()) {
            let path = if prefix.is_empty() {
                s.get_name().to_string()
            } else {
                format!("{prefix} {}", s.get_name())
            };
            out.insert(path.clone());
            walk(s, &path, out);
        }
    }
    let mut out = std::collections::BTreeSet::new();
    walk(&Cli::command(), "", &mut out);
    out
}

#[cfg(test)]
mod exit_tools_tests {
    use super::Cli;
    use crate::gates::shell::ExitTools;
    use clap::CommandFactory;

    /// `.gitea/exit-tools.toml` (what C100 reads) names real `./dev` commands that take the declared flag: a tool that is renamed or
    /// loses its code flag fails here, and an emptied register fails the non-empty check (ER-33).
    #[test]
    fn the_exit_tools_register_names_real_commands() {
        let text = include_str!("../../../.gitea/exit-tools.toml");
        let tools = ExitTools::parse(text).expect("the register parses");
        let declared = tools.commands();
        assert!(!declared.is_empty(), "the register declares no tool");
        let cli = Cli::command();
        for (command, flag) in declared {
            let mut node = &cli;
            for word in command.split_whitespace() {
                node = node
                    .find_subcommand(word)
                    .unwrap_or_else(|| panic!("`./dev {command}` is not a command"));
            }
            let long = flag.trim_start_matches("--");
            assert!(
                node.get_arguments().any(|a| a.get_long() == Some(long)),
                "`./dev {command}` takes no {flag}"
            );
        }
    }
}

#[cfg(test)]
mod command_tree_snapshot {
    use super::Cli;
    use clap::CommandFactory;
    use std::fmt::Write as _;

    /// One line per command and per argument: the facts `--help` is made from, commands in the order `--help` lists them (the registry is
    /// generated, user decision 417), arguments by name.
    fn describe(c: &clap::Command, path: &str, out: &mut String) {
        let aliases: Vec<&str> = c.get_all_aliases().collect();
        let about = c.get_about().map(ToString::to_string).unwrap_or_default().replace('\n', "\\n");
        let long = c.get_long_about().map(ToString::to_string).unwrap_or_default().replace('\n', "\\n");
        let _ = writeln!(
            out,
            "cmd {path} hidden={} aliases={aliases:?} about={about:?} long={long:?}",
            c.is_hide_set()
        );
        let mut args: Vec<&clap::Arg> = c.get_arguments().collect();
        args.sort_by_key(|a| a.get_id().to_string());
        for a in args {
            let defaults: Vec<String> = a.get_default_values().iter().map(|v| v.to_string_lossy().into_owned()).collect();
            let help = a.get_help().map(ToString::to_string).unwrap_or_default().replace('\n', "\\n");
            let _ = writeln!(
                out,
                "  arg {} long={:?} short={:?} aliases={:?} required={} global={} hidden={} value_names={:?} default={defaults:?} help={help:?}",
                a.get_id(),
                a.get_long(),
                a.get_short(),
                a.get_all_aliases(),
                a.is_required_set(),
                a.is_global_set(),
                a.is_hide_set(),
                a.get_value_names(),
            );
        }
        for s in c.get_subcommands() {
            describe(s, format!("{path} {}", s.get_name()).trim(), out);
        }
    }

    /// Every command, alias, flag, help text and default of `./dev`, recorded before the registry was generated (refactor only, ER-56):
    /// a change to the command tree shows here as a differing line. Rewrite with `PADDOCK_UPDATE_GOLDEN=1` when a command changes on purpose.
    #[test]
    fn the_command_tree_is_what_the_golden_records() {
        let mut out = String::new();
        describe(&Cli::command(), "", &mut out);
        // A help text names the shared scratch root; a golden holds no machine path (C131, ER-46).
        let out = out.replace("/private/tmp/", "<tmp>/");
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/cli/command-tree.txt");
        paddock_testkit::golden::assert_golden(&path, &out);
    }

    /// The `--help` of the root and of every command, in the order the commands are listed: what `./dev <command> --help` prints, word for
    /// word, as the hand-written registry of origin/main printed it (the golden was checked against that binary's help walk).
    #[test]
    fn the_help_of_every_command_is_what_the_golden_records() {
        fn walk(root: &clap::Command, c: &clap::Command, path: &str, out: &mut String) {
            if !out.is_empty() {
                out.push('\n');
            }
            let _ = writeln!(out, "=== {}", if path.is_empty() { "(root)" } else { path });
            // What `--help` prints: clap picks the short or the long form per command, so ask it through a parse.
            let mut args: Vec<&str> = vec!["dev"];
            args.extend(path.split(' ').filter(|w| !w.is_empty()));
            args.push("--help");
            // A command that takes the rest of the line as its own arguments (`conformance`) never shows clap's help on `--help`.
            match root.clone().try_get_matches_from(args) {
                Err(err) => {
                    let _ = write!(out, "{}", err.render());
                }
                Ok(_) => {
                    let _ = write!(out, "{}", c.clone().render_help());
                }
            }
            for s in c.get_subcommands().filter(|s| !s.is_hide_set()) {
                walk(root, s, format!("{path} {}", s.get_name()).trim(), out);
            }
        }
        let mut root = Cli::command();
        root.build();
        let mut out = String::new();
        walk(&root, &root, "", &mut out);
        let out = out.replace("/private/tmp/", "<tmp>/");
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/cli/help.txt");
        paddock_testkit::golden::assert_golden(&path, &out);
    }
}

#[cfg(test)]
mod start_check_exemption_tests {
    use super::{Cli, skips_the_root_check};
    use clap::Parser;

    fn parse(args: &[&str]) -> Cli {
        Cli::try_parse_from(std::iter::once("dev").chain(args.iter().copied())).expect("the arguments parse")
    }

    fn skips(args: &[&str]) -> bool {
        skips_the_root_check(&parse(args))
    }

    /// The commands the original member's `run` answered before the start check (and `ci runner-health`, which reports the lost disk)
    /// skip it; every other command runs it. The slot holder runs it too; its `close_inherited` must close only the descriptors the process inherited, which
    /// `paddock_proc::note_inherited` (first line of `main`) records. That change is `fix/paddock-proc-inherited-fds` (ER-56) and lands before this one.
    #[test]
    fn only_the_commands_with_a_contract_of_their_own_skip_the_start_check() {
        for exempt in [
            &["ci", "runner-health", "--once"][..],
            &["hook", "pre-tool-use"],
            &["conformance", "list"],
            &["--json", "plan", "origin/main"],
            &["ci", "isolation", "status"],
            &["ci", "setup-rust"],
            &["ci", "s3-guard", "stop", "--port", "1"],
            &["ci", "build-jobs"],
            &["ci", "deny-flags"],
            &["ci", "fleet"],
            &["ci", "build-env"],
            &["ci", "dev-tool-store", "publish", "--hash", "x", "--from", "y"],
            &["ci", "run", "crates", "checks"],
            &["ci", "host-tools"],
            &["disk", "check"],
        ] {
            // A line that does not parse here is a stale list, not a pass (ER-33).
            let parsed = Cli::try_parse_from(std::iter::once("dev").chain(exempt.iter().copied()));
            let cli = parsed.unwrap_or_else(|e| panic!("{exempt:?} does not parse: {e}"));
            assert!(skips_the_root_check(&cli), "{exempt:?} must skip the start check");
        }
        assert!(!skips(&["ci", "slot", "hold", "--max", "1", "--owner", "x", "--root", "y"]));
        assert!(!skips(&["ci", "slot", "status", "--max", "1", "--root", "y"]));
        assert!(!skips(&["worktree", "list"]));
        assert!(!skips(&["plan", "origin/main"]));
        assert!(!skips(&["disk", "report"]));
    }
}

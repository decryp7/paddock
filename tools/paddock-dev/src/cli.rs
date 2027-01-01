#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::cmd::{Command, Flow, Io};
use crate::log_text::write_line;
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
            Ok(p) => match write_line(out, &p.display().to_string()) {
                Ok(()) => Exit::Ok.code(),
                Err(e) => finish(
                    Format::Text,
                    Err(CliError::failure(format!("the program's own path could not be written: {e}."))),
                    out,
                    err,
                )
                .code(),
            },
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
            return paddock_cli::print(out, err, &e.to_string()).code();
        }
        Err(e) => {
            let message = e.render().to_string();
            let first = message.lines().next().unwrap_or("").trim_start_matches("error: ").to_string();
            let hint = "Run `./dev --help` for the commands.";
            return finish(format, Err(CliError::usage(first).with_hint(hint)), out, err).code();
        }
    };
    let json = cli.json;
    let flow = cli.command.run(&mut Io {
        out: &mut *out,
        err: &mut *err,
        json,
        args,
    });
    match flow {
        Flow::Exit(code) => code,
        Flow::Report(result) => finish(if json { Format::Json } else { Format::Text }, result, out, err).code(),
    }
}

/// The command tree, for the completion ([`crate::completion`]): only `cli` may name [`Cli`].
pub(crate) fn tree() -> clap::Command {
    <Cli as clap::CommandFactory>::command()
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
mod named_commands_tests;

#[cfg(test)]
mod print_binary_tests {
    /// Whoever asks for the path would go on with an empty one.
    #[test]
    fn a_path_that_could_not_be_written_is_a_failure() {
        let args = ["--print-binary".to_string()];
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(super::run(&args, &mut out, &mut err), 0, "the control");
        assert!(!out.is_empty() && err.is_empty());
        let mut full = [0u8; 0];
        assert_ne!(super::run(&args, &mut full.as_mut_slice(), &mut err), 0);
        let err = String::from_utf8(err).unwrap();
        assert!(err.contains("could not be written"), "{err}");
    }

    /// Whoever reads ten lines of an answer (`| head`) wants no more, and that is no fault. An answer lost for another reason is one, and never a pass.
    #[test]
    fn an_answer_that_was_not_written_fails_only_when_somebody_still_read() {
        struct Fails(ErrorKind);
        impl std::io::Write for Fails {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(self.0.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        use std::io::ErrorKind;
        let (green, red) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for tree in [&green, &red] {
            let write = |rel: &str, text: &str| {
                let to = tree.path().join(rel);
                std::fs::create_dir_all(to.parent().unwrap()).unwrap();
                std::fs::write(to, text).unwrap();
            };
            let listed = r#"{"allow": [{"path": "scripts/a.sh", "site": "tooling file", "reason": "baseline: ported later"}]}"#;
            write(crate::check::c173::ALLOW, listed);
            write("scripts/a.sh", "echo\n");
        }
        std::fs::write(red.path().join("scripts/new.sh"), "echo\n").unwrap();
        let at = |tree: &tempfile::TempDir| tree.path().to_str().unwrap().to_string();
        for asked in [
            &["--help"][..],
            &["conformance", "list"],
            &["conformance", "list", "--json"],
            &["conformance", "commands"],
            &["conformance", "--app", "x", "--root", &at(&green), "--only", "C173"],
            &["conformance", "--app", "x", "--root", &at(&red), "--only", "C173"],
        ] {
            let asked: Vec<String> = asked.iter().map(|a| a.to_string()).collect();
            let run = |kind| {
                let mut err = Vec::new();
                let code = super::run(&asked, &mut Fails(kind), &mut err);
                (code, String::from_utf8(err).unwrap())
            };
            let mut whole = Vec::new();
            let good = super::run(&asked, &mut whole, &mut Vec::new());
            assert!(!whole.is_empty(), "{asked:?}");
            assert_eq!(good, i32::from(asked.contains(&at(&red))), "{asked:?}");
            let (code, err) = run(ErrorKind::BrokenPipe);
            assert_eq!((code, err.contains("could not be written")), (good, false), "{asked:?}: {err}");
            let (code, err) = run(ErrorKind::StorageFull);
            assert!(code != 0 && err.contains("could not be written"), "{asked:?}: {code} {err}");
        }
    }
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

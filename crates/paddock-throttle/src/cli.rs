//! The command line: `run [--low] [--no-copy] [--run-max S] [--stall S] [--verbose] [--log-file F] <agent> [--] <cmd...>`. Hand parsed: options
//! first, the agent name, an optional `--`, the command.

/// What was asked.
#[derive(Debug, Clone, PartialEq)]
pub enum Cli {
    /// `quiet-report`: the longest quiet gap per command class from the end records of the run logs ([`crate::quiet`]).
    QuietReport,
    /// `dir`: print the lock folder this environment resolves to ([`crate::places`]), the one definition `./dev` asks.
    Dir,
    /// `run ...`.
    Run(RunArgs),
    /// `shims install <dir>`: write the shim links (`cargo`, `npm`, ... as this program) into `<dir>` (paddock-shim). The parser only reads
    /// it; the program that has the shim crate does the work.
    ShimsInstall {
        /// The folder to write the links into.
        dir: String,
    },
    /// `--help`.
    Help,
    /// `--version`.
    Version,
}

/// The arguments of `run`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RunArgs {
    /// Run the command at lower priority.
    pub low: bool,
    /// End the command (exit 80) when it has run this many seconds.
    pub run_max: Option<f64>,
    /// End the command (exit 81) when it has written nothing and its process tree used no CPU for this many seconds (a hang detector).
    pub stall: Option<f64>,
    /// Options of the queue that is gone, as they were given: accepted, and without effect.
    pub without_effect: Vec<String>,
    /// Keep none of the command's output in the run log.
    pub no_copy: bool,
    /// Echo log events to stderr.
    pub verbose: bool,
    /// Log file override.
    pub log_file: Option<String>,
    /// Agent name.
    pub name: String,
    /// The command and its arguments.
    pub command: Vec<String>,
}

/// Usage text.
pub const USAGE: &str = "usage: throttle run [--low] [--no-copy] [--run-max S] [--stall S] [--verbose] [--log-file FILE] <agent-name> -- <command...>\n       throttle quiet-report   (the longest quiet gap per command class, from the end records of the run logs; the hang detector's limits rest on it)\n       throttle dir   (print the state folder: THROTTLE_DIR, else config.toml `dir`, else the per-user state folder)\n       throttle shims install <dir>   (links named cargo, npm, npx, node, playwright, ng that run those tools through throttle; put <dir> first on PATH to use them)\nSteps start at once; the options of the queue (--high, --light, --no-gate, --gate-load, --slots, --queue-max, --queue-stall, --priority) are accepted and have no effect.\nExit codes: the command's own; 64 usage, 78 refused (home guard), 80 run limit, 81 hung (--stall), 126/127 cannot run it, 129/130/143 stopped by a signal.\n";

/// The options of the queue, with whether each takes a value. The one list of them.
const OF_THE_QUEUE: &[(&str, bool)] = &[
    ("--high", false),
    ("--light", false),
    ("--no-gate", false),
    ("--gate-load", true),
    ("--slots", true),
    ("--queue-max", true),
    ("--queue-stall", true),
    ("--priority", true),
];

/// Whether the option of `run` is followed by its value.
pub(crate) fn takes_a_value(option: &str) -> bool {
    matches!(option, "--run-max" | "--stall" | "--log-file")
        || OF_THE_QUEUE.iter().any(|o| o.1 && o.0 == option)
}

/// Parses the arguments after the program name. Err is the message to print (exit 64).
pub fn parse(args: &[String]) -> Result<Cli, String> {
    let mut it = args.iter().peekable();
    match it.next().map(String::as_str) {
        Some("quiet-report") => Ok(Cli::QuietReport),
        Some("dir") => Ok(Cli::Dir),
        Some("--help" | "-h") => Ok(Cli::Help),
        Some("--version" | "-V") => Ok(Cli::Version),
        Some("run") => {
            let mut r = RunArgs::default();
            while let Some(a) = it.peek().map(|s| s.as_str()) {
                if !a.starts_with("--") || a == "--" {
                    break;
                }
                it.next();
                let mut value = |what: &str| {
                    it.next()
                        .cloned()
                        .ok_or_else(|| format!("{a} needs {what}"))
                };
                if let Some((_, takes)) = OF_THE_QUEUE.iter().find(|o| o.0 == a) {
                    let given = if *takes {
                        format!("{a} {}", value("a value")?)
                    } else {
                        a.to_string()
                    };
                    r.without_effect.push(given);
                    continue;
                }
                match a {
                    "--low" => r.low = true,
                    "--no-copy" => r.no_copy = true,
                    "--verbose" => r.verbose = true,
                    "--run-max" | "--stall" => {
                        let v = value("a number of seconds")?;
                        let x = v
                            .parse::<f64>()
                            .ok()
                            // `--stall 0` turns the hang detector off (decision 411); the other limits stay > 0.
                            .filter(|x| {
                                x.is_finite() && (*x > 0.0 || (a == "--stall" && *x == 0.0))
                            })
                            .ok_or(format!("{a} {v:?} is not a number of seconds > 0"))?;
                        if a == "--stall" {
                            r.stall = Some(x);
                        } else {
                            r.run_max = Some(x);
                        }
                    }
                    "--log-file" => r.log_file = Some(value("a file")?),
                    _ => return Err(format!("unknown option {a}")),
                }
            }
            let name = it.next().cloned().unwrap_or_default();
            if it.peek().is_some_and(|s| s.as_str() == "--") {
                it.next();
            }
            r.name = name;
            r.command = it.cloned().collect();
            if r.name.is_empty() || r.command.is_empty() {
                return Err("missing agent name or command".into());
            }
            Ok(Cli::Run(r))
        }
        Some("shims") => match (it.next().map(String::as_str), it.next(), it.next()) {
            (Some("install"), Some(dir), None) if !dir.starts_with("--") => {
                Ok(Cli::ShimsInstall { dir: dir.clone() })
            }
            _ => Err("usage: shims install <dir>".into()),
        },
        _ => Err("expected run, quiet-report, dir or shims".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Cli, String> {
        parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn shims_install_takes_exactly_one_folder() {
        assert_eq!(
            p("shims install /x/shims"),
            Ok(Cli::ShimsInstall {
                dir: "/x/shims".into()
            })
        );
        assert!(p("shims install").is_err());
        assert!(p("shims install a b").is_err());
        assert!(p("shims remove a").is_err());
        assert!(p("shims").is_err());
    }

    fn run(s: &str) -> RunArgs {
        match p(s) {
            Ok(Cli::Run(r)) => r,
            other => panic!("not a run: {other:?}"),
        }
    }

    #[test]
    fn the_shapes_of_a_command_line() {
        assert_eq!(p("quiet-report"), Ok(Cli::QuietReport));
        assert_eq!(p("dir"), Ok(Cli::Dir));
        let r = run("run A -- cargo test -p x");
        assert_eq!(
            (r.name.as_str(), r.command.join(" ")),
            ("A", "cargo test -p x".into())
        );
        assert!(r.without_effect.is_empty());
        assert_eq!(run("run A cargo build").command, ["cargo", "build"]);
        for gone in ["status", "mark ci-s2 --pid 7"] {
            assert!(p(gone).is_err(), "{gone}");
        }
    }

    /// Commands of older branches and texts keep working; what they asked of the queue is named, and an option of the command itself is not.
    #[test]
    fn the_options_of_the_queue_are_accepted_and_named() {
        let r = run(
            "run --high --no-gate --light --gate-load 12.5 --slots 3 --queue-max 300 --queue-stall 1800 --priority train --run-max 9 A -- c --high",
        );
        assert_eq!(
            r.without_effect,
            [
                "--high",
                "--no-gate",
                "--light",
                "--gate-load 12.5",
                "--slots 3",
                "--queue-max 300",
                "--queue-stall 1800",
                "--priority train"
            ]
        );
        assert_eq!(
            (r.run_max, r.command),
            (Some(9.0), vec!["c".into(), "--high".into()])
        );
        assert!(p("run --slots").is_err(), "a value is still asked for");
    }

    #[test]
    fn errors() {
        for bad in [
            "run A",
            "run --bogus A -- x",
            "",
            "run --log-file",
            "run --run-max nope A -- c",
            "run --run-max 0 A -- c",
            "run --stall -1 A -- c",
            "run --stall x A -- c",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn limits_and_the_other_options() {
        let r =
            run("run --run-max 900.5 --stall 600 --low --no-copy --verbose --log-file /x/y A -- c");
        assert_eq!((r.run_max, r.stall), (Some(900.5), Some(600.0)));
        assert!(r.low && r.no_copy && r.verbose);
        assert_eq!(r.log_file.as_deref(), Some("/x/y"));
        // `--stall 0` turns the detector off.
        assert_eq!(run("run --stall 0 A -- c").stall, Some(0.0));
    }
}

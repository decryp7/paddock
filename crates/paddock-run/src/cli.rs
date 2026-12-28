//! The command line: `[options] [name] -- <command...>`. Hand parsed: options first, a name for the logs if one is given, the two dashes,
//! the command. What stands behind the dashes is never read as an option.

use paddock_env::parse_duration;
use std::time::Duration;

/// What was asked.
#[derive(Debug, Clone, PartialEq)]
pub enum Cli {
    /// `dir`: print the state folder this environment resolves to ([`crate::places`]), the one definition `./dev` asks.
    Dir,
    /// A command to run.
    Run(RunArgs),
    /// `--look`: say whether a step that compiles or tests would start now ([`crate::room`]).
    Look {
        /// Wait this long for a yes.
        max_wait: Option<Duration>,
    },
    /// `front install <dir> [names] [--rules <checkout>] [--landed <commit>]`: put the front (`cargo`, `git`, ... as this program) into
    /// `<dir>` ([`crate::front::install`]).
    FrontInstall(Install),
    /// `front remove <dir>`: take the front out of `<dir>` again.
    FrontRemove {
        /// The folder of the front.
        dir: String,
    },
    /// `hook pre-tool-use`: what a coding agent's hook starts before each tool call ([`crate::rules::hook`]).
    Hook,
    /// `rules status`: which command rules hold here and what sees to them ([`crate::rules::status`]).
    RulesStatus,
    /// `--help`.
    Help,
    /// `--version`.
    Version,
}

/// What `front install` is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Install {
    /// The folder of the front.
    pub dir: String,
    /// The tools to put there, besides those that are there already; none, and none there: the usual ones.
    pub names: Vec<String>,
    /// The repository, by one of its checkouts, whose command rules are put in force as well ([`crate::rules::copy`]).
    pub rules: Option<String>,
    /// The commit that has just landed on the default branch, and that this program was built from: the landing asks, for everybody.
    pub landed: Option<String>,
}

/// How a command is to be run.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RunArgs {
    /// Run the command at lower priority.
    pub low: bool,
    /// End the command (exit 80) when it has run this long.
    pub run_max: Option<Duration>,
    /// End the command (exit 81) when it has written nothing and its process tree used no CPU for this long (a hang detector); zero turns that off.
    pub stall: Option<Duration>,
    /// The longest wait for room, in the place of the machine's setting.
    pub max_wait: Option<Duration>,
    /// Do not wait for room.
    pub no_wait: bool,
    /// How many threads the command gets, where it takes a number.
    pub threads: Option<u32>,
    /// Options of the queue that is gone, as they were given: accepted, and without effect.
    pub without_effect: Vec<String>,
    /// Keep none of the command's output in the run log.
    pub no_copy: bool,
    /// Echo log events to stderr.
    pub verbose: bool,
    /// Log file override.
    pub log_file: Option<String>,
    /// The name in the logs, when one was given; else the command's own ([`RunArgs::name_or_program`]).
    pub name: Option<String>,
    /// The command and its arguments.
    pub command: Vec<String>,
}

/// The help, for a program that is called as `called`.
pub fn usage(called: &str) -> String {
    format!(
        "usage: {called} [--name NAME] [--low] [--max-wait TIME | --no-wait] [--threads N] [--no-copy] [--run-max TIME] [--stall TIME] [--verbose] [--log-file FILE] -- <command...>
       \
         {called} dir   (print the state folder: DEVKIT_RUN_DIR, else `dir` in config.toml, else the default)
       \
         {called} front install <dir> [names] [--rules <checkout>] [--landed <commit>]   (puts cargo, npm, npx and node, or the names given, into <dir>: each runs the tool and keeps a record of it, where this machine records; put <dir> first on PATH. git only by its name: it costs each call about 7 ms. On Windows a front that is killed leaves its tool running. --rules puts the command rules of that repository in force for coding agents, as they stand on the default branch of its `origin`. Program and rules change together or not at all. --landed is for the program that lands a change on that branch)
       \
         {called} front remove <dir>
\
         {called} rules status   (which command rules hold for coding agents here, and what sees to them: 0 all is in place, 1 something is not)
\
         {called} hook pre-tool-use   (for the settings of a coding agent: reads one tool call from standard input and refuses it or says nothing)
\
         {called} --look [--max-wait TIME]   (whether a build or a test run would start now: 0 yes, 1 no, 2 not measured)
       \
         A command that compiles or runs tests waits while the machine is full, 10 minutes at most; then it starts with one thread.
\
         Its output goes on to you and into a log, whose path is printed first.
\
         TIME is 90s, 30m, 2h or 1h30m; a plain number is seconds. `--stall 0` turns the hang detector off.
\
         Exit codes: the command's own; 64 usage, 78 refused (home guard), 80 run limit, 81 hung (--stall, or the judge of a recorded step where the settings let it end one), 126/127 cannot run it, 129/130/143 stopped by a signal.
"
    )
}

impl RunArgs {
    /// The name in the logs: the one that was given, else the command's program.
    pub fn name_or_program(&self) -> String {
        self.name.clone().unwrap_or_else(|| {
            let program = self
                .command
                .first()
                .map(|c| std::path::Path::new(c).file_stem().unwrap_or(c.as_ref()));
            program.map_or_else(|| "run".into(), |p| p.to_string_lossy().into_owned())
        })
    }
}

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
    matches!(
        option,
        "--name" | "--run-max" | "--stall" | "--log-file" | "--max-wait" | "--threads"
    ) || OF_THE_QUEUE.iter().any(|o| o.1 && o.0 == option)
}

/// The options of a run that take the next word as their value, beside the ones of [`OF_THE_QUEUE`].
const VALUED: &[&str] = &[
    "--stall",
    "--run-max",
    "--max-wait",
    "--threads",
    "--log-file",
    "--name",
];

/// Reads a line of `throttle`, the earlier name of `run`, which starts its command without `--` too: the words before the command, and
/// where the command begins. `./dev throttle` and the command rules both ask here, so that the rules judge what is started.
pub fn of_the_earlier_name<S: AsRef<str>>(typed: &[S]) -> (std::ops::Range<usize>, usize) {
    let word = |at: usize| typed.get(at).map(AsRef::as_ref);
    // `run [options] <name> -- <command>`, as the installed tool took it.
    if word(0) == Some("run")
        && let Some(dashes) = typed.iter().position(|w| w.as_ref() == "--")
    {
        return (1..dashes, dashes + 1);
    }
    let mut at = 0;
    while let Some(option) = word(at).filter(|w| w.starts_with('-') && *w != "--") {
        let valued = VALUED.contains(&option) || OF_THE_QUEUE.contains(&(option, true));
        at += 1 + usize::from(valued);
    }
    let at = at.min(typed.len());
    (0..at, at + usize::from(word(at) == Some("--")))
}

/// Whether a run line whose first words are `words` (none, or `front install <folder>`) may have `option` (`--stall`), with a value or without.
pub fn knows_option(words: &[&str], option: &str) -> bool {
    // Alone, with a value, or before a command: one of them is a whole line for every option there is.
    let lines: [&[&str]; 4] = [
        &[option],
        &[option, "1"],
        &[option, "1", "--", "true"],
        &[option, "--", "true"],
    ];
    lines.iter().any(|rest| {
        parse(
            &[words, rest]
                .concat()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
        )
        .is_ok()
    })
}

/// Parses the arguments after the program's name. Err is the message to print (exit 64).
pub fn parse(args: &[String]) -> Result<Cli, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words[..] {
        ["dir"] => return Ok(Cli::Dir),
        ["--look"] => return Ok(Cli::Look { max_wait: None }),
        ["--look", "--max-wait", s] => {
            let max_wait = Some(time("--max-wait", s, true)?);
            return Ok(Cli::Look { max_wait });
        }
        ["--look", ..] => return Err("usage: --look [--max-wait TIME]".into()),
        ["hook", "pre-tool-use"] => return Ok(Cli::Hook),
        ["rules", "status"] => return Ok(Cli::RulesStatus),
        ["--help" | "-h"] => return Ok(Cli::Help),
        ["--version" | "-V"] => return Ok(Cli::Version),
        ["front", "install", dir, ref names @ ..]
            if !dir.starts_with('-') && !words.contains(&"--") =>
        {
            let (names, landed) = match names {
                [names @ .., "--landed", commit] => (names, Some(commit.to_string())),
                _ => (names, None),
            };
            let (names, rules) = match names {
                [names @ .., "--rules", checkout] => (names, Some(checkout.to_string())),
                _ => (names, None),
            };
            if let Some(unknown) = names.iter().find(|n| !crate::front::FRONTED.contains(n)) {
                return Err(format!(
                    "front install: no front for `{unknown}`; there is one for {}",
                    crate::front::FRONTED.join(", ")
                ));
            }
            let names = names.iter().map(ToString::to_string).collect();
            return Ok(Cli::FrontInstall(Install {
                dir: dir.into(),
                names,
                rules,
                landed,
            }));
        }
        ["front", "remove", dir] if !dir.starts_with('-') => {
            return Ok(Cli::FrontRemove { dir: dir.into() });
        }
        ["front", ..] if !words.contains(&"--") => {
            return Err(
                "usage: front install <dir> [names] [--rules <checkout>] [--landed <commit>] | front remove <dir>"
                    .into(),
            );
        }
        _ => {}
    }
    let mut it = args.iter();
    let mut r = RunArgs::default();
    loop {
        let a = it.next().ok_or("put `--` before the command")?;
        let mut value = |what: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{a} needs {what}"))
        };
        if let Some((_, takes)) = OF_THE_QUEUE.iter().find(|o| o.0 == a) {
            let given = if *takes {
                format!("{a} {}", value("a value")?)
            } else {
                a.clone()
            };
            r.without_effect.push(given);
            continue;
        }
        match a.as_str() {
            "--" => break,
            "--low" => r.low = true,
            "--no-copy" => r.no_copy = true,
            "--verbose" => r.verbose = true,
            // `--stall 0` turns the hang detector off (decision 411); the other limit stays > 0.
            "--stall" => r.stall = Some(time(a, &value("a time")?, true)?),
            "--run-max" => r.run_max = Some(time(a, &value("a time")?, false)?),
            "--max-wait" => {
                r.max_wait = Some(time(a, &value("a time")?, true)?);
            }
            "--no-wait" => r.no_wait = true,
            "--threads" => {
                let n = value("a number")?.parse().ok().filter(|n| *n > 0);
                r.threads = Some(n.ok_or("--threads takes a number from 1")?);
            }
            "--log-file" => r.log_file = Some(value("a file")?),
            "--name" => r.name = Some(value("a name")?),
            // What stands behind a `=`, and any other word, may be a secret: it is not repeated.
            _ if a.starts_with('-') => {
                return Err(format!(
                    "unknown option {}",
                    a.split('=').next().unwrap_or_default()
                ));
            }
            // `<name> -- <command>`: the name as the word before the dashes.
            _ if it.as_slice().first().is_some_and(|w| w == "--") => r.name = Some(a.clone()),
            _ => return Err("put `--` before the command".into()),
        }
    }
    r.command = it.cloned().collect();
    if r.command.is_empty() {
        return Err("no command behind `--`".into());
    }
    if r.name.as_ref().is_some_and(String::is_empty) {
        return Err("the name is empty".into());
    }
    Ok(Cli::Run(r))
}

fn time(option: &str, text: &str, zero: bool) -> Result<Duration, String> {
    match parse_duration(text).map_err(|e| format!("{option}: {e}"))? {
        Duration::ZERO if !zero => Err(format!("{option} must be longer than 0")),
        time => Ok(time),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Cli, String> {
        parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn front_install_takes_a_folder_and_the_names_it_has_a_front_for() {
        let install = |names: &[&str]| {
            Cli::FrontInstall(Install {
                dir: "/x/shims".into(),
                names: names.iter().map(ToString::to_string).collect(),
                ..Install::default()
            })
        };
        assert_eq!(p("front install /x/shims"), Ok(install(&[])));
        let mut all = Install {
            dir: "/x".into(),
            names: vec!["ng".into()],
            rules: Some("/repo".into()),
            landed: None,
        };
        let with_rules = Cli::FrontInstall(all.clone());
        assert_eq!(p("front install /x ng --rules /repo"), Ok(with_rules));
        all.landed = Some("abc".into());
        assert_eq!(
            p("front install /x ng --rules /repo --landed abc"),
            Ok(Cli::FrontInstall(all))
        );
        assert_eq!(
            p("front install /x/shims git ng"),
            Ok(install(&["git", "ng"]))
        );
        assert_eq!(
            p("front remove /x/shims"),
            Ok(Cli::FrontRemove {
                dir: "/x/shims".into()
            })
        );
        for bad in [
            "front install",
            "front install a b",
            "front install a run",
            "front install a --rules",
            "front install a --landed",
            "front remove",
            "front",
            "front install --x",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
        assert_eq!(
            run("front -- x").name.as_deref(),
            Some("front"),
            "behind it stands a command: a name like any other"
        );
    }

    fn run(s: &str) -> RunArgs {
        match p(s) {
            Ok(Cli::Run(r)) => r,
            other => panic!("not a run: {other:?}"),
        }
    }

    #[test]
    fn the_shapes_of_a_command_line() {
        assert_eq!(p("dir"), Ok(Cli::Dir));
        for named in ["A -- cargo test -p x", "--name A -- cargo test -p x"] {
            let r = run(named);
            assert_eq!(
                (r.name.as_deref(), r.command.join(" ")),
                (Some("A"), "cargo test -p x".into())
            );
            assert!(r.without_effect.is_empty());
        }
        // Without a name the program names it, and the command keeps its own dashes.
        let r = run("-- /usr/bin/git checkout -- file");
        assert_eq!((r.name_or_program().as_str(), r.command.len()), ("git", 4));
        assert_eq!(run("A -- x").name_or_program(), "A");
        // A command without the dashes is refused with the way to write it, not read as a name.
        for bare in ["cargo build", "cargo", "git checkout -- file"] {
            assert!(
                p(bare).unwrap_err().contains("put `--` before the command"),
                "{bare}"
            );
        }
    }

    /// [`VALUED`] says the same as [`parse`]: with nothing behind it, an option that takes a value asks for one.
    #[test]
    fn the_options_with_a_value_are_the_ones_that_ask_for_it() {
        let help = usage("run");
        let mut seen = 0;
        for option in help
            .split([' ', '[', ']', '|', '\n'])
            .filter(|w| w.starts_with("--") && w.len() > 2)
            .chain(OF_THE_QUEUE.iter().map(|o| o.0))
        {
            let asks = p(option).is_err_and(|e| e.starts_with(&format!("{option} needs ")));
            let line = [option, "value", "command"];
            assert_eq!(of_the_earlier_name(&line).1 == 2, asks, "{option}");
            seen += usize::from(asks);
        }
        assert!(seen >= VALUED.len(), "{seen}");
    }

    /// Commands of older branches and texts keep working; what they asked of the queue is named, and an option of the command itself is not.
    #[test]
    fn the_options_of_the_queue_are_accepted_and_named() {
        let r = run(
            "--high --no-gate --light --gate-load 12.5 --slots 3 --queue-max 300 --queue-stall 1800 --priority train --run-max 9 A -- c --high",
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
            (
                Some(Duration::from_secs(9)),
                vec!["c".into(), "--high".into()]
            )
        );
        assert!(p("--slots").is_err(), "a value is still asked for");
    }

    #[test]
    fn errors() {
        for bad in [
            "A",
            "A --",
            "--",
            "--bogus A -- x",
            "",
            "--log-file",
            "--run-max nope A -- c",
            "--run-max 0 A -- c",
            "--stall -1 A -- c",
            "--stall x A -- c",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
        for secret in ["--pass=Quiet72 -- c", "Quiet72 c"] {
            assert!(!p(secret).unwrap_err().contains("Quiet72"), "{secret}");
        }
    }

    /// As the other commands take them, and a plain number is seconds as before.
    #[test]
    fn a_time_has_a_unit_or_is_a_number_of_seconds() {
        for (text, millis) in [
            ("90s", 90_000),
            ("30m", 1_800_000),
            ("2h", 7_200_000),
            ("1h30m", 5_400_000),
            ("250ms", 250),
            ("600", 600_000),
            ("900.5", 900_500),
        ] {
            let time = Some(Duration::from_millis(millis));
            let r = run(&format!(
                "--stall {text} --run-max {text} --max-wait {text} A -- c"
            ));
            assert_eq!(
                (r.stall, r.run_max, r.max_wait),
                (time, time, time),
                "{text}"
            );
            let look = p(&format!("--look --max-wait {text}"));
            assert_eq!(look, Ok(Cli::Look { max_wait: time }), "{text}");
        }
        for zero in ["0", "0s", "0m"] {
            let r = run(&format!("--stall {zero} --max-wait {zero} A -- c"));
            assert_eq!(
                (r.stall, r.max_wait),
                (Some(Duration::ZERO), Some(Duration::ZERO))
            );
            let e = p(&format!("--run-max {zero} A -- c")).unwrap_err();
            assert!(
                e.contains("--run-max") && e.contains("longer than 0"),
                "{e}"
            );
        }
        for bad in [
            "30x", "1.5h", "", "-1", "-5m", "5 m", "1h30", "m", "nan", "inf", "99999h", "1e30",
        ] {
            for option in ["--stall", "--run-max", "--max-wait"] {
                let words = [option, bad, "A", "--", "c"].map(String::from);
                let e = parse(&words).expect_err(bad);
                assert!(
                    e.starts_with(option) && e.contains("write 90s, 5m, 2h or 1h30m"),
                    "{e}"
                );
            }
        }
    }

    #[test]
    fn the_readme_shows_the_command_line_of_the_help() {
        let help = usage("run");
        let line = help
            .lines()
            .next()
            .unwrap()
            .strip_prefix("usage: ")
            .unwrap();
        assert!(
            line.contains("--max-wait") && line.ends_with("-- <command...>"),
            "{line}"
        );
        let readme = include_str!("../README.md");
        assert!(readme.lines().any(|l| l == line), "README.md lacks: {line}");
    }

    #[test]
    fn limits_and_the_other_options() {
        let r = run("--run-max 900.5 --stall 600 --low --no-copy --verbose --log-file /x/y A -- c");
        let ms = |n| Some(Duration::from_millis(n));
        assert_eq!((r.run_max, r.stall), (ms(900_500), ms(600_000)));
        assert!(r.low && r.no_copy && r.verbose);
        assert_eq!(r.log_file.as_deref(), Some("/x/y"));
    }
}

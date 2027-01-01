//! Which commands of a CI step start a listed program without the launcher (`ci step ... -- <command>`). Read from the parse tree of
//! tree-sitter-bash, and turned round on purpose: a listed program at any word of a command is a finding whatever stands before it
//! (`timeout 60 cargo test`), unless the launcher does, or the command is known to start nothing ([`STARTS_NOTHING`]). What cannot be read
//! (a program named by a variable, text a shell reads from elsewhere, a script that does not parse) is `not measured`: a finding too.
//!
//! Not seen: what a script of the repository starts, and a command in the quoted text that an unknown program gets as one argument.
#![allow(clippy::unwrap_used)]

use crate::workflow_steps::root;
use paddock_dev::run_settings::{Kind, Settings};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;
use tree_sitter::{Node, Parser};

/// Why the command right below it is right as it is: it runs before `./dev` is there, or it is one that cannot be read here.
const REASON: &str = "# no launcher:";

/// How each finding's next step begins.
const WAY_OUT: &str = ". Next: ";

/// A finding on one command, with what to do.
fn finding(what: &str) -> String {
    format!("{what}{WAY_OUT}put `./dev ci step --name <n> --kind <k> --` before it, or `{REASON} <why>` alone on the line above it")
}

/// Commands that start no program they are given the name of. A command that is not here counts as one that does.
const STARTS_NOTHING: [&str; 17] = [
    "[",
    "cache-report.sh",
    "cat",
    "cp",
    "echo",
    "export",
    "grep",
    "hash",
    "local",
    "ls",
    "mkdir",
    "printf",
    "read",
    "rm",
    "test",
    "type",
    "which",
];

/// Shells: the text after `-c` is a script, and one from standard input cannot be read here.
const SHELLS: [&str; 4] = ["bash", "sh", "zsh", "dash"];

/// The variable job-isolation puts the job's own `./dev` in.
const PINNED: &str = "PADDOCK_DEV";

/// The listed programs: the first four kinds of `[kinds]` in docs/runs.toml, `npx`, which starts one of them, and cargo's other tools.
fn is_listed(name: &str) -> bool {
    static SETTINGS: LazyLock<Settings> = LazyLock::new(|| Settings::read(&root()).unwrap());
    match SETTINGS.kind_of(name) {
        Some(kind) => kind != Kind::Tool || name == "npx",
        None => name.starts_with("cargo-"),
    }
}

/// The program a word names: its file name, without Windows' endings in any case.
fn program(word: &str) -> &str {
    let name = word.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = name.trim_end_matches('}');
    match name.rsplit_once('.') {
        Some((stem, end)) if ["bat", "cmd", "exe", "ps1"].contains(&end.to_ascii_lowercase().as_str()) => stem,
        _ => name,
    }
}

/// One command of a script.
struct Command {
    /// Its words without quotes; the first is the program.
    words: Vec<String>,
    /// Where it starts: line and column.
    at: (usize, usize),
    /// The shell function it stands in.
    function: Option<String>,
}

/// One script, read.
#[derive(Default)]
struct Script {
    commands: Vec<Command>,
    /// The words given to a variable, by its name: one list for each place that gives it some.
    values: BTreeMap<String, Vec<Vec<String>>>,
    functions: BTreeSet<String>,
    /// Each comment that stands alone on its line, by that line.
    comments: BTreeMap<usize, String>,
    unread: bool,
}

/// The text of a node without quotes and escapes.
fn plain(n: Node, src: &str) -> String {
    src[n.byte_range()].replace(['"', '\'', '\\'], "")
}

impl Script {
    fn read(run: &str) -> Script {
        let mut parser = Parser::new();
        parser.set_language(&tree_sitter_bash::LANGUAGE.into()).unwrap();
        let src = without_expressions(run);
        let tree = parser.parse(&src, None).unwrap();
        let mut out = Script {
            unread: tree.root_node().has_error(),
            ..Script::default()
        };
        out.visit(tree.root_node(), &src, None);
        out
    }

    fn visit(&mut self, n: Node, src: &str, function: Option<&str>) {
        let line = n.start_position().row;
        let mut own = None;
        match n.kind() {
            "command" => {
                let mut c = n.walk();
                let name = n.child_by_field_name("name").map(|w| plain(w, src));
                let arguments = n.children_by_field_name("argument", &mut c);
                // A script in quotes keeps the quotes inside it.
                let script = |w: Node| match w.kind() {
                    "raw_string" => src[w.byte_range()].trim_matches('\'').to_string(),
                    "string" => src[w.byte_range()].trim_matches('"').replace("\\\"", "\""),
                    _ => plain(w, src),
                };
                self.commands.push(Command {
                    words: name.into_iter().chain(arguments.map(script)).collect(),
                    at: (line, n.start_position().column),
                    function: function.map(str::to_string),
                });
            }
            "function_definition" => own = n.child_by_field_name("name").map(|w| plain(w, src)),
            "variable_assignment" => {
                if let (Some(k), Some(v)) = (n.child_by_field_name("name"), n.child_by_field_name("value")) {
                    let mut c = v.walk();
                    let words = match v.kind() {
                        "array" => v.named_children(&mut c).map(|w| plain(w, src)).collect(),
                        _ if src[v.byte_range()].contains(['$', '`']) => vec![plain(v, src)],
                        _ => plain(v, src).split_whitespace().map(str::to_string).collect(),
                    };
                    self.values.entry(plain(k, src)).or_default().push(words);
                }
            }
            "comment" if src.lines().nth(line).unwrap_or_default().trim_start().starts_with('#') => {
                self.comments.insert(line, src[n.byte_range()].to_string());
            }
            _ => {}
        }
        self.functions.extend(own.clone());
        let mut c = n.walk();
        for child in n.children(&mut c) {
            self.visit(child, src, own.as_deref().or(function));
        }
    }

    /// The words a word may stand for: itself, or each list its variable is given in this script. `None`: it cannot be read.
    fn meanings(&self, word: &str) -> Option<Vec<Vec<String>>> {
        self.meanings_below(word, 4)
    }

    /// As [`Script::meanings`], through at most `depth` variables that name each other.
    fn meanings_below(&self, word: &str, depth: usize) -> Option<Vec<Vec<String>>> {
        // `$root/dev` and `${PADDOCK_DEV:-$GITHUB_WORKSPACE/dev}` are read: the file name is plain text.
        if !program(word).contains(['$', '`', '(', '{']) {
            return Some(vec![vec![word.to_string()]]);
        }
        let name = word.strip_prefix('$')?.trim_start_matches('{').trim_end_matches('}');
        let name = name.trim_end_matches("[@]");
        if name == PINNED {
            return Some(vec![vec!["./dev".to_string()]]);
        }
        let mut out = Vec::new();
        for words in self.values.get(name)? {
            let Some((first, rest)) = words.split_first() else {
                out.push(Vec::new());
                continue;
            };
            let known = self.meanings_below(first, depth.checked_sub(1)?)?;
            out.extend(known.into_iter().map(|m| [m, rest.to_vec()].concat()));
        }
        Some(out)
    }

    /// Where a command calls the tool: `./dev`, `bash dev`, or a variable that holds it.
    fn dev_call(&self, words: &[String]) -> Option<usize> {
        let all_dev = |w: &String| {
            self.meanings(w)
                .is_some_and(|all| all.iter().all(|m| m.last().is_some_and(|l| program(l) == "dev")))
        };
        let is_path = |n: usize| words[n].contains(['/', '$']) || (n > 0 && SHELLS.contains(&program(&words[n - 1])));
        (0..words.len()).find(|n| is_path(*n) && all_dev(&words[*n]))
    }

    /// What a command starts besides the launcher and what the launcher starts: the words before a call of the tool, and those that a
    /// command of the tool other than `ci step` is given after `--`.
    fn outside<'a>(&self, words: &'a [String]) -> [&'a [String]; 2] {
        let Some(at) = self.dev_call(words) else { return [words, &[]] };
        let shell = at > 0 && SHELLS.contains(&program(&words[at - 1]));
        let before = &words[..at - usize::from(shell)];
        let own = &words[at + 1..];
        let given = own.iter().position(|w| w == "--").map_or(own.len(), |n| n + 1);
        match own {
            [a, b, ..] if a == "ci" && b == "step" => [before, &[]],
            _ => [before, &own[given..]],
        }
    }

    /// Whether a function hands its arguments to the launcher, and to nothing else.
    fn forwards(&self, function: &str) -> bool {
        let given = |w: &String| w == "$@";
        let of = |c: &&Command| c.function.as_deref() == Some(function) && c.words.iter().any(given);
        let mut handed = self.commands.iter().filter(of).peekable();
        handed.peek().is_some() && handed.all(|c| !self.outside(&c.words).concat().iter().any(given))
    }

    /// What is wrong with one command, its first word read: one finding, or one for each command of a script it is given.
    fn judge(&self, c: &Command) -> Vec<String> {
        let Some((first, rest)) = c.words.split_first() else {
            return Vec::new();
        };
        // `"$@"` in a function: its calls are judged.
        if first == "$@" && c.function.is_some() {
            return Vec::new();
        }
        let Some(all) = self.meanings(first) else {
            let text = c.words.join(" ");
            return vec![finding(&format!("not measured: `{text}` starts a program that cannot be read"))];
        };
        let handed = c.words.iter().position(|w| w == "--").map_or(&[][..], |n| &c.words[n + 1..]);
        if self
            .dev_call(&c.words)
            .is_some_and(|n| c.words[n + 1..].starts_with(&["ci".into(), "step".into()]))
            && self.dev_call(handed) == Some(0)
        {
            let text = c.words.join(" ");
            return vec![format!(
                "`{text}` fails on Windows, which starts no shell script{WAY_OUT}call the tool by itself, without `ci step`"
            )];
        }
        let words = all.into_iter().map(|m| [m, rest.to_vec()].concat());
        let judged = words.flat_map(|words| self.outside(&words).map(|w| self.judge_words(w)));
        judged.into_iter().find(|found| !found.is_empty()).unwrap_or_default()
    }

    /// What is wrong with words that no launcher stands before.
    fn judge_words(&self, words: &[String]) -> Vec<String> {
        let Some(first) = words.first() else { return Vec::new() };
        let text = words.join(" ");
        let shell = words.iter().position(|w| SHELLS.contains(&program(w)));
        let script = |n: usize| words.get(n + 1).and_then(|w| self.meanings(w)).unwrap_or_default().concat();
        let harmless = |w: &String| STARTS_NOTHING.contains(&program(w));
        if harmless(first) || matches!(words, [c, v, ..] if c == "command" && ["-v", "-V"].contains(&v.as_str())) {
            return Vec::new();
        }
        if shell == Some(0) && script(0).first().is_some_and(harmless) {
            return Vec::new();
        }
        if self.functions.contains(first) && self.forwards(first) {
            return Vec::new();
        }
        if let Some(n) = words.iter().position(|w| is_listed(program(w))) {
            // It only asks for the version: `cargo clippy --version`, not `cargo install x --version 1.2` or `cargo run -- --version`.
            let asks = words.last().is_some_and(|w| ["--version", "-vV", "-V"].contains(&w.as_str()));
            let only = asks && n + 1 < words.len() && !words.iter().any(|w| w == "--");
            let found = || finding(&format!("`{text}` runs without `ci step`"));
            return (!only).then(found).into_iter().collect();
        }
        let inner = match (first.as_str(), shell) {
            ("eval", _) => words[1..].join(" "),
            ("trap", _) => words.get(1).cloned().unwrap_or_default(),
            (_, Some(n)) => {
                let options = words[n + 1..].iter().take_while(|w| w.starts_with(['-', '+'])).count();
                let short = |c: char| words[n + 1..][..options].iter().any(|w| !w.starts_with("--") && w.contains(c));
                match words.get(n + 1 + options) {
                    Some(text) if short('c') => text.clone(),
                    Some(_) if !short('s') => return Vec::new(),
                    _ => return vec![finding(&format!("not measured: `{text}` reads its script from standard input"))],
                }
            }
            _ => return Vec::new(),
        };
        unseen_in(&inner).into_iter().map(|below| format!("in `{text}`: {below}")).collect()
    }
}

/// One command that a script gives the launcher (`ci step`).
#[derive(Debug, PartialEq, Eq)]
pub struct Launched {
    /// What `--kind` says; `None`: nothing, or a variable that cannot be read.
    pub kind: Option<String>,
    /// The command: behind `--`, or the one of `--beside`.
    pub words: Vec<String>,
}

/// The name of the variable that a word is made of: `${beside[@]+"${beside[@]}"}` is `beside`.
fn variable(word: &str) -> Option<&str> {
    let rest = word.strip_prefix('$')?.trim_start_matches('{');
    rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .next()
        .filter(|n| !n.is_empty())
}

/// Every command that a script gives `ci step`, and what of them cannot be read. A function that hands its arguments on (`step check "Clippy"
/// cargo clippy`) counts once for each of its calls.
pub fn launched_in(run: &str) -> (Vec<Launched>, Vec<String>) {
    let script = Script::read(run);
    let (mut out, mut unread) = (Vec::new(), Vec::new());
    if script.unread {
        unread.push("the script cannot be parsed".to_string());
    }
    for command in &script.commands {
        let words = &command.words;
        let Some(at) = script.dev_call(words) else { continue };
        let [ci, step, own @ ..] = &words[at + 1..] else { continue };
        if (ci.as_str(), step.as_str()) != ("ci", "step") {
            continue;
        }
        let text = words.join(" ");
        let Some(end) = own.iter().position(|w| w == "--") else {
            unread.push(format!("`{text}` names no command"));
            continue;
        };
        let (options, given) = (&own[..end], own[end + 1..].to_vec());
        let of = |name: &str| options.iter().position(|w| w == name).and_then(|n| options.get(n + 1)).cloned();
        let kind = of("--kind");
        // An option that a variable holds can be a second command.
        let mut besides: Vec<String> = of("--beside").into_iter().collect();
        let named = |n: usize| n > 0 && options[n - 1].starts_with("--");
        for (_, word) in options.iter().enumerate().filter(|(n, w)| w.starts_with('$') && !named(*n)) {
            let Some(lists) = variable(word).and_then(|name| script.values.get(name)) else {
                unread.push(format!("`{text}`: what `{word}` holds"));
                continue;
            };
            besides.extend(
                lists
                    .iter()
                    .filter(|l| l.first().is_some_and(|w| w == "--beside"))
                    .filter_map(|l| l.get(1))
                    .cloned(),
            );
        }
        for beside in besides {
            match paddock_dev::ci_runs::step::Beside::read(&beside) {
                Ok(beside) => out.push(Launched {
                    kind: kind.clone(),
                    words: beside.words,
                }),
                Err(why) => unread.push(format!("`{text}`: {why}")),
            }
        }
        match &command.function {
            Some(function) if given.first().is_some_and(|w| w == "$@") => {
                let inside = |c: &&Command| c.function.as_ref() == Some(function) && c.words.first().is_some_and(|w| w == "shift");
                let shifted = |c: &Command| c.words.get(1).map_or(Some(1), |n| n.parse().ok());
                let gone: Option<usize> = script.commands.iter().filter(inside).map(shifted).sum();
                let place = kind
                    .as_deref()
                    .and_then(variable)
                    .and_then(|name| match script.values.get(name)?.as_slice() {
                        [one] => one.first()?.strip_prefix('$')?.parse::<usize>().ok(),
                        _ => None,
                    });
                for call in script.commands.iter().filter(|c| c.words.first() == Some(function)) {
                    match gone.and_then(|gone| call.words.get(1 + gone..)) {
                        Some(rest) => out.push(Launched {
                            kind: place.map_or(kind.clone(), |n| call.words.get(n).cloned()),
                            words: rest.to_vec(),
                        }),
                        None => unread.push(format!("`{}`: what it hands on", call.words.join(" "))),
                    }
                }
            }
            _ => out.push(Launched { kind, words: given }),
        }
    }
    (out, unread)
}

/// Where the words behind a call of the tool begin: `bash ../dev check x` is `check x`.
pub fn of_the_tool(words: &[String]) -> Option<&[String]> {
    let at = Script::default().dev_call(words)?;
    Some(&words[at + 1..])
}

#[test]
fn a_launched_command_is_read_with_its_kind_its_second_command_and_through_a_function() {
    let of = |kind: &str, words: &str| Launched {
        kind: Some(kind.into()),
        words: words.split(' ').map(String::from).collect(),
    };
    for (run, want) in [
        ("./dev ci step --name x --kind test -- cargo test", vec![of("test", "cargo test")]),
        (
            "b=(--beside \"The look=bash ../dev check y --kit\"); if a; then b=(); fi\n../dev ci step --name x --kind check ${b[@]+\"${b[@]}\"} -- cargo clippy",
            vec![of("check", "bash ../dev check y --kit"), of("check", "cargo clippy")],
        ),
        (
            "dev=x/dev\nstep() {\n  local kind=$1 name=$2; shift 2\n  \"$dev\" ci step --name \"$name\" --kind \"$kind\" -- \"$@\"\n}\nstep check \"A b\" cargo fmt\nstep test C cargo test",
            vec![of("check", "cargo fmt"), of("test", "cargo test")],
        ),
    ] {
        assert_eq!(launched_in(run), (want, Vec::new()), "{run}");
    }
    for run in [
        "./dev ci step --name x $MORE -- cargo test",
        "./dev ci step --name x",
        "./dev ci step --beside x -- cargo test",
    ] {
        assert_eq!(launched_in(run).1.len(), 1, "{run}");
    }
}

/// `${{ ... }}` as a variable, so that a program it names is one that cannot be read.
fn without_expressions(run: &str) -> String {
    let mut out = String::new();
    let mut rest = run;
    while let Some((before, after)) = rest.split_once("${{") {
        out.push_str(before);
        out.push_str("${EXPRESSION}");
        rest = after.split_once("}}").map_or("", |(_, rest)| rest);
    }
    out + rest
}

/// What of a script for another shell (cmd, PowerShell) cannot be told: no parser reads it here, so a listed program at any word is one.
pub fn unread_in(shell: &str, run: &str) -> Vec<String> {
    let words = run.split(|c: char| c.is_whitespace() || "()&|;\"'`".contains(c));
    let named: BTreeSet<&str> = words.map(program).filter(|w| is_listed(w)).collect();
    let line = |w: &str| format!("not measured: a script for `{shell}` names `{w}`{WAY_OUT}use `shell: bash` for this step");
    named.into_iter().map(line).collect()
}

/// What of one step no launcher sees, and what of it cannot be read.
pub fn unseen_in(run: &str) -> Vec<String> {
    let script = Script::read(run);
    let mut out = Vec::new();
    if script.unread {
        out.push(format!(
            "not measured: the script cannot be parsed{WAY_OUT}write it in plainer bash, or as a script file that `ci step` starts"
        ));
    }
    // The reasons, by the line each stands above; it excuses the first finding of that line.
    let mut reasons: BTreeMap<usize, bool> = BTreeMap::new();
    for (line, text) in &script.comments {
        let Some(why) = text.strip_prefix(REASON) else { continue };
        if why.trim().is_empty() {
            out.push(format!("`{REASON}` without a reason{WAY_OUT}write the reason behind it"));
            continue;
        }
        let below = (line + 1..).find(|l| !script.comments.contains_key(l)).unwrap();
        reasons.insert(below, false);
    }
    let mut commands: Vec<&Command> = script.commands.iter().collect();
    commands.sort_by_key(|c| c.at);
    for (line, found) in commands.iter().flat_map(|c| script.judge(c).into_iter().map(|f| (c.at.0, f))) {
        match reasons.get_mut(&line) {
            Some(used @ false) => *used = true,
            _ => out.push(found),
        }
    }
    let idle = reasons.iter().filter(|(_, used)| !**used);
    out.extend(idle.map(|(l, _)| format!("the reason above line {} excuses nothing{WAY_OUT}remove it", l + 1)));
    out
}

#[test]
fn a_listed_program_is_found_whatever_stands_before_it() {
    for bare in [
        "npm ci",
        "if ! A=1 cargo test 2>&1 | tee x; then :; fi",
        "rustup component add clippy",
        "dpkg-deb -x a b",
        "npx ng build",
        "cargo install x --version 1.2 --locked",
        "cargo \\\n  test",
        "~/.cargo/bin/cargo.exe test",
        "cargo.BAT test",
        "npm.Cmd ci",
        "xvfb-run -a cargo nextest run",
        "env -u A cargo nextest run",
        "timeout 600 cargo bench",
        "time cargo bench",
        "nice -n 10 cargo bench",
        "command cargo bench",
        "sudo -E cargo bench",
        "coproc cargo bench",
        "some-new-wrapper --x cargo bench",
        "RUSTFLAGS=\"-C debuginfo=0 -D warnings\" cargo bench",
        "while ! cargo test; do sleep 1; done",
        "until cargo test; do sleep 1; done",
        "if a; then b; elif cargo test; then c; fi",
        "x=$(cargo nextest list)",
        "echo \"$(cargo nextest list)\"",
        "bash -c \"cargo test\"",
        "bash -ec 'cd x && cargo test'",
        "eval \"cargo test\"",
        "cargo-fuzz build",
        "\"cargo\" test",
        "CARGO=cargo\n$CARGO test",
        "step() {\n  \"$@\"\n}\nstep cargo test",
        "listed() { cargo nextest list; }\nlisted",
        "step() { ./dev ci step --name x -- \"$@\"; \"$@\"; }\nstep cargo test",
        "cargo test && ./dev ci step --name x -- cargo test",
        "./dev run x -- cargo test",
        "trap 'cargo test' EXIT",
        "cargo run -- --version",
        "run=(nice cargo)\n\"${run[@]}\" test",
        "timeout 9 cargo x ./dev ci step --name x -- cargo test",
        "other ci step --name x -- cargo test",
        "# no launcher: it builds the tool\ncargo build\ncargo test",
        "# no launcher: it builds the tool\ncargo build; cargo test",
    ] {
        let found = unseen_in(bare);
        assert!(found.len() == 1 && !found[0].contains("not measured"), "{bare}: {found:?}");
        assert!(found[0].contains(WAY_OUT), "{found:?}");
    }
}

#[test]
fn a_command_that_the_launcher_starts_or_that_starts_nothing_is_fine() {
    for fine in [
        "./dev ci step --name x -- cargo test",
        "env -u A ../dev ci step --name x -- xvfb-run -a cargo test",
        "\"${PADDOCK_WORKSPACE:-$GITHUB_WORKSPACE}/dev\" ci step --name x -- cargo test",
        "dev=\"$GITHUB_WORKSPACE/dev\"\n\"$dev\" ci step --name x -- bash -c 'cargo test'",
        "step() {\n  \"$dev\" ci step --name x -- \"$@\"\n}\ndev=./dev\nstep cargo test",
        "# no launcher: it builds the tool\ncargo build",
        "cargo clippy --version || { echo \"run rustup component add clippy\"; }",
        "have=$(cargo mutants --version 2>/dev/null)",
        "command -v cargo",
        "echo cargo test",
        "node x.mjs",
        "./dev ci run crates fmt",
        "../../dev audit npm",
        "bash dev ci isolation path npm",
        "if a; then D=(\"$PADDOCK_DEV\"); else D=(bash \"$x/dev\"); fi\n\"${D[@]}\" ci slot npm",
        "r=\"$x/cache-report.sh\"\nbash \"$r\" line npm",
        "bash x.sh a",
        "bash -c 'echo done'",
    ] {
        assert_eq!(unseen_in(fine), Vec::<String>::new(), "{fine}");
    }
}

#[test]
fn what_cannot_be_read_is_not_measured_and_a_finding() {
    for unread in [
        "$TOOL test",
        "\"$(which x)\" test",
        "${{ inputs.prepare }}",
        "bash -c \"$SCRIPT\"",
        "bash <<EOF\ncargo test\nEOF",
        "bash <<< \"cargo test\"",
        "echo \"cargo test\" | bash",
        "curl x | sh -s -- a",
        "x() { \"$1\" test; }",
        "A=$A\n$A test",
        "if cargo",
    ] {
        let found = unseen_in(unread);
        assert!(found.iter().any(|f| f.contains("not measured")), "{unread}: {found:?}");
        assert!(found.iter().all(|f| f.contains(WAY_OUT)), "{found:?}");
    }
}

/// `./dev` is a shell script; the launcher starts programs (run 12423, the crate job on Windows).
#[test]
fn the_tool_is_not_given_to_its_own_launcher() {
    for line in [
        "../dev ci step --name x -- ../dev check y",
        "dev=./dev\n\"$dev\" ci step --name x -- \"$dev\" check y",
    ] {
        let found = unseen_in(line);
        assert!(
            found.len() == 1 && found[0].contains("on Windows") && found[0].contains(WAY_OUT),
            "{line}: {found:?}"
        );
    }
    assert!(unseen_in("../dev ci step --name x -- bash ../dev check y").is_empty());
}

#[test]
fn a_script_for_another_shell_that_names_a_program_is_not_measured() {
    assert_eq!(unread_in("cmd", "whoami\necho npm_config_audit=false>>x").len(), 0);
    for (shell, run) in [
        ("pwsh", "& C:\\x\\cargo.exe test"),
        ("cmd", "call npm.CMD ci"),
        ("cmd", "Cargo.bat test"),
        ("pwsh", "./dev ci step --name x -- cargo test"),
    ] {
        let found = unread_in(shell, run);
        assert!(
            found.len() == 1 && found[0].contains(WAY_OUT) && found[0].contains("`shell: bash`"),
            "{run}: {found:?}"
        );
    }
}

#[test]
fn a_reason_needs_words_and_a_command_below_it() {
    assert_eq!(unseen_in("# no launcher:\ncargo build").len(), 2);
    assert_eq!(unseen_in("# no launcher: it builds the tool\necho x").len(), 1);
    assert!(
        unseen_in("# no launcher:\necho x\n# no launcher: y\necho x")
            .iter()
            .all(|f| f.contains(WAY_OUT))
    );
}

#[test]
fn a_reason_stands_alone_on_its_line_and_excuses_one_command() {
    for (run, left) in [
        ("# no launcher: x\n./dev ci step --name y -- cargo build # note\ncargo test", 2),
        ("echo a # no launcher: x\ncargo test", 1),
        ("cargo build # no launcher: x\ncargo test", 2),
        ("# no launcher: x\n# more of it\ncargo test", 0),
        ("# no launcher: x\nbash -c \"cargo build; cargo test; npm publish\"", 2),
        ("bash -c \"cargo build; cargo test; npm publish\"", 3),
        ("# no launcher: x\nbash -c 'cargo build'", 0),
        ("bash -c '# no launcher: x\ncargo build\ncargo test'", 1),
        ("eval 'cargo build; cargo test'", 2),
    ] {
        let found = unseen_in(run);
        assert_eq!(found.len(), left, "{run}: {found:?}");
    }
}

//! The one way from raw text to a text that may be kept or printed. What a command was started with and what it wrote are raw: they can hold a
//! secret. Whatever names a file, stands in a record or a log, or is said on the screen takes one of the two types made here, so raw text does
//! not compile there: [`Safe`], a text, and [`LogName`], a part of a path.
//!
//! **A command is judged by what is known to be harmless.** Of the programs in [`TOOLS`] the arguments stay, but for the values that a name
//! calls secret. Of every other program, a shell and `env` included, only the names of its flags stay: a list of the dangerous forms is
//! never complete, and `tool <token>` has no form at all.
//!
//! What still gets through: a secret that no variable holds and no name announces, as an argument of a program in the list (`git checkout
//! <token>`), and one that is itself written like a flag of small letters (`--abc`).

use crate::mask::Secrets;
use crate::timefmt::oneline;
use paddock_env::Login;
use paddock_env::secret_names::{is_sign_in_header, mask_sign_in, says_secret};
use std::fmt;
use std::path::Path;

/// A text that may be kept and printed. Made only by [`Secrets`], and from words that stand in the code.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Safe(String);

impl Safe {
    /// The text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// At most `most` characters of it: a text that loses some ends with "…". It is masked before it is cut, so no half of a secret stays.
    pub fn cut(self, most: usize) -> Safe {
        if self.0.chars().nth(most).is_none() {
            return self;
        }
        let kept = self.0.chars().take(most.saturating_sub(1));
        Safe(kept.chain((most > 0).then_some('…')).collect())
    }
}

impl fmt::Display for Safe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&'static str> for Safe {
    fn from(s: &'static str) -> Safe {
        Safe(s.into())
    }
}

/// A part of a file's name: letters, digits, `.`, `_` and `-` only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogName(String);

impl LogName {
    /// The name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&'static str> for LogName {
    fn from(s: &'static str) -> LogName {
        LogName(crate::capture::clean_name(s, 64))
    }
}

/// A command with its arguments as it was typed. It can be started and judged ([`Argv::raw`]); it cannot be printed.
#[derive(Clone, Default)]
pub struct Argv(Vec<String>);

impl Argv {
    /// The program and its arguments.
    pub fn new(words: impl IntoIterator<Item = impl Into<String>>) -> Argv {
        Argv(words.into_iter().map(Into::into).collect())
    }

    /// What it is, to start it or to decide about it. Never for a text: that is [`Secrets::command`].
    pub fn raw(&self) -> &[String] {
        &self.0
    }
}

impl fmt::Debug for Argv {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Argv({} words)", self.0.len())
    }
}

/// What the words after `--` of a tool are.
#[derive(Clone, Copy, PartialEq)]
enum After {
    /// Its own.
    Own,
    /// A command that it starts.
    Command,
    /// What a program that nobody knows here gets.
    Unknown,
}

/// A program whose arguments are known.
struct Tool {
    names: &'static [&'static str],
    /// Its subcommands: the ones that may stand in a file's name.
    subs: &'static [&'static str],
    after: After,
    /// Its first word that is no flag is a command of its own (`npx`).
    starts: bool,
    /// Flags whose value is a program's text.
    code: &'static [&'static str],
}

const PLAIN: Tool = Tool {
    names: &[],
    subs: &[],
    after: After::Own,
    starts: false,
    code: &[],
};

/// The programs whose arguments may be kept. A shell is none of them: its arguments are a program of their own.
const TOOLS: &[Tool] = &[
    Tool {
        names: &["cargo"],
        subs: &[
            "bench", "build", "check", "clean", "clippy", "deny", "doc", "fetch", "fmt", "fuzz",
            "install", "llvm-cov", "metadata", "mutants", "nextest", "run", "test", "tree",
            "update", "xwin",
        ],
        ..PLAIN
    },
    Tool {
        names: &["npm"],
        subs: &["ci", "exec", "install", "run", "test"],
        after: After::Unknown,
        code: &["-c", "--call"],
        ..PLAIN
    },
    Tool {
        names: &["npx"],
        after: After::Command,
        starts: true,
        code: &["-c", "--call"],
        ..PLAIN
    },
    Tool {
        names: &["node"],
        // `--import` and its like take a file or, as `data:...`, the text itself.
        code: &[
            "-e",
            "--eval",
            "-p",
            "--print",
            "-pe",
            "--import",
            "--loader",
            "--experimental-loader",
        ],
        ..PLAIN
    },
    Tool {
        names: &["git"],
        subs: &[
            "checkout", "clone", "commit", "diff", "fetch", "log", "merge", "pull", "push",
            "rebase", "status", "worktree",
        ],
        ..PLAIN
    },
    // This program, under its former names too.
    Tool {
        names: &["run", "throttle", "heavy"],
        subs: &["run"],
        after: After::Command,
        ..PLAIN
    },
    // A project's own developer tool: `./dev`, and the program behind it (`<project>-dev`).
    Tool {
        names: &["dev"],
        subs: &["build", "check", "ci", "run", "test"],
        after: After::Command,
        ..PLAIN
    },
    Tool {
        names: &[
            "cargo-clippy",
            "cargo-deny",
            "cargo-nextest",
            "cargo-xwin",
            "clippy-driver",
            "dpkg-deb",
            "hdiutil",
            "linuxdeploy",
            "makensis",
            "ng",
            "playwright",
            "rustc",
            "rustfmt",
            "rustup",
            "sccache",
            "tsc",
            "vitest",
        ],
        ..PLAIN
    },
    // Programs that sign take paths and the name of a key or an identity, never the key's text or its password: codesign asks the keychain,
    // appimagetool reads a passphrase from the environment.
    Tool {
        names: &["appimagetool", "codesign"],
        ..PLAIN
    },
];

/// Subcommands of any tool that are given a secret: nothing after them stays.
const SECRET_SUBS: &[&str] = &[
    "adduser",
    "add-user",
    "auth",
    "config",
    "credential",
    "credentials",
    "login",
    "secret",
    "secrets",
    "set",
    "token",
];

/// The names of the programs whose arguments may be kept.
pub fn known_tools() -> impl Iterator<Item = &'static str> {
    TOOLS.iter().flat_map(|t| t.names).copied()
}

fn base(program: &str) -> &str {
    let b = program.rsplit(['/', '\\']).next().unwrap_or(program);
    b.strip_suffix(".exe").unwrap_or(b)
}

fn tool(program: &str) -> Option<&'static Tool> {
    let base = base(program);
    let name = if base.ends_with("-dev") { "dev" } else { base };
    TOOLS.iter().find(|t| t.names.contains(&name))
}

const HIDDEN: &str = "***";

/// Whether a command can be typed again from what is kept of it, and the line when it can.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Repeat {
    /// The words, each quoted for a POSIX shell: the line runs as it stands.
    Line(Safe),
    /// Longer than the record keeps: the start of a command looks like a whole one.
    Cut,
    /// A value was hidden: the line would run something else.
    Masked,
}

impl Repeat {
    /// Why there is no line, in words; `None` with a line.
    pub fn why_not(&self) -> Option<&'static str> {
        match self {
            Repeat::Line(_) => None,
            Repeat::Cut => Some("the command is longer than the record keeps"),
            Repeat::Masked => Some("a value of the command is hidden"),
        }
    }
}

/// `word` as one word of a POSIX shell.
fn quoted(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:,+@%".contains(c));
    if plain {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

impl Secrets {
    /// The words of a command as they may be kept and printed.
    fn words(&self, args: &Argv) -> Vec<String> {
        // Each word first: a value may stand inside one.
        let words: Vec<String> = args.raw().iter().map(|a| self.hide(a)).collect();
        let mut out = Vec::with_capacity(words.len());
        command(&words, &mut out);
        out
    }

    /// The form of a command that may be kept and printed, on one line.
    pub fn command(&self, args: &Argv) -> Safe {
        Safe(oneline(&self.words(args).join(" ")))
    }

    /// The line that does `args` again, of at most `most` characters.
    pub fn repeat(&self, args: &Argv, most: usize) -> Repeat {
        let words = self.words(args);
        if words.iter().any(|w| w.contains(HIDDEN)) {
            return Repeat::Masked;
        }
        let line = words
            .iter()
            .map(|w| quoted(w))
            .collect::<Vec<_>>()
            .join(" ");
        if line.chars().count() > most {
            return Repeat::Cut;
        }
        Repeat::Line(Safe(line))
    }

    /// The name of a command in a file's name: its program, and its subcommand when that is known.
    pub fn log_name(&self, args: &Argv) -> LogName {
        let Some(first) = args.raw().first() else {
            return LogName("run".into());
        };
        let first = Words::default().word(&self.hide(first));
        let sub =
            tool(&first).and_then(|t| args.raw().get(1).filter(|a| t.subs.contains(&a.as_str())));
        let program = Path::new(&first)
            .file_stem()
            .map_or_else(|| first.clone(), |s| s.to_string_lossy().into_owned());
        let name = sub.map_or(program.clone(), |s| format!("{program}-{s}"));
        LogName(crate::capture::clean_name(&name, 40))
    }

    /// A name that somebody gave, as a part of a file's name.
    pub fn folder_name(&self, name: &str) -> LogName {
        LogName(crate::capture::clean_name(&self.hide(name), 64))
    }

    /// A line of our own that names a path or an error: known values and token shapes are hidden.
    pub fn own(&self, text: &str) -> Safe {
        Safe(self.hide(text))
    }

    /// What a program printed: line by line, word by word, the value of every name that says secret is hidden too.
    pub fn text(&self, text: &str) -> Safe {
        let hidden = self.hide(text);
        let lines: Vec<String> = hidden.lines().map(line).collect();
        Safe(lines.join("\n"))
    }
}

/// Where the command begins in `words`, a call by a former name without the two dashes: `run [options] <name> <command>`.
fn command_of_run(words: &[String]) -> Option<usize> {
    let run = match base(words.first()?) {
        "throttle" | "heavy" => 1,
        "dev" if words.get(1).is_some_and(|w| w == "throttle") => 2,
        _ => return None,
    };
    let mut at = words.get(run).filter(|w| *w == "run").map(|_| run + 1)?;
    while let Some(option) = words.get(at).filter(|w| w.starts_with("--")) {
        if option == "--" {
            return None;
        }
        at += 1 + usize::from(crate::cli::takes_a_value(option));
    }
    // Behind the name.
    Some(at + 1).filter(|at| words.get(*at).is_some_and(|w| w != "--"))
}

fn command(words: &[String], out: &mut Vec<String>) {
    if let Some(at) = command_of_run(words) {
        let mut state = Words::default();
        out.extend(words[..at].iter().map(|w| state.word(w)));
        return command(&words[at..], out);
    }
    let Some((first, rest)) = words.split_first() else {
        return;
    };
    out.push(Words::default().word(first));
    let Some(t) = tool(first) else {
        out.extend(rest.iter().map(|w| flag_only(w)));
        return;
    };
    let mut state = Words::default();
    for (i, w) in rest.iter().enumerate() {
        let flag = w.starts_with('-');
        if w == "--" && t.after != After::Own {
            out.push(w.clone());
            match t.after {
                After::Command => command(&rest[i + 1..], out),
                _ => out.extend(rest[i + 1..].iter().map(|w| flag_only(w))),
            }
            return;
        }
        if t.starts && !flag && !state.waits() {
            return command(&rest[i..], out);
        }
        // `cargo run -- <what the program gets>`.
        if w == "--"
            && rest[..i]
                .iter()
                .any(|w| matches!(w.as_str(), "run" | "r" | "xtask"))
        {
            out.push(w.clone());
            out.extend(rest[i + 1..].iter().map(|w| flag_only(w)));
            return;
        }
        if !flag && !state.waits() && SECRET_SUBS.contains(&w.as_str()) {
            out.push(w.clone());
            out.extend(rest[i + 1..].iter().map(|_| HIDDEN.to_string()));
            return;
        }
        let name = w.split_once('=').map_or(w.as_str(), |(n, _)| n);
        if t.code.contains(&name) {
            out.push(flag_only(w));
            if name == w {
                state.next = Next::Hidden;
            }
            continue;
        }
        out.push(state.word(w));
    }
}

/// An argument of a program nobody knows here: the name of a flag stays, never a value.
fn flag_only(word: &str) -> String {
    if word == "--" {
        return word.into();
    }
    if let Some(long) = word.strip_prefix("--") {
        let end = long
            .find(|c: char| !c.is_ascii_lowercase() && c != '-')
            .unwrap_or(long.len());
        let (name, rest) = long.split_at(end);
        return match rest.chars().next() {
            None => word.into(),
            Some(sep @ ('=' | ':')) if !name.is_empty() => format!("--{name}{sep}{HIDDEN}"),
            Some(_) => format!("--{HIDDEN}"),
        };
    }
    let mut chars = word.chars();
    match (chars.next(), chars.next(), chars.next()) {
        (Some('-'), Some(c), None) if c.is_ascii_alphabetic() => word.into(),
        (Some('-'), Some(c), Some(_)) if c.is_ascii_alphabetic() => format!("-{c}{HIDDEN}"),
        _ => HIDDEN.into(),
    }
}

/// What becomes of the next word.
#[derive(Clone, Copy, Default, PartialEq)]
enum Next {
    #[default]
    Shown,
    /// It is the value of a name that says secret.
    Hidden,
    /// It is the value of a sign-in header, or its scheme: then the secret is the word after it.
    Header,
    /// It goes on up to this quotation mark.
    Until(char),
}

/// Words one after another, where one can say that the next is a secret.
#[derive(Default)]
struct Words {
    next: Next,
}

impl Words {
    fn waits(&self) -> bool {
        self.next != Next::Shown
    }

    /// `word` as it may stand in a text.
    fn word(&mut self, word: &str) -> String {
        match std::mem::take(&mut self.next) {
            Next::Shown => {}
            now @ (Next::Hidden | Next::Header) => {
                let scheme = word.to_ascii_lowercase();
                let quote = word.chars().next().filter(|c| matches!(c, '"' | '\''));
                if matches!(scheme.as_str(), "bearer" | "basic" | "token")
                    || (now == Next::Header && is_scheme(word))
                {
                    self.next = Next::Hidden;
                } else if let Some(q) = quote
                    && !word[1..].contains(q)
                {
                    self.next = Next::Until(q);
                }
                return HIDDEN.into();
            }
            Next::Until(q) => {
                if !word.contains(q) {
                    self.next = Next::Until(q);
                }
                return HIDDEN.into();
            }
        }
        let word = without_logins(word);
        if let Some(end) = named_value(&word) {
            let (name, value) = word.split_at(end);
            let header = is_sign_in_header(name.trim_end_matches("%3A").trim_end_matches("%3a"));
            if value
                .trim_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\''))
                .is_empty()
            {
                self.next = if header { Next::Header } else { Next::Hidden };
                return word;
            }
            // A scheme alone (`Authorization:Bearer`): the secret is the next word.
            if matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "bearer" | "basic" | "token"
            ) || (header && is_scheme(value.trim()))
            {
                self.next = Next::Hidden;
            } else if let Some(q) = value.chars().next().filter(|c| matches!(c, '"' | '\''))
                && !value[1..].contains(q)
            {
                self.next = Next::Until(q);
            }
            return format!("{name}{HIDDEN}");
        }
        if word.starts_with('-') {
            if says_secret(&word) {
                self.next = Next::Hidden;
            }
        } else if word.contains(' ') && says_secret(&word) {
            return HIDDEN.into();
        } else if let Some((before, name)) = word.rsplit_once(':')
            && !before.ends_with(':')
            && says_secret(name)
        {
            // `//registry/:_authToken` is a name: the next word is its value.
            self.next = Next::Hidden;
            return HIDDEN.into();
        }
        word
    }
}

/// Where the value of the first name that says secret begins: behind its `:` or `=`, plain or as `%3A` and `%3D`.
fn named_value(word: &str) -> Option<usize> {
    let b = word.as_bytes();
    (0..b.len()).find_map(|i| {
        let len = match b[i] {
            b'=' => 1,
            // `a::b` is a path in code.
            b':' if word.starts_with('-')
                || (b.get(i + 1) != Some(&b':') && (i == 0 || b[i - 1] != b':')) =>
            {
                1
            }
            b'%' if b.len() > i + 2
                && b[i + 1] == b'3'
                && matches!(b[i + 2], b'A' | b'a' | b'D' | b'd') =>
            {
                3
            }
            _ => return None,
        };
        let before = word[..i]
            .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | ':'));
        let part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
        let name = before.rfind(|c| !part(c)).map_or(before, |at| {
            &before[at + before[at..].chars().next().map_or(1, char::len_utf8)..]
        });
        (says_secret(name) || is_sign_in_header(name)).then_some(i + len)
    })
}

/// Whether `word` can be the scheme of a sign-in header: letters, digits and `-`. Each such word counts, known or not.
fn is_scheme(word: &str) -> bool {
    word.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// `word` without the name and password in any address in it.
fn without_logins(word: &str) -> String {
    let mut out = String::new();
    let mut rest = word;
    while let Some(at) = rest.find("://") {
        let from = at + 3;
        // Up to the next address, a space or a quotation mark.
        let mut to = rest[from..]
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
            .map_or(rest.len(), |n| from + n);
        if let Some(next) = rest[from..to].find("://") {
            let scheme = rest[from..from + next]
                .rfind(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '-' | '.'))
                .map_or(from, |n| {
                    from + n + rest[from + n..].chars().next().map_or(1, char::len_utf8)
                });
            to = scheme.max(from);
        }
        let address = &rest[from..to];
        out.push_str(&rest[..from]);
        match paddock_env::login_of(address) {
            Login::None => out.push_str(address),
            // Where it is not clear, everything up to the last `@` is hidden; what follows is never a login.
            Login::Until(at) | Login::Unclear(at) => {
                out.push_str(HIDDEN);
                out.push_str(&address[at..]);
            }
        }
        rest = &rest[to..];
    }
    out.push_str(rest);
    out
}

/// Programs that take a login behind a short flag: their call can stand in what another program prints.
const LOGIN_FLAGS: &[&str] = &[
    "curl",
    // conformance: no-local-vm — a name in a text whose flags are masked, starts nothing
    "docker",
    "mariadb",
    "mysql",
    "mysqldump",
    // conformance: no-local-vm — a name in a text whose flags are masked, starts nothing
    "podman",
    "security",
    "sshpass",
    "wget",
];

/// One line of a program's output.
fn line(text: &str) -> String {
    let (text, _) = mask_sign_in(text, HIDDEN);
    let (mut state, mut call) = (Words::default(), false);
    let words = text.split_whitespace().map(|w| {
        call |= LOGIN_FLAGS.contains(&base(w));
        if call
            && !state.waits()
            && let Some(f) = ["--user", "--proxy-user", "-u", "-p", "-w"]
                .into_iter()
                .find(|f| w.starts_with(f))
        {
            if f == w {
                state.next = Next::Hidden;
                return w.to_string();
            }
            if !f.starts_with("--") {
                return format!("{f}{HIDDEN}");
            }
        }
        state.word(w)
    });
    words.collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod repeat_tests {
    use super::*;

    fn words(args: &[&str]) -> Argv {
        Argv::new(args.iter().map(|w| w.to_string()))
    }

    /// The command of a record on this machine that did not run as printed: a filter with brackets, a bar and a dollar.
    #[cfg(unix)]
    const AUDITS: [&str; 9] = [
        "cargo",
        "nextest",
        "run",
        "--profile",
        "member-audits",
        "--locked",
        "--no-tests=fail",
        "-E",
        "not (test(/(^|::)graph_[^:]*$/) | test(/(^|::)tree_[^:]*$/))",
    ];

    #[cfg(unix)]
    #[test]
    fn the_line_that_repeats_a_command_gives_the_shell_its_very_words() {
        let mut all = AUDITS.to_vec();
        all.extend(["it's", "a;b&c>d", ""]);
        let Repeat::Line(line) = Secrets::default().repeat(&words(&all), 1000) else {
            panic!("it is whole and hides nothing")
        };
        let out = paddock_proc::command("sh")
            .args(["-c", &format!("printf '%s\\n' {line}")])
            .output()
            .unwrap();
        assert!(out.status.success(), "{line}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .collect::<Vec<_>>(),
            all,
            "{line}"
        );
    }

    #[test]
    fn a_cut_or_masked_command_has_no_line() {
        let secrets = Secrets::of([(
            "NAS_PASSWORD".to_string(),
            ["quiet", "Harbour", "73"].concat(),
        )]);
        let long = "x".repeat(2000);
        assert_eq!(
            secrets.repeat(&words(&["cargo", "test", &long]), 1000),
            Repeat::Cut
        );
        let value = ["quiet", "Harbour", "73"].concat();
        assert_eq!(
            secrets.repeat(&words(&["sh", "-c", &value]), 1000),
            Repeat::Masked
        );
        assert!(Repeat::Cut.why_not().is_some() && Repeat::Masked.why_not().is_some());
    }
}

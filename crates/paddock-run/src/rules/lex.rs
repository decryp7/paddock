//! A small shell lexer for Bash tool calls (ADR 0083 §2, plan RT-4).
//!
//! It turns a command line into [`Item`]s: simple commands (words with quotes removed, redirections dropped, heredoc bodies
//! kept apart) and the separators between them. Nested shell text is parsed too and appended after the command that holds it:
//! `$(...)` and backticks, `bash -c '...'`, `eval ...`, and a heredoc or here-string fed to a shell. Quoted text and heredoc
//! bodies fed to anything else are data, never commands, so a commit message that mentions `git push -f` does not match.
//!
//! Shells do not agree on the letters outside ASCII: zsh takes them into a name (`größe=1`, `$größe`), bash ends the name before them. So a
//! line has several readings ([`Script::readings`]), and what any of them runs is judged.
//!
//! It is not a shell. It never expands variables or globs and never fails on odd input beyond [`LexError`]; a line with such an error is
//! refused ([`super::decide`]). Every loop is bounded by a limit with its own error: the input size (`MAX_SOURCE`, 1 MiB), the nesting
//! depth (`MAX_DEPTH`), the number of nested pieces (`MAX_NESTED`) and the characters the `((`...`))` scans pass over
//! (`MAX_ARITH_WORK`); a test feeds 1 MiB of `(` with a time bound as a hang guard.
//!
//! brush-parser 0.4.0 was measured first and not taken: it pulls 94 crates (`bon`, `darling`, `cached`, a second `syn` major) for a
//! walk over an AST of which the rules need the flat command list. The numbers are in `docs/benchmarks.md`.

use super::starters::{Kind, Starter};

/// The longest command text parsed (the whole input and every nested piece count against it).
pub const MAX_SOURCE: usize = 1 << 20;
/// The deepest nesting of `$(...)`, `bash -c` and `eval`; a line past a limit is refused ([`super::decide`]).
const MAX_DEPTH: usize = 16;
/// The most nested pieces parsed for one command.
const MAX_NESTED: usize = 10_000;
/// The most characters the scans for `))` may pass over in one piece of text, all attempts together. Each `((` starts a scan to the
/// end of the text when it never closes, so 1 MiB of `(` was quadratic (256 s) before this limit.
const MAX_ARITH_WORK: usize = 4 * MAX_SOURCE;
/// The deepest the lexer's own recursion goes inside one piece of text (`$(` in `"` in `${` in `((` ...): 1 MiB of `(($(` recursed
/// until the stack overflowed before this limit.
const MAX_LEX_NEST: usize = 64;

/// Whether a character may stand in the name of a variable, beside `_`. ASCII digits are asked too; that none stands first is the caller's.
type InName = fn(char) -> bool;

/// What the shells take for a name: zsh letters and digits of every script, bash and a zsh without a UTF-8 locale only those of ASCII. zsh
/// asks the system, whose tables lack some characters that Rust counts (letterlike numbers, combining vowel signs, new ones). The first two
/// cover a name with one kind of these, not every mix of them.
const NAMES: [InName; 3] = [
    |c| c.is_alphanumeric(),
    |c| c.is_alphabetic() || c.is_ascii_digit(),
    |c| c.is_ascii_alphanumeric(),
];

/// Why a command could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LexError {
    /// A quote, `$(`, backtick or `${` was never closed.
    Unterminated(&'static str),
    /// The text is over `MAX_SOURCE`, or the scans for `((` ... `))` did more work than `MAX_ARITH_WORK` allows.
    TooLarge,
    /// More than `MAX_DEPTH` levels of nested shell text. No ordinary command has that; the hook denies it.
    TooDeep,
    /// More than `MAX_NESTED` nested pieces. No ordinary command has that; the hook denies it.
    TooMany,
    /// An option of a program that starts another one is not known (`timeout --frob`), so neither is where that command begins.
    Option(String),
}

impl LexError {
    /// What to do about it.
    pub fn next_step(&self) -> &'static str {
        match self {
            LexError::Option(_) => {
                "Leave the option out, or write its value into the same word (`--option=value`). If it must stand like this, write the command \
                 into a file and run the file."
            }
            _ => {
                "Check its quotes and brackets. If they are right, split it, or write it into a file and run the file."
            }
        }
    }
}

impl std::fmt::Display for LexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LexError::Unterminated(what) => write!(f, "unterminated {what}"),
            LexError::TooLarge => write!(f, "command text or arithmetic scanning past the limit"),
            LexError::TooDeep => write!(f, "shell text nested more than {MAX_DEPTH} levels deep"),
            LexError::TooMany => write!(f, "more than {MAX_NESTED} nested pieces of shell text"),
            LexError::Option(which) => write!(
                f,
                "the check does not know the option `{which}`, so not which command it starts either"
            ),
        }
    }
}

/// What stands in a [`Hole`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fill {
    /// `$name` and `${name}`, also `$!`, `$$`, `$1`...
    Var(String),
    /// `${name:-text}` and `${name-text}`.
    VarOr(String, String),
    /// `$(...)`, backticks, arithmetic and every other `${...}`.
    Made,
}

/// A place in a word that the shell fills in when the line runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hole {
    /// Where it stands in [`Word::text`], in bytes.
    pub at: usize,
    /// How long it is there; a substitution takes no room.
    pub len: usize,
    /// What fills it.
    pub fill: Fill,
    /// It holds what other commands print: which ones, as far as the line shows them ([`super::walk`] knows; the lexer says `None`).
    pub from: Option<Vec<std::ops::Range<usize>>>,
}

/// One word of a command with its quotes removed. Nothing is expanded.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Word {
    /// The text after quote removal (command substitutions stay out of it).
    pub text: String,
    /// What the shell fills in, in the order of the text. A `$` that is only text (`'$x'`, `\$x`) is not among them.
    pub holes: Vec<Hole>,
    /// The source of every `$(...)`, backtick and `<(...)` inside the word.
    pub subs: Vec<String>,
    /// The word is `NAME=value` with the name unquoted.
    pub assignment: bool,
    /// Any part of it was quoted or escaped (`'a'`, `"a"`, `\a`, `$'a'`).
    pub quoted: bool,
    /// A `{` stands in it that is not quoted, so the shell may make several words of it: see [`Word::braces`].
    pub brace: bool,
}

/// What separates two commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sep {
    /// `;`
    Semi,
    /// `&&`
    And,
    /// `||`
    Or,
    /// `|` and `|&`
    Pipe,
    /// `&`
    Amp,
    /// A line end.
    Newline,
    /// `(`
    Open,
    /// `)`
    Close,
}

/// A simple command: its words (redirections removed) and the text a heredoc or here-string gives its input.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Simple {
    /// The words in order.
    pub words: Vec<Word>,
    /// Heredoc bodies and here-strings.
    pub docs: Vec<String>,
    /// Substitutions in redirection targets (`> $(...)`), which run too.
    pub subs: Vec<String>,
    /// The files its redirections write to (`> file`, `2>> file`, `&> file`).
    pub writes: Vec<Word>,
}

/// One element of a parsed command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// A simple command.
    Cmd(Simple),
    /// A separator.
    Sep(Sep),
    /// The start of a nested piece (`$(...)`, `bash -c`...): it runs inside the command before it, so it starts with that state
    /// (a loop condition) and the state is restored at the matching [`Item::Leave`].
    Enter,
    /// The end of a nested piece.
    Leave,
}

/// A parsed command line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Script {
    /// The commands and separators, nested pieces appended after the command that holds them.
    pub items: Vec<Item>,
}

/// Words that may stand before a command without being it.
const PREFIX: &[&str] = &[
    "!", "{", "then", "do", "else", "elif", "if", "while", "until",
];

/// The name of a program: the last path component, without the ending it has on Windows.
pub fn basename(word: &str) -> &str {
    let word = without_ending(word);
    word.rsplit('/').next().unwrap_or(word)
}

/// `word` without `.exe` or `.cmd`: `./dev.cmd` is `./dev`.
pub(super) fn without_ending(word: &str) -> &str {
    let bare = |ending| word.strip_suffix(ending);
    bare(".exe").or_else(|| bare(".cmd")).unwrap_or(word)
}

/// `words` from the command itself on ([`Simple::command`]), and the first option before it that is not known.
fn past_wrappers(mut words: &[Word]) -> (&[Word], Option<String>) {
    let mut unknown = None;
    // `env` takes more options behind an assignment.
    let mut last: Option<&Starter> = None;
    while let Some((word, rest)) = words.split_first() {
        if word.text == "coproc" {
            // `coproc NAME { ...; }`
            let named = rest.get(1).is_some_and(|w| w.text == "{");
            words = &rest[usize::from(named)..];
            continue;
        }
        if !word.assignment {
            if PREFIX.contains(&word.text.as_str()) {
                (words, last) = (rest, None);
                continue;
            }
            last = Starter::of(word).filter(|s| s.kind == Kind::Command);
            if last.is_none() {
                break;
            }
        }
        let Some(starter) = last else {
            words = rest;
            continue;
        };
        let asks = |(option, _): &(&str, Option<&str>)| starter.asks.contains(option);
        if !starter.asks.is_empty() && starter.read(rest).options.iter().any(asks) {
            break;
        }
        words = behind(starter, word, rest, &mut unknown);
    }
    (words, unknown)
}

/// The command behind the options `rest` of `starter`, which the line calls `name`.
fn behind<'a>(
    starter: &Starter,
    name: &Word,
    rest: &'a [Word],
    unknown: &mut Option<String>,
) -> &'a [Word] {
    let read = starter.read(rest);
    if let Some(option) = read.unknown {
        unknown.get_or_insert_with(|| format!("{} {option}", basename(&name.text)));
    }
    read.rest.get(starter.words..).unwrap_or_default()
}

impl Simple {
    /// The words from the command itself on: assignments, `!`, reserved words (`do`, `then`, `while`...) and the programs that start another
    /// one (`sudo`, `env`, `timeout`...: [`Starter`]) with their options are skipped.
    pub fn command(&self) -> &[Word] {
        past_wrappers(&self.words).0
    }

    /// The words from the program on that really starts: past [`Self::command`]'s wrappers, `xargs`, `npx`, and `run` and every program of
    /// `starters` (globs), which start the command behind their `--`
    /// (`throttle`, the earlier name of `run`, also without one).
    pub fn program(&self, starters: &[String]) -> &[Word] {
        self.program_or_unknown(starters).0
    }

    /// The option that leaves open what this line starts, `timeout --frob`: the program that has it starts what stands behind its options, and
    /// whether the next word is still a value of this one is not known.
    pub fn unknown_option(&self, starters: &[String]) -> Option<String> {
        self.program_or_unknown(starters).1
    }

    fn program_or_unknown(&self, starters: &[String]) -> (&[Word], Option<String>) {
        let (mut words, mut unknown) = past_wrappers(&self.words);
        let tool = |w: &Word| {
            starters
                .iter()
                .any(|s| super::file::glob(s, without_ending(&w.text)))
        };
        while let Some((first, rest)) = words.split_first() {
            let starter = Starter::of(first);
            let command = match starter.map(|s| (s, s.kind)) {
                Some((starter, Kind::Fed)) => behind(starter, first, rest, &mut unknown),
                Some((starter, Kind::Shell | Kind::Text)) => {
                    let script = behind(starter, first, rest, &mut unknown);
                    if !script.first().is_some_and(tool) {
                        break;
                    }
                    // `bash ./dev run -- x`: the shell reads the tool's own script.
                    script
                }
                _ => {
                    let is = |w: &Word, text: &str| w.text == text;
                    let ours = tool(first);
                    let earlier = matches!(basename(&first.text), "throttle" | "heavy");
                    let called = rest.iter().position(|w| !w.text.starts_with('-'));
                    let of_ours = called.filter(|at| ours && is(&rest[*at], "throttle"));
                    // `run` starts what stands behind its `--` and nothing without one; `throttle` also starts a command without it.
                    if let Some(typed) = of_ours
                        .map(|at| &rest[at + 1..])
                        .or(earlier.then_some(rest))
                    {
                        let at = crate::cli::of_the_earlier_name(typed).1;
                        // `heavy <name> -- <command>`, as the installed tools took it.
                        let named = earlier
                            && typed.get(at + 1).is_some_and(|w| is(w, "--"))
                            && !typed[..at].last().is_some_and(|w| is(w, "--"));
                        &typed[at + if named { 2 } else { 0 }..]
                    } else {
                        // `cargo run -p tool -- run -- x`: what stands behind its `--` is what the built program is told.
                        let built = basename(&first.text) == "cargo"
                            && called.is_some_and(|at| is(&rest[at], "run"));
                        let starts = ours || built || basename(&first.text) == "run";
                        match rest.iter().position(|w| is(w, "--")).filter(|_| starts) {
                            Some(at) => &rest[at + 1..],
                            None => break,
                        }
                    }
                }
            };
            let (next, open) = past_wrappers(command);
            words = next;
            unknown = unknown.or(open);
        }
        (words, unknown)
    }

    /// The word that opens a loop, when one stands where a command begins: behind `do`, `then`, `{`, `time -p`, `coproc NAME`...
    fn loop_word(&self) -> Option<&str> {
        let mut words = self.words.as_slice();
        while let Some((word, rest)) = words.split_first() {
            let text = word.text.as_str();
            let opens = |w: &Word| matches!(w.text.as_str(), "while" | "until" | "for" | "select");
            if opens(word) {
                return Some(text);
            }
            let skipped = match text {
                "time" => rest.iter().take_while(|w| w.text.starts_with('-')).count(),
                "coproc" => {
                    usize::from(!rest.first().is_some_and(opens) && rest.get(1).is_some_and(opens))
                }
                _ if word.assignment || PREFIX.contains(&text) => 0,
                _ => return None,
            };
            words = &rest[skipped..];
        }
        None
    }

    /// The command line starts a `while` or `until` loop: its condition follows.
    pub fn opens_condition(&self) -> bool {
        matches!(self.loop_word(), Some("while" | "until"))
    }

    /// How many of the nested pieces that follow this command in [`Script::items`] are substitutions (`$(...)`, backticks, `<(...)`
    /// in a word or a redirection target): they come first, and they run before the command does. The pieces after them are
    /// the shell text the command itself runs (`bash -c`, `eval`, a heredoc to a shell).
    pub fn substitution_count(&self) -> usize {
        self.words.iter().map(|w| w.subs.len()).sum::<usize>() + self.subs.len()
    }

    /// The command line starts with the `do` of a loop.
    pub fn is_do(&self) -> bool {
        self.words.first().is_some_and(|w| w.text == "do")
    }

    /// The command line starts a `for` or `select` loop.
    pub fn opens_for(&self) -> bool {
        matches!(self.loop_word(), Some("for" | "select"))
    }

    /// Shell text this command runs: the argument of `eval`, of a shell's `-c` (a shell may stand after any word: `xargs sh -c`,
    /// `find -exec bash -c`, `nohup sh -c`, `ssh host bash -c`), of `env -S`, `watch` and `script`, and the input of a shell that reads a
    /// heredoc or here-string.
    ///
    /// `piped` are the heredocs of the command before it in the pipeline (`cat <<EOF | sh`).
    fn nested_sources(&self, piped: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        let joined = |words: &[Word]| {
            let words: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
            words.join(" ")
        };
        if let Some((first, args)) = self.command().split_first()
            && first.text == "eval"
        {
            out.push(joined(args));
        }
        let command = self.words.len() - self.command().len();
        let mut shell_reads_stdin = false;
        for (k, word) in self.words.iter().enumerate() {
            let Some(starter) = Starter::of(word) else {
                continue;
            };
            // The others are read only where they are the command: their names are ordinary words.
            let anywhere = starter.kind == Kind::Shell || word.text.ends_with("env");
            if !(anywhere || k == command) {
                continue;
            }
            let read = starter.read(&self.words[k + 1..]);
            let has = |name: &str| read.options.iter().any(|(n, _)| *n == name);
            if starter.kind == Kind::Shell {
                match read.rest.first().map(|w| w.text.as_str()) {
                    Some(script) if has("c") => out.push(script.to_string()),
                    Some(file) if !has("s") && !STDIN.contains(&file) => {}
                    _ => shell_reads_stdin = true,
                }
                continue;
            }
            let given: Vec<&str> = read
                .options
                .iter()
                .filter(|(n, _)| starter.text.contains(n))
                .filter_map(|(_, v)| *v)
                .collect();
            match given[..] {
                [] if starter.kind == Kind::Text => {
                    out.push(joined(read.rest.get(starter.words..).unwrap_or_default()))
                }
                // `env -S 'a b' c`: the words behind it are its arguments.
                [text] if starter.kind == Kind::Command => {
                    out.push(format!("{text} {}", joined(read.rest)))
                }
                _ => out.extend(given.iter().map(|t| t.to_string())),
            }
        }
        if out.is_empty() && shell_reads_stdin {
            out.extend(self.docs.iter().chain(piped).cloned());
        }
        out
    }
}

/// Names of standard input.
const STDIN: &[&str] = &["/dev/stdin", "/dev/fd/0", "/proc/self/fd/0"];

impl Script {
    /// Parses `src` and everything nested in it, once for each way the shells read a name; readings that are the same are given once.
    /// Whoever judges a line judges all of them.
    pub fn readings(src: &str) -> Result<Vec<Script>, LexError> {
        let mut all = Vec::new();
        for in_name in NAMES {
            let script = Script::read(src, in_name)?;
            if !all.contains(&script) {
                all.push(script);
            }
        }
        Ok(all)
    }

    fn read(src: &str, in_name: InName) -> Result<Script, LexError> {
        let mut budget = MAX_NESTED;
        let mut items = Vec::new();
        parse_into(src, in_name, 0, &mut budget, &mut items)?;
        Ok(Script { items })
    }

    /// The one reading of a line that every shell reads the same way.
    #[cfg(test)]
    pub fn parse(src: &str) -> Result<Script, LexError> {
        let mut all = Script::readings(src)?;
        assert_eq!(all.len(), 1, "the shells differ: {src:?}");
        Ok(all.remove(0))
    }

    /// Every simple command, in order.
    pub fn commands(&self) -> impl Iterator<Item = &Simple> {
        self.items.iter().filter_map(|i| match i {
            Item::Cmd(c) => Some(c),
            _ => None,
        })
    }
}

fn parse_into(
    src: &str,
    in_name: InName,
    depth: usize,
    budget: &mut usize,
    out: &mut Vec<Item>,
) -> Result<(), LexError> {
    if src.len() > MAX_SOURCE {
        return Err(LexError::TooLarge);
    }
    if depth > MAX_DEPTH {
        return Err(LexError::TooDeep);
    }
    let (toks, bodies, body_subs) = Lexer::new(src, in_name).run()?;
    let mut items = Vec::new();
    let mut cur = Simple::default();
    let mut slots: Vec<usize> = Vec::new();
    let (mut skip_target, mut here_string) = (None, false);
    let flush = |cur: &mut Simple, slots: &mut Vec<usize>, items: &mut Vec<Item>| {
        for s in slots.drain(..) {
            if let Some(b) = bodies.get(s) {
                cur.docs.push(b.clone());
            }
            if let Some(subs) = body_subs.get(s) {
                cur.subs.extend(subs.iter().cloned());
            }
        }
        if !(cur.words.is_empty()
            && cur.docs.is_empty()
            && cur.subs.is_empty()
            && cur.writes.is_empty())
        {
            items.push(Item::Cmd(std::mem::take(cur)));
        }
    };
    for tok in toks {
        match tok {
            Tok::Word(w) if skip_target.is_some() => {
                // A redirection target is a file name; a substitution in it still runs.
                cur.subs.extend(w.subs.iter().cloned());
                if skip_target.take() == Some(true) {
                    cur.writes.push(w);
                }
            }
            Tok::Word(w) if here_string => {
                here_string = false;
                cur.docs.push(w.text);
                cur.subs.extend(w.subs);
            }
            Tok::Word(w) => cur.words.push(w),
            Tok::Redir { writes } => skip_target = Some(writes),
            Tok::HereString => here_string = true,
            Tok::HereDoc(slot) => slots.push(slot),
            Tok::Sep(s) => {
                skip_target = None;
                here_string = false;
                flush(&mut cur, &mut slots, &mut items);
                items.push(Item::Sep(s));
            }
        }
    }
    flush(&mut cur, &mut slots, &mut items);
    let (mut docs, mut piped): (Vec<String>, Vec<String>) = Default::default();
    for item in items {
        match &item {
            Item::Cmd(c) => docs.clone_from(&c.docs),
            Item::Sep(Sep::Pipe) => piped = std::mem::take(&mut docs),
            _ => piped.clear(),
        }
        let nested: Vec<String> = match &item {
            Item::Cmd(c) => c
                .words
                .iter()
                .flat_map(|w| w.subs.iter().cloned())
                .chain(c.subs.iter().cloned())
                .chain(c.nested_sources(&std::mem::take(&mut piped)))
                .collect(),
            _ => Vec::new(),
        };
        out.push(item);
        for n in nested {
            if *budget == 0 {
                return Err(LexError::TooMany);
            }
            *budget -= 1;
            out.push(Item::Enter);
            parse_into(&n, in_name, depth + 1, budget, out)?;
            out.push(Item::Leave);
        }
    }
    Ok(())
}

/// The tokens, the heredoc bodies and each body's substitutions.
type Lexed = (Vec<Tok>, Vec<String>, Vec<Vec<String>>);

enum Tok {
    Word(Word),
    Sep(Sep),
    /// A redirection; the next word is its target. `writes`: it makes or changes that file.
    Redir {
        writes: bool,
    },
    HereString,
    HereDoc(usize),
}

struct Lexer {
    s: Vec<char>,
    in_name: InName,
    i: usize,
    toks: Vec<Tok>,
    /// Heredocs whose bodies start after the next line end: (delimiter, strip leading tabs, slot, expansions run).
    pending: Vec<(String, bool, usize, bool)>,
    bodies: Vec<String>,
    /// The substitutions of each unquoted heredoc body, by slot.
    body_subs: Vec<Vec<String>>,
    /// Characters the `((` scans have passed over (see `MAX_ARITH_WORK`).
    arith_work: usize,
    /// How deep the lexer's own recursion is (see `MAX_LEX_NEST`).
    nest: usize,
}

impl AsRef<str> for Word {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

impl From<String> for Word {
    /// A word that is what it says.
    fn from(text: String) -> Word {
        Word {
            text,
            ..Word::default()
        }
    }
}

impl Word {
    /// Adds `text` that the shell replaces by what `fill` says.
    fn hole(&mut self, text: &str, fill: Fill) {
        self.holes.push(Hole {
            at: self.text.len(),
            len: text.len(),
            fill,
            from: None,
        });
        self.text.push_str(text);
    }

    /// Adds `other` behind it, with what is open in it.
    pub(super) fn append(&mut self, other: &Word) {
        let shift = self.text.len();
        self.holes.extend(other.holes.iter().map(|h| Hole {
            at: h.at + shift,
            ..h.clone()
        }));
        self.text.push_str(&other.text);
    }

    /// The bytes `range` of it, with what is open there.
    pub(super) fn part(&self, range: std::ops::Range<usize>) -> Word {
        let inside = |h: &&Hole| h.at >= range.start && h.at + h.len <= range.end;
        let holes = self.holes.iter().filter(inside).map(|h| Hole {
            at: h.at - range.start,
            ..h.clone()
        });
        Word {
            holes: holes.collect(),
            text: self.text[range.clone()].to_string(),
            quoted: self.quoted,
            brace: self.brace,
            ..Word::default()
        }
    }

    /// The line does not show what stands here when it runs.
    pub fn open(&self) -> bool {
        !self.holes.is_empty()
    }

    /// The shell makes several words of it (`{a,b}`, `{1..3}`), which are not written out here.
    pub fn braces(&self) -> bool {
        let list = |inside: &str| inside.contains(',') || inside.contains("..");
        let inside = self
            .text
            .split_once('{')
            .and_then(|(_, behind)| behind.rsplit_once('}'));
        self.brace && inside.is_some_and(|(inside, _)| list(inside))
    }
}

/// The variable's name at the start of `s`, behind a `$`: a name, or one of the shell's own (`$!`, `$$`, `$1`).
fn var_name(s: &[char], in_name: InName) -> String {
    match s.first() {
        Some(c) if c.is_ascii_digit() || "!$?#@*-".contains(*c) => c.to_string(),
        Some(_) => s
            .iter()
            .take_while(|c| in_name(**c) || **c == '_')
            .collect(),
        _ => String::new(),
    }
}

/// What `${inner}` stands for.
fn braced(inner: &str, in_name: InName) -> Fill {
    let name = var_name(&inner.chars().collect::<Vec<_>>(), in_name);
    match &inner[name.len()..] {
        _ if name.is_empty() => Fill::Made,
        "" => Fill::Var(name),
        rest => match rest.strip_prefix(":-").or(rest.strip_prefix('-')) {
            Some(text) if !text.contains(['$', '`', '\'', '"', '\\']) => {
                Fill::VarOr(name, text.to_string())
            }
            _ => Fill::Made,
        },
    }
}

fn is_meta(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\n' | ';' | '&' | '|' | '(' | ')' | '<' | '>'
    )
}

impl Lexer {
    fn new(src: &str, in_name: InName) -> Lexer {
        Lexer {
            s: src.chars().collect(),
            in_name,
            i: 0,
            toks: Vec::new(),
            pending: Vec::new(),
            bodies: Vec::new(),
            body_subs: Vec::new(),
            arith_work: 0,
            nest: 0,
        }
    }

    fn peek(&self, n: usize) -> Option<char> {
        self.s.get(self.i + n).copied()
    }

    fn run(mut self) -> Result<Lexed, LexError> {
        while let Some(c) = self.peek(0) {
            match c {
                ' ' | '\t' => self.i += 1,
                '\\' if self.peek(1) == Some('\n') => self.i += 2,
                '#' => {
                    while self.peek(0).is_some_and(|c| c != '\n') {
                        self.i += 1;
                    }
                }
                '\n' => {
                    self.i += 1;
                    self.toks.push(Tok::Sep(Sep::Newline));
                    self.read_bodies()?;
                }
                ';' => {
                    while self.peek(0) == Some(';') {
                        self.i += 1;
                    }
                    if self.peek(0) == Some('&') {
                        self.i += 1;
                    }
                    self.toks.push(Tok::Sep(Sep::Semi));
                }
                '&' => match self.peek(1) {
                    Some('&') => {
                        self.i += 2;
                        self.toks.push(Tok::Sep(Sep::And));
                    }
                    Some('>') => {
                        self.i += 2;
                        if self.peek(0) == Some('>') {
                            self.i += 1;
                        }
                        self.toks.push(Tok::Redir { writes: true });
                    }
                    _ => {
                        self.i += 1;
                        self.toks.push(Tok::Sep(Sep::Amp));
                    }
                },
                '|' => {
                    self.i += 1;
                    if self.peek(0) == Some('|') {
                        self.i += 1;
                        self.toks.push(Tok::Sep(Sep::Or));
                    } else {
                        if self.peek(0) == Some('&') {
                            self.i += 1;
                        }
                        self.toks.push(Tok::Sep(Sep::Pipe));
                    }
                }
                '(' if self.peek(1) == Some('(') => {
                    // `(( ... ))`: arithmetic, where `<<` is a shift and not a heredoc. It must close with `))`; `((a); b)` is two
                    // nested subshells (as bash reads it) and is lexed as parentheses.
                    let start = self.i;
                    self.i += 2;
                    match self.arith() {
                        Err(LexError::TooLarge) => return Err(LexError::TooLarge),
                        Ok(subs)
                            if self.i >= 2
                                && self.s[self.i - 2] == ')'
                                && self.s[self.i - 1] == ')' =>
                        {
                            self.toks.push(Tok::Word(Word {
                                text: "((".to_string(),
                                subs,
                                ..Word::default()
                            }));
                        }
                        _ => {
                            self.i = start + 1;
                            self.toks.push(Tok::Sep(Sep::Open));
                        }
                    }
                }
                '(' => {
                    self.i += 1;
                    self.toks.push(Tok::Sep(Sep::Open));
                }
                ')' => {
                    self.i += 1;
                    self.toks.push(Tok::Sep(Sep::Close));
                }
                '<' | '>' => self.redirection()?,
                _ => {
                    let w = self.word()?;
                    // `2>file`: a file descriptor number glued to a redirection is part of it.
                    let fd = !w.text.is_empty()
                        && w.text.chars().all(|c| c.is_ascii_digit())
                        && matches!(self.peek(0), Some('<' | '>'));
                    if !fd {
                        self.toks.push(Tok::Word(w));
                    }
                }
            }
        }
        Ok((self.toks, self.bodies, self.body_subs))
    }

    fn redirection(&mut self) -> Result<(), LexError> {
        let c = self.s[self.i];
        if self.peek(1) == Some('(') {
            // Process substitution: a word that runs a command.
            self.i += 2;
            let sub = self.balanced("process substitution")?;
            let mut word = Word {
                subs: vec![sub],
                ..Word::default()
            };
            word.hole("", Fill::Made);
            self.toks.push(Tok::Word(word));
            return Ok(());
        }
        if c == '<' && self.peek(1) == Some('<') {
            if self.peek(2) == Some('<') {
                self.i += 3;
                self.toks.push(Tok::HereString);
                return Ok(());
            }
            self.i += 2;
            let strip = self.peek(0) == Some('-');
            if strip {
                self.i += 1;
            }
            while matches!(self.peek(0), Some(' ' | '\t')) {
                self.i += 1;
            }
            let delim_word = self.word()?;
            let slot = self.bodies.len();
            self.bodies.push(String::new());
            self.body_subs.push(Vec::new());
            self.pending
                .push((delim_word.text, strip, slot, !delim_word.quoted));
            self.toks.push(Tok::HereDoc(slot));
            return Ok(());
        }
        self.i += 1;
        let next = self.peek(0);
        if matches!(next, Some('>' | '&' | '|')) {
            self.i += 1;
        }
        // `>&1` and `<&3` name a descriptor.
        let writes = (c == '>' || next == Some('>')) && next != Some('&');
        self.toks.push(Tok::Redir { writes });
        Ok(())
    }

    /// Reads the bodies of the pending heredocs, which start at `self.i` (just after a line end).
    fn read_bodies(&mut self) -> Result<(), LexError> {
        for (delim, strip, slot, expand) in std::mem::take(&mut self.pending) {
            let mut body = String::new();
            while self.i < self.s.len() {
                let start = self.i;
                while self.peek(0).is_some_and(|c| c != '\n') {
                    self.i += 1;
                }
                let line: String = self.s[start..self.i].iter().collect();
                if self.peek(0) == Some('\n') {
                    self.i += 1;
                }
                let cmp = if strip {
                    line.trim_start_matches('\t')
                } else {
                    line.as_str()
                };
                if cmp == delim {
                    break;
                }
                body.push_str(&line);
                body.push('\n');
            }
            if expand && let Some(subs) = self.body_subs.get_mut(slot) {
                *subs = Lexer::new(&body, self.in_name).substitutions_in_text()?;
            }
            if let Some(b) = self.bodies.get_mut(slot) {
                *b = body;
            }
        }
        Ok(())
    }

    fn word(&mut self) -> Result<Word, LexError> {
        let mut w = Word::default();
        let mut plain_prefix = true; // nothing but name characters so far: an `=` now makes an assignment
        while let Some(c) = self.peek(0) {
            if is_meta(c) {
                break;
            }
            match c {
                '\'' => {
                    plain_prefix = false;
                    w.quoted = true;
                    self.i += 1;
                    let text = self.until('\'', "single quote")?;
                    w.text.push_str(&text);
                }
                '"' => {
                    plain_prefix = false;
                    w.quoted = true;
                    self.i += 1;
                    self.double_quoted(&mut w)?;
                }
                '\\' => {
                    plain_prefix = false;
                    w.quoted = true;
                    self.i += 1;
                    if let Some(n) = self.peek(0) {
                        self.i += 1;
                        if n != '\n' {
                            w.text.push(n);
                        }
                    }
                }
                '$' if self.peek(1) == Some('\'') => {
                    plain_prefix = false;
                    w.quoted = true;
                    self.i += 2;
                    let text = self.ansi_c()?;
                    w.text.push_str(&text);
                }
                '$' | '`' => {
                    plain_prefix = false;
                    self.expansion(&mut w, false)?;
                }
                '=' if plain_prefix && !w.text.is_empty() => {
                    w.assignment = true;
                    plain_prefix = false;
                    w.text.push('=');
                    self.i += 1;
                }
                _ => {
                    if !((self.in_name)(c) || c == '_') {
                        plain_prefix = false;
                    }
                    if plain_prefix && w.text.is_empty() && c.is_ascii_digit() {
                        plain_prefix = false;
                    }
                    w.brace |= c == '{';
                    w.text.push(c);
                    self.i += 1;
                }
            }
        }
        Ok(w)
    }

    /// At `$` or a backtick: `$(...)` and backticks give a substitution, `${...}` and `$name` stay text.
    fn expansion(&mut self, w: &mut Word, in_dq: bool) -> Result<(), LexError> {
        match (self.peek(0), self.peek(1)) {
            (Some('`'), _) => {
                self.i += 1;
                let mut text = String::new();
                loop {
                    match self.peek(0) {
                        None => return Err(LexError::Unterminated("backtick")),
                        Some('\\') if matches!(self.peek(1), Some('`' | '\\' | '$')) => {
                            text.push(self.s[self.i + 1]);
                            self.i += 2;
                        }
                        Some('`') => {
                            self.i += 1;
                            break;
                        }
                        Some(ch) => {
                            text.push(ch);
                            self.i += 1;
                        }
                    }
                }
                w.subs.push(text);
                w.hole("", Fill::Made);
            }
            (Some('$'), Some('(')) if self.peek(2) == Some('(') => {
                // `$(( ... ))`: arithmetic.
                self.i += 3;
                let subs = self.arith()?;
                w.subs.extend(subs);
                w.hole("", Fill::Made);
            }
            (Some('$'), Some('(')) => {
                self.i += 2;
                let sub = self.balanced("$(")?;
                w.subs.push(sub);
                w.hole("", Fill::Made);
            }
            (Some('$'), Some('{')) => {
                self.i += 2;
                let start = self.i;
                let mut depth = 1;
                while let Some(ch) = self.peek(0) {
                    self.i += 1;
                    match ch {
                        '\\' => self.i += 1,
                        // Outside double quotes the default word of `${x:-...}` has quotes of its own; inside, a quote is text.
                        '\'' if !in_dq => {
                            self.until('\'', "single quote")?;
                        }
                        '"' if !in_dq => {
                            let mut scratch = Word::default();
                            self.double_quoted(&mut scratch)?;
                            w.subs.extend(scratch.subs);
                        }
                        '$' if self.peek(0) == Some('\'') && !in_dq => {
                            self.i += 1;
                            self.ansi_c_skip()?;
                        }
                        '$' if self.peek(0) == Some('(') => {
                            self.i += 1;
                            let sub = self.balanced("$(")?;
                            w.subs.push(sub);
                        }
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                let inner: String = self.s[start..self.i - 1].iter().collect();
                                w.hole(&format!("${{{inner}}}"), braced(&inner, self.in_name));
                                return Ok(());
                            }
                        }
                        _ => {}
                    }
                }
                return Err(LexError::Unterminated("${"));
            }
            _ => {
                self.i += 1;
                let name = var_name(&self.s[self.i..], self.in_name);
                self.i += name.chars().count();
                if name.is_empty() {
                    w.text.push('$');
                } else {
                    w.hole(&format!("${name}"), Fill::Var(name));
                }
            }
        }
        Ok(())
    }

    fn double_quoted(&mut self, w: &mut Word) -> Result<(), LexError> {
        self.nested(|l| l.double_quoted_inner(w))
    }

    /// Runs `f` one level deeper in the lexer's own recursion (`$(`, `((`, `"` and `${` call each other); past `MAX_LEX_NEST`
    /// levels it fails with `TooDeep` instead of overflowing the stack.
    fn nested<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, LexError>,
    ) -> Result<T, LexError> {
        if self.nest >= MAX_LEX_NEST {
            return Err(LexError::TooDeep);
        }
        self.nest += 1;
        let result = f(self);
        self.nest -= 1;
        result
    }

    fn double_quoted_inner(&mut self, w: &mut Word) -> Result<(), LexError> {
        loop {
            match self.peek(0) {
                None => return Err(LexError::Unterminated("double quote")),
                Some('"') => {
                    self.i += 1;
                    return Ok(());
                }
                Some('\\') => {
                    self.i += 1;
                    match self.peek(0) {
                        Some(n @ ('$' | '`' | '"' | '\\')) => {
                            w.text.push(n);
                            self.i += 1;
                        }
                        Some('\n') => self.i += 1,
                        _ => w.text.push('\\'),
                    }
                }
                Some('$' | '`') => self.expansion(w, true)?,
                Some(ch) => {
                    w.text.push(ch);
                    self.i += 1;
                }
            }
        }
    }

    fn until(&mut self, end: char, what: &'static str) -> Result<String, LexError> {
        let start = self.i;
        while let Some(c) = self.peek(0) {
            if c == end {
                let text = self.s[start..self.i].iter().collect();
                self.i += 1;
                return Ok(text);
            }
            self.i += 1;
        }
        Err(LexError::Unterminated(what))
    }

    /// After `$'`: the text up to the closing quote, with the escapes a shell knows (`\n`, `\x6b`, `\153`, `\u006b`).
    fn ansi_c(&mut self) -> Result<String, LexError> {
        let start = self.i;
        self.ansi_c_skip()?;
        let body: String = self.s[start..self.i - 1].iter().collect();
        let mut out = String::new();
        let mut rest = body.as_str();
        while let Some((before, behind)) = rest.split_once('\\') {
            out.push_str(before);
            let Some(c) = behind.chars().next() else {
                break;
            };
            let (skip, radix, most) = match c {
                'x' => (1, 16, 2),
                'u' => (1, 16, 4),
                'U' => (1, 16, 8),
                _ => (0, 8, 3),
            };
            let digits = &behind[skip..];
            let len = digits
                .chars()
                .take(most)
                .take_while(|d| d.is_digit(radix))
                .count();
            let code = u32::from_str_radix(&digits[..len], radix).ok();
            if let Some(made) = code.and_then(char::from_u32) {
                out.push(made);
                rest = &digits[len..];
            } else {
                out.push(match c {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    other => other,
                });
                rest = &behind[c.len_utf8()..];
            }
        }
        Ok(out + rest)
    }

    /// After `$'`: skips to the closing quote; a backslash escapes the next character (`\'`).
    fn ansi_c_skip(&mut self) -> Result<(), LexError> {
        while let Some(c) = self.peek(0) {
            self.i += 1;
            match c {
                '\\' => self.i += 1,
                '\'' => return Ok(()),
                _ => {}
            }
        }
        Err(LexError::Unterminated("$' quote"))
    }

    /// After `((` or `$((`: skips to the `))` that closes it, counting parentheses. Returns the `$(...)` substitutions inside,
    /// which run. The characters passed over count against `MAX_ARITH_WORK` whether the scan succeeds or not.
    fn arith(&mut self) -> Result<Vec<String>, LexError> {
        if self.arith_work > MAX_ARITH_WORK {
            return Err(LexError::TooLarge);
        }
        let from = self.i;
        let result = self.nested(Self::arith_scan);
        self.arith_work += self.i.saturating_sub(from);
        result
    }

    fn arith_scan(&mut self) -> Result<Vec<String>, LexError> {
        let mut depth = 2;
        let mut subs = Vec::new();
        while let Some(c) = self.peek(0) {
            match c {
                '\\' => self.i += 2,
                '(' => {
                    depth += 1;
                    self.i += 1;
                }
                ')' => {
                    depth -= 1;
                    self.i += 1;
                    if depth == 0 {
                        return Ok(subs);
                    }
                }
                '$' if self.peek(1) == Some('(') && self.peek(2) != Some('(') => {
                    self.i += 2;
                    subs.push(self.balanced("$(")?);
                }
                _ => self.i += 1,
            }
        }
        Err(LexError::Unterminated("arithmetic"))
    }

    /// The `$(...)` and backtick substitutions in the text of an unquoted heredoc body (an escaped `$` or backtick is text).
    fn substitutions_in_text(mut self) -> Result<Vec<String>, LexError> {
        let mut subs = Vec::new();
        while let Some(c) = self.peek(0) {
            match c {
                '\\' => self.i += 2,
                '$' if self.peek(1) == Some('(') && self.peek(2) == Some('(') => {
                    self.i += 3;
                    subs.extend(self.arith()?);
                }
                '$' if self.peek(1) == Some('(') => {
                    self.i += 2;
                    subs.push(self.balanced("$(")?);
                }
                '`' => {
                    self.i += 1;
                    let mut text = String::new();
                    loop {
                        match self.peek(0) {
                            None => return Err(LexError::Unterminated("backtick")),
                            Some('\\') if matches!(self.peek(1), Some('`' | '\\' | '$')) => {
                                text.push(self.s[self.i + 1]);
                                self.i += 2;
                            }
                            Some('`') => {
                                self.i += 1;
                                break;
                            }
                            Some(ch) => {
                                text.push(ch);
                                self.i += 1;
                            }
                        }
                    }
                    subs.push(text);
                }
                _ => self.i += 1,
            }
        }
        Ok(subs)
    }

    /// The text up to the `)` that closes a `$(` already consumed. Quotes, escapes, nested parentheses and heredoc bodies
    /// are skipped, so a `)` or an apostrophe inside them does not end it.
    fn balanced(&mut self, what: &'static str) -> Result<String, LexError> {
        self.nested(|l| l.balanced_inner(what))
    }

    fn balanced_inner(&mut self, what: &'static str) -> Result<String, LexError> {
        let start = self.i;
        let mut depth = 1;
        let mut pending: Vec<(String, bool)> = Vec::new();
        while let Some(c) = self.peek(0) {
            match c {
                '\'' => {
                    self.i += 1;
                    self.until('\'', what)?;
                }
                '"' => {
                    self.i += 1;
                    let mut scratch = Word::default();
                    self.double_quoted(&mut scratch)?;
                }
                '\\' => self.i += 2,
                '$' if self.peek(1) == Some('\'') => {
                    self.i += 2;
                    self.ansi_c_skip()?;
                }
                '(' if self.peek(1) == Some('(') => {
                    // arithmetic: `<<` inside is a shift
                    self.i += 2;
                    self.arith()?;
                }
                '<' if self.peek(1) == Some('<') && self.peek(2) != Some('<') => {
                    self.i += 2;
                    let strip = self.peek(0) == Some('-');
                    if strip {
                        self.i += 1;
                    }
                    while matches!(self.peek(0), Some(' ' | '\t')) {
                        self.i += 1;
                    }
                    let delim = self.word()?.text;
                    pending.push((delim, strip));
                }
                '\n' => {
                    self.i += 1;
                    for (delim, strip) in std::mem::take(&mut pending) {
                        while self.i < self.s.len() {
                            let line_start = self.i;
                            while self.peek(0).is_some_and(|c| c != '\n') {
                                self.i += 1;
                            }
                            let line: String = self.s[line_start..self.i].iter().collect();
                            if self.peek(0) == Some('\n') {
                                self.i += 1;
                            }
                            let cmp = if strip {
                                line.trim_start_matches('\t')
                            } else {
                                line.as_str()
                            };
                            if cmp == delim {
                                break;
                            }
                        }
                    }
                }
                '(' => {
                    depth += 1;
                    self.i += 1;
                }
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        let text = self.s[start..self.i].iter().collect();
                        self.i += 1;
                        return Ok(text);
                    }
                    self.i += 1;
                }
                _ => self.i += 1,
            }
        }
        Err(LexError::Unterminated(what))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmds(src: &str) -> Vec<Vec<String>> {
        Script::parse(src)
            .unwrap()
            .commands()
            .map(|c| c.words.iter().map(|w| w.text.clone()).collect())
            .collect()
    }

    #[test]
    fn words_split_on_blanks_and_lose_their_quotes() {
        assert_eq!(
            cmds(r#"git commit -m "a b" 'c d' e\ f"#),
            [["git", "commit", "-m", "a b", "c d", "e f"]]
        );
        assert_eq!(cmds("echo $'a\\'b' x"), vec![vec!["echo", "a'b", "x"]]);
    }

    #[test]
    fn separators_split_commands_and_redirections_vanish() {
        assert_eq!(
            cmds("a && b || c; d | e & f\ng"),
            vec![
                vec!["a"],
                vec!["b"],
                vec!["c"],
                vec!["d"],
                vec!["e"],
                vec!["f"],
                vec!["g"]
            ]
        );
        assert_eq!(cmds("ls >out 2>&1 -l &>x"), vec![vec!["ls", "-l"]]);
        assert_eq!(cmds("a 2>/dev/null; b >> f"), vec![vec!["a"], vec!["b"]]);
    }

    #[test]
    fn comments_end_at_the_line_and_a_hash_inside_a_word_is_text() {
        assert_eq!(cmds("a # b c\nd x#y"), vec![vec!["a"], vec!["d", "x#y"]]);
    }

    /// Each reading of a line: its words with their open places and what fills these, `NAME=` marked.
    fn read(src: &str) -> Vec<String> {
        let hole = |w: &Word, h: &Hole| format!("[{} {:?}]", &w.text[h.at..h.at + h.len], h.fill);
        let word = |w: &Word| {
            let holes: String = w.holes.iter().map(|h| hole(w, h)).collect();
            let set = if w.assignment { "set " } else { "" };
            format!("{set}{}{holes}", w.text)
        };
        let line = |s: &Script| {
            let words: Vec<String> = s.commands().flat_map(|c| &c.words).map(word).collect();
            words.join("; ")
        };
        Script::readings(src).unwrap().iter().map(line).collect()
    }

    #[test]
    fn a_name_with_other_letters_is_read_as_each_shell_reads_it() {
        assert_eq!(
            read("größe=1"),
            ["set größe=1", "größe=1"],
            "zsh sets it, bash looks for a command"
        );
        assert_eq!(
            read("$für/x"),
            [r#"$für/x[$für Var("für")]"#, r#"$für/x[$f Var("f")]"#],
            "what stands behind the name is kept whole"
        );
        assert_eq!(
            read("${für}"),
            [r#"${für}[${für} Var("für")]"#, r#"${für}[${für} Made]"#],
            "bash knows no such name, so what stands there is not known"
        );
        // zsh asks the system, for which a raised two is no letter and a digit of another script is one.
        assert_eq!(
            read("$fü²"),
            [
                r#"$fü²[$fü² Var("fü²")]"#,
                r#"$fü²[$fü Var("fü")]"#,
                r#"$fü²[$f Var("f")]"#
            ]
        );
        assert_eq!(read("$f_1/ü 1ü=2 'ü'=3").len(), 1, "nothing differs here");
    }

    #[test]
    fn assignments_are_marked_only_for_an_unquoted_name() {
        let s = Script::parse(r#"A=1 B="x y" 'C=2' =3 1D=4 cmd"#).unwrap();
        let w: Vec<bool> = s
            .commands()
            .next()
            .unwrap()
            .words
            .iter()
            .map(|w| w.assignment)
            .collect();
        assert_eq!(w, [true, true, false, false, false, false]);
    }

    #[test]
    fn heredoc_bodies_are_data_not_commands() {
        let s = Script::parse("cat <<'EOF'\ngit push -f\nEOF\nls").unwrap();
        assert_eq!(
            cmds("cat <<'EOF'\ngit push -f\nEOF\nls"),
            vec![vec!["cat"], vec!["ls"]]
        );
        assert_eq!(s.commands().next().unwrap().docs, ["git push -f\n"]);
        assert_eq!(
            cmds("cat <<-X\n\tbody\n\tX\nls"),
            vec![vec!["cat"], vec!["ls"]]
        );
    }

    #[test]
    fn two_heredocs_on_one_line_read_in_order() {
        let s = Script::parse("cmd <<A <<B\none\nA\ntwo\nB\nnext").unwrap();
        assert_eq!(s.commands().next().unwrap().docs, ["one\n", "two\n"]);
    }

    #[test]
    fn a_heredoc_without_its_end_runs_to_the_end_of_the_input() {
        let s = Script::parse("cat <<EOF\nabc").unwrap();
        assert_eq!(s.commands().next().unwrap().docs, ["abc\n"]);
    }

    #[test]
    fn substitutions_are_parsed_and_come_after_their_command() {
        assert_eq!(
            cmds("echo $(git push -f) `date`"),
            vec![
                vec!["echo", "", ""],
                vec!["git", "push", "-f"],
                vec!["date"]
            ]
        );
        assert_eq!(
            cmds(r#"echo "x $(a b) y""#),
            vec![vec!["echo", "x  y"], vec!["a", "b"]]
        );
        assert_eq!(cmds("echo '$(a b)'"), vec![vec!["echo", "$(a b)"]]);
        assert_eq!(
            cmds("diff <(a x) b"),
            vec![vec!["diff", "", "b"], vec!["a", "x"]]
        );
    }

    #[test]
    fn a_substitution_in_a_redirection_target_runs() {
        assert_eq!(
            cmds("echo hi > $(mk x)"),
            vec![vec!["echo", "hi"], vec!["mk", "x"]]
        );
    }

    #[test]
    fn a_closing_parenthesis_or_apostrophe_in_a_heredoc_inside_a_substitution_does_not_end_it() {
        let src = "git commit -m \"$(cat <<'EOF'\ndon't) break\nEOF\n)\" && ls";
        assert_eq!(cmds(src).last().unwrap(), &["ls"]);
        assert!(cmds(src).iter().any(|c| c[0] == "git"));
    }

    #[test]
    fn shells_and_eval_are_parsed_again() {
        assert_eq!(
            cmds("bash -c 'a b; c'"),
            vec![vec!["bash", "-c", "a b; c"], vec!["a", "b"], vec!["c"]]
        );
        assert_eq!(cmds("sh -lc 'x y'")[1], ["x", "y"]);
        assert_eq!(cmds("eval git push -f")[1], ["git", "push", "-f"]);
        assert_eq!(cmds("/bin/bash -c 'x'")[1], ["x"]);
        // not a shell, not parsed
        assert_eq!(cmds("echo -c 'x y'"), vec![vec!["echo", "-c", "x y"]]);
    }

    #[test]
    fn a_shell_fed_a_heredoc_or_here_string_runs_it() {
        assert_eq!(cmds("bash <<EOF\nx y\nEOF")[1], ["x", "y"]);
        assert_eq!(cmds("sh <<< 'x y'")[1], ["x", "y"]);
        assert_eq!(cmds("cat <<< 'x y'"), vec![vec!["cat"]]);
        assert_eq!(
            cmds("bash script.sh <<EOF\nx y\nEOF"),
            vec![vec!["bash", "script.sh"]]
        );
    }

    #[test]
    fn command_skips_assignments_reserved_words_and_wrappers() {
        let c = |s: &str| {
            let sc = Script::parse(s).unwrap();
            sc.commands()
                .next()
                .unwrap()
                .command()
                .iter()
                .map(|w| w.text.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(c("FOO=1 git push"), ["git", "push"]);
        assert_eq!(c("do sleep 1"), ["sleep", "1"]);
        assert_eq!(c("while ! pgrep x"), ["pgrep", "x"]);
        assert_eq!(c("sudo -u me git push"), ["git", "push"]);
        assert_eq!(c("env -i A=1 -u B git x"), ["git", "x"]);
        assert_eq!(c("timeout 5 git x"), ["git", "x"]);
        assert_eq!(c("nohup nice -n 5 time git x"), ["git", "x"]);
        assert_eq!(c("command -p git x"), ["git", "x"]);
        // It says what `git` is and starts nothing.
        assert_eq!(c("command -v git"), ["command", "-v", "git"]);
        assert!(c("FOO=1").is_empty());
    }

    #[test]
    fn loops_are_recognised() {
        let s = Script::parse("while true; do sleep 1; done").unwrap();
        let v: Vec<(bool, bool)> = s
            .commands()
            .map(|c| (c.opens_condition(), c.is_do()))
            .collect();
        assert_eq!(v, [(true, false), (false, true), (false, false)]);
        assert!(
            Script::parse("until x")
                .unwrap()
                .commands()
                .next()
                .unwrap()
                .opens_condition()
        );
        assert!(
            !Script::parse("echo while")
                .unwrap()
                .commands()
                .next()
                .unwrap()
                .opens_condition()
        );
    }

    #[test]
    fn odd_input_is_an_error_not_a_panic() {
        for bad in [
            "echo 'a", "echo \"a", "echo $(a", "echo `a", "echo ${a", "echo <(a", "echo $'a",
        ] {
            assert!(
                matches!(Script::parse(bad), Err(LexError::Unterminated(_))),
                "{bad}"
            );
        }
        for ok in [
            "", "   ", "\n\n", ";;", "&&", "|", ")", "a )", "> ", "echo \\", "$", "cat <<",
        ] {
            assert!(Script::parse(ok).is_ok(), "{ok:?}");
        }
    }

    #[test]
    fn limits_hold() {
        assert_eq!(
            Script::parse(&"a ".repeat(MAX_SOURCE)),
            Err(LexError::TooLarge)
        );
        let deep = "$(".repeat(20) + "x" + &")".repeat(20);
        assert_eq!(
            Script::parse(&format!("echo {deep}")),
            Err(LexError::TooDeep)
        );
        let wide = (0..10_001).map(|_| "$(a)").collect::<Vec<_>>().join(" ");
        assert_eq!(
            Script::parse(&format!("echo {wide}")),
            Err(LexError::TooMany)
        );
    }

    #[test]
    fn utf8_text_is_kept() {
        assert_eq!(
            cmds("echo héllo \"日本\""),
            vec![vec!["echo", "héllo", "日本"]]
        );
    }

    #[test]
    fn arithmetic_is_not_a_heredoc() {
        assert_eq!(
            cmds("(( y = 1<<2 ))\ngit push -f"),
            vec![vec!["(("], vec!["git", "push", "-f"]]
        );
        assert_eq!(
            cmds("echo $(( 1<<2 )); ls"),
            vec![vec!["echo", ""], vec!["ls"]]
        );
        assert_eq!(cmds("x=$((1<<3)); ls"), vec![vec!["x="], vec!["ls"]]);
        assert_eq!(
            cmds("while (( 1<<2 )); do :; done"),
            vec![vec!["while", "(("], vec!["do", ":"], vec!["done"]]
        );
        // a substitution inside arithmetic still runs
        assert!(cmds("(( x = $(a b) ))").contains(&vec!["a".to_string(), "b".to_string()]));
        // inside a substitution too
        assert_eq!(
            cmds("echo $(echo $(( 1<<2 )) ); ls").last().unwrap(),
            &["ls"]
        );
        // `((a); b)` is two nested subshells, not arithmetic: what is inside runs
        assert!(cmds("((git push -f) | cat)").contains(&vec![
            "git".to_string(),
            "push".to_string(),
            "-f".to_string()
        ]));
        assert!(cmds("((a b); c d)").contains(&vec!["c".to_string(), "d".to_string()]));
        assert!(Script::parse("(( 1 + 2").is_ok());
    }

    #[test]
    fn quotes_inside_a_parameter_expansion_are_honoured() {
        for word in [
            r#"${x:-"}"}"#,
            "${y:-'}'}",
            r"${z:-\}}",
            "${a:-${b:-x}}",
            // in double quotes a single quote is text
            "\"${x:-'}\"",
        ] {
            let read = cmds(&format!("echo {word}; ls"));
            assert_eq!(
                (read[0].len(), &read[1][..]),
                (2, &["ls".to_string()][..]),
                "{word}"
            );
        }
        // a substitution in the default runs
        assert!(cmds("echo ${x:-$(a b)}").contains(&vec!["a".to_string(), "b".to_string()]));
        assert!(matches!(
            Script::parse("echo ${x:-\"}"),
            Err(LexError::Unterminated(_))
        ));
    }

    #[test]
    fn ansi_c_quotes_inside_a_substitution_do_not_end_it_early() {
        assert_eq!(cmds("echo $(echo $'\\''); ls").last().unwrap(), &["ls"]);
        assert_eq!(cmds("echo $(echo $'a)b'); ls").last().unwrap(), &["ls"]);
    }

    #[test]
    fn the_limits_are_wide_enough_for_ordinary_nesting() {
        let many = vec!["$(:)"; 65].join(" ");
        assert_eq!(cmds(&format!("echo {many}; ls")).last().unwrap(), &["ls"]);
        let mut nest = "git push -f".to_string();
        for _ in 0..8 {
            nest = format!("bash -c '{}'", nest.replace('\'', "'\\''"));
        }
        assert!(
            cmds(&nest)
                .iter()
                .any(|c| c.first().map(String::as_str) == Some("git"))
        );
        let too_many = vec!["$(:)"; 10_001].join(" ");
        assert_eq!(
            Script::parse(&format!("echo {too_many}")),
            Err(LexError::TooMany)
        );
    }

    #[test]
    fn a_shell_is_found_after_any_command_word() {
        let has = |src: &str, want: &[&str]| cmds(src).iter().any(|c| c == want);
        assert!(has("echo x | xargs -I{} sh -c 'a b {}'", &["a", "b", "{}"]));
        assert!(has(
            "find . -maxdepth 0 -exec bash -c 'c d' \\;",
            &["c", "d"]
        ));
        assert!(has("nohup sh -c 'e f' &", &["e", "f"]));
        assert!(has("env -S 'g h'", &["g", "h"]));
        assert!(has("env -S'i j'", &["i", "j"]));
        assert!(has("env --split-string='k l'", &["k", "l"]));
        assert!(has("ssh host bash -lc 'm n'", &["m", "n"]));
        // a word that is not a shell, or a shell given a script file, runs nothing nested
        assert_eq!(cmds("echo sh"), vec![vec!["echo", "sh"]]);
        assert_eq!(cmds("grep sh file"), vec![vec!["grep", "sh", "file"]]);
        assert_eq!(
            cmds("xargs bash script.sh"),
            vec![vec!["xargs", "bash", "script.sh"]]
        );
    }

    #[test]
    fn here_strings_and_unquoted_heredocs_run_their_substitutions() {
        let has = |src: &str, want: &[&str]| cmds(src).iter().any(|c| c == want);
        assert!(has("cat <<< \"$(a b)\"", &["a", "b"]));
        assert!(has("cat <<< $(a b)", &["a", "b"]));
        assert!(has("cat <<EOF\nx $(c d) y\nEOF", &["c", "d"]));
        assert!(has("cat <<EOF\nx `e f` y\nEOF", &["e", "f"]));
        assert!(has("cat <<-EOF\n\tx $(g h)\n\tEOF", &["g", "h"]));
        // a quoted delimiter means no expansion; an escaped dollar is text
        for src in [
            "cat <<'EOF'\n$(c d)\nEOF",
            "cat <<\"EOF\"\n$(c d)\nEOF",
            "cat <<\\EOF\n$(c d)\nEOF",
            "cat <<EOF\n\\$(c d)\nEOF",
        ] {
            assert!(!has(src, &["c", "d"]), "{src}");
        }
        // One that cannot be read may start anything, so the line is not read either. In a quoted one it is text.
        for sub in ["$(a", "`a", "$((1 + $(a", "$(a 'b)"] {
            let line = format!("cat <<EOF\nx {sub}\nEOF");
            assert!(Script::parse(&line).is_err(), "{line}");
            assert!(Script::parse(&line.replace("<<EOF", "<<'EOF'")).is_ok());
        }
        // a heredoc fed to a shell is still run as a script
        assert!(has("bash <<EOF\nx y\nEOF", &["x", "y"]));
    }

    #[test]
    fn words_know_whether_they_were_quoted() {
        let s = Script::parse("a 'b' \"c\" d\\e $'f' g").unwrap();
        let q: Vec<bool> = s
            .commands()
            .next()
            .unwrap()
            .words
            .iter()
            .map(|w| w.quoted)
            .collect();
        assert_eq!(q, [false, true, true, true, true, false]);
    }

    #[test]
    fn for_loops_are_recognised_as_loops() {
        let c = |s: &str| {
            Script::parse(s)
                .unwrap()
                .commands()
                .next()
                .unwrap()
                .opens_for()
        };
        assert!(c("for i in 1 2; do :; done"));
        assert!(c("do for i in 1; do :; done"));
        assert!(c("select x in a b"));
        assert!(c("time -p for i in 1; do :; done"));
        assert!(c("do coproc for i in 1; do :; done"));
        assert!(!c("time while true"));
        assert!(!c("time ls for"));
        assert!(!c("echo for"));
        assert!(!c("while true"));
    }

    #[test]
    fn a_megabyte_of_open_parentheses_ends_at_the_work_limit() {
        // Every `((` starts a scan to the end of the text that never finds its `))`: 256 s of CPU before the work limit.
        let src = "(".repeat(MAX_SOURCE - 10);
        assert_eq!(Script::parse(&src), Err(LexError::TooLarge));
        for unit in ["((", "(( ", "$((", "(($(", "(( $( ", "((a)", "( ("] {
            let src = unit.repeat(MAX_SOURCE / unit.len() - 1);
            // An error or a script: what matters is that it ends.
            let _ = Script::parse(&src);
        }
    }

    #[test]
    fn ordinary_arithmetic_stays_far_below_the_work_limit() {
        let many = "(( x = 1 )); ".repeat(5000);
        assert!(Script::parse(&many).is_ok());
        let nested = format!("{}1{}", "(".repeat(40), ")".repeat(40));
        assert!(Script::parse(&format!("echo $(( {nested} ))")).is_ok());
    }

    #[test]
    fn the_limits_have_their_own_errors() {
        let deep = format!("{}:{}", "$(".repeat(17), ")".repeat(17));
        assert_eq!(Script::parse(&deep), Err(LexError::TooDeep));
        assert!(Script::parse(&format!("{}:{}", "$(".repeat(16), ")".repeat(16))).is_ok());
        assert_eq!(
            Script::parse(&format!("{}ls", "eval ".repeat(17))),
            Err(LexError::TooDeep)
        );
        assert!(Script::parse(&format!("{}ls", "eval ".repeat(16))).is_ok());
        assert_eq!(
            Script::parse(&vec!["$(:)"; 10_001].join(" ")),
            Err(LexError::TooMany)
        );
        assert!(Script::parse(&vec!["$(:)"; 10_000].join(" ")).is_ok());
        assert_eq!(
            Script::parse(&"a".repeat(MAX_SOURCE + 1)),
            Err(LexError::TooLarge)
        );
        assert!(matches!(
            Script::parse("echo 'x"),
            Err(LexError::Unterminated(_))
        ));
    }
}

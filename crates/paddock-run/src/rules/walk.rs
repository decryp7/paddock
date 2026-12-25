//! What a line starts, one step for each command, with what the line itself says about it: the folder it runs in, the variables that make
//! up its words, the environment it gets, and where words that the line does not show come from.
//!
//! It follows `cd`, `pushd`, subshells, `NAME=value`, `export`, `alias`, `for` and `read`, and what a nested shell inherits. The body of a
//! `for` whose values stand in the line has its steps once for each value. It does not run
//! anything and does not choose a branch: a `cd` behind `if` or `&&` counts as done. What it cannot know stays open in the word
//! ([`Word::open`]) or `None` in the folder; what an open word means for a rule, the rule says.

use super::lex::{Fill, Hole, Item, LexError, MAX_SOURCE, Script, Sep, Simple, Word, basename};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::rc::Rc;

/// The most variables and aliases of one line, and the most text they may grow into: `a=$a$a` twenty times over is a million times `a`.
const MAX_NAMES: usize = 500;
const MAX_FILLED: usize = 4 * MAX_SOURCE;
/// The most values of one `for`, and the most steps of a line, up to which a body is read once for each value; past them the variable is not
/// known. Loops in loops multiply.
const MAX_VALUES: usize = 100;
const MAX_STEPS: usize = 10_000;

/// One command that a line starts.
#[derive(Debug, Clone, Default)]
pub struct Step {
    /// Where it stands in [`Script::items`].
    pub at: usize,
    /// Its words from the program on ([`Simple::program`]), filled in as far as the line shows.
    pub words: Vec<Word>,
    /// The variables that the line sets for it.
    pub env: BTreeMap<String, Word>,
    /// The folder it runs in; `None`: the line does not say.
    pub folder: Option<String>,
    /// It gets further words from a pipe (`xargs`) or a search (`find -exec`): from the steps of these ranges.
    pub fed: Option<Vec<Range<usize>>>,
    /// The files its redirections write.
    pub writes: Vec<Word>,
    /// What ends it.
    pub ends: Option<Sep>,
    /// How many subshells it is in.
    pub depth: usize,
    /// It is the condition of an `if`, `while` or `until`.
    pub condition: bool,
    /// It stands in shell text of its own: `bash -c`, `eval`, a heredoc for a shell, `find -exec`.
    pub inner: bool,
    /// The shell stops at the first failure (`set -e`).
    pub stops: bool,
    /// It runs behind a `cd X && ...` that has ended, so in another folder if that `cd` failed.
    pub astray: bool,
}

impl Step {
    /// The program's name without its folder and `.exe`.
    pub fn program(&self) -> &str {
        let name = self.words.first().map_or("", |w| basename(&w.text));
        name.strip_suffix(".exe").unwrap_or(name)
    }

    /// The words behind the program.
    pub fn args(&self) -> &[Word] {
        self.words.get(1..).unwrap_or_default()
    }
}

/// How a line starts.
pub struct Start<'a> {
    /// The folder.
    pub folder: Option<&'a str>,
    /// The programs that start what stands behind their `--` ([`Simple::program`]).
    pub starters: &'a [String],
    /// A variable of the shell that will run the line.
    pub var: &'a dyn Fn(&str) -> Option<String>,
}

/// The steps of `script`, in the order they start.
///
/// # Errors
///
/// Too many variables, or too much text in them.
pub fn walk(script: &Script, start: &Start) -> Result<Vec<Step>, LexError> {
    let mut walker = Walker {
        items: &script.items,
        start,
        steps: Vec::new(),
        filled: 0,
    };
    let state = State {
        folder: start.folder.map(str::to_string),
        ..State::default()
    };
    walker.level(0..script.items.len(), state, false)?;
    Ok(walker.steps)
}

/// `path` as seen from `folder`, with `.` and `..` taken out; `None` when it depends on something that is not known.
pub fn resolve(
    folder: Option<&str>,
    path: &Word,
    var: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    let text = path.text.as_str();
    if path.open() || text.contains("{}") || (!path.quoted && text.contains(['*', '?', '['])) {
        return None;
    }
    let home = (text == "~" || text.starts_with("~/")) && !path.quoted;
    let whole = match home {
        true => format!("{}{}", var("HOME")?, &text[1..]),
        false if absolute(text) => text.to_string(),
        false => format!("{}/{text}", folder?),
    };
    Some(tidy(&whole))
}

fn absolute(path: &str) -> bool {
    path.starts_with('/') || path.as_bytes().get(1) == Some(&b':')
}

/// `path` without `.`, `..` and double slashes.
pub fn tidy(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let root = if path.starts_with('/') { "/" } else { "" };
    format!("{root}{}", parts.join("/"))
}

/// What the shell knows at one point of the line. Cloned at each subshell: the maps are shared until one writes.
#[derive(Clone, Default)]
struct State {
    folder: Option<String>,
    vars: Rc<HashMap<String, Word>>,
    exported: Rc<BTreeMap<String, Word>>,
    aliases: Rc<HashMap<String, Vec<Word>>>,
    stops: bool,
    depth: usize,
    loops: usize,
    /// What standard input comes from.
    input: Option<Range<usize>>,
    /// The chain of `&&` and `||` that is open: it has a `cd`, it is a condition, and the next command is its first.
    chain_cd: bool,
    chain_condition: bool,
    chain_open: bool,
    astray: bool,
}

struct Walker<'a> {
    items: &'a [Item],
    start: &'a Start<'a>,
    steps: Vec<Step>,
    filled: usize,
}

impl Walker<'_> {
    /// The steps of `range`, which starts in `st`; returns the state at its end.
    fn level(
        &mut self,
        range: Range<usize>,
        mut st: State,
        inner: bool,
    ) -> Result<State, LexError> {
        let items = self.items;
        let mut outside: Vec<State> = Vec::new();
        let mut last: Option<usize> = None;
        let mut at = range.start;
        while at < range.end {
            match &items[at] {
                Item::Cmd(cmd) => {
                    let mut pieces = pieces(items, at + 1);
                    let behind = pieces.last().map_or(at, |p| p.end);
                    let text = pieces.split_off(cmd.substitution_count().min(pieces.len()));
                    // What it substitutes runs first.
                    let mut from = Vec::new();
                    for piece in pieces {
                        let first = self.steps.len();
                        let mut below = st.clone();
                        below.depth += 1;
                        self.level(piece, below, inner)?;
                        from.push(first..self.steps.len());
                    }
                    last = Some(self.steps.len());
                    let step = self.command(cmd, at, &from, &mut st, inner)?;
                    for piece in text {
                        let mut below = st.clone();
                        if step.program() == "eval" {
                            st = self.level(piece, below, true)?;
                        } else {
                            below.depth += 1;
                            for (name, value) in &step.env {
                                Rc::make_mut(&mut below.vars).insert(name.clone(), value.clone());
                            }
                            below.exported = Rc::new(step.env.clone());
                            self.level(piece, below, true)?;
                        }
                    }
                    if let Some((name, values, body)) = self.each(&step, behind + 1..range.end)
                        && let Some((end, before)) = values.split_last()
                    {
                        let mut now = end.clone();
                        for value in before {
                            if self.steps.len() >= MAX_STEPS {
                                now = open("$..", None);
                                break;
                            }
                            self.set(&mut st, name.clone(), value.clone())?;
                            st = self.level(body.clone(), st, inner)?;
                        }
                        // The last time it is read with the rest of the line; where not all fitted in, the value is not known.
                        self.set(&mut st, name, now)?;
                    }
                    at = behind;
                }
                Item::Sep(sep) => {
                    if let Some(step) = last.take().and_then(|k| self.steps.get_mut(k)) {
                        step.ends = Some(*sep);
                        let is_cd = step.program() == "cd";
                        if is_cd {
                            st.chain_cd = *sep == Sep::And;
                        }
                    }
                    match sep {
                        Sep::Open => {
                            outside.push(st.clone());
                            st.depth += 1;
                            st.chain_open = false;
                        }
                        Sep::Close => {
                            if let Some(before) = outside.pop() {
                                st = before;
                                st.chain_open = true;
                            }
                        }
                        Sep::Pipe => {
                            // Of a group or a loop only its last command is looked at.
                            st.input = self.steps.len().checked_sub(1).map(|k| k..k + 1);
                            st.chain_open = true;
                        }
                        Sep::And | Sep::Or => st.chain_open = true,
                        Sep::Semi | Sep::Newline | Sep::Amp => {
                            st.astray |= *sep != Sep::Amp && st.chain_cd && !st.chain_condition;
                            st.chain_cd = false;
                            st.chain_open = false;
                        }
                    }
                    if *sep != Sep::Pipe && st.loops == 0 {
                        st.input = None;
                    }
                }
                Item::Enter | Item::Leave => {}
            }
            at += 1;
        }
        Ok(st)
    }

    /// The variable, the values and the body of the `for` that `step` opens, when there are several values and the line has them all.
    fn each(&self, step: &Step, behind: Range<usize>) -> Option<(String, Vec<Word>, Range<usize>)> {
        let ("for", [name, within, values @ ..]) = (step.program(), step.args()) else {
            return None;
        };
        let known = within.text == "in" && !values.iter().any(|v| v.open() || v.braces());
        if !known || !(2..=MAX_VALUES).contains(&values.len()) || self.steps.len() >= MAX_STEPS {
            return None;
        }
        let mut open = 0;
        for at in behind.clone() {
            let Item::Cmd(cmd) = &self.items[at] else {
                continue;
            };
            if cmd.opens_for() || cmd.opens_condition() {
                open += 1;
            } else if cmd.command().first().is_some_and(|w| w.text == "done") {
                if open == 0 {
                    return Some((name.text.clone(), values.to_vec(), behind.start..at));
                }
                open -= 1;
            }
        }
        None
    }

    /// Adds the step of `cmd` and what it changes for those behind it. `from`: the steps of each of its substitutions.
    fn command(
        &mut self,
        cmd: &Simple,
        at: usize,
        from: &[Range<usize>],
        st: &mut State,
        inner: bool,
    ) -> Result<Step, LexError> {
        let mut from = from.iter().cloned();
        let mut line = Simple::default();
        for word in &cmd.words {
            let sources: Vec<_> = from.by_ref().take(word.subs.len()).collect();
            line.words.extend(self.fill(word, &sources, st)?);
        }
        for word in &cmd.writes {
            line.writes.extend(self.fill(word, &[], st)?);
        }
        let front = line.words.len() - line.command().len();
        if let Some(meant) = line.words.get(front).and_then(|w| st.aliases.get(&w.text)) {
            line.words.splice(front..=front, meant.iter().cloned());
        }
        self.readable(&line)?;
        let mut condition = false;
        for word in &line.words[..front] {
            match word.text.as_str() {
                "if" | "elif" => condition = true,
                "while" | "until" => {
                    condition = true;
                    st.loops += 1;
                }
                _ => {}
            }
        }
        if !st.chain_open {
            st.chain_condition = condition;
        }

        let words = line.program(self.start.starters).to_vec();
        let before = &line.words[..line.words.len() - words.len()];
        let set: Vec<(String, Word)> = before.iter().filter_map(assigned).collect();
        let mut env = (*st.exported).clone();
        if words.is_empty() {
            for (name, value) in set {
                if let Some(old) = Rc::make_mut(&mut st.exported).get_mut(&name) {
                    *old = value.clone();
                }
                self.set(st, name, value)?;
            }
        } else {
            env.extend(set);
        }
        let mut step = Step {
            at,
            env,
            folder: st.folder.clone(),
            fed: before
                .iter()
                .any(|w| matches!(basename(&w.text), "xargs" | "parallel"))
                .then(|| st.input.iter().cloned().collect()),
            writes: line.writes,
            ends: None,
            depth: st.depth,
            condition,
            inner,
            stops: st.stops,
            astray: st.astray && !st.stops,
            words,
        };
        self.effect(&mut step, st)?;
        self.steps.push(step.clone());
        self.found(&step)?;
        Ok(step)
    }

    /// Whether the line says which program it starts.
    fn readable(&self, line: &Simple) -> Result<(), LexError> {
        match line.unknown_option(self.start.starters) {
            Some(option) => Err(LexError::Option(option)),
            None => Ok(()),
        }
    }

    /// What `step` changes in the shell it runs in.
    fn effect(&mut self, step: &mut Step, st: &mut State) -> Result<(), LexError> {
        let args = step.args();
        let listed = |from: Vec<Range<usize>>| open("$..", Some(from));
        match step.words.first().map_or("", |w| w.text.as_str()) {
            "export" | "declare" | "typeset" | "local" | "readonly" => {
                let exports = step.program() == "export" || args.iter().any(|w| w.text == "-x");
                for word in args {
                    let (name, value) = match assigned(word) {
                        Some((name, value)) => {
                            self.set(st, name.clone(), value.clone())?;
                            (name, value)
                        }
                        None => match st.vars.get(&word.text) {
                            Some(value) => (word.text.clone(), value.clone()),
                            None => continue,
                        },
                    };
                    if exports {
                        Rc::make_mut(&mut st.exported).insert(name, value);
                    }
                }
            }
            "unset" => {
                for word in args {
                    Rc::make_mut(&mut st.vars).remove(&word.text);
                    Rc::make_mut(&mut st.exported).remove(&word.text);
                }
            }
            "alias" => {
                for (name, value) in args.iter().filter_map(assigned) {
                    let words = split(&value);
                    Rc::make_mut(&mut st.aliases).insert(name, words);
                }
                if st.aliases.len() > MAX_NAMES {
                    return Err(LexError::TooMany);
                }
            }
            "for" | "select" => {
                st.loops += 1;
                if let [name, within, values @ ..] = args
                    && within.text == "in"
                {
                    let from: Vec<_> = values.iter().filter_map(comes_from).flatten().collect();
                    let value = match values {
                        [one] if !one.open() && !one.braces() => one.clone(),
                        _ if values.iter().any(|v| comes_from(v).is_some()) => listed(from),
                        _ => open("$..", None),
                    };
                    self.set(st, name.text.clone(), value)?;
                }
            }
            "done" => st.loops = st.loops.saturating_sub(1),
            "read" | "mapfile" | "readarray" => {
                for word in args.iter().filter(|w| !w.text.starts_with('-')) {
                    let from = st.input.iter().cloned().collect();
                    self.set(st, word.text.clone(), listed(from))?;
                }
            }
            "set" => {
                let short = |w: &Word| {
                    w.text.starts_with('-') && !w.text.starts_with("--") && w.text.contains('e')
                };
                st.stops |= args.iter().any(|w| short(w) || w.text == "errexit");
            }
            // The chain goes on only where the `cd` worked.
            "exit" | "return" if st.chain_open => st.chain_cd = false,
            "cd" | "pushd" => {
                let target = args
                    .iter()
                    .find(|w| !w.text.starts_with('-') || w.text == "-");
                let folder = match target {
                    None => (self.start.var)("HOME").filter(|_| step.program() == "cd"),
                    Some(w) if w.text == "-" => None,
                    Some(w) => resolve(st.folder.as_deref(), w, &|name| self.known(st, name)),
                };
                st.folder = folder;
                st.astray = false;
            }
            "popd" => st.folder = None,
            _ => {}
        }
        Ok(())
    }

    /// `find ... -exec command {} \;` starts that command on what it finds.
    fn found(&mut self, step: &Step) -> Result<(), LexError> {
        if step.program() != "find" {
            return Ok(());
        }
        let mut rest = step.args();
        while let Some(k) = rest
            .iter()
            .position(|w| matches!(w.text.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir"))
        {
            let call = &rest[k + 1..];
            let end = call
                .iter()
                .position(|w| matches!(w.text.as_str(), ";" | "+"));
            let (call, behind) = call.split_at(end.unwrap_or(call.len()));
            let found = Simple {
                words: call.to_vec(),
                ..Simple::default()
            };
            self.readable(&found)?;
            self.steps.push(Step {
                words: found.program(self.start.starters).to_vec(),
                fed: Some(Vec::new()),
                writes: Vec::new(),
                inner: true,
                ..step.clone()
            });
            rest = behind;
        }
        Ok(())
    }

    fn set(&mut self, st: &mut State, name: String, value: Word) -> Result<(), LexError> {
        let vars = Rc::make_mut(&mut st.vars);
        vars.insert(name, value);
        if vars.len() > MAX_NAMES {
            return Err(LexError::TooMany);
        }
        Ok(())
    }

    /// The text of a variable, where the line or the shell's environment has one.
    fn known(&self, st: &State, name: &str) -> Option<String> {
        match st.vars.get(name) {
            Some(value) => (!value.open()).then(|| value.text.clone()),
            None => (self.start.var)(name),
        }
    }

    /// `word` with its variables filled in: several words, or none, where the shell splits what it filled in.
    fn fill(
        &mut self,
        word: &Word,
        from: &[Range<usize>],
        st: &State,
    ) -> Result<Vec<Word>, LexError> {
        if !word.open() {
            return Ok(vec![word.clone()]);
        }
        let mut out = Word {
            quoted: word.quoted,
            brace: word.brace,
            assignment: word.assignment,
            ..Word::default()
        };
        let mut copied = 0;
        for hole in &word.holes {
            out.text.push_str(&word.text[copied..hole.at]);
            copied = hole.at + hole.len;
            let value = match &hole.fill {
                Fill::Made => open("$(..)", (!from.is_empty()).then(|| from.to_vec())),
                Fill::Var(name) => self.variable(name, st).unwrap_or(Word {
                    holes: vec![Hole {
                        at: 0,
                        len: name.len() + 1,
                        ..hole.clone()
                    }],
                    text: format!("${name}"),
                    ..Word::default()
                }),
                Fill::VarOr(name, other) => {
                    let set = self.variable(name, st).filter(|v| !v.text.is_empty());
                    set.unwrap_or(Word {
                        text: other.clone(),
                        ..Word::default()
                    })
                }
            };
            out.append(&value);
            self.filled += value.text.len();
            if self.filled > MAX_FILLED {
                return Err(LexError::TooLarge);
            }
        }
        out.text.push_str(&word.text[copied..]);
        Ok(if word.quoted || word.assignment {
            vec![out]
        } else {
            split(&out)
        })
    }

    fn variable(&self, name: &str, st: &State) -> Option<Word> {
        let text = |text: &str| Word {
            text: text.into(),
            ..Word::default()
        };
        match st.vars.get(name) {
            Some(value) => Some(value.clone()),
            None if name == "IFS" => Some(text(" ")),
            // Of the shell that runs the line, not of the one that asks.
            None if name == "PWD" => st.folder.as_deref().map(text),
            None if name == "OLDPWD" => None,
            None => (self.start.var)(name).map(|v| text(&v)),
        }
    }
}

/// A word that is not known: `text` only shows that something stands there.
fn open(text: &str, from: Option<Vec<Range<usize>>>) -> Word {
    Word {
        text: text.into(),
        holes: vec![Hole {
            at: 0,
            len: text.len(),
            fill: Fill::Made,
            from,
        }],
        ..Word::default()
    }
}

/// The steps whose output is in `word`; `None` when none is.
pub fn comes_from(word: &Word) -> Option<Vec<Range<usize>>> {
    let mut from = word.holes.iter().filter_map(|h| h.from.clone()).peekable();
    from.peek()?;
    Some(from.flatten().collect())
}

/// Name and value of `NAME=value`.
fn assigned(word: &Word) -> Option<(String, Word)> {
    let at = word.text.find('=').filter(|_| word.assignment)?;
    Some((
        word.text[..at].to_string(),
        word.part(at + 1..word.text.len()),
    ))
}

/// `word` split at its blanks, as the shell splits what it filled in.
fn split(word: &Word) -> Vec<Word> {
    let mut out = Vec::new();
    let mut from = 0;
    for part in word.text.split_whitespace() {
        let at = from + word.text[from..].find(part).unwrap_or(0);
        from = at + part.len();
        out.push(word.part(at..from));
    }
    out
}

/// The nested pieces that stand from `at` on, without their marks.
fn pieces(items: &[Item], mut at: usize) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    while let Some(Item::Enter) = items.get(at) {
        let mut open = 1;
        let first = at + 1;
        while open > 0 {
            at += 1;
            match items.get(at) {
                Some(Item::Enter) => open += 1,
                Some(Item::Leave) => open -= 1,
                Some(_) => {}
                None => break,
            }
        }
        out.push(first..at);
        at += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The steps of `line` in `/w`, by a shell that has `HOME=/h`.
    fn steps(line: &str) -> Vec<Step> {
        let script = Script::parse(line).unwrap();
        let var = |name: &str| (name == "HOME").then(|| "/h".to_string());
        let starters = ["*/dev".to_string()];
        let start = Start {
            folder: Some("/w"),
            starters: &starters,
            var: &var,
        };
        walk(&script, &start).unwrap()
    }

    fn text(step: &Step) -> String {
        let words: Vec<&str> = step.words.iter().map(|w| w.text.as_str()).collect();
        words.join(" ")
    }

    /// `line` has the step `wanted`; returns it.
    fn step(line: &str, wanted: &str) -> Step {
        let all = steps(line);
        let found = all.iter().find(|s| text(s) == wanted);
        found
            .unwrap_or_else(|| panic!("{line}: {:?}", all.iter().map(text).collect::<Vec<_>>()))
            .clone()
    }

    #[test]
    fn the_body_of_a_loop_is_read_once_for_each_value_that_the_line_shows() {
        let seen = |line: &str| -> Vec<String> {
            let all = steps(line);
            let ours = all.iter().filter(|s| s.program() == "x");
            ours.map(|s| format!("{} in {}", text(s), s.folder.as_deref().unwrap_or("?")))
                .collect()
        };
        let many = |n: usize| (0..n).map(|k| format!(" v{k}")).collect::<String>();
        for (line, wanted) in [
            (
                "for d in a b; do cd $d; x; done",
                &["x in /w/a", "x in /w/a/b"][..],
            ),
            (
                "for d in a b; do D=/k/$d; (cd $D && x); done; x $d",
                &["x in /k/a", "x in /k/b", "x b in /w"],
            ),
            (
                "for d in a b; do for e in 1 2; do x $d$e; done; done",
                &["x a1 in /w", "x a2 in /w", "x b1 in /w", "x b2 in /w"],
            ),
            ("for d in a; do x $d; done", &["x a in /w"]),
            ("for d in a $Y; do x $d; done", &["x $.. in /w"]),
            ("for d in /k/{a,b}; do x $d; done", &["x $.. in /w"]),
            ("for d in a {1..3}; do x $d; done", &["x $.. in /w"]),
            ("for d in \"/k\"/{a,b}; do x $d; done", &["x $.. in /w"]),
            (
                "V=/k; for d in \"$V\"/{a,b}; do x $d; done",
                &["x $.. in /w"],
            ),
            ("V=/k; for d in $V/{a,b}; do x $d; done", &["x $.. in /w"]),
            ("V='{a,b}'; for d in $V; do x $d; done", &["x {a,b} in /w"]),
            (
                "for d in \"{a,b}\" '{c,d}'; do x $d; done",
                &["x {a,b} in /w", "x {c,d} in /w"],
            ),
            (
                "for d in a '{b,c}'; do x $d; done",
                &["x a in /w", "x {b,c} in /w"],
            ),
            (
                "for d in a b; do time for e in 1 2; do ls; done; x $d; done",
                &["x a in /w", "x b in /w"],
            ),
            (
                &format!("for d in{}; do x $d; done", many(MAX_VALUES + 1)),
                &["x $.. in /w"],
            ),
        ] {
            assert_eq!(seen(line), wanted, "{line}");
        }
        // The reading has an end, and a value that no longer fitted in is not known.
        let long = format!(
            "for d in{}; do {}done; x $d",
            many(MAX_VALUES),
            "x; ".repeat(200)
        );
        let read = seen(&long);
        assert!(
            (MAX_STEPS..MAX_STEPS + 1_000).contains(&read.len()),
            "{}",
            read.len()
        );
        assert_eq!(read.last().unwrap(), "x $.. in /w");
        let nested = format!(
            "{}x{}",
            format!("for d in{}; do ", many(MAX_VALUES)).repeat(5),
            "; done".repeat(5)
        );
        assert!(seen(&nested).len() < MAX_STEPS + 1_000);
    }

    /// An option that the table of starters does not have may take a value or not, so the program behind it is not known.
    #[test]
    fn a_line_that_does_not_show_what_it_starts_is_not_read() {
        let walked = |line: &str| {
            let start = Start {
                folder: Some("/w"),
                starters: &["*/dev".into()],
                var: &|_| None,
            };
            walk(&Script::parse(line).unwrap(), &start)
                .map(|steps| steps.iter().map(text).collect::<Vec<_>>())
        };
        for (line, option) in [
            ("timeout --frob 5 git push", "--frob"),
            ("sudo --frob x git push", "--frob"),
            ("bash --frob -c 'git push'", "--frob"),
            ("O=--frob; timeout $O 5 git push", "--frob"),
            ("find . -exec nice --frob git push \\;", "--frob"),
        ] {
            let why = walked(line).unwrap_err();
            assert!(
                matches!(&why, LexError::Option(o) if o.contains(option)),
                "{line}: {why:?}"
            );
        }
        for line in [
            "timeout --signal=KILL 5 x",
            "sudo -u me x",
            "nice -n 5 x",
            "ls --frob",
        ] {
            assert!(walked(line).is_ok(), "{line}");
        }
    }

    #[test]
    fn a_command_runs_where_the_line_has_gone_to() {
        for (line, folder) in [
            ("x", "/w"),
            ("cd a && x", "/w/a"),
            ("cd a; cd ../b/./c; x", "/w/b/c"),
            ("cd /a && (cd b && y); x", "/a"),
            ("(cd b && x)", "/w/b"),
            ("D=/a/b; cd \"$D/c\" && x", "/a/b/c"),
            ("cd && x", "/h"),
            ("cd ~/a && x", "/h/a"),
            ("cd a && y $(cd /b && z); x", "/w/a"),
            ("cd a && bash -c 'cd b && x'", "/w/a/b"),
            ("bash -c 'cd b'; x", "/w"),
            ("eval cd b; x", "/w/b"),
            ("pushd a; x", "/w/a"),
            ("cd a && cd \"$PWD/b\" && x", "/w/a/b"),
            ("for d in a; do cd $d; x; done", "/w/a"),
        ] {
            assert_eq!(step(line, "x").folder.as_deref(), Some(folder), "{line}");
        }
        for line in [
            "cd $(mktemp -d) && x",
            "cd $NOBODY && x",
            "cd - && x",
            "cd a* && x",
            "popd; x",
            "D=$(pwd); cd $D && x",
            "for d in a $Y; do cd $d; x; done",
        ] {
            assert_eq!(step(line, "x").folder, None, "{line}");
        }
    }

    #[test]
    fn what_the_line_sets_stands_in_the_words() {
        for (line, words) in [
            ("X=-f; p $X", "p -f"),
            ("X=-f && p \"$X\"", "p -f"),
            ("P='p -a'; $P b", "p -a b"),
            ("P='p -a'; \"$P\" b", "p -a b"),
            ("p ${X:-a}", "p a"),
            ("X=b; p ${X:-a} ${X}", "p b b"),
            ("p${IFS}-f", "p -f"),
            ("alias q='p -a'; q b", "p -a b"),
            ("p '$HOME' \\$HOME $HOME", "p $HOME $HOME /h"),
            ("$'\\x70\\141'", "pa"),
            ("X=1; unset X; p $X", "p $X"),
            ("echo a | xargs -n1 sudo p", "p"),
            ("find . -name x -exec p {} \\; -exec q +", "q"),
            ("./dev run -- p a", "p a"),
            ("cat <<E | sh\np a\nE", "p a"),
            ("watch -n 5 p a", "p a"),
            ("script -q /dev/null p a", "p a"),
            ("script -c 'p a' f", "p a"),
        ] {
            step(line, words);
        }
        let all = steps("P='p -a'; $P b; \"$P\" b");
        assert_eq!(all[1].words.len(), 3, "an open word is split");
        assert_eq!(all[2].words.len(), 2, "a quoted one is not");
    }

    #[test]
    fn a_word_that_the_line_does_not_show_stays_open_and_names_its_source() {
        for (line, at) in [
            ("p $(list)", "p $(..)"),
            ("X=$(list); p $X", "p $(..)"),
            ("for x in $(list); do p $x; done", "p $.."),
            ("list | while read x; do p $x; done", "p $.."),
        ] {
            let all = steps(line);
            let word = &step(line, at).words[1];
            let from = comes_from(word).unwrap();
            assert!(word.open());
            assert_eq!(from.len(), 1, "{line}");
            assert_eq!(text(&all[from[0].start]), "list", "{line}");
        }
        assert_eq!(comes_from(&step("p $X", "p $X").words[1]), None);
        assert!(step("p $X", "p $X").words[1].open());
        let all = steps("list | xargs p");
        assert_eq!(all[1].fed.as_deref(), Some(std::slice::from_ref(&(0..1))));
        assert_eq!(step("xargs p < f", "p").fed, Some(vec![]));
    }

    #[test]
    fn a_command_gets_what_the_line_sets_or_exports() {
        for line in [
            "A=1 p",
            "env -u B A=1 p",
            "export A=1; p",
            "A=1; export A; p",
            "export A=0; A=1; p",
            "declare -x A=1; p",
            "A=1 sh -c p",
            "export A=1; (p)",
        ] {
            let env = step(line, "p").env;
            assert_eq!(env.get("A").map(|w| w.text.as_str()), Some("1"), "{line}");
        }
        for line in [
            "A=1; p",
            "A=1 q; p",
            "(export A=1); p",
            "export A=1; unset A; p",
        ] {
            assert!(step(line, "p").env.is_empty(), "{line}");
        }
    }

    #[test]
    fn a_line_that_grows_without_end_is_not_read() {
        let doubled = format!("a=xxxxxxxx{}", "; a=$a$a".repeat(40));
        let many: String = (0..=MAX_NAMES).map(|n| format!("a{n}=1;")).collect();
        for line in [doubled, many] {
            let script = Script::parse(&line).unwrap();
            let start = Start {
                folder: None,
                starters: &[],
                var: &|_| None,
            };
            assert!(walk(&script, &start).is_err());
        }
    }

    #[test]
    fn a_chain_with_cd_that_has_ended_leaves_what_follows_astray() {
        for line in ["cd a && y; x", "cd a && y\nx", "cd a && y || z; x"] {
            assert!(step(line, "x").astray, "{line}");
        }
        for line in [
            "cd a && x",
            "cd a && y || exit 1; x",
            "set -e; cd a && y; x",
            "(cd a && y); x",
            "cd a && y; cd b && x",
            "if cd a && y; then z; fi; x",
        ] {
            assert!(!step(line, "x").astray, "{line}");
        }
    }
}

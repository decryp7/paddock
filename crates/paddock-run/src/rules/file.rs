//! A project's rules file: which rules hold there and what each says, read once into typed rules. A rule that is not in the file does not
//! hold.
//!
//! It is read strictly: an unknown key, an unknown rule or kind, a tool that is not declared, an empty reason or list or a repeated id is a
//! [`ConfigError`] that names the rule. Half a file is no file.
//!
//! ```toml
//! [[tool]]                       # a program the rules speak of
//! name = "installer"
//! commands = ["rustup", "*/rustup"]  # the words that start it; `*` stands for any text
//! valued = ["--config"]          # its options that take the next word as their value (optional)
//! runs_what_follows = true       # `tool ... -- command` starts that command (optional)
//!
//! [[rule]]
//! id = "no-installs"
//! kind = "arguments"             # the tool is called with one of `starts`: its first word, then the others somewhere behind it
//! tool = "installer"
//! starts = [["update"], ["toolchain", "add"], ["default", "*"]]   # `[]`: any call
//! any_case = true                # `starts`, in small letters, means the words in any case (optional)
//! unless = ["--help"]            # not a call with one of these options (optional)
//! reason = "Agents don't install toolchains."
//! instead = "Stop and say what is missing."
//! ```
//!
//! The other kinds: `pipe-into` (the output of the tool, called like this, goes through one of `into`), `wrapped-by` (one of `wrappers` stands before the tool) and
//! `built-in`: a rule of this crate, by its id. That one says itself what it saw; `instead` is the project's next step and `reason`, when
//! given, why it matters there. Some take `names`: what they protect in this project.

use super::lex::{Item, Script, Sep, Simple, Word, basename, without_ending};
use super::{Ask, NAMED, Rule, built_in};
use std::collections::HashSet;

/// The largest rules file read.
pub const MAX_FILE: usize = 256 * 1024;

/// Why a rules file was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "command rules: {}", self.0)
    }
}

/// A program the rules speak of.
#[derive(Debug, Clone, Default)]
struct Tool {
    name: String,
    commands: Vec<String>,
    valued: Vec<String>,
}

impl Tool {
    fn is(&self, word: &Word) -> bool {
        self.commands
            .iter()
            .any(|p| glob(p, without_ending(&word.text)))
    }
}

/// The calls of a tool that a rule means.
struct Call {
    tool: Tool,
    starts: Vec<Vec<String>>,
    any_case: bool,
    unless: Vec<String>,
}

/// When a rule refuses.
enum When {
    PipeInto(Call, Vec<String>),
    WrappedBy(Tool, Vec<String>),
    Arguments(Call),
    BuiltIn(Box<dyn Rule>),
}

/// One rule that holds.
struct Held {
    id: String,
    when: When,
    /// Why, and what to do instead, in the project's words.
    words: String,
}

/// The rules that hold in one project.
#[derive(Default)]
pub struct Rules {
    held: Vec<Held>,
    /// The words that start a program which starts the command behind its `--`.
    starters: Vec<String>,
}

/// `*` matches any text; everything else is literal.
pub(super) fn glob(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if parts.len() == 1 {
        return pattern == text;
    }
    if !text.starts_with(first)
        || !text[first.len()..].ends_with(last)
        || text.len() < first.len() + last.len()
    {
        return false;
    }
    let mut rest = &text[first.len()..text.len() - last.len()];
    for mid in &parts[1..parts.len() - 1] {
        match rest.find(mid) {
            Some(at) => rest = &rest[at + mid.len()..],
            None => return false,
        }
    }
    true
}

fn any(words: &[Word], names: &[String]) -> bool {
    words
        .first()
        .is_some_and(|w| names.iter().any(|n| basename(&w.text) == n))
}

/// The words of `call` (behind the tool) that are no options, from the subcommand on.
fn plain<'a>(call: &'a [Word], valued: &[String]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut words = call.iter().map(|w| w.text.as_str());
    while let Some(w) = words.next() {
        let option = w.starts_with('-') || (out.is_empty() && w.starts_with('+'));
        if !option {
            out.push(w);
        } else if valued.iter().any(|v| v == w) {
            words.next();
        }
    }
    out
}

/// Whether `call` begins with the first word of `start` and has the others behind it, in their order.
fn begins(call: &[String], start: &[String]) -> bool {
    let Some((first, others)) = start.split_first() else {
        return true;
    };
    let mut call = call.iter();
    call.next().is_some_and(|w| glob(first, w)) && others.iter().all(|o| call.any(|w| glob(o, w)))
}

impl Call {
    /// Whether `words` are such a call.
    fn is(&self, words: &[Word]) -> bool {
        let Some((_, args)) = words.split_first().filter(|(p, _)| self.tool.is(p)) else {
            return false;
        };
        // What stands behind `--` belongs to another program.
        let mut own = args.iter().take_while(|w| w.text != "--");
        if own.any(|w| self.unless.contains(&w.text)) {
            return false;
        }
        let word = |w: &str| match self.any_case {
            true => w.to_lowercase(),
            false => w.to_string(),
        };
        let call: Vec<String> = plain(args, &self.tool.valued)
            .into_iter()
            .map(word)
            .collect();
        self.starts.iter().any(|s| begins(&call, s))
    }
}

/// Whether a pipeline of `script` has such a `call`, and one of `into` behind it.
fn piped_into(script: &Script, call: &Call, into: &[String]) -> bool {
    let mut behind_it = false;
    script.items.iter().any(|item| match item {
        Item::Cmd(cmd) => {
            let hit = behind_it && any(cmd.command(), into);
            behind_it |= call.is(cmd.command());
            hit
        }
        Item::Sep(Sep::Pipe) | Item::Enter | Item::Leave => false,
        Item::Sep(_) => {
            behind_it = false;
            false
        }
    })
}

fn wrapped(cmd: &Simple, tool: &Tool, wrappers: &[String]) -> bool {
    let wrapper = |w: &Word| !w.quoted && wrappers.iter().any(|n| basename(&w.text) == n);
    let at = cmd.words.iter().position(wrapper);
    at.is_some_and(|at| cmd.words[at + 1..].iter().any(|w| !w.quoted && tool.is(w)))
}

impl Rules {
    /// The first refusal of `ask`: the id of the rule and what the caller reads.
    pub(super) fn first(&self, ask: &Ask) -> Option<(String, String)> {
        self.held.iter().find_map(|r| {
            let script = ask.script;
            let hit = |found: bool| found.then(String::new);
            let seen = match &r.when {
                When::BuiltIn(rule) => rule.check(ask),
                When::PipeInto(call, into) => hit(piped_into(script?, call, into)),
                When::WrappedBy(tool, wrappers) => {
                    hit(script?.commands().any(|c| wrapped(c, tool, wrappers)))
                }
                When::Arguments(call) => hit(ask.steps.iter().any(|s| call.is(&s.words))),
            }?;
            let space = if seen.is_empty() { "" } else { " " };
            Some((r.id.clone(), format!("{seen}{space}{}", r.words)))
        })
    }

    /// The words that start a program which starts the command behind its `--`.
    pub(super) fn starters(&self) -> &[String] {
        &self.starters
    }

    /// How many rules hold.
    pub fn len(&self) -> usize {
        self.held.len()
    }

    /// Whether none does.
    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    /// Reads a rules file.
    ///
    /// # Errors
    ///
    /// The first thing in it that is not understood.
    pub fn parse(text: &str) -> Result<Rules, ConfigError> {
        if text.len() > MAX_FILE {
            return err(format!("the file is over {} KiB", MAX_FILE >> 10));
        }
        // What a rule says is printed into terminals.
        if text
            .chars()
            .any(|c| c.is_control() && !"\n\r\t".contains(c))
        {
            return err("the file has a control character".into());
        }
        let root: toml::Table = text
            .parse()
            .map_err(|e| ConfigError(format!("not TOML: {e}")))?;
        if let Some(bad) = root.keys().find(|k| !matches!(k.as_str(), "tool" | "rule")) {
            return err(format!("unknown key `{bad}` (allowed: tool, rule)"));
        }
        let mut out = Rules::default();
        let mut tools: Vec<Tool> = Vec::new();
        for t in tables(&root, "tool")? {
            let f = Fields::of(
                t,
                "tool",
                "name",
                &["commands", "valued", "runs_what_follows"],
            )?;
            let tool = Tool {
                name: f.name.clone(),
                commands: f.strings("commands")?,
                valued: f.strings_or_none("valued")?,
            };
            if f.is_true("runs_what_follows")? {
                out.starters.extend(tool.commands.clone());
            }
            if tools.iter().any(|t| t.name == tool.name) {
                return f.err("the name is used twice");
            }
            tools.push(tool);
        }
        let mut ids = HashSet::new();
        for t in tables(&root, "rule")? {
            // What is missing or no text here is refused below, by the kind and by `Fields::of`.
            let text = |key| t.get(key).and_then(toml::Value::as_str).unwrap_or("");
            let (id, kind) = (text("id"), text("kind"));
            let keys: &[&str] = match kind {
                "pipe-into" => &["tool", "starts", "any_case", "unless", "into"],
                "wrapped-by" => &["tool", "wrappers"],
                "arguments" => &["tool", "starts", "any_case", "unless"],
                "built-in" if NAMED.contains(&id) => &["names"],
                "built-in" => &[],
                _ => {
                    return err(format!(
                        "unknown kind `{kind}` (allowed: arguments, built-in, pipe-into, wrapped-by)"
                    ));
                }
            };
            let keys = [&["kind", "reason", "instead"], keys].concat();
            let f = Fields::of(t, "rule", "id", &keys)?;
            if !ids.insert(f.name.clone()) {
                return f.err("the id is used twice");
            }
            let tool = || {
                let name = f.string("tool")?;
                let tool = tools.iter().find(|t| t.name == name).cloned();
                tool.ok_or_else(|| f.wrong(&format!("tool `{name}` is not declared")))
            };
            let call = || {
                let (starts, any_case) = (f.lists("starts")?, f.is_true("any_case")?);
                if any_case && starts.iter().flatten().any(|w| *w != w.to_lowercase()) {
                    // It would never be met, and the rule would hold nothing.
                    return f.err("with `any_case`, `starts` is written in small letters");
                }
                Ok(Call {
                    tool: tool()?,
                    starts,
                    any_case,
                    unless: f.strings_or_none("unless")?,
                })
            };
            let names = match NAMED.contains(&id) {
                true => f.strings("names")?,
                false => Vec::new(),
            };
            let when = match kind {
                "pipe-into" => When::PipeInto(call()?, f.strings("into")?),
                "wrapped-by" => When::WrappedBy(tool()?, f.strings("wrappers")?),
                "arguments" => When::Arguments(call()?),
                _ => match built_in(&f.name, &names) {
                    Some(rule) => When::BuiltIn(rule),
                    None => return f.err("there is no built-in rule of this name"),
                },
            };
            let mut words = f.string("instead")?;
            if kind != "built-in" || t.contains_key("reason") {
                words = format!("{} {words}", f.string("reason")?);
            }
            out.held.push(Held {
                id: f.name,
                when,
                words,
            });
        }
        if out.is_empty() {
            return err("there is no [[rule]] in the file".into());
        }
        Ok(out)
    }
}

fn err<T>(msg: String) -> Result<T, ConfigError> {
    Err(ConfigError(msg))
}

/// The tables of `key`.
fn tables<'a>(root: &'a toml::Table, key: &str) -> Result<Vec<&'a toml::Table>, ConfigError> {
    let Some(v) = root.get(key) else {
        return Ok(Vec::new());
    };
    let items: Option<Vec<_>> = v
        .as_array()
        .and_then(|items| items.iter().map(toml::Value::as_table).collect());
    items.ok_or_else(|| ConfigError(format!("`{key}` must be written as [[{key}]]")))
}

/// One table, with what it is for the errors.
struct Fields<'a> {
    table: &'a toml::Table,
    what: &'static str,
    name: String,
}

impl<'a> Fields<'a> {
    /// `table`, named by its key `name`, with no key but that and `allowed`.
    fn of(
        table: &'a toml::Table,
        what: &'static str,
        name: &str,
        allowed: &[&str],
    ) -> Result<Fields<'a>, ConfigError> {
        let mut f = Fields {
            table,
            what,
            name: "?".into(),
        };
        f.name = f.string(name)?;
        match table
            .keys()
            .find(|k| *k != name && !allowed.contains(&k.as_str()))
        {
            Some(bad) => f.err(&format!("unknown key `{bad}`")),
            None => Ok(f),
        }
    }

    fn wrong(&self, why: &str) -> ConfigError {
        ConfigError(format!("{} `{}`: {why}", self.what, self.name))
    }

    fn err<T>(&self, why: &str) -> Result<T, ConfigError> {
        Err(self.wrong(why))
    }

    fn string(&self, key: &str) -> Result<String, ConfigError> {
        let text = self.table.get(key).and_then(toml::Value::as_str);
        let text = text.filter(|s| !s.trim().is_empty()).map(str::to_string);
        text.ok_or_else(|| self.wrong(&format!("`{key}` is needed, as a text that is not empty")))
    }

    fn strings(&self, key: &str) -> Result<Vec<String>, ConfigError> {
        let list = self.table.get(key).and_then(texts);
        list.filter(|l| !l.is_empty())
            .ok_or_else(|| self.wrong(&format!("`{key}` is needed, as a list of texts")))
    }

    fn strings_or_none(&self, key: &str) -> Result<Vec<String>, ConfigError> {
        match self.table.contains_key(key) {
            true => self.strings(key),
            false => Ok(Vec::new()),
        }
    }

    fn is_true(&self, key: &str) -> Result<bool, ConfigError> {
        match self.table.get(key) {
            None => Ok(false),
            Some(toml::Value::Boolean(yes)) => Ok(*yes),
            Some(_) => self.err(&format!("`{key}` is true or false")),
        }
    }

    fn lists(&self, key: &str) -> Result<Vec<Vec<String>>, ConfigError> {
        let lists = self.table.get(key).and_then(toml::Value::as_array);
        let lists: Option<Vec<_>> = lists.and_then(|l| l.iter().map(texts).collect());
        lists
            .filter(|l| !l.is_empty())
            .ok_or_else(|| self.wrong(&format!("`{key}` is needed, as a list of lists of texts")))
    }
}

/// A list of texts that are not empty.
fn texts(v: &toml::Value) -> Option<Vec<String>> {
    let text = |v: &toml::Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
    v.as_array()?.iter().map(text).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
[[tool]]
name = "t"
commands = ["t", "*/t"]
valued = ["--with"]
[[tool]]
name = "starter"
commands = ["*/dev"]
runs_what_follows = true
[[rule]]
id = "r"
kind = "arguments"
tool = "t"
starts = [["update"], ["self", "update"], ["add", "big*"]]
reason = "why"
instead = "how"
"#;

    #[test]
    fn a_file_that_is_not_understood_in_full_is_refused_and_says_where() {
        assert_eq!(Rules::parse(FILE).map(|r| r.len()).unwrap(), 1);
        let again = format!("{FILE}{}", &FILE[FILE.find("[[rule]]").unwrap()..]);
        for (from, to, said) in [
            ("[[tool]]", "[[tool", "not TOML"),
            ("[[tool]]", "[[tools]]", "unknown key `tools`"),
            ("[[tool]]\nname = \"t\"", "[tool]\nname = \"t\"", ""),
            ("starts =", "start =", "unknown key `start`"),
            (
                "name = \"starter\"",
                "name = \"t\"",
                "the name is used twice",
            ),
            (
                "starts = [[\"update\"]",
                "any_case = true\nstarts = [[\"Update\"]",
                "small letters",
            ),
            (
                "runs_what_follows = true",
                "runs_what_follows = 1",
                "true or false",
            ),
            ("[\"update\"], ", "[\"update\", 1], ", "list of lists"),
            (
                "[[\"update\"], [\"self\", \"update\"], [\"add\", \"big*\"]]",
                "[]",
                "list of lists",
            ),
            ("tool = \"t\"", "tool = \"u\"", "tool `u` is not declared"),
            ("\"why\"", "\" \"", "`reason` is needed"),
            ("instead = \"how\"", "", "`instead` is needed"),
            ("\"arguments\"", "\"sideways\"", "unknown kind `sideways`"),
            (
                "commands = [\"t\", \"*/t\"]",
                "commands = []",
                "`commands` is needed",
            ),
            ("\"why\"", "\"w\u{1b}[1mhy\"", "control character"),
        ] {
            assert!(FILE.contains(from), "{from}");
            let e = Rules::parse(&FILE.replacen(from, to, 1)).err();
            let e = e.unwrap_or_else(|| panic!("{to} was taken")).to_string();
            assert!(e.contains(said), "{said}: {e}");
        }
        let said = |text: &str| Rules::parse(text).err().unwrap().to_string();
        assert!(said(&again).contains("rule `r`: the id is used twice"));
        assert!(said("").contains("no [[rule]]"));
        assert!(said(&"#".repeat(MAX_FILE + 1)).contains("over 256 KiB"));
        let built_in = "[[rule]]\nid='x'\nkind='built-in'\ninstead='y'\n";
        assert!(said(built_in).contains("no built-in rule"));
        assert!(Rules::parse(&built_in.replace("'x'", "'no-force-push'")).is_ok());
    }

    #[test]
    fn a_call_of_a_tool_is_judged_by_its_first_words() {
        let rules = Rules::parse(FILE).unwrap();
        let refused = |line: &str| {
            crate::rules::try_out::asked(line, &rules.starters, |ask| rules.first(ask))
        };
        assert_eq!(refused("t update"), Some(("r".into(), "why how".into())));
        for yes in [
            "/bin/t -v update --now",
            "t +old --with x update",
            "t self update",
            "t add --quick bigger",
            "t add small bigger",
            "FOO=1 env -u X t update",
            "xargs -n 1 t update",
            "./dev run --name x -- t update",
            "sh -c 't update'",
            "'t' update",
        ] {
            assert!(refused(yes).is_some(), "{yes}");
        }
        for no in [
            "t",
            "t list update",
            "t --with update",
            "t self",
            "t add small",
            "echo t update",
            "t2 update",
            "./dev run -- echo t update",
        ] {
            assert!(refused(no).is_none(), "{no}");
        }
    }

    #[test]
    fn globs_match_the_whole_word() {
        for (pattern, text, want) in [
            ("*/dev", "./dev", true),
            ("*/dev", "/a/b/dev", true),
            ("*/dev", "dev", false),
            ("*/dev", "./dev2", false),
            ("dev-*", "dev-x", true),
            ("a*b*c", "aXbYc", true),
            ("a*b*c", "acb", false),
        ] {
            assert_eq!(glob(pattern, text), want, "{pattern} {text}");
        }
    }
}

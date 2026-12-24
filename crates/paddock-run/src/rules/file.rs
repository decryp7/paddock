//! A project's own command rules: one TOML file parsed once into typed rules (the engine is generic, the project's file says what to
//! refuse).
//!
//! Parse at the edge: an unknown key, a [[rule]] naming a tool that is not declared, an empty reason or list, or a repeated id is a
//! [`ConfigError`] that names the rule.

use super::Rule;
use super::decision::Denial;
use super::input::ToolCall;
use super::lex::{Item, Script, Sep, Simple, basename};
use std::collections::HashSet;

/// Why a rules file was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "agent command rules: {}", self.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    PipeInto,
    WrappedBy,
}

/// One refusal, typed.
#[derive(Debug, Clone)]
pub struct DataRule {
    id: &'static str,
    kind: Kind,
    commands: Vec<String>,
    names: Vec<String>,
    reason: String,
}

/// `*` matches any text; everything else is literal.
fn glob(pattern: &str, text: &str) -> bool {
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

impl DataRule {
    fn runs_tool(&self, cmd: &Simple) -> bool {
        cmd.command()
            .first()
            .is_some_and(|w| !w.quoted && self.commands.iter().any(|p| glob(p, &w.text)))
    }

    fn is_named(&self, cmd: &Simple) -> bool {
        cmd.command()
            .first()
            .is_some_and(|w| self.names.iter().any(|n| basename(&w.text) == n))
    }

    fn matches(&self, script: &Script) -> bool {
        match self.kind {
            Kind::WrappedBy => script.commands().any(|cmd| {
                let words = &cmd.words;
                words
                    .iter()
                    .position(|w| !w.quoted && self.names.iter().any(|n| basename(&w.text) == n))
                    .is_some_and(|k| {
                        words[k + 1..]
                            .iter()
                            .any(|w| !w.quoted && self.commands.iter().any(|p| glob(p, &w.text)))
                    })
            }),
            Kind::PipeInto => {
                let mut in_pipeline = false;
                for item in &script.items {
                    match item {
                        Item::Cmd(cmd) => {
                            if in_pipeline && self.is_named(cmd) {
                                return true;
                            }
                            if self.runs_tool(cmd) {
                                in_pipeline = true;
                            }
                        }
                        Item::Sep(Sep::Pipe) | Item::Enter | Item::Leave => {}
                        Item::Sep(_) => in_pipeline = false,
                    }
                }
                false
            }
        }
    }
}

impl Rule for DataRule {
    fn id(&self) -> &'static str {
        self.id
    }

    fn check(&self, _call: &ToolCall, script: Option<&Script>) -> Option<Denial> {
        self.matches(script?).then(|| Denial {
            rule: self.id,
            reason: self.reason.clone(),
        })
    }
}

fn err<T>(msg: String) -> Result<T, ConfigError> {
    Err(ConfigError(msg))
}

/// The tables of `key`, refusing keys outside `allowed` (a typo must not silently drop a field).
fn tables<'a>(
    root: &'a toml::Table,
    key: &str,
    allowed: &[&str],
) -> Result<Vec<&'a toml::Table>, ConfigError> {
    let Some(v) = root.get(key) else {
        return Ok(Vec::new());
    };
    let Some(items) = v.as_array() else {
        return err(format!("`{key}` must be an array of tables ([[{key}]])"));
    };
    let mut out = Vec::new();
    for item in items {
        let Some(t) = item.as_table() else {
            return err(format!("`{key}` must be an array of tables ([[{key}]])"));
        };
        if let Some(bad) = t.keys().find(|k| !allowed.contains(&k.as_str())) {
            return err(format!(
                "unknown field `{bad}` in [[{key}]] (allowed: {})",
                allowed.join(", ")
            ));
        }
        out.push(t);
    }
    Ok(out)
}

fn string(t: &toml::Table, what: &str, key: &str) -> Result<String, ConfigError> {
    match t.get(key).and_then(toml::Value::as_str) {
        Some(s) if !s.trim().is_empty() => Ok(s.to_string()),
        _ => err(format!(
            "{what}: `{key}` is needed and must be a non-empty string"
        )),
    }
}

fn strings(t: &toml::Table, what: &str, key: &str) -> Result<Vec<String>, ConfigError> {
    let list = t.get(key).and_then(toml::Value::as_array);
    let out: Vec<String> = list
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if out.is_empty() || out.len() != list.map_or(0, Vec::len) || out.iter().any(|s| s.is_empty()) {
        return err(format!(
            "{what}: `{key}` is needed and must be a non-empty list of non-empty strings"
        ));
    }
    Ok(out)
}

/// Parses a rules file into typed rules.
pub fn parse(text: &str) -> Result<Vec<DataRule>, ConfigError> {
    let root: toml::Table = text
        .parse()
        .map_err(|e| ConfigError(format!("not TOML: {e}")))?;
    if let Some(bad) = root.keys().find(|k| !matches!(k.as_str(), "tool" | "rule")) {
        return err(format!(
            "unknown top-level key `{bad}` (allowed: tool, rule)"
        ));
    }
    let mut tools: Vec<(String, Vec<String>)> = Vec::new();
    for t in tables(&root, "tool", &["name", "commands"])? {
        let name = string(t, "a [[tool]]", "name")?;
        let commands = strings(t, &format!("tool `{name}`"), "commands")?;
        tools.push((name, commands));
    }
    let mut ids = HashSet::new();
    let mut rules = Vec::new();
    for t in tables(
        &root,
        "rule",
        &[
            "id", "kind", "tool", "into", "wrappers", "reason", "instead",
        ],
    )? {
        let id = string(t, "a [[rule]]", "id")?;
        let what = format!("rule `{id}`");
        if !ids.insert(id.clone()) {
            return err(format!("{what}: the id is used twice"));
        }
        let (kind, key) = match string(t, &what, "kind")?.as_str() {
            "pipe-into" => (Kind::PipeInto, "into"),
            "wrapped-by" => (Kind::WrappedBy, "wrappers"),
            other => {
                return err(format!(
                    "{what}: unknown kind `{other}` (allowed: pipe-into, wrapped-by)"
                ));
            }
        };
        let tool = string(t, &what, "tool")?;
        let Some((_, commands)) = tools.iter().find(|(n, _)| *n == tool) else {
            return err(format!("{what}: tool `{tool}` is not declared"));
        };
        let names = strings(t, &what, key)?;
        let reason = string(t, &what, "reason")?;
        let instead = string(t, &what, "instead")?;
        rules.push(DataRule {
            // One leak per rule per process: the rules are parsed once .
            id: Box::leak(id.into_boxed_str()),
            kind,
            commands: commands.clone(),
            names,
            reason: format!("{reason} {instead}"),
        });
    }
    Ok(rules)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bad_file_fails_clearly() {
        let tool = "[[tool]]\nname='t'\ncommands=['*/t']\n";
        let rule = |extra: &str| {
            format!(
                "{tool}[[rule]]\nid='r'\nkind='pipe-into'\ntool='t'\nreason='why'\ninstead='how'\n{extra}"
            )
        };
        assert!(parse(&rule("into=['tail']\n")).is_ok());
        for (text, needle) in [
            ("not toml [", "not TOML"),
            (&rule(""), "`into` is needed"),
            (&rule("into=['tail']\nbogus=1\n"), "unknown field `bogus`"),
            (
                &format!(
                    "{}into=['tail']\n[[rule]]\nid='r'\nkind='pipe-into'\ntool='t'\ninto=['x']\nreason='a'\ninstead='b'\n",
                    rule("")
                ),
                "used twice",
            ),
            (
                &rule("into=['tail']\n").replace("tool='t'\nreason", "tool='nope'\nreason"),
                "tool `nope` is not declared",
            ),
            (
                &rule("into=['tail']\n").replace("reason='why'", "reason=''"),
                "`reason` is needed",
            ),
            (
                &rule("into=['tail']\n").replace("'pipe-into'", "'sideways'"),
                "unknown kind `sideways`",
            ),
            (
                &rule("into=['tail']\n").replace("commands=['*/t']", "commands=[]"),
                "`commands` is needed",
            ),
        ] {
            let e = parse(text).unwrap_err().to_string();
            assert!(e.contains(needle), "{needle}: {e}");
        }
    }

    #[test]
    fn globs_match_the_whole_word() {
        assert!(
            glob("*/dev", "./dev")
                && glob("*/dev", "/a/b/dev")
                && !glob("*/dev", "dev")
                && !glob("*/dev", "./dev2")
        );
        assert!(
            glob("paddock-dev-*", "paddock-dev-x")
                && glob("a*b*c", "aXbYc")
                && !glob("a*b*c", "acb")
        );
    }
}

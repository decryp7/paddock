//! The hook's data-driven rules: `docs/agent-command-rules.toml` parsed once into typed rules (ER-62: the engine is generic, a
//! project's own file says what to refuse). The schema is documented at the top of that file.
//!
//! Parse at the edge: an unknown key, a [[rule]] naming a tool that is not declared, an empty reason or list, or a repeated id is a
//! [`ConfigError`] that names the rule. The hook embeds the repository's file; a file that fails to parse gives one log line and no
//! data rules (the hard-coded rules still run), and a test fails on it.
//!
//! Still hard-coded (one file each under `rules/`; each can move here as a new `kind`): no-pgrep-wait, no-force-push,
//! no-unbounded-wait, no-unscoped-cleanup, no-kill-by-name, no-plain-cargo-test.

use super::decision::Denial;
use super::input::ToolCall;
use super::lex::{Item, Script, Sep, Simple, basename};
use super::rules::Rule;
use std::collections::HashSet;
use std::sync::OnceLock;

/// The repository's rules file, embedded.
pub const EMBEDDED: &str = include_str!("../../../../docs/agent-command-rules.toml");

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
    if !text.starts_with(first) || !text[first.len()..].ends_with(last) || text.len() < first.len() + last.len() {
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
fn tables<'a>(root: &'a toml::Table, key: &str, allowed: &[&str]) -> Result<Vec<&'a toml::Table>, ConfigError> {
    let Some(v) = root.get(key) else { return Ok(Vec::new()) };
    let Some(items) = v.as_array() else {
        return err(format!("`{key}` must be an array of tables ([[{key}]])"));
    };
    let mut out = Vec::new();
    for item in items {
        let Some(t) = item.as_table() else {
            return err(format!("`{key}` must be an array of tables ([[{key}]])"));
        };
        if let Some(bad) = t.keys().find(|k| !allowed.contains(&k.as_str())) {
            return err(format!("unknown field `{bad}` in [[{key}]] (allowed: {})", allowed.join(", ")));
        }
        out.push(t);
    }
    Ok(out)
}

fn string(t: &toml::Table, what: &str, key: &str) -> Result<String, ConfigError> {
    match t.get(key).and_then(toml::Value::as_str) {
        Some(s) if !s.trim().is_empty() => Ok(s.to_string()),
        _ => err(format!("{what}: `{key}` is needed and must be a non-empty string")),
    }
}

fn strings(t: &toml::Table, what: &str, key: &str) -> Result<Vec<String>, ConfigError> {
    let list = t.get(key).and_then(toml::Value::as_array);
    let out: Vec<String> = list
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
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
    let root: toml::Table = text.parse().map_err(|e| ConfigError(format!("not TOML: {e}")))?;
    if let Some(bad) = root.keys().find(|k| !matches!(k.as_str(), "tool" | "rule")) {
        return err(format!("unknown top-level key `{bad}` (allowed: tool, rule)"));
    }
    let mut tools: Vec<(String, Vec<String>)> = Vec::new();
    for t in tables(&root, "tool", &["name", "commands"])? {
        let name = string(t, "a [[tool]]", "name")?;
        let commands = strings(t, &format!("tool `{name}`"), "commands")?;
        tools.push((name, commands));
    }
    let mut ids = HashSet::new();
    let mut rules = Vec::new();
    for t in tables(&root, "rule", &["id", "kind", "tool", "into", "wrappers", "reason", "instead"])? {
        let id = string(t, "a [[rule]]", "id")?;
        let what = format!("rule `{id}`");
        if !ids.insert(id.clone()) {
            return err(format!("{what}: the id is used twice"));
        }
        let (kind, key) = match string(t, &what, "kind")?.as_str() {
            "pipe-into" => (Kind::PipeInto, "into"),
            "wrapped-by" => (Kind::WrappedBy, "wrappers"),
            other => return err(format!("{what}: unknown kind `{other}` (allowed: pipe-into, wrapped-by)")),
        };
        let tool = string(t, &what, "tool")?;
        let Some((_, commands)) = tools.iter().find(|(n, _)| *n == tool) else {
            return err(format!("{what}: tool `{tool}` is not declared"));
        };
        let names = strings(t, &what, key)?;
        let reason = string(t, &what, "reason")?;
        let instead = string(t, &what, "instead")?;
        rules.push(DataRule {
            // One leak per rule per process: the rules are parsed once ([`data_rules`]).
            id: Box::leak(id.into_boxed_str()),
            kind,
            commands: commands.clone(),
            names,
            reason: format!("{reason} {instead}"),
        });
    }
    Ok(rules)
}

/// The embedded file's rules, parsed once. A file that does not parse gives no rules and one log line.
pub fn data_rules() -> &'static [DataRule] {
    static RULES: OnceLock<Vec<DataRule>> = OnceLock::new();
    RULES.get_or_init(|| match parse(EMBEDDED) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("paddock-dev hook: data rules not loaded ({e})");
            Vec::new()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (command, rule that refuses it or "" for allowed).
    const TABLE: &[(&str, &str)] = &[
        ("./dev check --pre-push | tail -20", "no-dev-pipe"),
        ("./dev check --pre-push 2>&1 | tail -20", "no-dev-pipe"),
        ("./dev throttle -- cargo nextest run | head -50", "no-dev-pipe"),
        ("./dev plan origin/main --explain | less", "no-dev-pipe"),
        ("./dev plan | grep x | tail -5", "no-dev-pipe"),
        ("cd /x && ./dev gates check | tail", "no-dev-pipe"),
        ("/work/checkout/dev check | tail -3", "no-dev-pipe"),
        ("~/.paddock-dev/bin/abc123/paddock-dev-aarch64 check | tail", "no-dev-pipe"),
        ("/home/u/.paddock-dev/bin/h/paddock-dev-x86_64 plan |& head", "no-dev-pipe"),
        ("x=$(./dev plan | tail -1)", "no-dev-pipe"),
        ("timeout 600 ./dev check --pre-push", "no-dev-timeout"),
        ("gtimeout -k 5 600 ./dev throttle -- cargo build", "no-dev-timeout"),
        ("timeout 60 ~/.paddock-dev/bin/h/paddock-dev-aarch64 plan", "no-dev-timeout"),
        ("./dev check --pre-push > /tmp/log 2>&1", ""),
        ("./dev check --pre-push 2>&1 | grep error", ""),
        ("./dev check --pre-push", ""),
        ("./dev wait --ci-run 5 --max 10m", ""),
        ("./dev plan; tail -20 /tmp/log", ""),
        ("./dev plan && tail -20 /tmp/log", ""),
        ("tail -20 run.log", ""),
        ("git log | head -5", ""),
        ("timeout 5 sleep 1", ""),
        ("ls /dev | head", ""),
        ("echo './dev x | tail'", ""),
        ("git commit -m 'fix ./dev | tail'", ""),
    ];

    fn call() -> ToolCall {
        ToolCall::parse(r#"{"tool_name":"Bash","tool_input":{}}"#).unwrap()
    }

    #[test]
    fn the_embedded_file_parses() {
        let rules = parse(EMBEDDED).unwrap();
        assert_eq!(rules.iter().map(|r| r.id).collect::<Vec<_>>(), ["no-dev-pipe", "no-dev-timeout"]);
    }

    #[test]
    fn the_table_of_commands_gets_its_verdict() {
        for (cmd, want) in TABLE {
            let script = Script::parse(cmd).unwrap();
            let got = data_rules()
                .iter()
                .find_map(|r| r.check(&call(), Some(&script)))
                .map_or("", |d| d.rule);
            assert_eq!(got, *want, "{cmd}");
        }
    }

    #[test]
    fn the_reasons_name_the_run_log_and_the_bounded_wait() {
        for cmd in ["./dev plan | tail", "timeout 5 ./dev plan"] {
            let script = Script::parse(cmd).unwrap();
            let r = data_rules().iter().find_map(|r| r.check(&call(), Some(&script))).unwrap().reason;
            assert!(r.contains("run log") && r.contains("./dev wait --max"), "{cmd}: {r}");
        }
    }

    #[test]
    fn the_hook_refuses_end_to_end_with_the_blocked_line_first() {
        let input = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": "echo hi && ./dev check | tail"}}).to_string();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        crate::hook::pre_tool_use(&mut input.as_bytes(), &mut out, &mut err);
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        let msg = v["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap();
        assert!(
            msg.starts_with("BLOCKED: nothing in this command ran (not even the parts before"),
            "{msg}"
        );
        assert!(String::from_utf8(err).unwrap().contains("denied by no-dev-pipe"));
    }

    #[test]
    fn a_bad_file_fails_clearly() {
        let tool = "[[tool]]\nname='t'\ncommands=['*/t']\n";
        let rule = |extra: &str| format!("{tool}[[rule]]\nid='r'\nkind='pipe-into'\ntool='t'\nreason='why'\ninstead='how'\n{extra}");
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
            (&rule("into=['tail']\n").replace("reason='why'", "reason=''"), "`reason` is needed"),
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
        assert!(glob("*/dev", "./dev") && glob("*/dev", "/a/b/dev") && !glob("*/dev", "dev") && !glob("*/dev", "./dev2"));
        assert!(glob("paddock-dev-*", "paddock-dev-x") && glob("a*b*c", "aXbYc") && !glob("a*b*c", "acb"));
    }
}

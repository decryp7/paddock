//! C35: the UI never times out a running job (rule 12), and a call that is left untimed is a deliberate choice. Every entry in the
//! `untimed` list of a `withCallTimeout(...)` policy (`@decryp7/paddock-ui/ipc`) must be declared by the app in
//! `paddock.conformance.json` "untimedCommands": `{ "<method>": "<why: it starts a job / it waits for the user>" }`. A method that
//! merely takes long gets a generous `limits` entry instead. A declared command that no policy lists any more is stale.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C35-untimed-calls.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c35-*.json` and `tests/it/check_c35.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::{rx, trim, units};
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

static CALL: LazyLock<Regex> = LazyLock::new(|| rx(r"\bwithCallTimeout\s*(?:<[^>(]*>)?\s*\("));
static KEY: LazyLock<Regex> = LazyLock::new(|| rx(r"\buntimed\s*:\s*"));
static NAME: LazyLock<Regex> = LazyLock::new(|| rx(r"^[\w$.-]+$"));
static TS_FILE: LazyLock<Regex> = LazyLock::new(|| rx(r"\.[mc]?tsx?$"));
static SPEC_FILE: LazyLock<Regex> = LazyLock::new(|| rx(r"\.(?:spec|test)\.[mc]?tsx?$"));

/// The text between the bracket at byte `open` and its match (exclusive), or `None`.
fn balanced(text: &str, open: usize) -> Option<&str> {
    let bytes = text.as_bytes();
    let o = *bytes.get(open)?;
    let c = match o {
        b'(' => b')',
        b'[' => b']',
        b'{' => b'}',
        _ => return None,
    };
    let mut depth = 0usize;
    for (i, &b) in bytes.iter().enumerate().skip(open) {
        if b == o {
            depth += 1;
        } else if b == c {
            depth -= 1;
            if depth == 0 {
                return Some(&text[open + 1..i]);
            }
        }
    }
    None
}

/// One `withCallTimeout` policy: its line and its `untimed` names, or `None` when the list is not a literal array of strings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    /// The 1-based line of the call.
    pub line: usize,
    /// The names, or `None`.
    pub untimed: Option<Vec<String>>,
}

/// The name a list item is when it is a quoted literal (`'a'`, `"a"`, `` `a` ``).
fn literal_name(item: &str) -> Option<String> {
    let q = item.chars().next().filter(|c| matches!(c, '\'' | '"' | '`'))?;
    let inner = item.strip_prefix(q)?.strip_suffix(q)?;
    NAME.is_match(inner).then(|| inner.to_string())
}

/// The policies in a TypeScript source.
pub fn untimed_policies(source: &str) -> Vec<Policy> {
    let mut out = Vec::new();
    for m in CALL.find_iter(source) {
        let open = m.end() - 1;
        let Some(args) = balanced(source, open) else { continue };
        let line = source.as_bytes()[..m.start()].iter().filter(|b| **b == b'\n').count() + 1;
        let Some(key) = KEY.find(args) else {
            out.push(Policy {
                line,
                untimed: Some(Vec::new()),
            });
            continue;
        };
        let at = key.end();
        if args.as_bytes().get(at) != Some(&b'[') {
            out.push(Policy { line, untimed: None });
            continue;
        }
        let list = balanced(args, at).unwrap_or("");
        let names: Option<Vec<String>> = list.split(',').map(trim).filter(|s| !s.is_empty()).map(literal_name).collect();
        out.push(Policy { line, untimed: names });
    }
    out
}

/// The check.
pub struct C35;

impl Check for C35 {
    fn id(&self) -> &'static str {
        "C35"
    }

    fn rule(&self) -> u32 {
        12
    }

    fn title(&self) -> &'static str {
        "Untimed calls are declared job-starting or user-waiting commands"
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "app/src/ipc.ts",
                    "const a = 1;\nwithCallTimeout(base, { untimed: ['start_job'] });\nwithCallTimeout(base, { limits: {} });\nconst c = withCallTimeout(base, { untimed: names });\n",
                ),
                ("app/src/ipc.spec.ts", "withCallTimeout(base, { untimed: ['x'] });\n"),
                ("other/ipc.ts", "withCallTimeout(base, { untimed: ['y'] });\n"),
            ],
            expect: vec![("app/src/ipc.ts", 2), ("app/src/ipc.ts", 4)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut out = Vec::new();
        let declared = ctx.config().get("untimedCommands").as_object().cloned().unwrap_or_default();
        let mut used: HashSet<String> = HashSet::new();
        let root = format!("{}/", ctx.config().str("appDir"));
        let mut probes = 0;
        for f in ctx.files().iter() {
            if !f.starts_with(&root) || !TS_FILE.is_match(f) || SPEC_FILE.is_match(f) {
                continue;
            }
            probes += 1;
            let text = ctx.read(f).map(|t| t.to_string()).unwrap_or_default();
            if !text.contains("withCallTimeout") {
                continue;
            }
            for p in untimed_policies(&text) {
                let Some(names) = p.untimed else {
                    out.push(Finding::warn(
                        "C35",
                        12,
                        f,
                        p.line,
                        "the untimed list is not a literal array of method names, so it cannot be checked",
                        "Write untimed: [\"method\", ...] with string literals.",
                    ));
                    continue;
                };
                for name in names {
                    used.insert(name.clone());
                    match declared.get(&name) {
                        None => out.push(Finding::error(
                            "C35",
                            12,
                            f,
                            p.line,
                            format!("{name} is untimed but not declared in \"untimedCommands\" of paddock.conformance.json"),
                            "Declare it with the reason (it starts a job that reports through events, or it waits for the user); if it only takes long, give it a limit instead.",
                        )),
                        Some(why) => {
                            if why.as_str().is_none_or(|w| units(trim(w)) < 8) {
                                out.push(Finding::error(
                                    "C35",
                                    12,
                                    "paddock.conformance.json",
                                    1,
                                    format!("untimedCommands.{name} needs a reason (why the call is never timed out)"),
                                    "Write what the command does: starts a job, waits for the user, ...",
                                ));
                            }
                        }
                    }
                }
            }
        }
        for name in declared.keys() {
            if !used.contains(name) {
                out.push(Finding::warn(
                    "C35",
                    12,
                    "paddock.conformance.json",
                    1,
                    format!("untimedCommands.{name} is declared but no withCallTimeout policy lists it"),
                    "Remove the stale entry.",
                ));
            }
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} TypeScript files under {root} read"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_literal_list_is_read_and_anything_else_is_not() {
        let p = untimed_policies(
            "withCallTimeout<X>(b, { untimed: ['a', \"b.c\", `d` ] });\nwithCallTimeout(b, {});\nwithCallTimeout(b, { untimed: x });\nwithCallTimeout(b, { untimed: ['a', y] });",
        );
        let got: Vec<_> = p.iter().map(|p| (p.line, p.untimed.clone())).collect();
        assert_eq!(
            got,
            [
                (1, Some(vec!["a".to_string(), "b.c".into(), "d".into()])),
                (2, Some(vec![])),
                (3, None),
                (4, None)
            ]
        );
    }
}

//! The push row `main-reads` (`./dev check main-reads --range <base>..<commit>`, roadmap 1910): can the tool of `origin/main` read what the
//! branch brings? `./dev land` judges a branch with that tool, so a new key that only the branch's own tool knows stops the landing at its
//! end. The row says it at the push. It warns and stops nothing: a branch that carries the reader and its data is right to be pushed.
//!
//! It asks main's tool the two [`Question`]s that found every case that was tried (`docs/benchmarks.md`), side by side. Where main's tool
//! refuses, the branch's own tool is asked the same: only what it doesn't refuse is news ([`settle`]), for the rest a row of its own says it.
//! An answer is read from the JSON fields of the two commands, never from words, and one that can't be read is "not known", never "fine".
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::ci_tool::{Ran, ToolCall};
use paddock_cli::{CliError, Exit, Report};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The most characters that a warning shows of one refusal: main's text can hold a whole list. The table shows a warning up to 600.
const CAUSE_MOST: usize = 300;

/// What main's tool is asked about the branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Question {
    /// The planner's model at the base and at the commit.
    Model,
    /// The plan and the rows of the landing's push check. It lists them and runs none.
    Plan,
}

impl Question {
    const ALL: [Question; 2] = [Question::Model, Question::Plan];

    fn args(self, range: &str, base: &str) -> Vec<String> {
        let words: Vec<&str> = match self {
            Question::Model => vec!["--json", "check", "unresolved", "--range", range],
            Question::Plan => vec!["--json", "check", "--pre-push", "--base", base, "--set", "land", "--dry-run"],
        };
        words.into_iter().map(String::from).collect()
    }

    /// What the tool said, from how it ended and its JSON.
    fn read(self, ran: &Result<Ran, String>) -> Said {
        let ran = match ran {
            Ok(r) => r,
            Err(why) => return Said::NotKnown(format!("it could not be started: {why}")),
        };
        if ran.code.is_none() {
            return Said::NotKnown(format!("it was ended before it had answered ({})", ran.how));
        }
        let out = match &ran.stdout {
            Ok(out) => out,
            Err(why) => return Said::NotKnown(format!("its answer is not whole: {why}")),
        };
        let unread = |why: &str| Said::NotKnown(format!("its answer can't be read ({}): {why}", ran.how));
        let v: Value = match serde_json::from_str(out.trim()) {
            Ok(v) => v,
            Err(e) => return unread(&e.to_string()),
        };
        match (v["ok"].as_bool(), ran.success) {
            (Some(true), true) => match self {
                Question::Model if v["new"].is_u64() => Said::Reads,
                Question::Model => unread("it doesn't say how many new references there are"),
                Question::Plan => refused_rows(&v).unwrap_or_else(|why| unread(&why)),
            },
            (Some(false), false) => match (v["kind"].as_str(), v["error"].as_str()) {
                (Some(kind), Some(why)) if kind == Exit::Usage.name() => Said::TooOld(why.to_string()),
                (Some(_), Some(why)) => Said::Refuses(vec![Refusal {
                    row: None,
                    why: why.to_string(),
                }]),
                _ => unread("it names no error"),
            },
            _ => unread("what it says and its exit code don't fit together"),
        }
    }
}

/// The rows of a listed push check that say "broken" or "not measured". `Err`: an entry of a form that this program doesn't know.
fn refused_rows(v: &Value) -> Result<Said, String> {
    let rows = v["gates"].as_array().ok_or("it lists no rows")?;
    let mut refused = Vec::new();
    for r in rows {
        let (Some(id), Some(action)) = (r["id"].as_str(), r["action"].as_str()) else {
            return Err("a row has no id or no action".into());
        };
        match action {
            "run" | "skip" => {}
            "broken" | "not-measured" => refused.push(Refusal {
                row: Some(id.to_string()),
                why: format!("row {id}: {}", r["reason"].as_str().unwrap_or("it gives no reason")),
            }),
            other => return Err(format!("row {id} has the unknown action {other:?}")),
        }
    }
    Ok(if refused.is_empty() { Said::Reads } else { Said::Refuses(refused) })
}

/// One thing that a tool could not read.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Refusal {
    /// The row that says it; `None`: the tool gave no answer at all.
    row: Option<String>,
    why: String,
}

/// What one tool said to one [`Question`].
#[derive(Debug, Clone, PartialEq, Eq)]
enum Said {
    Reads,
    Refuses(Vec<Refusal>),
    /// It doesn't know the question; the text is its own.
    TooOld(String),
    NotKnown(String),
}

/// What the two tools' answers mean together.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    Reads,
    /// Main's tool refuses this, and the branch's own doesn't.
    OnlyMain(Vec<String>),
    /// Both refuse it.
    Both(Vec<String>),
    NotKnown {
        why: String,
        /// Main's tool lacks the question.
        too_old: bool,
    },
}

/// `own` is asked only when main's tool refuses. Own refusals are matched by row: a refusal without a row stands for everything.
fn settle(main: Said, own: impl FnOnce() -> Said) -> Found {
    let not_known = |why: String, too_old| Found::NotKnown { why, too_old };
    let refused = match main {
        Said::Reads => return Found::Reads,
        Said::NotKnown(why) => return not_known(why, false),
        Said::TooOld(why) => return not_known(format!("it is too old for the question ({why})"), true),
        Said::Refuses(r) => r,
    };
    let own = match own() {
        Said::Reads => Vec::new(),
        Said::Refuses(r) => r,
        Said::NotKnown(why) | Said::TooOld(why) => {
            return not_known(
                format!(
                    "it refuses ({}), and whether this branch's own tool does too is not known: {why}",
                    refused[0].why
                ),
                false,
            );
        }
    };
    let (both, only): (Vec<_>, Vec<_>) = refused
        .into_iter()
        .partition(|r| own.iter().any(|o| o.row.is_none() || o.row == r.row));
    let texts = |r: Vec<Refusal>| r.into_iter().map(|r| r.why).collect();
    if only.is_empty() {
        Found::Both(texts(both))
    } else {
        Found::OnlyMain(texts(only))
    }
}

/// The command: main's tool from the cache, and this program as the branch's own.
pub fn command(range: &str, root: Option<&Path>) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(root)?;
    let main = crate::tool_cache::of_main(&root).map(|(path, _)| path);
    let own = crate::tool_cache::self_exe().map_err(|e| e.to_string());
    let commit = crate::git::Git::new(&root).known_commit("refs/remotes/origin/main");
    let commit = crate::log_text::or_warn(commit, "main-reads: which commit origin/main is, is not known");
    let env = crate::git_env::without(&paddock_env::vars().collect());
    look(&root, range, commit.as_deref(), &main, &own, &env)
}

/// [`command`] with the two tools given.
fn look(
    root: &Path,
    range: &str,
    commit: Option<&str>,
    main: &Result<PathBuf, String>,
    own: &Result<PathBuf, String>,
    env: &HashMap<String, String>,
) -> Result<Report, CliError> {
    let base = match range.split_once("..") {
        Some((base, tip)) if !base.is_empty() && !tip.is_empty() && !tip.starts_with('.') => base,
        _ => return Err(CliError::usage(format!("`{range}` is no range; write <base>..<commit>."))),
    };
    let main = match main {
        Ok(m) => m,
        // It names the next step itself.
        Err(why) => return Ok(report(range, commit, vec![], Some(why))),
    };
    let ask = |tool: &Path, q: Question| {
        let call = ToolCall::new(tool.display().to_string())
            .args(q.args(range, base))
            .pass(crate::child_env::PASS.iter().copied())
            .cwd(root);
        q.read(&call.run(env, &mut std::io::stderr()))
    };
    let found = std::thread::scope(|s| {
        let asked = Question::ALL.map(|q| {
            s.spawn(move || {
                settle(ask(main, q), || match own {
                    Ok(own) => ask(own, q),
                    Err(why) => Said::NotKnown(why.clone()),
                })
            })
        });
        asked
            .into_iter()
            .map(|t| t.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
            .collect()
    });
    Ok(report(range, commit, found, None))
}

/// What the row says. Exit 5: main's tool can't read something; 6: it is not known; the push shows both as a warning.
fn report(range: &str, commit: Option<&str>, found: Vec<Found>, no_tool: Option<&str>) -> Report {
    let tool = format!(
        "main's tool (origin/main {})",
        commit.map_or("at an unknown commit", |c| &c[..c.len().min(12)])
    );
    let (mut refused, mut both, mut not_known) = (Vec::new(), Vec::new(), Vec::new());
    let mut outdated = false;
    for f in found {
        match f {
            Found::Reads => {}
            Found::OnlyMain(why) => refused.extend(why),
            Found::Both(why) => both.extend(why),
            Found::NotKnown { why, too_old } => {
                outdated |= too_old;
                if !not_known.contains(&why) {
                    not_known.push(why);
                }
            }
        }
    }
    let mut lines = Vec::new();
    let mut warn = |text: String| lines.push(format!("::warning::main-reads: {text}"));
    if !refused.is_empty() {
        warn(format!(
            "{tool} can't read what this branch brings, so ./dev land would stop: {}",
            shown(&refused)
        ));
        warn("Next: land the code that reads it first, in a branch of its own and without the new data (rule 135), then merge main here. If this branch brings nothing new, merge origin/main: main's reader is newer than yours.".into());
    }
    if let Some(why) = no_tool {
        warn(format!("not known whether main's tool can read this branch: {}", one_line(why)));
    }
    if !not_known.is_empty() {
        warn(format!("not known whether {tool} can read this branch: {}", shown(&not_known)));
        let again = format!("./dev check main-reads --range {range}");
        warn(if outdated {
            format!("Next: run `git fetch origin`, which may bring a newer main, then `{again}`.")
        } else {
            format!("Next: run `{again}` again.")
        });
    }
    let exit = if !refused.is_empty() {
        Exit::Findings
    } else if !not_known.is_empty() || no_tool.is_some() {
        Exit::NotMeasured
    } else {
        Exit::Ok
    };
    if !both.is_empty() {
        lines.push(format!(
            "main-reads: no warning for what this branch's own tool refuses too; its own row says it: {}",
            shown(&both)
        ));
    }
    if lines.is_empty() {
        lines.push(format!("main-reads: {tool} can read this branch."));
    }
    let not_known: Vec<String> = no_tool.map(String::from).into_iter().chain(not_known).collect();
    Report::new(
        json!({"range": range, "main": commit, "refused": refused, "both": both, "not_known": not_known}),
        lines.join("\n"),
    )
    .with_exit(exit)
}

/// The causes in one line, each with its own prefix of an annotation taken off and cut at [`CAUSE_MOST`].
fn shown(causes: &[String]) -> String {
    let short = |c: &String| {
        let line = one_line(c);
        let line = line.trim_start_matches("::error::");
        if line.chars().count() > CAUSE_MOST {
            format!("{}...", line.chars().take(CAUSE_MOST).collect::<String>())
        } else {
            line.to_string()
        }
    };
    let mut each: Vec<String> = causes.iter().map(short).collect();
    each.dedup();
    let more = each.len().saturating_sub(1);
    let first = each.into_iter().next().unwrap_or_default();
    match more {
        0 => first,
        n => format!("{first} (and {n} more, all of them with --json)"),
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests;

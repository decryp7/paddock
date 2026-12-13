//! C23 (rule 8). First part: the commit messages of the last 200 commits (`commitRange` of `paddock.conformance.json`) follow the
//! commit-lint rules ([`super::commit_lint`]: Conventional Commits, no Co-Authored-By, no AI attribution, a re-land names what it
//! reverts). Second part (plan X43): the shared doc blocks (the AGENTS.md common sections, suite lessons, releasing, first launch)
//! between `<!-- paddock:block -->` markers equal Paddock's `docs/blocks` ([`super::sync`]). The second part needs a Paddock checkout
//! (`--paddock`); without one it stays quiet. The port of `conformance/src/checks/C23-process.mjs`.

use super::commit_lint::{self, Commit, Judging, RELAND_RULE_COMMIT};
use super::finding::Finding;
use super::sync::{self, blocks::State};
use super::{Check, CheckOutput, CheckScope, Control, Ctx};
use serde_json::{Value, json};

const ID: &str = "C23";
const RULE: u32 = 8;
const DEFAULT_RANGE: &str = "-200";

fn what(state: State, block: &str) -> String {
    match state {
        State::Missing => format!("the shared block \"{block}\" is missing"),
        State::Unmarked => format!("the section \"{block}\" is not between paddock:block markers (it may have drifted)"),
        State::Outdated => format!("the shared block \"{block}\" is outdated: Paddock's source changed"),
        State::Edited => format!("the shared block \"{block}\" was edited by hand inside its markers"),
        State::Broken => format!("the markers of the shared block \"{block}\" are unmatched"),
        State::Ok => String::new(),
    }
}

/// The findings for the doc blocks of the app (none without a Paddock checkout), and how many blocks were compared. A planner error
/// (an unknown block name, a source that cannot be read) makes the check crash, as the JavaScript check did: the run reports it broken.
fn block_findings(ctx: &Ctx) -> (Vec<Finding>, usize) {
    let Some(paddock) = sync::paddock_root(ctx.config()) else {
        return (Vec::new(), 0);
    };
    let read = |rel: &str| -> Result<Option<String>, String> {
        match ctx.read(rel) {
            Some(t) => Ok(Some(t.to_string())),
            None if ctx.exists(rel) => Err(format!("{rel}: the file exists but cannot be read")),
            None => Ok(None),
        }
    };
    let items = match sync::plan_blocks_with(&read, &paddock, ctx.config()) {
        Ok(items) => items,
        Err(e) => std::panic::panic_any(e),
    };
    let n = items.len();
    let found = items
        .into_iter()
        .filter(|i| i.state != State::Ok)
        .map(|i| {
            let fix = if i.state == State::Broken {
                "Repair the markers by hand, then run `./dev conformance sync --write`."
            } else {
                "Run `./dev conformance sync --write`; change the text in Paddock (docs/blocks) first, and keep app-specific text outside the markers."
            };
            Finding::error(ID, RULE, &i.path, 1, format!("{}: {}", i.path, what(i.state, &i.block)), fix)
        })
        .collect();
    (found, n)
}

/// The commits a test gives in place of the history (`commits` of the config: `[{ "sha", "message" }]`), as the control does: an
/// in-memory tree has no git.
fn given_commits(v: &Value) -> Option<Vec<Commit>> {
    let list = v.as_array()?;
    Some(
        list.iter()
            .map(|c| {
                let sha = c["sha"].as_str().unwrap_or_default().to_string();
                Commit {
                    id: sha.chars().take(10).collect(),
                    sha,
                    message: c["message"].as_str().unwrap_or_default().to_string(),
                }
            })
            .collect(),
    )
}

/// The findings for the commit messages, and how many commits were judged.
fn commit_findings(ctx: &Ctx) -> (Vec<Finding>, usize) {
    let config = ctx.config();
    let given = given_commits(config.get("commits"));
    let range = match config.get("commitRange").as_str() {
        Some(r) => r.to_string(),
        None => DEFAULT_RANGE.to_string(),
    };
    let items = match given {
        Some(items) => items,
        None => {
            let root = ctx.root();
            if !root.join(".git").exists() {
                return (
                    vec![Finding::warn(
                        ID,
                        RULE,
                        ".git",
                        1,
                        "not a git checkout (an export?): commit messages were not checked",
                        "Run the conformance job on a checkout with history.",
                    )],
                    0,
                );
            }
            match commit_lint::messages_in_range(&range, root, false) {
                Ok(items) => items,
                Err(e) => {
                    return (
                        vec![Finding::error(
                            ID,
                            RULE,
                            ".git",
                            1,
                            format!("cannot read the commit history ({range}): {e}"),
                            "Fetch enough history (fetch-depth) or set commitRange in paddock.conformance.json.",
                        )],
                        0,
                    );
                }
            }
        }
    };
    let rule = match config.get("relandRule").as_str() {
        Some(r) => r.to_string(),
        None => RELAND_RULE_COMMIT.to_string(),
    };
    let mut out = Vec::new();
    let mut unmeasured = false;
    for c in &items {
        // A re-land is judged when it descends from the commit that introduces the rule; the ones before it stay as they are.
        let mut reland = false;
        if commit_lint::reland_problem(&c.message).is_some() {
            let d = if config.get("commits").is_array() {
                None
            } else {
                commit_lint::descends_from_rule(&c.sha, ctx.root(), &rule)
            };
            reland = d == Some(true);
            unmeasured |= d.is_none();
        }
        for p in commit_lint::lint(&c.message, Judging { landed: true, reland }) {
            out.push(Finding::error(
                ID,
                RULE,
                &format!("commit {}", c.id),
                1,
                p,
                "Reword the commit (git commit --amend / rebase) before it is pushed.",
            ));
        }
    }
    if unmeasured {
        // CI must measure it: a shallow clone would otherwise make the re-land rule never run there (ER-33).
        let strict = config.get("strictUnmeasured").as_bool().unwrap_or_else(|| ctx.in_ci());
        let message = "re-lands were not judged (not measured): the commit that introduces the re-land rule is not in this clone";
        let fix = "Fetch the full history (fetch-depth: 0).";
        out.push(if strict {
            Finding::error(ID, RULE, ".git", 1, message, fix)
        } else {
            Finding::warn(ID, RULE, ".git", 1, message, fix)
        });
    }
    (out, items.len())
}

/// The check.
pub struct C23;

fn control() -> Control {
    Control {
        files: vec![("AGENTS.md", "# Rules\n")],
        expect: vec![("commit 2222222222", 1)],
    }
}

impl Check for C23 {
    fn id(&self) -> &'static str {
        ID
    }
    fn rule(&self) -> u32 {
        RULE
    }
    fn title(&self) -> &'static str {
        "Commit messages: Conventional Commits, no co-author or AI attribution"
    }
    fn scope(&self) -> CheckScope {
        CheckScope::Apps
    }
    fn control(&self) -> Control {
        control()
    }
    fn control_config(&self) -> Vec<(&'static str, Value)> {
        vec![(
            "commits",
            json!([
                { "sha": "1111111111111111111111111111111111111111", "message": "feat: a good subject\n\nA body.\n" },
                { "sha": "2222222222222222222222222222222222222222", "message": "fix: a subject\n\nCo-Authored-By: Someone <a@example.test>\n" },
            ]),
        )]
    }
    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let (mut findings, commits) = commit_findings(ctx);
        let (blocks, compared) = block_findings(ctx);
        findings.extend(blocks);
        CheckOutput {
            findings,
            // The history read counts as one look, so a checkout with no history still reads as looked at (its warning says so).
            probes: 1 + commits + compared,
            completed: true,
            precondition: super::record::Precondition {
                met: true,
                detail: format!("{commits} commit(s) and {compared} doc block(s) compared"),
            },
        }
    }
}

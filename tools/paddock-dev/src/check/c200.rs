//! C200: inline shell only shrinks (ER-62, ER-46; ADR 0022 section 3.7, WP-7 of docs/plans/ci-in-rust.md). Logic belongs in a Rust command; a workflow
//! step or a contract line that grows shell is a step back. Two counts per file, each compared with the same file at the merge base
//! ([`baseline::merge_base`]: the tree at its own base is the baseline, so there is no list to keep and nothing to approve down):
//!
//! - **run lines**: the non-blank, non-comment lines of the `run:` blocks of a workflow file (`workflowsDir` of the check config) and of
//!   every composite action (`action.yml` or `action.yaml` anywhere), read through [`super::util::workflows`].
//! - **shell operators**: in a CI contract (a `paddock.ci.json`, the repository's own tests and fixtures aside), only in its phase arrays
//!   ([`crate::ci_run::contract::phases`]: the command lines the executor runs; `$comment`, `reason` and other prose are not shell), the
//!   operators that make a line more than one program call: `|`, `||`, `&&`, `;`, `$(` and a backtick, `<<`, and the words `if`, `for`,
//!   `while`, `until`, `case` and `trap`. Quoted text is not read for the plain operators (a `;` in a quoted argument is data), but a
//!   command substitution inside double quotes is. Lexical by design: a missed operator only costs a missed count.
//!
//! A file whose count is higher than at the merge base is one finding (a new file counts from zero). A count that cannot be measured
//! (no merge base, a base version that cannot be read) is "not measured", an error in CI (ADR 0089), never a pass. A contract that does not
//! parse is one check-broken finding. Born blocking with zero findings (ER-41): a branch that ports shell to Rust lowers its file's number and
//! nothing else is needed. The `paddock.ci.json` name is Paddock's value of the repository's contract file; the reader of a contract takes
//! the file name from [`CONTRACT_FILE`], the one constant here.

use super::baseline::{self, Unmeasured};
use super::finding::Finding;
use super::outcome::Outcome;
use super::record::Precondition;
use super::util::workflows;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use crate::ci_run::contract;
use std::collections::BTreeMap;

const RULE: u32 = 62;

/// The contract file of a project, as Paddock names it.
pub const CONTRACT_FILE: &str = "paddock.ci.json";

const FIX: &str = "Put the logic in a Rust command (`./dev ci <step>`, docs/plans/ci-in-rust.md) and leave one program call in the step or phase line. The count only shrinks: a file that grew is measured against the same file at the merge base.";
const BROKEN_FIX: &str = "Restore the contract: a JSON object whose phases are arrays of command-line strings.";

/// What is counted in a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `run:` lines of a workflow or an action.
    RunLines,
    /// Shell operators in the phase arrays of a contract.
    Operators,
}

impl Kind {
    fn what(self) -> &'static str {
        match self {
            Kind::RunLines => "inline shell line(s) in `run:` blocks",
            Kind::Operators => "shell operator(s) in the phase lines",
        }
    }
}

/// The kind of count a file gets, if any: `workflows_dir` is the repository's workflow folder (with a trailing `/`).
pub fn kind_of(rel: &str, workflows_dir: &str) -> Option<Kind> {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    if name == CONTRACT_FILE && !rel.split('/').any(|p| p == "tests") {
        return Some(Kind::Operators);
    }
    let yaml = name.ends_with(".yml") || name.ends_with(".yaml");
    let action = name == "action.yml" || name == "action.yaml";
    (yaml && (action || rel.starts_with(workflows_dir))).then_some(Kind::RunLines)
}

/// The non-blank, non-comment lines of the `run:` blocks of a workflow or action text.
pub fn run_lines(rel: &str, text: &str) -> usize {
    workflows::read(rel, text)
        .steps
        .iter()
        .filter_map(|s| s.run.as_deref())
        .flat_map(str::lines)
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        .count()
}

/// The shell operators of one command line (see the module text).
pub fn operators(line: &str) -> usize {
    let c: Vec<char> = line.chars().collect();
    let (mut n, mut i) = (0, 0);
    let (mut single, mut double) = (false, false);
    let mut word = String::new();
    let flush = |word: &mut String, n: &mut usize| {
        if ["if", "for", "while", "until", "case", "trap"].contains(&word.as_str()) {
            *n += 1;
        }
        word.clear();
    };
    while i < c.len() {
        let ch = c[i];
        let next = c.get(i + 1).copied();
        if single {
            single = ch != '\'';
        } else if ch == '\\' {
            i += 1;
        } else if ch == '`' || (ch == '$' && next == Some('(')) {
            n += 1;
            if ch == '$' {
                i += 1;
            }
        } else if double {
            double = ch != '"';
        } else if ch == '\'' {
            single = true;
        } else if ch == '"' {
            double = true;
        } else if ch == '&' && next == Some('&') || ch == '|' && next == Some('|') || ch == '<' && next == Some('<') {
            flush(&mut word, &mut n);
            n += 1;
            i += 1;
        } else if ch == '|' || ch == ';' {
            flush(&mut word, &mut n);
            n += 1;
        } else if ch.is_whitespace() {
            flush(&mut word, &mut n);
        } else {
            word.push(ch);
        }
        i += 1;
    }
    flush(&mut word, &mut n);
    n
}

/// The count of `rel`'s text, or why it cannot be read. `strict`: the tree's own contract is refused for a key an object holds twice
/// ([`contract::parse`]); an older commit's is read leniently (an older version may hold one: it is only counted there).
pub fn count(kind: Kind, rel: &str, text: &str, strict: bool) -> Result<usize, String> {
    match kind {
        Kind::RunLines => Ok(run_lines(rel, text)),
        Kind::Operators => {
            let value = if strict {
                contract::parse(rel, text)?
            } else {
                serde_json::from_str(text).map_err(|e| format!("{rel} is not valid JSON: {e}"))?
            };
            let mut total = 0;
            for phase in contract::phases(&value) {
                for line in contract::phase_lines(&value, rel, phase)? {
                    total += operators(&line);
                }
            }
            Ok(total)
        }
    }
}

/// The check.
pub struct C200;

impl Check for C200 {
    fn id(&self) -> &'static str {
        "C200"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "inline shell in workflows, actions and CI contracts only shrinks"
    }

    fn origin(&self) -> super::Origin {
        super::Origin::BornInRust
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn mode(&self) -> Mode {
        Mode::Gate
    }

    fn control(&self) -> Control {
        // A contract that cannot be read is the one finding a tree without a base can show: it proves the check reads contracts.
        Control {
            files: vec![
                ("apps/x/paddock.ci.json", "{ not json"),
                ("apps/y/paddock.ci.json", "{\"fmt\":[\"cargo fmt\"]}"),
            ],
            expect: vec![("apps/x/paddock.ci.json", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let dir = format!("{}/", ctx.config().str("workflowsDir"));
        let mut findings = Vec::new();
        let mut now: BTreeMap<String, (Kind, usize)> = BTreeMap::new();
        let mut looked = 0;
        for rel in ctx.files().iter() {
            let Some(kind) = kind_of(rel, &dir) else { continue };
            let Some(text) = ctx.read(rel) else { continue };
            looked += 1;
            match count(kind, rel, &text, true) {
                Ok(n) => {
                    now.insert(rel.clone(), (kind, n));
                }
                Err(e) => findings.push(
                    Finding::error("C200", RULE, rel, 1, format!("the check cannot look: {e}"), BROKEN_FIX)
                        .unwaivable()
                        .with_outcome(Outcome::CheckBroken),
                ),
            }
        }
        let total: usize = now.values().map(|v| v.1).sum();
        if !ctx.is_in_memory() && baseline::is_work_tree(ctx.root()) {
            findings.extend(grown(ctx, &now));
        }
        CheckOutput {
            findings,
            probes: looked,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{looked} files read, {total} counted"),
            },
        }
    }
}

/// The files whose count is higher than at the merge base, or the one finding that says the base cannot be read.
fn grown(ctx: &Ctx, now: &BTreeMap<String, (Kind, usize)>) -> Vec<Finding> {
    let unmeasured = |why: Unmeasured| {
        vec![baseline::unmeasured_finding(
            ctx.in_ci(),
            "C200",
            RULE,
            ".",
            "the inline shell count",
            &why,
        )]
    };
    let base = match baseline::merge_base(ctx.root(), &ctx.base_ref()) {
        Ok(b) => b,
        Err((msg, _)) => {
            let first: String = msg.split('\n').next().unwrap_or("").chars().take(120).collect();
            return unmeasured(Unmeasured::NoBase(format!("no merge base ({first})")));
        }
    };
    let mut out = Vec::new();
    // per-item: one `git show` for each file that holds any shell at all (about a hundred); a file with a count of zero cannot have grown.
    for (rel, &(kind, n)) in now.iter().filter(|(_, v)| v.1 > 0) {
        let before = match baseline::git(ctx.root(), &["show", &format!("{base}:{rel}")]) {
            Ok(text) => match count(kind, rel, &text, false) {
                Ok(b) => b,
                Err(e) => return unmeasured(Unmeasured::BaselineUnparsed(format!("{rel} at the merge base: {e}"))),
            },
            Err((_, stderr)) => {
                if !["does not exist", "exists on disk, but not in", "not in"]
                    .iter()
                    .any(|p| stderr.contains(p))
                {
                    return unmeasured(Unmeasured::BaselineUnreadable(format!("{rel} at the merge base cannot be read")));
                }
                0
            }
        };
        if n > before {
            out.push(
                Finding::error(
                    "C200",
                    RULE,
                    rel,
                    1,
                    format!(
                        "{n} {} (merge base {}: {before}); it may only shrink",
                        kind.what(),
                        &base[..base.len().min(9)]
                    ),
                    FIX,
                )
                .unwaivable()
                .as_base_growth(),
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operators_count_what_makes_a_line_more_than_one_call() {
        assert_eq!(operators("cargo fmt --all --check"), 0);
        assert_eq!(operators("cd crates && cargo test"), 1);
        assert_eq!(operators("a | b || c; d"), 3);
        assert_eq!(operators("x=$(git rev-parse HEAD) && echo $x"), 2);
        assert_eq!(operators("if [ -z \"$A\" ]; then echo x; fi"), 3);
        assert_eq!(operators("cat <<EOF"), 1);
        assert_eq!(operators("trap 'rm -rf x' EXIT"), 1);
    }

    #[test]
    fn quoted_text_is_data_but_a_substitution_inside_quotes_is_not() {
        assert_eq!(operators("grep 'a;b|c && d' f"), 0);
        assert_eq!(operators("echo \"a;b | c\""), 0);
        assert_eq!(operators("echo \"$(date)\""), 1);
        assert_eq!(operators("echo \\; ok"), 0);
        assert_eq!(operators("echo 'it' && true"), 1);
    }

    #[test]
    fn only_phase_arrays_of_a_contract_are_shell() {
        let text = r#"{"$comment":"a; b | c && d","reason":"x && y","fmt":["cd a && b","c | d"],"nextestArgs":["--all-features"]}"#;
        assert_eq!(count(Kind::Operators, "x/paddock.ci.json", text, true), Ok(2));
        assert!(count(Kind::Operators, "x/paddock.ci.json", "{ no", true).is_err());
        // a key held twice: refused in the tree, counted (the last one wins) in an older commit
        let twice = r#"{"fmt":["a && b"],"fmt":["c"]}"#;
        assert!(count(Kind::Operators, "x/paddock.ci.json", twice, true).is_err());
        assert_eq!(count(Kind::Operators, "x/paddock.ci.json", twice, false), Ok(0));
    }

    #[test]
    fn a_run_block_counts_its_code_lines_only() {
        let text = "jobs:\n  a:\n    steps:\n      - name: x\n        run: |\n          # a comment\n          one\n\n          two\n      - run: three\n";
        assert_eq!(run_lines(".gitea/workflows/a.yml", text), 3);
    }

    #[test]
    fn files_are_counted_by_what_they_are() {
        let d = ".gitea/workflows/";
        assert_eq!(kind_of("crates/paddock.ci.json", d), Some(Kind::Operators));
        assert_eq!(kind_of("tools/paddock-dev/tests/golden/fixture/apps/x/paddock.ci.json", d), None);
        assert_eq!(kind_of(".gitea/workflows/ci.yml", d), Some(Kind::RunLines));
        assert_eq!(kind_of("x/y/action.yml", d), Some(Kind::RunLines));
        assert_eq!(kind_of("docs/other.yml", d), None);
    }
}

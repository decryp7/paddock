//! C200: inline shell only shrinks (ER-62, ER-46; ADR 0022 section 3.7, WP-7 of docs/plans/ci-in-rust.md). Logic belongs in a Rust command; a workflow
//! step or a contract line that grows shell is a step back. Two counts per file, each compared with the same file at the merge base
//! ([`baseline::merge_base`]: the tree at its own base is the baseline, so there is no list to keep and nothing to approve down):
//!
//! - **run units**: in every YAML file under the CI folder (the parent of `workflowsDir`: workflows, actions and templates) and in every
//!   composite action (`action.yml` or `action.yaml` anywhere), each non-blank, non-comment line of a step's `run:` value counts 1 plus its
//!   shell operators (the unit of a contract line below), so a line that gains `&&` grows and ten lines folded into one with `;` do not
//!   shrink. A `run:` value that is a plain or quoted scalar continued on later lines counts those lines too. Read through
//!   [`super::util::workflows`].
//! - **script lines**: the code lines (comments and blanks left out; a `.sh` line counts its operators too) of the CI script files that
//!   C173 lists (`conformance/tooling-files.json`): every `.sh` and `.ps1`, and the `.mjs`, `.js`, `.cjs`, `.py` and `.ts` files under the
//!   CI folder, `conformance/ci/`, `conformance/release/` and `ci-image/`. Shell moved from a step into such a file grows there; the
//!   conformance checks written in JavaScript are not counted (a bug fix to one is not a step back, and each is ported on its own).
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
//! the file name from [`contract::FILE`], the one constant.

use super::baseline::{self, Unmeasured};
use super::finding::Finding;
use super::outcome::Outcome;
use super::record::Precondition;
use super::util::workflows;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use crate::ci_run::contract;
use std::collections::{BTreeMap, BTreeSet};

const RULE: u32 = 62;

const FIX: &str = "Put the logic in a Rust command (`./dev ci <step>`, docs/plans/ci-in-rust.md) and leave one program call in the step or phase line. The count only shrinks: a file that grew is measured against the same file at the merge base.";
const BROKEN_FIX: &str = "Restore the contract: a JSON object whose phases are arrays of command-line strings.";

/// What is counted in a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Units of the `run:` values of a workflow, an action or a template.
    RunLines,
    /// Code lines of an existing CI script file.
    ScriptLines,
    /// Shell operators in the phase arrays of a contract.
    Operators,
}

impl Kind {
    fn what(self) -> &'static str {
        match self {
            Kind::RunLines => "inline shell unit(s) in `run:` values",
            Kind::ScriptLines => "script line unit(s)",
            Kind::Operators => "shell operator(s) in the phase lines",
        }
    }
}

/// Where the counted files are: the repository's workflow folder, its parent (the CI folder) and the CI script files its tooling list names.
pub struct Scope {
    /// The workflow folder with a trailing `/`.
    pub workflows_dir: String,
    /// The CI folder (the parent of the workflow folder) with a trailing `/`.
    pub ci_dir: String,
    /// The script files C173's list names.
    pub tooling: BTreeSet<String>,
}

impl Scope {
    /// The scope of a repository: `workflows_dir` is `workflowsDir` of the check config; `tooling_list` the text of the C173 list, if any.
    pub fn new(workflows_dir: &str, tooling_list: Option<&str>) -> Scope {
        let dir = workflows_dir.trim_end_matches('/');
        let ci = dir.rsplit_once('/').map_or(String::new(), |(parent, _)| format!("{parent}/"));
        let tooling = tooling_list
            .and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
            .and_then(|v| v.get("allow").and_then(|a| a.as_array()).cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|e| e.get("path").and_then(|p| p.as_str()).map(str::to_string))
            .collect();
        Scope {
            workflows_dir: format!("{dir}/"),
            ci_dir: ci,
            tooling,
        }
    }
}

const CI_SCRIPT_ROOTS: [&str; 2] = ["conformance/ci/", "conformance/release/"];

/// Whether `rel` is a CI script file the tooling list names and this check counts.
fn is_script(rel: &str, scope: &Scope) -> bool {
    if !scope.tooling.contains(rel) {
        return false;
    }
    let ext = rel.rsplit('.').next().unwrap_or("");
    ext == "sh"
        || ext == "ps1"
        || (["mjs", "js", "cjs", "py", "ts"].contains(&ext)
            && (rel.starts_with(&scope.ci_dir) || rel.starts_with("ci-image/") || CI_SCRIPT_ROOTS.iter().any(|r| rel.starts_with(r))))
}

/// The kind of count a file gets, if any.
pub fn kind_of(rel: &str, scope: &Scope) -> Option<Kind> {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    if name == contract::FILE && !rel.split('/').any(|p| p == "tests") {
        return Some(Kind::Operators);
    }
    let yaml = name.ends_with(".yml") || name.ends_with(".yaml");
    if yaml
        && (name.starts_with("action.")
            || (!scope.ci_dir.is_empty() && rel.starts_with(&scope.ci_dir))
            || rel.starts_with(&scope.workflows_dir))
    {
        return Some(Kind::RunLines);
    }
    is_script(rel, scope).then_some(Kind::ScriptLines)
}

fn is_comment(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with('#') || t.starts_with("//") || t.starts_with('*') || t.starts_with("/*")
}

/// The units of one code line: 1 plus its shell operators.
fn unit(line: &str) -> usize {
    1 + operators(line)
}

/// The units of the `run:` values of a workflow, action or template text, and whether the file holds a `run:` key the reader did not see
/// (then the count is blind and the check says so).
pub fn run_units(rel: &str, text: &str) -> (usize, bool) {
    let mut total = 0;
    let mut keys = 0;
    for step in workflows::read(rel, text).steps {
        let lines: Vec<&str> = step.text.split('\n').collect();
        let base = lines.first().map_or(0, |l| l.len() - l.trim_start().len());
        let Some(at) = lines
            .iter()
            .position(|l| l.len() - l.trim_start().len() == base && l.trim_start().starts_with("run:"))
        else {
            continue;
        };
        keys += 1;
        let value = lines[at].trim_start()["run:".len()..].trim();
        let block = value.is_empty() || value.starts_with('|') || value.starts_with('>');
        if !block {
            let value = value.trim_matches(|c| c == '"' || c == '\'');
            if !value.is_empty() && !is_comment(value) {
                total += unit(value);
            }
        }
        // The block scalar's lines, or the continuation of a plain or quoted value: the lines indented deeper than the key.
        for l in lines[at + 1..]
            .iter()
            .take_while(|l| l.trim().is_empty() || l.len() - l.trim_start().len() > base)
        {
            if !l.trim().is_empty() && !is_comment(l) {
                total += unit(l.trim());
            }
        }
    }
    let blind = total == 0 && keys == 0 && text.lines().any(|l| l.trim_start().trim_start_matches("- ").starts_with("run:"));
    (total, blind)
}

/// The code lines of a script file: a line and, in a shell file, its operators.
pub fn script_units(rel: &str, text: &str) -> usize {
    let shell = rel.ends_with(".sh");
    text.lines()
        .filter(|l| !l.trim().is_empty() && !is_comment(l))
        .map(|l| if shell { unit(l.trim()) } else { 1 })
        .sum()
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
        Kind::RunLines => {
            let (n, blind) = run_units(rel, text);
            if blind {
                Err(format!("{rel} holds a `run:` the reader could not see"))
            } else {
                Ok(n)
            }
        }
        Kind::ScriptLines => Ok(script_units(rel, text)),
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
            // A workflow whose `run:` the reader must see (a blind reader would break the file), a contract it cannot parse (the one finding)
            // and one that is fine.
            files: vec![
                (
                    ".gitea/workflows/w.yml",
                    "jobs:\n  a:\n    steps:\n      - run: echo hi && echo there\n",
                ),
                ("apps/x/paddock.ci.json", "{ not json"),
                ("apps/y/paddock.ci.json", "{\"fmt\":[\"cargo fmt\"]}"),
            ],
            expect: vec![("apps/x/paddock.ci.json", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let list = ctx.read(super::c173::ALLOW);
        let scope = Scope::new(ctx.config().str("workflowsDir"), list.as_deref().map(String::as_str));
        let mut findings = Vec::new();
        let mut now: BTreeMap<String, (Kind, usize)> = BTreeMap::new();
        let mut looked = 0;
        for rel in ctx.files().iter() {
            let Some(kind) = kind_of(rel, &scope) else { continue };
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
                met: looked > 0,
                detail: format!("{looked} files read, {total} units counted"),
            },
        }
    }
}

/// The files whose count is higher than at the merge base, or the one finding that says the base cannot be read.
fn grown(ctx: &Ctx, now: &BTreeMap<String, (Kind, usize)>) -> Vec<Finding> {
    let unmeasured =
        |file: &str, why: Unmeasured| baseline::unmeasured_finding(ctx.in_ci(), "C200", RULE, file, "the inline shell count", &why);
    let base = match baseline::merge_base(ctx.root(), &ctx.base_ref()) {
        Ok(b) => b,
        Err((msg, _)) => {
            let first: String = msg.split('\n').next().unwrap_or("").chars().take(120).collect();
            return vec![unmeasured(".", Unmeasured::NoBase(format!("no merge base ({first})")))];
        }
    };
    let mut out = Vec::new();
    // per-item: one `git show` for each file that holds any shell at all (about a hundred); a file with a count of zero cannot have grown.
    for (rel, &(kind, n)) in now.iter().filter(|(_, v)| v.1 > 0) {
        let before = match baseline::git(ctx.root(), &["show", &format!("{base}:{rel}")]) {
            Ok(text) => match count(kind, rel, &text, false) {
                Ok(b) => b,
                Err(e) => {
                    out.push(unmeasured(
                        rel,
                        Unmeasured::BaselineUnreadable(format!("{rel} at the merge base is not readable as a count: {e}")),
                    ));
                    continue;
                }
            },
            Err((_, stderr)) => {
                if !["does not exist", "exists on disk, but not in", "not in"]
                    .iter()
                    .any(|p| stderr.contains(p))
                {
                    out.push(unmeasured(
                        rel,
                        Unmeasured::BaselineUnreadable(format!("{rel} at the merge base cannot be read")),
                    ));
                    continue;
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
    fn a_run_value_counts_each_code_line_with_its_operators_and_a_continuation() {
        let text = "jobs:\n  a:\n    steps:\n      - name: x\n        run: |\n          # a comment\n          one\n\n          two && three\n      - run: four\n      - run: >-\n          five\n      - run: \"six\n          seven\"\n";
        // one 1, two && three 2, four 1, five 1, "six 1, seven" 1
        assert_eq!(run_units(".gitea/workflows/a.yml", text), (7, false));
    }

    #[test]
    fn a_line_that_gains_an_operator_grows_and_folding_lines_with_semicolons_does_not_shrink() {
        let ten: String = (0..10).map(|i| format!("          c{i}\n")).collect();
        let before = format!("jobs:\n  a:\n    steps:\n      - run: |\n{ten}");
        let folded = "jobs:\n  a:\n    steps:\n      - run: |\n          c0; c1; c2; c3; c4; c5; c6; c7; c8; c9\n";
        assert_eq!(run_units("w.yml", &before).0, 10);
        assert!(
            run_units("w.yml", folded).0 >= 10,
            "ten commands in one line are still at least ten units"
        );
        let one = "jobs:\n  a:\n    steps:\n      - run: |\n          a\n";
        let more = "jobs:\n  a:\n    steps:\n      - run: |\n          a && b\n";
        assert!(
            run_units("w.yml", more).0 > run_units("w.yml", one).0,
            "the same line count with an operator is more"
        );
    }

    #[test]
    fn files_are_counted_by_what_they_are() {
        let scope = Scope::new(
            ".gitea/workflows",
            Some(
                r#"{"allow":[{"path":"conformance/ci/x.sh"},{"path":"conformance/ci/y.mjs"},{"path":"conformance/src/checks/C1.mjs"},{"path":"tools/z.sh"}]}"#,
            ),
        );
        assert_eq!(kind_of("crates/paddock.ci.json", &scope), Some(Kind::Operators));
        assert_eq!(
            kind_of("tools/paddock-dev/tests/golden/fixture/apps/x/paddock.ci.json", &scope),
            None
        );
        assert_eq!(kind_of(".gitea/workflows/ci.yml", &scope), Some(Kind::RunLines));
        assert_eq!(
            kind_of(".gitea/templates/t.yml", &scope),
            Some(Kind::RunLines),
            "a template under the CI folder"
        );
        assert_eq!(kind_of("x/y/action.yml", &scope), Some(Kind::RunLines));
        assert_eq!(kind_of("docs/other.yml", &scope), None);
        assert_eq!(kind_of("conformance/ci/x.sh", &scope), Some(Kind::ScriptLines));
        assert_eq!(kind_of("tools/z.sh", &scope), Some(Kind::ScriptLines));
        assert_eq!(kind_of("conformance/ci/y.mjs", &scope), Some(Kind::ScriptLines));
        assert_eq!(
            kind_of("conformance/src/checks/C1.mjs", &scope),
            None,
            "a JavaScript check is not a CI script"
        );
        assert_eq!(
            kind_of("conformance/ci/unlisted.sh", &scope),
            None,
            "only what the list names (C173 flags the rest)"
        );
    }

    #[test]
    fn a_script_counts_code_lines_and_a_shell_one_its_operators() {
        assert_eq!(script_units("a.sh", "#!/bin/sh\n# c\n\nset -e\nx && y\n"), 1 + 2);
        assert_eq!(script_units("a.mjs", "// c\nconst a = 1; const b = 2;\n\nrun();\n"), 2);
    }
}

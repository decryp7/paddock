//! C184: a composite action reads only the expression contexts an action gets (rule 3, ER-9: fix everything locally first).
//!
//! `vars`, `secrets` and `needs` belong to the workflow. An `action.yml` that names one is refused when the runner loads it, and the job
//! fails at that step. The trigger, 2026-11-28: dev-tool.yml run 9416 failed on main in 80 s, `Failed to load .../setup-rust/action.yml:
//! (Line: 21, Col: 14): Unrecognized named-value: 'vars'`. It was the first job on gitea runner v6.1.0, whose `gitea.dev/actionslib`
//! 1.7 validates every expression of an action file against GitHub's action schema (`pkg/model/action_validate.go`, called from
//! `ReadAction`). Runner v6.0.1 had loaded the same file for months.
//!
//! The contexts allowed per field are GitHub's (actions/runner `src/Runner.Worker/action_yaml.json`: `input-default-context`,
//! `step-with` and the others) plus Gitea's `gitea`, as actionslib lists them:
//!
//! - `inputs.<id>.default`: github, gitea, strategy, matrix, job, runner;
//! - `outputs.<id>.value` and a composite step's `if`, `name`, `run`, `shell`, `working-directory`, `env`, `with`,
//!   `continue-on-error`, `timeout-minutes`: those, plus steps, inputs, env;
//! - a Docker action's `runs.args` and `runs.env`: inputs;
//! - any other field (a description, `uses`, `id`): no expression at all.
//!
//! A value the workflow owns reaches the action as an input: the caller writes `with: { x: ${{ vars.X }} }` (C141 checks setup-rust's).
//!
//! What is read, and how: every `.gitea/actions/**/action.yml|yaml`, through `paddock_ci_config::yaml` (ER-42). In each scalar the
//! `${{ }}` parts (and a step's `if:` written without one) are tokenised here: string literals are dropped, a name followed by `(` is a
//! function, a name after `.` is a property, `true`, `false` and `null` are literals. Only named values are judged, not functions.
//!
//! Errors, blocking (mode gate; ER-41) since 2026-12-07 (user decision 299). First green run on the real tree: `./dev check run --only C184` on
//! feat/gates-review-gate-four, 2026-12-07, 0 findings (before: 0); the CI run id of its first conformance job is recorded here after the landing.
//! No baseline file (ER-46): the report is the list. Rust host only: born in Rust (C173).

use super::finding::Finding;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use paddock_ci_config::yaml::{self, Node, Value};

const RULE: u32 = 3;
const BASE: &[&str] = &["github", "gitea", "strategy", "matrix", "job", "runner"];
const STEP: &[&str] = &["github", "gitea", "strategy", "matrix", "job", "runner", "steps", "inputs", "env"];
const DOCKER: &[&str] = &["inputs"];
const STEP_FIELDS: &[&str] = &[
    "if",
    "name",
    "run",
    "shell",
    "working-directory",
    "env",
    "with",
    "continue-on-error",
    "timeout-minutes",
];
const LITERALS: &[&str] = &["true", "false", "null", "NaN", "Infinity"];

/// Whether a root-relative path is a composite action file.
fn is_action_file(rel: &str) -> bool {
    rel.starts_with(".gitea/actions/") && (rel.ends_with("/action.yml") || rel.ends_with("/action.yaml"))
}

/// The named values an action may read at `path` (mapping keys from the root, `*` for a sequence item); `None` where no expression may
/// stand at all.
fn allowed(path: &[&str]) -> Option<&'static [&'static str]> {
    match path {
        ["inputs", _, "default"] => Some(BASE),
        ["outputs", _, "value"] => Some(STEP),
        ["runs", "args" | "env", ..] => Some(DOCKER),
        ["runs", "steps", "*", field, ..] if STEP_FIELDS.contains(field) => Some(STEP),
        _ => None,
    }
}

/// The expressions of a scalar, each with its 0-based line offset in the text: the inside of each `${{ }}`, or the whole text of an
/// `if:` written without one.
fn expressions(text: &str, bare_if: bool) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut rest = text;
    let mut consumed = 0;
    while let Some(start) = rest.find("${{") {
        let body = &rest[start + 3..];
        let Some(end) = body.find("}}") else { break };
        let offset = text[..consumed + start].matches('\n').count();
        out.push((offset, &body[..end]));
        consumed += start + 3 + end + 2;
        rest = &text[consumed..];
    }
    if out.is_empty() && bare_if && !text.trim().is_empty() {
        out.push((0, text));
    }
    out
}

/// The named values one expression reads: names that start a property chain, outside string literals, that are not functions.
pub fn named_values(expr: &str) -> Vec<String> {
    // Drop string literals ('it''s' included), keeping a placeholder so `'a'.b` stays a property access.
    let mut code = String::with_capacity(expr.len());
    let mut chars = expr.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' {
            loop {
                match chars.next() {
                    Some('\'') if chars.peek() == Some(&'\'') => {
                        chars.next();
                    }
                    Some('\'') | None => break,
                    Some(_) => {}
                }
            }
            code.push_str("''");
        } else {
            code.push(c);
        }
    }
    let bytes = code.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-') {
                i += 1;
            }
            let name = &code[start..i];
            let before = code[..start].trim_end();
            let after = code[i..].trim_start();
            let property = before.ends_with('.');
            let function = after.starts_with('(');
            if !property && !function && !LITERALS.contains(&name) {
                out.push(name.to_string());
            }
        } else if b.is_ascii_digit() {
            // A number (also `1e3`, `0x1F`): not a name.
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.') {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    out
}

/// One context an action reads that it does not get.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The 1-based line.
    pub line: usize,
    /// The field, keys joined with `.` (`inputs.x.default`).
    pub path: String,
    /// The named value read, or empty when the field allows no expression at all.
    pub name: String,
}

/// The problems of one parsed action file, in file order.
pub fn problems(doc: &Node) -> Vec<Problem> {
    fn walk<'a>(node: &'a Node, path: &mut Vec<&'a str>, out: &mut Vec<Problem>) {
        match &node.value {
            Value::Map(entries) => {
                for (k, v) in entries {
                    path.push(k);
                    walk(v, path, out);
                    path.pop();
                }
            }
            Value::Seq(items) => {
                for item in items {
                    path.push("*");
                    walk(item, path, out);
                    path.pop();
                }
            }
            Value::Scalar { text, .. } => {
                let bare_if = path.first() == Some(&"runs") && path.last() == Some(&"if");
                let exprs = expressions(text, bare_if);
                if exprs.is_empty() {
                    return;
                }
                let joined = path.join(".");
                match allowed(path) {
                    None => out.push(Problem {
                        line: node.line + exprs[0].0,
                        path: joined,
                        name: String::new(),
                    }),
                    Some(ok) => {
                        for (offset, e) in exprs {
                            for name in named_values(e) {
                                if !ok.contains(&name.as_str()) {
                                    out.push(Problem {
                                        line: node.line + offset,
                                        path: joined.clone(),
                                        name,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(doc, &mut Vec::new(), &mut out);
    out
}

fn message(p: &Problem) -> String {
    if p.name.is_empty() {
        format!(
            "`{}`: an action allows no expression in this field; the runner refuses the whole file (gitea runner 6.1, run 9416)",
            p.path
        )
    } else {
        let ok = allowed(&p.path.split('.').collect::<Vec<_>>()).unwrap_or_default().join(", ");
        format!(
            "`{}` reads `{}`, a context a composite action does not get (allowed here: {ok}); the runner refuses the whole file (gitea runner 6.1, run 9416)",
            p.path, p.name
        )
    }
}

const FIX: &str = "Pass the value in from the workflow: give the action an input with an empty default and write `with: { <input>: ${{ vars.X }} }` at each `uses:` of it (for setup-rust's S3 store C141 names the lines). In a description, write the words without `${{ }}`.";

/// The check.
pub struct C184;

impl Check for C184 {
    fn id(&self) -> &'static str {
        "C184"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "a composite action reads only the expression contexts an action gets (no vars, secrets or needs)"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn mode(&self) -> Mode {
        Mode::Gate
    }

    fn origin(&self) -> super::Origin {
        super::Origin::BornInRust
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                // Red: the incident (vars in an input default), secrets in a step's run, needs in an output, env in a description.
                (
                    ".gitea/actions/bad/action.yml",
                    "name: bad\ninputs:\n  endpoint:\n    description: \"x ${{ env.HOME }}\"\n    default: ${{ vars.PADDOCK_SCCACHE_S3_ENDPOINT }}\noutputs:\n  o:\n    value: ${{ needs.plan.outputs.x }}\nruns:\n  using: composite\n  steps:\n    - shell: bash\n      run: |\n        echo one\n        echo ${{ secrets.K }}\n",
                ),
                // Green: every context an action gets, string literals naming `vars`, functions, a bare `if:`.
                (
                    ".gitea/actions/ok/action.yml",
                    "name: ok\ninputs:\n  b:\n    default: ${{ github.event.inputs.x || 's3' }}\noutputs:\n  hit:\n    value: ${{ steps.p.outputs.hit }}\nruns:\n  using: composite\n  steps:\n    - id: p\n      if: runner.os == 'Windows' && inputs.b != 'vars.x'\n      shell: bash\n      env:\n        K: ${{ hashFiles('Cargo.lock') }}\n      run: echo \"${{ inputs.b }} ${{ github.action_path }} ${{ format('{0}', job.status) }}\"\n",
                ),
                // Not an action file: a workflow may read vars.
                (
                    ".gitea/workflows/w.yml",
                    "jobs:\n  a:\n    steps:\n      - run: echo ${{ vars.X }}\n",
                ),
            ],
            expect: vec![
                (".gitea/actions/bad/action.yml", 4),
                (".gitea/actions/bad/action.yml", 5),
                (".gitea/actions/bad/action.yml", 8),
                (".gitea/actions/bad/action.yml", 15),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let (mut files, mut probes) = (0, 0);
        let mut completed = true;
        let mut unread: Vec<String> = Vec::new();
        for f in ctx.files().iter().filter(|f| is_action_file(f)) {
            let Some(src) = ctx.read(f) else {
                completed = false;
                unread.push(format!("{f}: cannot be read"));
                continue;
            };
            let doc = match yaml::parse(&src) {
                Ok(d) => d,
                Err(e) => {
                    // An action the reader cannot read was not looked at (ER-33); C111 names the YAML problem.
                    completed = false;
                    unread.push(format!("{f}: {e}"));
                    continue;
                }
            };
            files += 1;
            probes += src.matches("${{").count();
            for p in problems(&doc) {
                findings.push(Finding::error("C184", RULE, f, p.line, message(&p), FIX));
            }
        }
        CheckOutput {
            findings,
            probes,
            completed,
            precondition: Precondition {
                met: files > 0 || ctx.is_in_memory(),
                detail: format!(
                    "{files} composite actions read, {probes} expressions{}",
                    if unread.is_empty() {
                        String::new()
                    } else {
                        format!("; not read: {}", unread.join("; "))
                    }
                ),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<(usize, String)> {
        problems(&yaml::parse(text).unwrap())
            .into_iter()
            .map(|p| (p.line, p.name))
            .collect()
    }

    /// The incident of run 9416: setup-rust's input defaults read `vars`.
    #[test]
    fn vars_in_an_input_default_is_found_at_its_line() {
        let t = "name: setup-rust\ninputs:\n  sccache-s3-endpoint:\n    description: The URL.\n    default: ${{ vars.PADDOCK_SCCACHE_S3_ENDPOINT }}\nruns:\n  using: composite\n  steps: []\n";
        assert_eq!(found(t), vec![(5, "vars".to_string())]);
        let p = &problems(&yaml::parse(t).unwrap())[0];
        assert!(
            message(p).contains("inputs.sccache-s3-endpoint.default") && message(p).contains("allowed here: github"),
            "{}",
            message(p)
        );
    }

    #[test]
    fn each_field_allows_its_own_contexts() {
        let t = "inputs:\n  a:\n    default: ${{ secrets.T }}\n  b:\n    default: ${{ inputs.a }}\noutputs:\n  o:\n    value: ${{ needs.plan.outputs.x }}\nruns:\n  using: composite\n  steps:\n    - if: vars.ON == 'true'\n      run: echo ${{ secrets.K }}\n      shell: bash\n      with:\n        x: ${{ vars.X }}\n        y: ${{ env.Y }}\n";
        let got: Vec<String> = found(t).into_iter().map(|(l, n)| format!("{l} {n}")).collect();
        assert_eq!(got, ["3 secrets", "5 inputs", "8 needs", "12 vars", "13 secrets", "16 vars"]);
    }

    #[test]
    fn literals_functions_properties_and_numbers_are_not_named_values() {
        assert_eq!(
            named_values("format('{0} vars.x', github.sha) && !cancelled() && 1e3 > 0 && null != true"),
            ["github"]
        );
        assert_eq!(named_values("'it''s vars' == steps.a.outputs.vars"), ["steps"]);
        assert_eq!(named_values("inputs['sccache-s3-endpoint'] || env.X"), ["inputs", "env"]);
    }

    #[test]
    fn a_field_that_allows_no_expression_is_found_and_a_line_inside_a_block_scalar_is_its_own() {
        assert_eq!(found("name: ${{ github.sha }}\n"), vec![(1, String::new())]);
        assert_eq!(
            found("runs:\n  steps:\n    - run: |\n        echo a\n        echo ${{ vars.X }}\n"),
            vec![(5, "vars".to_string())]
        );
    }

    #[test]
    fn only_action_files_are_read() {
        assert!(is_action_file(".gitea/actions/setup-rust/action.yml"));
        assert!(is_action_file(".gitea/actions/deep/er/action.yaml"));
        assert!(!is_action_file(".gitea/workflows/ci.yml"));
        assert!(!is_action_file(
            "tools/paddock-dev/tests/golden/fixture/.gitea/actions/x/action.yml"
        ));
    }

    /// Every composite action of this repository (the real tree, not a copy) reads only what it gets.
    #[test]
    fn the_real_actions_read_only_the_contexts_an_action_gets() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.gitea/actions");
        let mut bad = Vec::new();
        for entry in std::fs::read_dir(&root).unwrap() {
            let file = entry.unwrap().path().join("action.yml");
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            for p in problems(&yaml::parse(&text).unwrap()) {
                bad.push(format!("{}:{} {}", file.display(), p.line, message(&p)));
            }
        }
        assert_eq!(bad, Vec::<String>::new());
    }
}

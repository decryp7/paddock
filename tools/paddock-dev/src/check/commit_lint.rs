//! The commit message rules (C23's first part, rule 8): Conventional Commits, and no Co-Authored-By or AI attribution anywhere. The
//! port of `conformance/src/commit-lint.mjs`: the rules ([`lint`]), the history reader ([`messages_in_range`]) and the command line
//! `./dev conformance commit-lint` ([`main`]: the commit-msg hook's `--file`, an agent's `--subject` before committing, the push gate's
//! and CI's `--range`). The re-land rule is the one of `crate::git`, which `merge_check` uses too ([`is_reland_subject`], [`trailer_targets`]): one implementation,
//! held to the shared table `conformance/reland-cases.json`.

use super::finding::Finding;
use super::jsre::{self, DOT, rx};
use super::waivers;
use crate::git::{is_reland_subject, trailer_targets};
use regex::Regex;
use std::io::Write;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

/// The Conventional Commit types.
pub const TYPES: [&str; 11] = [
    "feat", "fix", "perf", "refactor", "test", "docs", "ci", "chore", "build", "style", "revert",
];
const MAX_HEADER: usize = 100;

/// Advice for a commit being made now (commit-msg hook, `--subject`): a rejected commit changes nothing, and amending an earlier one is
/// the wrong fix.
pub const LONG_SUBJECT_ADVICE: &str = "Shorten the subject to 100 characters or fewer; put the detail in the body. Nothing was committed; your staged files are unchanged. Do not amend an earlier commit.";
/// Advice for a commit that already exists (C23, `--range`): committing again changes nothing, the commit is reworded.
pub const REWORD_ADVICE: &str =
    "Reword the commit before it lands (git commit --amend for the last one, an interactive rebase for an earlier one), then push again.";
const SHAPE_ADVICE: &str =
    "Start the subject with \"<type>: \" or \"<type>(<scope>): \" using one of the types above, then a short subject.";

/// How to write a re-land so it names what it reverts.
pub const RELAND_ADVICE: &str = "Write it with `git revert <sha>` (then `git revert <that sha>` to reapply), or add the body line \"This reverts commit <sha>.\" (7 to 64 hex digits) naming what it re-lands.";
/// The commit that introduces the re-land rule: a landed range judges only commits that descend from it (the train-14 re-lands before
/// it stay as they are, with no waiver).
pub const RELAND_RULE_COMMIT: &str = "0d3bc4e01e3e21f012d6c1f1fe1bde5f6d73e10a";

/// A git call of this module is a hang detector, not a speed limit (ER-12): `git log -200` over this repository takes well under a
/// second; a range over the whole history a few seconds.
const GIT_LIMIT: Duration = Duration::from_secs(120);

/// The body-line requirement as a sentence: an error when the commit lacks it, a note for a subject typed before committing.
pub fn reland_line_requirement() -> String {
    format!(
        "a re-land commit must name the commit it reverts with a body line \"This reverts commit <sha>.\"; without it `./dev merge check --write-reverted` cannot tie its findings. {RELAND_ADVICE}"
    )
}

static HEADER: LazyLock<Regex> = LazyLock::new(|| {
    rx(&format!(
        r"\A({})(\([a-z0-9][a-z0-9._/-]*(?:,[a-z0-9][a-z0-9._/-]*)*\))?!?: \S{DOT}*\z",
        TYPES.join("|")
    ))
});

/// The lines that credit a co-author or an AI tool, matched against the message with only ASCII letters lowered: what JavaScript's
/// non-`u` `/i` does (it folds no other letter onto an ASCII one). A `^` of JavaScript's `/m` is any line start, after `\n`, `\r`,
/// U+2028 or U+2029; the `\s*` after it takes the same characters, so a line start is "the text start, or one of them".
static ATTRIBUTION: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    let line_start = r"(?:\A|[\n\r\u{2028}\u{2029}])";
    vec![
        (rx(&format!(r"{line_start}\s*co-authored-by\s*:")), "a Co-Authored-By trailer"),
        (rx(&format!(r"{line_start}\s*claude-session\s*:")), "a Claude-Session trailer"),
        (rx(r"claude\.ai/code/session"), "a Claude session link"),
        (
            rx(&format!(
                r"generated (?:with|by)\b{DOT}*\b(?:claude|chatgpt|openai|copilot|gemini|codex|cursor|\bai\b)"
            )),
            "a \"generated with/by\" AI line",
        ),
        (
            rx(r"\b(?:written|authored|created|assisted) (?:with|by) (?:claude|chatgpt|copilot|gemini|an? ai)\b"),
            "an AI authorship line",
        ),
        (rx(r"noreply@anthropic\.com"), "an Anthropic address"),
        (rx("\u{1F916}"), "a robot emoji used as AI attribution"),
    ]
});

/// The lines of a message that are not comments (`#`), with CRLF read as LF.
fn message_lines(message: &str) -> Vec<String> {
    message
        .replace("\r\n", "\n")
        .split('\n')
        .filter(|l| !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// The commit names git's `This reverts commit <hex>` lines give (7 to 64 hex digits).
pub fn reverts_targets(message: &str) -> Vec<String> {
    trailer_targets(message)
}

/// The re-land problem of a message, if any: it is a re-land and names no commit.
pub fn reland_problem(message: &str) -> Option<String> {
    let lines = message_lines(message);
    let header = jsre::trim(lines.first().map_or("", String::as_str));
    (is_reland_subject(header) && reverts_targets(&message.replace("\r\n", "\n")).is_empty()).then(reland_line_requirement)
}

/// How a message is judged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Judging {
    /// The commit exists already (C23, `--range`): only the advice text follows it.
    pub landed: bool,
    /// The re-land line is judged.
    pub reland: bool,
}

impl Judging {
    /// A commit being made now (the commit-msg hook, `--subject`): the re-land line is judged.
    pub const NEW: Judging = Judging {
        landed: false,
        reland: true,
    };
}

/// The problems of one message (empty when fine). The re-land line is judged where `reland` is set: for a commit being made, and in
/// landed history only for a commit that descends from [`RELAND_RULE_COMMIT`]. Merge, fixup, revert and reapply commits git generates
/// pass the header rule only.
pub fn lint(message: &str, how: Judging) -> Vec<String> {
    let advice = if how.landed { REWORD_ADVICE } else { LONG_SUBJECT_ADVICE };
    let text = message.replace("\r\n", "\n");
    let lines = message_lines(message);
    let header = jsre::trim(lines.first().map_or("", String::as_str));
    let mut problems = Vec::new();
    let folded = text.to_ascii_lowercase();
    for (re, what) in ATTRIBUTION.iter() {
        if re.is_match(&folded) {
            problems.push(format!("the message contains {what}; commits carry no co-author or AI attribution"));
        }
    }
    if how.reland
        && let Some(p) = reland_problem(message)
    {
        problems.push(p);
    }
    if ["Merge ", "Revert ", "Reapply ", "fixup! ", "squash! ", "amend! "]
        .iter()
        .any(|p| header.starts_with(p))
    {
        return problems;
    }
    if header.is_empty() {
        problems.push("the message is empty".into());
    } else if !HEADER.is_match(header) {
        problems.push(format!(
            "\"{header}\" does not start with \"<type>(<scope>)?: <subject>\"; types: {}. {}",
            TYPES.join(", "),
            if how.landed { REWORD_ADVICE } else { SHAPE_ADVICE }
        ));
    }
    let length = jsre::units(header);
    if length > MAX_HEADER {
        problems.push(format!("the first line is {length} characters (at most {MAX_HEADER}). {advice}"));
    }
    if lines.len() > 1 && !jsre::trim(&lines[1]).is_empty() {
        problems.push("the second line must be empty".into());
    }
    problems
}

/// One commit of a range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    /// The first 10 hex digits of the sha.
    pub id: String,
    /// The full sha.
    pub sha: String,
    /// The whole message.
    pub message: String,
}

fn run_git(cwd: &Path, args: &[&str]) -> Result<paddock_proc::Output, String> {
    let mut cmd = crate::git_env::git();
    cmd.arg("-C").arg(cwd).args(args);
    paddock_proc::run_bounded(cmd, paddock_proc::Limits::new(GIT_LIMIT).max_output(64 << 20)).map_err(|e| e.to_string())
}

/// The commits of a git revision range, run in `cwd`. `first_parent` lists the commits on the first-parent line as they are, the
/// landing merge among them (its `Merge` header is exempt from the header rule, its message is not from the attribution rule);
/// without it merge commits are left out. The range is one argument: a revision range or a count such as `-200`.
pub fn messages_in_range(range: &str, cwd: &Path, first_parent: bool) -> Result<Vec<Commit>, String> {
    if range.starts_with('-') && !(range.len() > 1 && range[1..].bytes().all(|b| b.is_ascii_digit())) {
        return Err(format!("\"{range}\" is not a revision range"));
    }
    let mode = if first_parent { "--first-parent" } else { "--no-merges" };
    let out = run_git(cwd, &["log", mode, "--format=%H%x00%B%x01", range])?;
    if !out.success() {
        let stderr = out.stderr_text();
        let first = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("no message");
        return Err(format!("git log {range} failed ({:?}): {first}", out.outcome));
    }
    Ok(out
        .stdout_text()
        .split('\u{1}')
        .map(jsre::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let (sha, body) = s.split_once('\0').unwrap_or((s, ""));
            Commit {
                id: jsre::head_units(sha, 10),
                sha: sha.to_string(),
                message: body.split('\0').next().unwrap_or("").to_string(),
            }
        })
        .collect())
}

/// Whether a landed commit descends from the commit that introduces the re-land rule: `None` when that commit is not in this clone
/// (not measured, never silently passed: the caller says so).
pub fn descends_from_rule(sha: &str, cwd: &Path, rule: &str) -> Option<bool> {
    let present = run_git(cwd, &["cat-file", "-e", &format!("{rule}^{{commit}}")]).ok()?;
    if !present.success() {
        return None;
    }
    Some(run_git(cwd, &["merge-base", "--is-ancestor", rule, sha]).is_ok_and(|o| o.success()))
}

/// What the command line takes besides its arguments.
pub struct Env<'a> {
    /// The folder the command runs in (git and `paddock.waivers.toml`).
    pub cwd: &'a Path,
    /// Today, `YYYY-MM-DD` (UTC), for the waivers' dates.
    pub today: &'a str,
    /// The commit that introduces the re-land rule.
    pub reland_rule: &'a str,
    /// A re-land rule that could not be judged fails the run (CI) instead of warning.
    pub strict_unmeasured: bool,
}

const USAGE: &str = "usage: paddock-conformance commit-lint --subject <text> | --file <path> | [--first-parent] --range <rev-range>";

/// The C23 waivers of `paddock.waivers.toml` in `cwd` and the problems of the file, read by the reader the conformance run uses. No
/// file is no waiver; a file that exists but cannot be read is an error.
fn c23_waivers(cwd: &Path) -> Result<(Vec<waivers::Waiver>, Vec<String>), String> {
    let path = cwd.join(waivers::FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let (all, problems) = waivers::parse(&text);
            Ok((all.into_iter().filter(|w| w.check.as_deref() == Some("C23")).collect(), problems))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((Vec::new(), Vec::new())),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// `commit-lint --subject <text>` (before committing), `--file <path>` (the commit-msg hook) or `[--first-parent] --range <rev-range>`
/// (the push gate and CI; re-lands are judged for the commits that descend from [`Env::reland_rule`]). Writes to `err`; returns the exit
/// status: 0 clean, 1 problems, 2 usage. With `--range`, a commit a live C23 waiver of `paddock.waivers.toml` names is printed as
/// `waived: ...` and does not fail; an expired or malformed waiver applies to nothing and only warns, and a waiver for a commit outside
/// the range is ignored.
pub fn main(argv: &[String], env: &Env, err: &mut dyn Write) -> i32 {
    let first_parent = argv.first().is_some_and(|a| a == "--first-parent");
    let rest = if first_parent { &argv[1..] } else { argv };
    let flag = rest.first().map_or("", String::as_str);
    let value = rest.get(1);
    let items: Result<Vec<Commit>, String> = match (flag, value) {
        ("--subject", Some(v)) => Ok(vec![Commit {
            id: "subject".into(),
            sha: String::new(),
            message: v.clone(),
        }]),
        ("--file", Some(v)) if !v.is_empty() => std::fs::read_to_string(v)
            .map(|message| {
                vec![Commit {
                    id: v.clone(),
                    sha: String::new(),
                    message,
                }]
            })
            .map_err(|e| format!("{v}: {e}")),
        ("--range", Some(v)) if !v.is_empty() => messages_in_range(v, env.cwd, first_parent),
        _ => {
            let _ = writeln!(err, "{USAGE}");
            return 2;
        }
    };
    let items = match items {
        Ok(i) => i,
        Err(e) => {
            let _ = writeln!(err, "commit-lint: {e}");
            return 2;
        }
    };
    let range = flag == "--range";
    let mut findings = Vec::new();
    let mut subjects: Vec<(String, String)> = Vec::new();
    let mut unmeasured = false;
    for c in &items {
        subjects.push((c.id.clone(), jsre::trim(c.message.split('\n').next().unwrap_or("")).to_string()));
        let mut reland = flag != "--subject" && !range;
        if flag == "--subject" {
            // A subject typed before committing has no body yet: the body-line requirement is a note, not a failure.
            if let Some(note) = reland_problem(&c.message) {
                let _ = writeln!(err, "note: {note}");
            }
        } else if range && reland_problem(&c.message).is_some() {
            let d = descends_from_rule(&c.sha, env.cwd, env.reland_rule);
            reland = d == Some(true);
            unmeasured |= d.is_none();
        }
        for p in lint(&c.message, Judging { landed: range, reland }) {
            let file = if range { format!("commit {}", c.id) } else { c.id.clone() };
            findings.push((Finding::error("C23", 8, &file, 1, p, ""), c.id.clone()));
        }
    }
    if unmeasured {
        let msg = format!(
            "re-lands were not judged (not measured): the commit that introduces the rule ({}) is not in this clone; fetch the full history (fetch-depth: 0).",
            jsre::head_units(env.reland_rule, 10)
        );
        if env.strict_unmeasured {
            findings.push((Finding::error("C23", 8, "clone", 1, msg, ""), "clone".into()));
        } else {
            let _ = writeln!(err, "warning: {msg}");
        }
    }
    let mut kept: Vec<(Finding, String)> = findings.clone();
    if range {
        let (live, problems) = match c23_waivers(env.cwd) {
            Ok(w) => w,
            Err(e) => {
                let _ = writeln!(err, "paddock-conformance: {e}");
                return 2;
            }
        };
        let ids: std::collections::HashMap<String, String> = findings.iter().map(|(f, id)| (f.file.clone(), id.clone())).collect();
        let (out, waived) = waivers::apply(waivers::Applying {
            findings: findings.into_iter().map(|(f, _)| f).collect(),
            waivers: &live,
            problems: &problems,
            today: env.today,
            checks_run: &[],
            skip_unused: &|_| false,
        });
        kept = Vec::new();
        for f in out {
            if f.check == "C23" {
                let id = ids.get(&f.file).cloned().unwrap_or_default();
                kept.push((f, id));
            } else {
                let _ = writeln!(err, "warning: {}:{}: {}", f.file, f.line, f.message);
            }
        }
        let mut seen = std::collections::HashSet::new();
        for w in waived {
            let id = ids.get(&w.finding.file).cloned().unwrap_or_default();
            if !seen.insert(id.clone()) {
                continue;
            }
            let subject = subjects.iter().find(|(i, _)| *i == id).map_or("", |(_, s)| s.as_str());
            let _ = writeln!(err, "waived: {id} {subject} ({})", w.reason);
        }
    }
    for (f, id) in &kept {
        let _ = writeln!(err, "{id}: {}", f.message);
    }
    if kept.is_empty() { 0 } else { 1 }
}

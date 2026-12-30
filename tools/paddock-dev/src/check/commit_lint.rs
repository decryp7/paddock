//! The commit message rules (C23's first part, rule 8): Conventional Commits, and no Co-Authored-By or AI attribution anywhere. The
//! rules ([`lint`]), the history reader ([`messages_in_range`]) and the command line `./dev conformance commit-lint` ([`main`]: the
//! commit-msg hook's `--file`, an agent's `--subject` before committing, the push gate's and CI's `--range`).
//!
//! `conformance/src/commit-lint.mjs` is the same in JavaScript until roadmap 1705 (docs/known-copies.toml, mechanism `commit-lint`).
//! Which subject is a re-land and which commit it names is asked of [`crate::trailers`], as the merge check does.

use super::finding::Finding;
use super::jsre::{self, DOT, rx};
use super::waivers;
use crate::git::Git;
use crate::git_ask::Ancestry;
use crate::trailers::{is_reland_subject, trailer_targets};
use paddock_cli::note;
use regex::Regex;
use std::io::Write;
use std::path::Path;
use std::sync::LazyLock;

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

/// The body-line requirement as a sentence: an error when the commit lacks it, a note for a subject typed before committing.
pub fn reland_line_requirement() -> String {
    format!(
        "a re-land commit must name the commit it reverts with a body line \"This reverts commit <sha>.\"; without it `./dev merge check` cannot tie its findings. {RELAND_ADVICE}"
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

/// The re-land problem of a message, if any: it is a re-land and names no commit.
pub fn reland_problem(message: &str) -> Option<String> {
    let lines = message_lines(message);
    let header = jsre::trim(lines.first().map_or("", String::as_str));
    (is_reland_subject(header) && trailer_targets(&message.replace("\r\n", "\n")).is_empty()).then(reland_line_requirement)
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

/// The commits of a git revision range, run in `cwd`. `first_parent` lists the commits on the first-parent line as they are, the
/// landing merge among them (its `Merge` header is exempt from the header rule, its message is not from the attribution rule);
/// without it merge commits are left out. The range is one argument: a revision range or a count such as `-200`.
pub fn messages_in_range(range: &str, cwd: &Path, first_parent: bool) -> Result<Vec<Commit>, String> {
    if range.starts_with('-') && !(range.len() > 1 && range[1..].bytes().all(|b| b.is_ascii_digit())) {
        return Err(format!("\"{range}\" is not a revision range"));
    }
    let mode = if first_parent { "--first-parent" } else { "--no-merges" };
    let log = Git::new(cwd)
        .text(&["log", mode, "--format=%H%x00%B%x01", range])
        .map_err(|e| e.to_string())?;
    Ok(log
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

/// What the command line takes besides its arguments.
pub struct Env<'a> {
    /// The folder the command runs in (git and `paddock.waivers.toml`).
    pub cwd: &'a Path,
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
/// status: 0 clean, 1 problems, 2 it could not look (a usage error, a file or a history that can't be read). With `--range`, a commit that
/// a C23 waiver of `paddock.waivers.toml` names is printed as `waived: ...` and does not fail; a malformed waiver applies to nothing and
/// only warns, and a waiver for a commit outside the range is ignored.
pub fn main(argv: &[String], env: &Env, err: &mut dyn Write) -> i32 {
    judge(argv, env, err).unwrap_or_else(|why| {
        note(err, &why);
        2
    })
}

/// Whether the command line knows `option`: the reader of its options answers.
#[cfg(test)]
pub fn knows_option(option: &str) -> bool {
    parse_args(&[option, "--range", "a..b"].map(String::from)).is_ok()
}

/// What to look at, as `--subject`, `--file` or `--range` with its value, and whether `--first-parent` stood before it.
fn parse_args(argv: &[String]) -> Result<(&'static str, &str, bool), String> {
    let first_parent = argv.first().is_some_and(|a| a == "--first-parent");
    let rest = if first_parent { &argv[1..] } else { argv };
    match (rest.first().map_or("", String::as_str), rest.get(1)) {
        ("--subject", Some(v)) => Ok(("--subject", v, first_parent)),
        ("--file", Some(v)) if !v.is_empty() => Ok(("--file", v, first_parent)),
        ("--range", Some(v)) if !v.is_empty() => Ok(("--range", v, first_parent)),
        _ => Err(USAGE.to_string()),
    }
}

/// The commits that `argv` names, and the option that named them.
fn asked_for(argv: &[String], cwd: &Path) -> Result<(Vec<Commit>, &'static str), String> {
    let (option, v, first_parent) = parse_args(argv)?;
    let one = |id: &str, message: String| {
        vec![Commit {
            id: id.to_string(),
            sha: String::new(),
            message,
        }]
    };
    let commits = match option {
        "--subject" => one("subject", v.to_string()),
        "--file" => {
            let bytes = std::fs::read(v).map_err(|e| format!("commit-lint: {v}: {e}"))?;
            one(v, String::from_utf8_lossy(&bytes).into_owned())
        }
        _ => messages_in_range(v, cwd, first_parent).map_err(|e| format!("commit-lint: {e}"))?,
    };
    Ok((commits, option))
}

/// The whole of [`main`]; an error is what kept it from looking.
fn judge(argv: &[String], env: &Env, err: &mut dyn Write) -> Result<i32, String> {
    let (commits, flag) = asked_for(argv, env.cwd)?;
    let landed = flag == "--range";
    let finding = |id: &str, problem: String| Finding::error("C23", 8, id, 1, problem, "");
    let mut findings = Vec::new();
    let mut unmeasured = false;
    for c in &commits {
        let mut reland = flag == "--file";
        if let Some(problem) = reland_problem(&c.message) {
            match flag {
                // A subject typed before committing has no body yet: the body-line requirement is a note, not a failure.
                "--subject" => note(err, &format!("note: {problem}")),
                "--range" => match Git::new(env.cwd).is_ancestor(env.reland_rule, &c.sha) {
                    Ok(Ancestry::Yes) => reland = true,
                    Ok(Ancestry::No) => {}
                    Ok(Ancestry::Missing(_)) => unmeasured = true,
                    Err(e) => {
                        return Err(format!(
                            "commit-lint: whether the re-land rule holds for {} is not known: {e}",
                            c.id
                        ));
                    }
                },
                _ => {}
            }
        }
        let file = if landed { format!("commit {}", c.id) } else { c.id.clone() };
        findings.extend(lint(&c.message, Judging { landed, reland }).into_iter().map(|p| finding(&file, p)));
    }
    if unmeasured {
        let why = format!(
            "re-lands were not judged (not measured): the commit that introduces the rule ({}) is not in this clone; fetch the full history (fetch-depth: 0).",
            jsre::head_units(env.reland_rule, 10)
        );
        if env.strict_unmeasured {
            findings.push(finding("clone", why));
        } else {
            note(err, &format!("warning: {why}"));
        }
    }
    if landed {
        findings = without_waived(findings, &commits, env.cwd, err)?;
    }
    for f in &findings {
        note(err, &format!("{}: {}", id_of(f), f.message));
    }
    Ok(i32::from(!findings.is_empty()))
}

/// The name of the commit or file that a finding of this command is about.
fn id_of(f: &Finding) -> &str {
    f.file.strip_prefix("commit ").unwrap_or(&f.file)
}

/// The findings that no waiver covers. Each waived commit, and each problem of the waiver file, is said on `err`.
fn without_waived(findings: Vec<Finding>, commits: &[Commit], cwd: &Path, err: &mut dyn Write) -> Result<Vec<Finding>, String> {
    let (live, problems) = c23_waivers(cwd).map_err(|e| format!("commit-lint: {e}"))?;
    let (kept, waived) = waivers::apply(waivers::Applying {
        findings,
        waivers: &live,
        problems: &problems,
        checks_run: &[],
        skip_unused: &|_| false,
    });
    let (kept, about_waivers): (Vec<Finding>, Vec<Finding>) = kept.into_iter().partition(|f| f.check == "C23");
    for f in about_waivers {
        note(err, &format!("warning: {}:{}: {}", f.file, f.line, f.message));
    }
    let mut said = std::collections::HashSet::new();
    for w in &waived {
        let id = id_of(&w.finding);
        if said.insert(id) {
            let message = commits.iter().find(|c| c.id == id).map_or("", |c| c.message.as_str());
            let subject = jsre::trim(message.split('\n').next().unwrap_or(""));
            note(err, &format!("waived: {id} {subject} ({})", w.reason));
        }
    }
    Ok(kept)
}

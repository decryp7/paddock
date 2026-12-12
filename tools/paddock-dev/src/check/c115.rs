//! C115: a cleanup touches only its own items (ER-2, ER-14; the third sighting of "a cleanup that reaches beyond its own items":
//! 2026-10-31 a reviewer's cleanup wiped the shared scratchpad, 2026-11-10 a worktree cleanup removed a live agent worktree, 2026-11-12
//! the pre-push sweep ran an unscoped `git worktree prune`). In tracked Rust, shell, PowerShell, JS/MJS and workflow YAML it flags:
//!
//! - `git worktree prune` (a dry run, `-n` or `--dry-run`, is fine), and `git worktree remove --force`/`-f` inside a loop or under
//!   `xargs`: use `./dev worktree clean`;
//! - `docker|podman system|container|volume|image|network|builder|buildx prune`, and a mass removal of every listed object unless the
//!   listing is narrowed by `-f` or `--filter`;
//! - `git clean` with `-x`, `-X` or `-d` and no pathspec (a pathspec of `.`, `./` or `:/` is the whole checkout; `-e`/`--exclude`
//!   values are not pathspecs). A dry run is fine;
//! - `rm -r` (also `-R`, `--recursive`) / `Remove-Item -Recurse` with a target that is a bare variable, `~`, `.`, `*`, `./*` or `/*`.
//!   Heuristic, kept narrow on purpose: a target with a literal part (`"$DIR/build"`) is not flagged; `"${VAR:?}"` is guarded, and a
//!   variable assigned from `$(mktemp ...)` or from a value with a literal path part in the same file is the script's own folder.
//!
//! In Rust and JS only commands are read (an argument array, or a line that runs a command), never a message string that mentions
//! one; `rm -r` is read in shell, YAML and PowerShell only. A site that only touches its own items carries
//! `// conformance: scoped-cleanup — <why>` (or the `#` form) on the line or the line above; the check lists the waived sites in one
//! warning. Existing sites sit in `conformance/baselines/C115.json` ([`super::site_baseline`]); the guard hook
//! (`tools/paddock-dev/src/hook/rules/no_unscoped_cleanup.rs`) refuses the worktree and container shapes at run time, and both answer
//! the rows of `tests/fixtures/cleanup-corpus.tsv` the same way.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C115-scoped-cleanup.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c115-*.json` and `tests/it/check_c115.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::{DOT, before_units, has_reason, head_units, rx, slice_units, trim, units};
use super::record::Precondition;
use super::site_baseline::{self, Site, Spec};
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

/// The baseline of the known sites.
pub const BASELINE_PATH: &str = "conformance/baselines/C115.json";

const Q: &str = "[\"'`]";
const ENGINE: &str = "(?:docker|podman)";
const KIND: &str = r"(?:(?:container|volume|image|network)\s+)?";
const KINDS: &str = "(?:system|container|volume|image|network|builder|buildx)";
const STOP: &str = "(?:rm|rmi|stop|kill|restart)";
const LIST: &str = "(?:ps|ls|images|list)";

const PRUNE_FIX: &str = "Use `./dev worktree clean` (it removes only unlocked, merged, clean worktrees that are not in use). A site that only touches its own items carries `// conformance: scoped-cleanup — <why>`.";
const DOCKER_FIX: &str = "Stop or remove only objects this task started, by name or label (`docker rm -f <name>`, `docker ps -q --filter label=<own>`), never every container, image or volume on the machine. A justified case carries `// conformance: scoped-cleanup — <why>`.";
const CLEAN_FIX: &str = "Give `git clean` a pathspec of the items you own (`git clean -fd -- <path>`; `.` is the whole checkout), or preview with `-n`. A justified case carries `// conformance: scoped-cleanup — <why>`.";
const RM_FIX: &str = "Delete a path built from an owned prefix (`rm -rf \"$OWN_DIR/build\"`), a guarded variable (`rm -rf \"${DIR:?}\"`), or a folder this script made with `mktemp -d`. Never a bare unguarded variable, `~`, `.`, `*` or `/*`; otherwise `// conformance: scoped-cleanup — <why it only holds this task's files>`.";

const WHAT_PRUNE: &str = "`git worktree prune` drops the record of every worktree whose folder is missing right now, also a live agent's";
const WHAT_FORCE: &str = "`git worktree remove --force` in a loop removes every worktree it lists, also a live agent's";
const WHAT_DOCKER: &str =
    "a container-engine `prune` or a removal of every listed object reaches objects of other agents and of the user, not only this task's";
const WHAT_CLEAN: &str =
    "`git clean` with `-d`, `-x` or `-X` and no pathspec removes files across the whole checkout, also other tasks' folders";
const WHAT_RM: &str = "`rm -r` on a bare variable, `~`, `.` or a glob deletes whatever it holds, an empty variable the parent";
const WHAT_RM_PS: &str = "`Remove-Item -Recurse` on a bare variable or glob deletes whatever the variable holds";

static WAIVER: LazyLock<Regex> = LazyLock::new(|| rx(r"conformance:\s*scoped-cleanup\s*([—–-]+)"));
static BARE_WAIVER: LazyLock<Regex> = LazyLock::new(|| rx(r"conformance:\s*scoped-cleanup"));
static SOURCE: LazyLock<Regex> = LazyLock::new(|| rx(r"\.(?:rs|sh|bash|ps1|psm1|js|mjs|cjs|ya?ml)$"));
static CODE: LazyLock<Regex> = LazyLock::new(|| rx(r"\.(?:rs|js|mjs|cjs)$"));
static EXTENSION: LazyLock<Regex> = LazyLock::new(|| rx(r"\.[^/]+$"));
static SHEBANG: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"^#!{DOT}*\b(?:ba|z)?sh\b")));
static SKIP_PATH: LazyLock<Regex> = LazyLock::new(|| {
    rx(
        r"^conformance/(?:test/|fixtures/)|(?:^|/)(?:node_modules|dist|target)/|(?:^|/)tests/fixtures/|^apps/[^/]+/vendor/|^tools/paddock-dev/(?:tests/fixtures/|src/check/c115\.rs$|src/hook/rules/no_unscoped_cleanup\.rs$)|^\.claude/hooks/[^/]+\.test\.sh$",
    )
});
static GATE: LazyLock<Regex> = LazyLock::new(|| rx(r"prune|\bclean\b|\brm\b|Remove-Item|docker|podman|worktree"));
static RUNS: LazyLock<Regex> =
    LazyLock::new(|| rx(r"\bCommand::new\b|\b(?:exec(?:Sync|File|FileSync)?|spawn(?:Sync)?|system)\s*\(|\.args?\("));
static STRING: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r#""(?:[^"\\]|\\{DOT})*"|'(?:[^'\\]|\\{DOT})*'|`[^`]*`"#)));
static FILTERED: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|\s)(?:-f|--filter)(?:[=\s]|$)"));
static DRY_RUN: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|\s)(?:-n|--dry-run)\b"));
static FORCE: LazyLock<Regex> = LazyLock::new(|| rx(r#"(?:^|[\s"'`,])(?:-f|--force)(?:[\s"'`,)\]]|$)"#));
static XARGS: LazyLock<Regex> = LazyLock::new(|| rx(r"\bxargs\b[^;&]*$"));
static LOOP_WORDS: LazyLock<Regex> = LazyLock::new(|| rx(r"\b(?:for|while|loop)\b|\.iter\(|\.forEach\(|\.map\("));
static WORKTREE_PRUNE: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"\bworktree({Q}?\s*,\s*{Q}|\s+)prune\b")));
static WORKTREE_REMOVE: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"\bworktree({Q}?\s*,\s*{Q}|\s+)remove\b")));
static DOCKER_PRUNE: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"\b{ENGINE}\s+(?:-\S+\s+)*{KINDS}\s+prune\b")));
static DOCKER_ARRAY: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"\b{KINDS}{Q}\s*,\s*{Q}prune\b")));
static ENGINE_WORD: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"\b{ENGINE}\b")));
static MASS: LazyLock<Regex> = LazyLock::new(|| {
    rx(&format!(
        r"\b{ENGINE}\s+(?:-\S+\s+)*{KIND}{STOP}\b[^\n]*(?P<l1>(?:\$\(|`)\s*{ENGINE}\s+{KIND}{LIST}\b[^\n)`]*)|(?P<l2>\b{ENGINE}\s+{KIND}{LIST}\b[^\n|]*)\|\s*xargs\s+(?:-\S+\s+)*{ENGINE}\s+{KIND}{STOP}\b"
    ))
});
static GIT_CLEAN: LazyLock<Regex> = LazyLock::new(|| rx(r"\bgit\b[^\n;|&]*?\bclean\b[ \t]+([^\n;|&)]*)"));
static CLEAN_ARRAY: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r#"{Q}clean{Q}\s*,\s*((?:{Q}[^"'`\n]*{Q}\s*,?\s*)+)\]"#)));
static QUOTED: LazyLock<Regex> = LazyLock::new(|| rx(r#"["'`]([^"'`\n]*)["'`]"#));
static RM: LazyLock<Regex> = LazyLock::new(|| rx(r"\brm[ \t]+([^\n;&|)#]*)"));
static REMOVE_ITEM: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)\bRemove-Item\b[^\n;|]*"));
static PS_RECURSE: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)^-Recurse$"));
static PS_PATH: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)^-(?:Path|LiteralPath)$"));
static PS_TAKES_VALUE: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)^-(?:Filter|Include|Exclude|Credential|Stream)$"));
static PS_BARE: LazyLock<Regex> = LazyLock::new(|| rx(r#"^"?(?:\$\w+(?::\w+)?|\$\{[^}]+\}|\*)(?:[\\/]\*)?"?$"#));
static TEMP_MKTEMP: LazyLock<Regex> =
    LazyLock::new(|| rx(r#"(?:^|[\s;&(])(?:(?:local|export|declare|readonly)\s+)?(\w+)=["']?(?:\$\(|`)\s*mktemp\b"#));
static TEMP_ASSIGN: LazyLock<Regex> =
    LazyLock::new(|| rx(r#"(?:^|[\s;&(])(?:(?:local|export|declare|readonly)\s+)?(\w+)=["']?([^\s"';&|)]*)"#));
static LITERAL_PART: LazyLock<Regex> = LazyLock::new(|| rx(r"\$\{?\w+\}?/[A-Za-z0-9._-]+"));
static DOTS: LazyLock<Regex> = LazyLock::new(|| rx(r"^\.+$"));
static BARE_TARGET: LazyLock<Regex> = LazyLock::new(|| rx(r"^(?:\./?|\.\./?|~(?:/\*?)?|\*|\./\*|/\*)$"));
static VARIABLE: LazyLock<Regex> = LazyLock::new(|| rx(r"^\$(?:(\w+)|\{(\w+)([^}]*)\})(?:/\*)?$"));
static GUARD: LazyLock<Regex> = LazyLock::new(|| rx(r"^:?\?"));
static CLEAN_NOT: LazyLock<Regex> = LazyLock::new(|| rx(r"^-[a-zA-Z]*n[a-zA-Z]*$"));
static CLEAN_WIDE: LazyLock<Regex> = LazyLock::new(|| rx(r"^-[a-zA-Z]*[xXd][a-zA-Z]*$"));
static CLEAN_EXCLUDE: LazyLock<Regex> = LazyLock::new(|| rx(r"^-[a-zA-Z]*e$"));
static RM_RECURSIVE: LazyLock<Regex> = LazyLock::new(|| rx(r"^-[a-zA-Z]*[rR][a-zA-Z]*$"));
static LOOP_OPEN: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|[\s;&|({])(?:for|while|until)\s"));
static LOOP_CLOSE: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|[\s;&|)}])done\b"));
static DQ: LazyLock<Regex> = LazyLock::new(|| rx(r#""[^"\n]*"|'[^'\n]*'"#));

fn unquote(t: &str) -> String {
    t.chars().filter(|c| !matches!(c, '"' | '\'' | '`')).collect()
}

fn words(s: &str) -> Vec<&str> {
    s.split(super::jsre::is_js_space).filter(|w| !w.is_empty()).collect()
}

/// Whether `flags` (words like `-fdx`, `--dry-run`) clean untracked directories or ignored files, and are not a dry run.
fn cleans_wide(flags: &[String]) -> bool {
    if flags.iter().any(|w| w == "--dry-run" || CLEAN_NOT.is_match(w)) {
        return false;
    }
    flags.iter().any(|w| CLEAN_WIDE.is_match(w))
}

/// `git clean` words (after `clean`): is it a wide clean with no real pathspec?
fn wide_clean(ws: &[String]) -> bool {
    let (mut flags, mut paths) = (Vec::new(), Vec::new());
    let mut rest = false;
    let mut k = 0;
    while k < ws.len() {
        let w = unquote(&ws[k]);
        if rest {
            paths.push(w);
        } else if w == "--" {
            rest = true;
        } else if w == "--exclude" || CLEAN_EXCLUDE.is_match(&w) {
            flags.push(w.strip_suffix('e').unwrap_or(&w).to_string());
            k += 1;
        } else if w.starts_with('-') {
            flags.push(w);
        } else {
            paths.push(w);
        }
        k += 1;
    }
    cleans_wide(&flags) && paths.iter().all(|p| matches!(p.as_str(), "." | "./" | ":/" | ""))
}

/// Names the file assigns from `mktemp`: the script's own folders.
fn temp_names(code: &str) -> HashSet<String> {
    let mut names: HashSet<String> = TEMP_MKTEMP.captures_iter(code).map(|m| m[1].to_string()).collect();
    // `stage="$dir/setup-disc"`: a value with a literal path part below a variable is a folder the script names itself. A segment of
    // only dots (`"$ROOT/.."`, `$HOME/.`) climbs out of the variable's folder, so it does not count.
    for m in TEMP_ASSIGN.captures_iter(code) {
        let value = &m[2];
        if LITERAL_PART.is_match(value) && !value.split('/').any(|seg| DOTS.is_match(seg)) {
            names.insert(m[1].to_string());
        }
    }
    names
}

/// Whether an `rm` target is bare: an unguarded variable, `~`, `.`, `*`, `/*` (not a mktemp variable of this file).
fn bare_target(raw: &str, temps: &HashSet<String>) -> bool {
    let t = unquote(raw);
    if BARE_TARGET.is_match(&t) {
        return true;
    }
    let Some(v) = VARIABLE.captures(&t) else { return false };
    if v.get(3).is_some_and(|g| !g.as_str().is_empty() && GUARD.is_match(g.as_str())) {
        return false; // ${VAR:?}: fails when empty
    }
    let name = v.get(1).or_else(|| v.get(2)).map_or("", |g| g.as_str());
    !temps.contains(name)
}

/// `text` with the full-line comments blanked (same length in UTF-16 units, newlines kept).
fn mask_comments(text: &str, file: &str) -> String {
    let slash = CODE.is_match(file);
    let comment = if slash { rx(r"^\s*//") } else { rx(r"^\s*#") };
    text.split('\n')
        .map(|l| if comment.is_match(l) { " ".repeat(units(l)) } else { l.to_string() })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether shell text is inside a `for`/`while`/`until` loop at byte `index`: opened and not yet closed by `done`.
fn in_shell_loop(code: &str, index: usize) -> bool {
    let before = DQ.replace_all(before_units(code, index, 4000), "\"\"");
    LOOP_OPEN.find_iter(&before).count() > LOOP_CLOSE.find_iter(&before).count()
}

/// The text of the line holding byte `index`, and the byte where it starts.
fn line_of(text: &str, index: usize) -> (usize, &str) {
    let a = text[..index].rfind('\n').map_or(0, |p| p + 1);
    let b = text[index..].find('\n').map_or(text.len(), |p| index + p);
    (a, &text[a..b])
}

fn line_at(text: &str, index: usize) -> usize {
    text.as_bytes()[..index].iter().filter(|b| **b == b'\n').count() + 1
}

/// How a hit is waived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waived {
    /// By a comment with a reason.
    Reason,
    /// By a comment with none.
    NoReason,
}

/// One unscoped cleanup.
#[derive(Clone, Debug)]
pub struct Cleanup {
    /// The 1-based line.
    pub line: usize,
    /// What is wrong.
    pub what: &'static str,
    /// What to do.
    pub fix: &'static str,
    /// The waiver, if any.
    pub waived: Option<Waived>,
}

struct Hit {
    index: usize,
    what: &'static str,
    fix: &'static str,
}

/// The unscoped cleanups of one file.
pub fn unscoped_cleanups(text: &str, file: &str) -> Vec<Cleanup> {
    let code = mask_comments(text, file);
    let is_code = CODE.is_match(file);
    let lines: Vec<&str> = text.split('\n').collect();
    let mut hits: Vec<Hit> = Vec::new();
    let mut add = |index: usize, what: &'static str, fix: &'static str| hits.push(Hit { index, what, fix });
    // Text forms in Rust and JS count only on a line that runs a command; array forms always.
    let text_ok = |index: usize| {
        !is_code
            || RUNS.is_match(&STRING.replace_all(line_of(&code, index).1, |c: &regex::Captures| {
                let q = c[0].chars().next().unwrap_or('"');
                format!("{q}{q}")
            }))
    };
    let near = |index: usize| before_units(&code, index, 160);

    for m in WORKTREE_PRUNE.captures_iter(&code) {
        let start = m.get(0).map_or(0, |g| g.start());
        let array = m[1].contains(',');
        let tail = slice_units(&code, start, 80).split('\n').next().unwrap_or("");
        if (array || text_ok(start)) && !DRY_RUN.is_match(tail) {
            add(start, WHAT_PRUNE, PRUNE_FIX);
        }
    }
    for m in WORKTREE_REMOVE.captures_iter(&code) {
        let start = m.get(0).map_or(0, |g| g.start());
        let array = m[1].contains(',');
        let tail = slice_units(&code, start, 120).split('\n').next().unwrap_or("");
        if !(array || text_ok(start)) || !FORCE.is_match(tail) {
            continue;
        }
        let (a, _) = line_of(&code, start);
        let under_xargs = XARGS.is_match(&code[a..start]);
        let in_loop = if is_code {
            LOOP_WORDS.is_match(near(start))
        } else {
            in_shell_loop(&code, start)
        };
        if under_xargs || in_loop {
            add(start, WHAT_FORCE, PRUNE_FIX);
        }
    }
    for m in DOCKER_PRUNE.find_iter(&code) {
        if text_ok(m.start()) {
            add(m.start(), WHAT_DOCKER, DOCKER_FIX);
        }
    }
    for m in DOCKER_ARRAY.find_iter(&code) {
        if ENGINE_WORD.is_match(near(m.start())) {
            add(m.start(), WHAT_DOCKER, DOCKER_FIX);
        }
    }
    for m in MASS.captures_iter(&code) {
        let start = m.get(0).map_or(0, |g| g.start());
        let listing = m.name("l1").or_else(|| m.name("l2")).map_or("", |g| g.as_str());
        if text_ok(start) && !FILTERED.is_match(listing) {
            add(start, WHAT_DOCKER, DOCKER_FIX);
        }
    }

    // git clean, as a command line or an argument array.
    for m in GIT_CLEAN.captures_iter(&code) {
        let start = m.get(0).map_or(0, |g| g.start());
        let ws: Vec<String> = words(&m[1]).into_iter().map(str::to_string).collect();
        if text_ok(start) && wide_clean(&ws) {
            add(start, WHAT_CLEAN, CLEAN_FIX);
        }
    }
    for m in CLEAN_ARRAY.captures_iter(&code) {
        let start = m.get(0).map_or(0, |g| g.start());
        let ws: Vec<String> = QUOTED.captures_iter(&m[1]).map(|x| x[1].to_string()).collect();
        if wide_clean(&ws) {
            add(start, WHAT_CLEAN, CLEAN_FIX);
        }
    }

    if !is_code {
        let temps = temp_names(&code);
        for m in RM.captures_iter(&code) {
            let start = m.get(0).map_or(0, |g| g.start());
            let (mut flags, mut targets) = (Vec::new(), Vec::new());
            let mut rest = false;
            for w in words(&m[1]) {
                if !rest && w == "--" {
                    rest = true;
                } else if !rest && w.starts_with('-') && w != "-" {
                    flags.push(w);
                } else {
                    targets.push(w);
                }
            }
            let recursive = flags.iter().any(|w| *w == "--recursive" || RM_RECURSIVE.is_match(w));
            if recursive && targets.iter().any(|t| bare_target(t, &temps)) {
                add(start, WHAT_RM, RM_FIX);
            }
        }
        for m in REMOVE_ITEM.find_iter(&code) {
            let ws: Vec<&str> = words(m.as_str()).into_iter().skip(1).collect();
            if !ws.iter().any(|w| PS_RECURSE.is_match(w)) {
                continue;
            }
            // The target is the -Path / -LiteralPath value or the first positional word; -Filter, -Include and -Exclude take a value.
            let mut target: Option<&str> = None;
            let mut k = 0;
            while k < ws.len() && target.is_none() {
                if PS_PATH.is_match(ws[k]) {
                    target = Some(ws.get(k + 1).copied().unwrap_or(""));
                } else if PS_TAKES_VALUE.is_match(ws[k]) {
                    k += 1;
                } else if !ws[k].starts_with('-') && !ws[k].starts_with('#') {
                    target = Some(ws[k]);
                }
                k += 1;
            }
            if target.is_some_and(|t| PS_BARE.is_match(t)) {
                add(m.start(), WHAT_RM_PS, RM_FIX);
            }
        }
    }
    hits.sort_by_key(|h| h.index);
    hits.into_iter()
        .map(|Hit { index, what, fix }| {
            let line = line_at(&code, index);
            let around = format!(
                "{}\n{}",
                lines.get(line - 1).copied().unwrap_or(""),
                line.checked_sub(2).and_then(|i| lines.get(i)).copied().unwrap_or("")
            );
            let waived = if has_reason(&around, &WAIVER) {
                Some(Waived::Reason)
            } else if BARE_WAIVER.is_match(&around) {
                Some(Waived::NoReason)
            } else {
                None
            };
            Cleanup { line, what, fix, waived }
        })
        .collect()
}

/// Whether a tracked file is read by C115: its extension, or an extensionless script with a shell shebang.
pub fn is_cleanup_source(file: &str, head: &str) -> bool {
    !SKIP_PATH.is_match(file) && (SOURCE.is_match(file) || (!EXTENSION.is_match(file) && SHEBANG.is_match(head)))
}

/// Every site of a file tree.
#[derive(Default)]
pub struct Sites {
    /// The sites to judge.
    pub sites: Vec<Site>,
    /// Sites let through by a comment with a reason.
    pub waived: Vec<Site>,
    /// Sites whose waiver gives no reason.
    pub no_reason: Vec<Site>,
}

/// Every site of the files of `ctx`, and how many files were probed.
pub fn sites_of(ctx: &Ctx) -> (Sites, usize) {
    let mut out = Sites::default();
    let mut probes = 0;
    for f in ctx.files().iter() {
        if SKIP_PATH.is_match(f) {
            continue;
        }
        let Some(text) = ctx.read(f).filter(|t| !t.is_empty()) else {
            continue;
        };
        if !is_cleanup_source(f, slice_units(&text, 0, 80)) {
            continue;
        }
        probes += 1;
        if !GATE.is_match(&text) {
            continue;
        }
        let lines: Vec<&str> = text.split('\n').collect();
        for k in unscoped_cleanups(&text, f) {
            let own = lines.get(k.line - 1).copied().unwrap_or("");
            let at = Site::new(f, k.line, k.what, own);
            match k.waived {
                Some(Waived::Reason) => out.waived.push(at),
                Some(Waived::NoReason) => out.no_reason.push(at),
                None => out.sites.push(at),
            }
        }
    }
    (out, probes)
}

fn fix_for(what: &str) -> &'static str {
    match what {
        WHAT_PRUNE | WHAT_FORCE => PRUNE_FIX,
        WHAT_DOCKER => DOCKER_FIX,
        WHAT_CLEAN => CLEAN_FIX,
        _ => RM_FIX,
    }
}

static SPEC: Spec<'static> = Spec {
    id: "C115",
    rule: 2,
    path: BASELINE_PATH,
    stale_fix: "Remove the entry (`./dev check baseline c115 --shrink`).",
    grow_fix: "Remove the entries and scope the cleanups (an owned prefix, `\"${VAR:?}\"`, or `// conformance: scoped-cleanup — <why>`).",
    list_added: false,
    shrink_ref: "",
};

/// The check.
pub struct C115;

impl Check for C115 {
    fn id(&self) -> &'static str {
        "C115"
    }

    fn rule(&self) -> u32 {
        2
    }

    fn title(&self) -> &'static str {
        "A cleanup touches only its own items"
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                ("x/bad.sh", "#!/bin/sh\nrm -rf \"$DIR\"\n"),
                (
                    "x/good.sh",
                    "#!/bin/sh\nrm -rf \"${DIR:?}\"\nrm -rf \"$OWN/build\"\n# rm -rf \"$X\"\n",
                ),
                ("x/own.sh", "#!/bin/sh\nT=$(mktemp -d)\nrm -rf \"$T\"\n"),
                ("x/node_modules/skipped.sh", "rm -rf \"$DIR\"\n"),
            ],
            expect: vec![("x/bad.sh", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let (found, probes) = sites_of(ctx);
        let mut out: Vec<Finding> = Vec::new();
        for s in &found.no_reason {
            out.push(Finding::error(
                "C115",
                2,
                &s.file,
                s.line,
                "the scoped-cleanup waiver gives no reason",
                "Write `// conformance: scoped-cleanup — <why it only touches its own items>`.",
            ));
        }
        let entries = match site_baseline::read(ctx, &SPEC) {
            Ok(e) => e,
            Err(broken) => {
                out.push(*broken);
                return CheckOutput {
                    findings: out,
                    probes: probes.max(1),
                    completed: true,
                    precondition: Precondition {
                        met: true,
                        detail: format!("{probes} scripts and sources read, the baseline unreadable (reported)"),
                    },
                };
            }
        };
        let fresh = |s: &Site| {
            Finding::error(
                "C115",
                2,
                &s.file,
                s.line,
                format!("{} (ER-2, ER-14): {}", s.what, head_units(trim(&s.text), 100)),
                fix_for(&s.what),
            )
        };
        let j = site_baseline::judge(ctx, &SPEC, &entries, &found.sites, &fresh);
        out.extend(j.moved);
        out.extend(j.fresh);
        out.extend(j.stale);
        if !found.waived.is_empty() {
            let n = found.waived.len();
            let list: Vec<String> = found.waived.iter().take(8).map(|s| format!("{}:{}", s.file, s.line)).collect();
            out.push(Finding::warn(
                "C115",
                2,
                BASELINE_PATH,
                1,
                format!(
                    "{n} site{} waived by a scoped-cleanup comment: {}{}",
                    if n == 1 { "" } else { "s" },
                    list.join(", "),
                    if n > 8 { ", ..." } else { "" }
                ),
                "Check that each reason still holds when the site changes.",
            ));
        }
        out.extend(j.growth);
        let (met, detail) = if j.stale_unmeasured {
            (
                false,
                format!(
                    "{BASELINE_PATH} is in a scoped run, which cannot tell which of its entries are stale: run the whole tree (no --files)"
                ),
            )
        } else {
            (true, format!("{probes} scripts and sources read"))
        };
        CheckOutput {
            findings: out,
            probes: (probes + usize::from(j.baseline_probe)).max(1),
            completed: true,
            precondition: Precondition { met, detail },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whats(text: &str, file: &str) -> Vec<(usize, &'static str)> {
        unscoped_cleanups(text, file).into_iter().map(|c| (c.line, c.what)).collect()
    }

    #[test]
    fn an_unscoped_prune_is_found_and_a_dry_run_is_not() {
        assert_eq!(whats("git worktree prune\n", "a.sh"), [(1, WHAT_PRUNE)]);
        assert!(whats("git worktree prune -n\n", "a.sh").is_empty());
        assert!(whats("// git worktree prune\n", "a.rs").is_empty());
        assert_eq!(whats("let a = [\"worktree\", \"prune\"];\n", "a.rs"), [(1, WHAT_PRUNE)]);
    }

    #[test]
    fn rm_needs_a_bare_target_and_a_guard_or_a_temp_folder_is_the_scripts_own() {
        assert_eq!(whats("rm -rf \"$DIR\"\n", "a.sh"), [(1, WHAT_RM)]);
        assert!(whats("rm -rf \"${DIR:?}\"\nrm -rf \"$DIR/build\"\n", "a.sh").is_empty());
        assert!(whats("T=$(mktemp -d)\nrm -rf \"$T\"\n", "a.sh").is_empty());
    }

    #[test]
    fn a_waiver_needs_a_reason() {
        let c = unscoped_cleanups("# conformance: scoped-cleanup — only our own folder\nrm -rf \"$DIR\"\n", "a.sh");
        assert_eq!(c[0].waived, Some(Waived::Reason));
        let c = unscoped_cleanups("# conformance: scoped-cleanup\nrm -rf \"$DIR\"\n", "a.sh");
        assert_eq!(c[0].waived, Some(Waived::NoReason));
    }
}

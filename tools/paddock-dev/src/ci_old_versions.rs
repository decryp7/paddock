//! `dev ci old-versions --base <rev>`: after a `filter: blob:none` checkout (every commit and folder listing, only HEAD's file
//! contents) it brings the older file versions a job reads, in ONE request, and fails when one is still missing (ER-33: a
//! missing object must never look like "nothing there"). Review: `docs/research`'s Caddy note of 2026-12-17 (a full checkout
//! moved 1,951 MiB per job; `blob:none` moves 411 MiB).
//!
//! What a job reads, by what it names (one list, sorted, no duplicates):
//!
//! The merge base is [`crate::base_ref::compare_base`]: the one function the growth checks use too (HEAD's first parent when HEAD is its own merge base).
//!
//! 1. the objects the branch adds (`git rev-list --objects <merge base>..HEAD`, the ones the clone lacks);
//! 2. both sides of every file each commit of `<merge base>..HEAD` touched (`git log --raw`: `git log -p`, gitleaks, audits);
//! 3. what the merge base had where HEAD differs (`git diff --raw`: the lists a growth check compares with);
//! 4. every version of `docs/gates.toml` along the first parent of the merge base (check C100);
//! 5. for a branch that changes a shrink-only list, both sides of the commits of main it may undo
//!    (`check::undone::older_versions`, which the callers hand in: this layer knows no check).
//!
//! Which of them the clone lacks is asked of the clone alone (`git rev-list --missing=print` never fetches). The missing ones
//! are fetched with one `git fetch --stdin` (a list on standard input, so its length is no argument limit). The login reaches that
//! one program only, as `GIT_CONFIG_*` variables of its environment: never on a command line, never in `.git/config`
//! (`GITEA_TOKEN`; without one the fetch is anonymous). Afterwards the same question is asked again: any id still missing is one
//! `::error::` line with the count and the next step.
//!
//! Nothing here reads a file version itself: the commands list ids and the fetch asks the server for them.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::ci_tool::{Ran, ToolCall};
use crate::log_text::error_line;
use clap::Args;
use paddock_cli::note;
use std::collections::{BTreeSet, HashMap};
use std::io::Write;

/// The most a listing may print (256 MiB); a longer one is an error, never a cut list.
const MAX_LISTING: usize = 256 << 20;

/// `dev ci old-versions`.
#[derive(Args, Debug)]
pub struct OldVersionsArgs {
    /// The ref the job compares with (the dispatch's `base`, else `origin/main`).
    #[arg(long)]
    pub base: String,
}

/// What the command needs from git: one place to run it, so a test can use a real local repository.
type Env = HashMap<String, String>;

/// What the checks read beyond this module's own points: the ids for the checkout at the path and its merge base. What takes long is told in
/// the log it is given.
pub type MoreIds<'a> = &'a dyn Fn(&std::path::Path, &str, &mut dyn Write) -> Result<BTreeSet<String>, String>;

/// `dev ci old-versions` in the current folder.
pub fn run(a: &OldVersionsArgs, more: MoreIds<'_>, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let env: Env = crate::process_env::vars().collect();
    match fetch(&env, &a.base, more, out) {
        Ok(()) => 0,
        Err((cause, next)) => {
            note(err, &error_line(&cause, &next));
            1
        }
    }
}

fn git(args: &[&str]) -> ToolCall {
    ToolCall::new("git").args(args.iter().copied()).max_output(MAX_LISTING)
}

/// Runs a call and gives its standard output, or the cause (git's own words).
fn text(env: &Env, call: ToolCall, log: &mut dyn Write) -> Result<String, String> {
    let ran: Ran = call.run(env, log)?;
    if ran.success {
        ran.stdout
    } else {
        Err(format!("`{}` {}: {}", call.display(), ran.how, last_line(&ran.stderr)))
    }
}

fn last_line(s: &str) -> String {
    s.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("no message")
        .trim()
        .to_string()
}

/// The ids of a `--raw` listing (`:<mode> <mode> <old> <new> <status>\t<path>`): fields `fields` of each line, the all-zero id (no file) left out.
fn raw_ids(listing: &str, both_sides: bool) -> impl Iterator<Item = String> + '_ {
    listing
        .lines()
        .filter(|l| l.starts_with(':'))
        .flat_map(move |l| {
            let mut f = l.split_whitespace().skip(2);
            let old = f.next();
            let new = f.next();
            [Some(old), both_sides.then_some(new)]
                .into_iter()
                .flatten()
                .flatten()
                .map(String::from)
        })
        .filter(|id| id.bytes().any(|b| b != b'0'))
}

/// The ids a job reads at older commits (see the module).
fn needed(env: &Env, base: &str, more: MoreIds<'_>, log: &mut dyn Write) -> Result<BTreeSet<String>, (String, String)> {
    // The one definition of the base the checks compare with (a push to main compares HEAD with its first parent, not with itself).
    let mb = crate::base_ref::compare_base(std::path::Path::new("."), base).map_err(|e| {
        (
            format!(
                "old-versions: no merge base of HEAD and {base} in this clone ({}: {}).",
                e.command,
                e.why.trim()
            ),
            "check that the checkout fetched the whole history (fetch-depth: 0) and that the base names a fetched branch or commit."
                .to_string(),
        )
    })?;
    let range = format!("{mb}..HEAD");
    let read = |what: &str, args: &[&str], log: &mut dyn Write| {
        text(env, git(args), log).map_err(|why| {
            (
                format!("old-versions: cannot list {what}: {why}."),
                "read git's message above and rerun the job once.".to_string(),
            )
        })
    };
    let mut ids: BTreeSet<String> = BTreeSet::new();
    // 1. the objects the branch adds that this clone lacks (a merge brings files no commit's own diff lists)
    let added = read(
        "the objects the branch adds",
        &["rev-list", "--objects", "--no-object-names", "--missing=print", &range],
        log,
    )?;
    ids.extend(added.lines().filter_map(|l| l.strip_prefix('?')).map(String::from));
    // 2. both sides of each commit; 3. what the merge base had instead; 4. the register's history
    let raw = ["--raw", "--no-abbrev", "--no-renames"];
    let log_range = read(
        "the files of the branch's commits",
        &[&["log"][..], &raw, &["--format=", &range]].concat(),
        log,
    )?;
    ids.extend(raw_ids(&log_range, true));
    let diff = read("the files the base had", &[&["diff"][..], &raw, &[&mb, "HEAD"]].concat(), log)?;
    ids.extend(raw_ids(&diff, false));
    // The register's history from every base the checks use: `gates check` without `--base` compares with origin/main, whatever base the
    // job was given (a train's), so its merge base's history is read too.
    let mut bases = vec![mb.clone()];
    if base != "origin/main" {
        let main = crate::base_ref::compare_base(std::path::Path::new("."), "origin/main").map_err(|e| {
            (
                format!(
                    "old-versions: no merge base of HEAD and origin/main in this clone ({}: {}).",
                    e.command,
                    e.why.trim()
                ),
                "check that the checkout fetched the whole history (fetch-depth: 0).".to_string(),
            )
        })?;
        if main != mb {
            bases.push(main);
        }
    }
    for b in &bases {
        let register = read(
            "the register's history",
            &[
                &["log", "--first-parent", "--diff-merges=first-parent"][..],
                &raw,
                &["--format=", b, "--", "docs/gates.toml"],
            ]
            .concat(),
            log,
        )?;
        ids.extend(raw_ids(&register, true));
    }
    // 5. what an undo is judged by
    ids.extend(more(std::path::Path::new("."), &mb, log).map_err(|why| {
        (
            format!("old-versions: cannot list the commits this branch may undo: {why}."),
            "read git's message above and rerun the job once.".to_string(),
        )
    })?);
    Ok(ids)
}

/// Which of `ids` this clone lacks: the clone alone is asked (`--missing=print` never fetches).
fn missing(env: &Env, ids: &BTreeSet<String>, log: &mut dyn Write) -> Result<BTreeSet<String>, String> {
    if ids.is_empty() {
        return Ok(BTreeSet::new());
    }
    let list: String = ids.iter().map(|i| format!("{i}\n")).collect();
    let call = git(&[
        "rev-list",
        "--objects",
        "--no-object-names",
        "--missing=print",
        "--no-walk=unsorted",
        "--stdin",
    ])
    .input(list.into_bytes());
    Ok(text(env, call, log)?
        .lines()
        .filter_map(|l| l.strip_prefix('?'))
        .map(String::from)
        .collect())
}

/// The standard base64 of `bytes` (the one place this tool needs it: a Basic login header).
pub fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The fetch call: the list on standard input, the login (when there is a token) in this program's environment only.
fn fetch_call(env: &Env, want: &BTreeSet<String>) -> ToolCall {
    let list: String = want.iter().map(|i| format!("{i}\n")).collect();
    let mut call = git(&[
        "-c",
        "fetch.negotiationAlgorithm=noop",
        "fetch",
        "-q",
        "origin",
        "--no-tags",
        "--no-write-fetch-head",
        "--recurse-submodules=no",
        "--filter=blob:none",
        "--stdin",
    ])
    .input(list.into_bytes());
    if let Some(token) = env.get("GITEA_TOKEN").filter(|t| !t.is_empty()) {
        let auth = base64(format!("x-access-token:{token}").as_bytes());
        call = call
            .secret(token.as_str())
            .secret(auth.as_str())
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "http.extraheader")
            .env("GIT_CONFIG_VALUE_0", format!("Authorization: Basic {auth}"));
    }
    call.pass(["GIT_TERMINAL_PROMPT", "HOME", "XDG_CONFIG_HOME"])
        .env("GIT_TERMINAL_PROMPT", "0")
}

/// The command over an environment (tests): `Ok` when every id a job reads is local afterwards.
pub fn fetch(env: &Env, base: &str, more: MoreIds<'_>, out: &mut dyn Write) -> Result<(), (String, String)> {
    let next_rerun = "rerun the job once; if it repeats, check that the server allows fetching an object by id (uploadpack.allowAnySHA1InWant) and that the job's token can read the repository.";
    let ids = needed(env, base, more, out)?;
    let want = missing(env, &ids, out).map_err(|why| {
        (
            format!("old-versions: cannot ask this clone which objects it lacks: {why}."),
            next_rerun.to_string(),
        )
    })?;
    if want.is_empty() {
        note(
            out,
            &format!("old-versions: all {} older file versions this job reads are here.", ids.len()),
        );
        return Ok(());
    }
    let n = want.len();
    let ran = fetch_call(env, &want).run(env, out).map_err(|why| {
        (
            format!("old-versions: the request for {n} older file versions did not start: {why}."),
            next_rerun.to_string(),
        )
    })?;
    if !ran.success {
        return Err((
            format!(
                "old-versions: the request for {n} older file versions failed ({}: {}).",
                ran.how,
                last_line(&ran.stderr)
            ),
            next_rerun.to_string(),
        ));
    }
    let left =
        missing(env, &want, out).map_err(|why| (format!("old-versions: cannot check what arrived: {why}."), next_rerun.to_string()))?;
    if !left.is_empty() {
        return Err((
            format!("old-versions: {} of {n} older file versions did not arrive.", left.len()),
            next_rerun.to_string(),
        ));
    }
    note(out, &format!("old-versions: fetched {n} older file versions in one request."));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An invented value of plain words, put together here.
    fn token() -> String {
        ["plain", "words", "only"].join("-")
    }

    #[test]
    fn base64_of_a_login_is_the_standard_form() {
        assert_eq!(base64(b"x-access-token:a"), "eC1hY2Nlc3MtdG9rZW46YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b""), "");
    }

    #[test]
    fn the_login_is_in_the_fetch_programs_environment_and_never_on_its_command_line_or_in_the_log() {
        let token = token();
        let env: Env = [("GITEA_TOKEN".to_string(), token.clone())].into_iter().collect();
        let want: BTreeSet<String> = ["0123456789abcdef0123456789abcdef01234567".to_string()].into_iter().collect();
        let call = fetch_call(&env, &want);
        let header = base64(format!("x-access-token:{token}").as_bytes());
        // The line `ToolCall::run` logs (`display`) and the masked text name neither the value nor its header form.
        assert!(
            !call.display().contains(&token) && !call.display().contains(&header),
            "{}",
            call.display()
        );
        assert_eq!(call.masked(&format!("{token} {header}")), "*** ***");
        // The header reaches the program as the value of its own variable, and only there.
        let child = call.child_env(&env);
        assert!(
            child.iter().any(|(k, v)| k == "GIT_CONFIG_VALUE_0" && v.contains(&header)),
            "{child:?}"
        );
        assert!(
            !child
                .iter()
                .any(|(k, v)| k != "GIT_CONFIG_VALUE_0" && (v.contains(&token) || v.contains(&header))),
            "{child:?}"
        );
        // Without a token the fetch is anonymous: no login variable at all.
        let anonymous = fetch_call(&Env::new(), &want).child_env(&Env::new());
        assert!(!anonymous.iter().any(|(k, _)| k.starts_with("GIT_CONFIG_")), "{anonymous:?}");
    }
}

//! A pushed commit this tool or CI has already proven. Never "a remote branch holds it": only recorded evidence for that exact sha
//! counts (ER-33), and the result is its own verdict, `known_commit`, that says nothing was re-checked.
//!
//! Evidence, in this order:
//! - a pass record this tool wrote for the sha ([`write_record`]: on every complete passing run, under the git common dir so every
//!   worktree sees it), valid while the sha's tree id is the recorded one and only for a push measured from the record's own base or
//!   a newer one: the record's base commit is an ancestor of (or is) the push's base, directly or through the records of the bases
//!   in between ([`MAX_CHAIN`]), and only when the push's base is a commit of the remote (a remote-tracking ref holds it). A record
//!   measured from a nearer base (a branch's own old commit) checked less than a push from an older base needs, so it does not stand
//!   in for it;
//! - a complete green CI run on the sha, read through the one shared reader (`./dev ci verdict`), and only when the push's own
//!   remote (`--remote`, git's `$1`) still has that sha as a branch tip, confirmed with `git ls-remote`.
//!
//! It never applies to `--files`, an explicit `--base`, `--only` or `--dry-run` runs.

use super::PrePushArgs;
use crate::git::git_text;
use crate::subject::GitRepo;
use paddock_cli::outcome::Sha;
use paddock_cli::{CheckId, Evidence as Proof, Exit, Outcome, Report, ToolVersion, UnixSeconds};
use serde_json::{Value, json};
use std::path::Path;

/// The CI workflow whose complete green run counts.
pub const CI_WORKFLOW: &str = "ci.yml";

/// What proves a commit.
#[derive(Debug, Clone)]
pub enum Evidence {
    /// A pass record written by this tool.
    Record {
        /// `<sha12>@<unix seconds>`.
        id: String,
        /// The record, adopted: a `known-commit` outcome that the commit's tree was re-read live for.
        outcome: Outcome,
    },
    /// A complete green CI run.
    CiRun {
        /// The run id.
        run: u64,
        /// The run as evidence, adopted the same way.
        outcome: Outcome,
    },
}

impl Evidence {
    fn kind(&self) -> &'static str {
        match self {
            Evidence::Record { .. } => "record",
            Evidence::CiRun { .. } => "ci_run",
        }
    }
    /// The evidence's id: the record's id, or the CI run number.
    pub fn id(&self) -> String {
        match self {
            Evidence::Record { id, .. } => id.clone(),
            Evidence::CiRun { run, .. } => run.to_string(),
        }
    }
    fn text(&self) -> String {
        match self {
            Evidence::Record { id, .. } => format!("this tool's own pass record {id}"),
            Evidence::CiRun { run, .. } => format!("a complete green {CI_WORKFLOW} run {run} on this exact commit"),
        }
    }
    /// The adopted outcome (`known-commit`).
    pub fn outcome(&self) -> &Outcome {
        match self {
            Evidence::Record { outcome, .. } | Evidence::CiRun { outcome, .. } => outcome,
        }
    }
}

/// Which rows a pass record covers. A `./dev land` push check (`--set land`) runs the fast rows and shows the slow ones as skipped, which is
/// exactly what a developer's push hook runs, so that record stands for that push; it is no full-set pass for anything else (ER-33).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Every row of the plan ran or was skipped by the plan itself.
    Full,
    /// The landing push check: every row but the slow ones (the host tests), which the landing CI run runs.
    Land,
}

impl Scope {
    fn word(self) -> &'static str {
        match self {
            Scope::Full => "full",
            Scope::Land => "land",
        }
    }
    /// A record without a scope is a full one (the only kind written before the land scope existed).
    fn of_record(v: &Value) -> Option<Scope> {
        match v["scope"].as_str() {
            None | Some("full") => Some(Scope::Full),
            Some("land") => Some(Scope::Land),
            Some(_) => None,
        }
    }
    /// Whether a record of this scope stands for a push that needs `need`.
    pub fn covers(self, need: Scope) -> bool {
        self == Scope::Full || need == Scope::Land
    }
}

/// The scope of the record a finished run of these arguments may leave: its row set (None for a partial one).
pub fn scope_of(args: &PrePushArgs) -> Option<Scope> {
    match args.set {
        super::train_split::RowSet::All => Some(Scope::Full),
        super::train_split::RowSet::Land => Some(Scope::Land),
        _ => None,
    }
}

/// The lookups that leave the machine, behind a trait so tests never touch a network (ER-14).
pub trait Lookups {
    /// The output of `git ls-remote <remote>` (None: it could not be read).
    fn ls_remote(&self, remote: &str) -> Option<String>;
    /// The id of the complete green run of [`CI_WORKFLOW`] on the sha, or why there is none.
    fn ci_green(&self, sha: &str) -> Result<u64, String>;
    /// Whether the sha may land on main (ER-49): `ci landing-held`'s answer ([`super::landing_held::landing_of`]). No default: a
    /// lookup that cannot say must say `NotHeld`, never be assumed to pass (ER-33).
    fn landing(&self, sha: &str) -> super::train_split::Landing;
}

/// Whether this run may use evidence at all: the hook's push of commits, with no override of what is measured.
pub fn applicable(args: &PrePushArgs, pushed: &[String]) -> bool {
    args.refs_from_stdin
        && args.files.is_empty()
        && args.base.is_none()
        && args.only.is_empty()
        && args.set == super::train_split::RowSet::All
        && !args.dry_run
        && !args.all_apps
        && !pushed.is_empty()
}

fn record_path(state: &Path, sha: &str) -> std::path::PathBuf {
    state.join("records").join(format!("{sha}.json"))
}

fn tree_of(root: &Path, sha: &str) -> Option<String> {
    git_text(root, &["rev-parse", "--verify", "--quiet", &format!("{sha}^{{tree}}")]).map(|t| t.trim().to_string())
}

/// The tool's fixed row set as one string, stored in every record and compared when one is read.
fn row_set() -> String {
    crate::gate_rows::row_set().join(",") + ","
}

/// How many records a base chain may follow: a record measured from a branch's old commit counts through that commit's own record.
pub const MAX_CHAIN: usize = 8;

/// The record of this exact sha: its sha matches, its `evidence` (a serialized `paddock_cli::Evidence` of a pass of this tool) is
/// about this commit and adopts against the tree the repository has now (`Evidence::adopt`, ADR 0089 amendment), and it was measured
/// from `base` or an older commit ([`covers`]). `Err` says why not, for the trail.
fn read_record(root: &Path, state: &Path, sha: &str, base: &str, need: Scope) -> Result<Evidence, String> {
    if let Some(v) = std::fs::read_to_string(record_path(state, sha))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        && v["gate_rows"].as_str() != Some(row_set().as_str())
    {
        return Err("the pass record was made with another set of push-gate rows than this tool has (a row was added since)".into());
    }
    let (id, outcome, from, _) = read_one(root, state, sha, need)
        .ok_or("no valid pass record that covers the rows this push runs (a record of the land set covers only a developer's push)")?;
    covers(root, state, &from, base, MAX_CHAIN, need)?;
    Ok(Evidence::Record { id, outcome })
}

/// Whether `sha` has a valid pass record (the push gate passed on it): evidence a later push may be measured from.
pub fn has_record(root: &Path, state: &Path, sha: &str) -> bool {
    read_one(root, state, sha, Scope::Full).is_some()
}

/// What a landing record lets a push to main skip: the record's id, the rows it lists as passed, the generator ids its `goldens` row
/// checked, and the rows it only covered through a base's record (row to base commit).
#[derive(Debug, Clone)]
pub struct Reusable {
    /// The record's id.
    pub id: String,
    /// The rows it lists.
    pub rows: Vec<String>,
    /// The generator ids its `goldens` row checked; `None` for a record that names none.
    pub generators: Option<Vec<String>>,
    /// The rows listed only because a base's record held them: row to that base commit.
    pub covered: std::collections::BTreeMap<String, String>,
}

impl Reusable {
    /// The rows this push may skip, given the generators it finds due (`facts.goldens`): `goldens` stands only for the generators the
    /// record's run checked, so a push that finds another due, cannot tell, or reads a record that names none runs it (ER-33).
    pub fn rows_for(&self, due: &Result<Vec<String>, String>) -> Vec<String> {
        let goldens_hold = match (due, &self.generators) {
            (Ok(due), Some(ran)) => due.iter().all(|g| ran.contains(g)),
            _ => false,
        };
        self.rows
            .iter()
            .filter(|r| r.as_str() != "goldens" || goldens_hold)
            .cloned()
            .collect()
    }
}

/// The rows a pass record of at least `need` passed on this exact commit, measured from `base` or older (see [`Reusable`]). A push to
/// main does not run them again (ER-8); `None` when there is no such record, and the push runs its rows.
pub fn reusable_rows(root: &Path, state: &Path, sha: &str, base: &str, need: Scope) -> Option<Reusable> {
    let (id, _, from, rows) = read_one(root, state, sha, need)?;
    covers(root, state, &from, base, MAX_CHAIN, need).ok()?;
    let v: Value = serde_json::from_str(&std::fs::read_to_string(record_path(state, sha)).ok()?).ok()?;
    let covered = v["covered"]
        .as_object()
        .map(|m| m.iter().filter_map(|(k, c)| Some((k.clone(), c.as_str()?.to_string()))).collect())
        .unwrap_or_default();
    Some(Reusable {
        id,
        rows,
        generators: record_generators(state, sha),
        covered,
    })
}

/// The rows a record may list as covered by its base's record, not run: `goldens` only. A row's "untouched" answer comes from lists made
/// to choose work (a generator's declared paths), not to key a result, so each row that wants this shortcut needs its own proof.
pub const COVERABLE: [&str; 1] = ["goldens"];

/// Changes that make an "untouched" answer unusable: the generator registry and the toolchain decide what the row checks, and the tool
/// that reads the lists is itself in `tools/paddock-dev/`. A change to any of them since the base means the row runs.
fn changes_what_untouched_means(files: &[String]) -> bool {
    files
        .iter()
        .any(|f| f == "docs/generators.toml" || f == "rust-toolchain.toml" || f.starts_with("tools/paddock-dev/"))
}

/// One row a base's record covers on this commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Covered {
    /// The row.
    pub row: String,
    /// The base commit whose record held it.
    pub base_commit: String,
    /// The generator ids that record's run checked (what the covered row stands for).
    pub generators: Vec<String>,
}

/// The rows of `skipped` (ids a run left out because nothing the row's lists name changed since `base`) that `base`'s own record held
/// as passed or covered, and that [`COVERABLE`] allows. `files` are the files changed since `base`. A base with no readable record, no
/// generator ids in it, or a change to [`changes_what_untouched_means`] covers nothing: the row runs (ER-33).
pub fn covered_rows(root: &Path, state: &Path, base: &str, skipped: &[String], need: Scope, files: &[String]) -> Vec<Covered> {
    if changes_what_untouched_means(files) {
        return Vec::new();
    }
    let Some(base_sha) = commit_of(root, base) else {
        return Vec::new();
    };
    let Some((_, _, _, held)) = read_one(root, state, &base_sha, need) else {
        return Vec::new();
    };
    let Some(generators) = record_generators(state, &base_sha) else {
        return Vec::new();
    };
    skipped
        .iter()
        .filter(|id| COVERABLE.contains(&id.as_str()) && held.contains(id))
        .map(|row| Covered {
            row: row.clone(),
            base_commit: base_sha.clone(),
            generators: generators.clone(),
        })
        .collect()
}

/// The generator ids the record of `sha` says its `goldens` row checked (`goldens_ids`); `None` when it names none.
fn record_generators(state: &Path, sha: &str) -> Option<Vec<String>> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(record_path(state, sha)).ok()?).ok()?;
    Some(
        v["goldens_ids"]
            .as_array()?
            .iter()
            .filter_map(|g| g.as_str().map(String::from))
            .collect(),
    )
}

/// One record of at least `need`, adopted: its id, outcome, base commit and passed rows.
fn read_one(root: &Path, state: &Path, sha: &str, need: Scope) -> Option<(String, Outcome, String, Vec<String>)> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(record_path(state, sha)).ok()?).ok()?;
    if v["sha"] != sha {
        return None;
    }
    if !Scope::of_record(&v)?.covers(need) {
        return None;
    }
    let from = v["base_commit"].as_str()?.to_string();
    let gates: Vec<String> = v["gates"].as_array()?.iter().filter_map(|g| g.as_str().map(String::from)).collect();
    // A record made with another set of rows says nothing about a row added since (ER-33).
    if v["gate_rows"].as_str() != Some(row_set().as_str()) {
        return None;
    }
    let proof = Proof::from_json(v.get("evidence")?).ok()?;
    if !matches!(proof.subject(), paddock_cli::Subject::Commit { sha: s, .. } if s.as_str() == sha) {
        return None;
    }
    match Proof::adopt(proof, &GitRepo(root)) {
        outcome @ Outcome::KnownCommit(_) => Some((v["id"].as_str().unwrap_or_default().to_string(), outcome, from, gates)),
        _ => None,
    }
}

/// Whether a record measured from `from` covers a push measured from `base`: `from` is `base` or one of its ancestors, or `from`
/// has a valid record of its own that covers `base` (at most `depth` more records).
fn covers(root: &Path, state: &Path, from: &str, base: &str, depth: usize, need: Scope) -> Result<(), String> {
    let short = |s: &str| s[..s.len().min(12)].to_string();
    let Some(base_sha) = commit_of(root, base) else {
        return Err(format!("the push's base {base} is not a commit here"));
    };
    if git_text(root, &["merge-base", "--is-ancestor", from, &base_sha]).is_some() {
        return Ok(());
    }
    let refused = format!(
        "the pass record was measured from {}, which is not this push's base {} or older",
        short(from),
        short(&base_sha)
    );
    if depth == 0 {
        return Err(format!("{refused} (and the chain of records is longer than {MAX_CHAIN})"));
    }
    match read_one(root, state, from, need) {
        Some((_, _, next, _)) => {
            covers(root, state, &next, base, depth - 1, need).map_err(|e| format!("{refused}; through its own record: {e}"))
        }
        None => Err(format!("{refused}, and {} has no valid pass record of its own", short(from))),
    }
}

fn commit_of(root: &Path, rev: &str) -> Option<String> {
    git_text(root, &["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")]).map(|t| t.trim().to_string())
}

/// Records that the gates passed on this sha: `{id, sha, tree, base, base_commit, gates, tool_version, time, evidence}`, where `base`
/// is what the run was measured from, `base_commit` that commit (what [`covers`] compares) and `evidence` the pass's own
/// `paddock_cli::Evidence` (taken from the run's `Clean` outcome, so only a real pass can leave one).
pub fn write_record(root: &Path, state: &Path, sha: &str, base: &str, gates: &[String], now: u64, pass: &Outcome) -> Result<(), String> {
    write_record_scoped(root, state, sha, base, gates, now, pass, Scope::Full)
}

/// [`write_record`] for the rows of `scope`.
#[allow(clippy::too_many_arguments)]
pub fn write_record_scoped(
    root: &Path,
    state: &Path,
    sha: &str,
    base: &str,
    gates: &[String],
    now: u64,
    pass: &Outcome,
    scope: Scope,
) -> Result<(), String> {
    write_record_with(root, state, sha, base, gates, now, pass, scope, Value::Null)
}

/// [`write_record_scoped`] with `extra`, an object whose keys join the record: `goldens_ids` (the generator ids the `goldens` row
/// stands for) and `covered` (row to the base commit whose record held it).
#[allow(clippy::too_many_arguments)]
pub fn write_record_with(
    root: &Path,
    state: &Path,
    sha: &str,
    base: &str,
    gates: &[String],
    now: u64,
    pass: &Outcome,
    scope: Scope,
    extra: Value,
) -> Result<(), String> {
    let Outcome::Clean(passed) = pass else {
        return Err("the run did not end in a pass, so there is nothing to record".into());
    };
    let tree = tree_of(root, sha).ok_or_else(|| format!("the tree of {sha} cannot be read"))?;
    let base_commit = commit_of(root, base).ok_or_else(|| format!("the base {base} is not a commit here"))?;
    let mut rec = json!({
        "id": format!("{}@{now}", &sha[..sha.len().min(12)]), "sha": sha, "tree": tree, "base": base, "base_commit": base_commit, "gates": gates, "gate_rows": row_set(), "scope": scope.word(),
        "tool_version": env!("CARGO_PKG_VERSION"), "time": now, "evidence": passed.evidence().to_json(),
    });
    if let (Some(into), Some(from)) = (rec.as_object_mut(), extra.as_object()) {
        into.extend(from.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    let path = record_path(state, sha);
    std::fs::create_dir_all(path.parent().unwrap_or(state)).map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::write(&path, rec.to_string()).map_err(|e| format!("{}: {e}", path.display()))
}

/// Whether a finished run may leave a record: it ran every gate (no `--only`, `--files`, dry run or override), for one commit, and
/// everything passed or was skipped by the plan.
pub fn recordable(args: &PrePushArgs, accepted: usize, extra: usize, exit: Exit) -> bool {
    args.files.is_empty()
        && args.base.is_none()
        && args.only.is_empty()
        && scope_of(args).is_some()
        && !args.dry_run
        && accepted == 0
        && extra == 0
        && exit == Exit::Ok
}

/// The evidence for every pushed sha (each needs its own), and the trail of what was looked at, for the log (ER-27).
pub fn find(
    root: &Path,
    state: &Path,
    remote: Option<&str>,
    pushed: &[String],
    bases: &[&str],
    look: &dyn Lookups,
) -> (Option<Vec<Evidence>>, Vec<String>) {
    find_for(root, state, remote, pushed, bases, look, Scope::Full)
}

/// [`find`] for a push that runs the rows of `need` only (a developer's push runs the land set): a record of that scope stands for it.
pub fn find_for(
    root: &Path,
    state: &Path,
    remote: Option<&str>,
    pushed: &[String],
    bases: &[&str],
    look: &dyn Lookups,
    need: Scope,
) -> (Option<Vec<Evidence>>, Vec<String>) {
    let mut trail = Vec::new();
    let mut ls: Option<Option<String>> = None;
    let mut all = Vec::new();
    for (i, sha) in pushed.iter().enumerate() {
        let short = &sha[..sha.len().min(12)];
        let Some(base) = bases.get(i).or(bases.last()) else {
            trail.push(format!("{short}: no base to compare a pass record with"));
            return (None, trail);
        };
        let tracking = remote.filter(|r| !r.is_empty() && !r.starts_with('-')).unwrap_or("origin");
        let on_remote = git_text(
            root,
            &[
                "for-each-ref",
                "--count=1",
                "--contains",
                base,
                "--format=%(refname)",
                &format!("refs/remotes/{tracking}/"),
            ],
        )
        .is_some_and(|t| !t.trim().is_empty());
        let found = if on_remote {
            read_record(root, state, sha, base, need)
        } else {
            Err(format!(
                "the push's base {} is on no remote-tracking ref of {tracking}, so no pass record counts against it",
                &base[..base.len().min(12)]
            ))
        };
        match found {
            Ok(e) => {
                trail.push(format!(
                    "{short}: pass record {} matches the commit and its tree and was measured from this push's base or older",
                    e.id()
                ));
                all.push(e);
                continue;
            }
            Err(why) => trail.push(format!("{short}: {why}")),
        }
        let Some(remote) = remote.filter(|r| !r.is_empty() && !r.starts_with('-')) else {
            trail.push(format!("{short}: no usable --remote, so no CI lookup"));
            return (None, trail);
        };
        let listing = ls.get_or_insert_with(|| look.ls_remote(remote));
        let tip = listing
            .as_ref()
            .is_some_and(|l| l.lines().any(|x| x.split_whitespace().next() == Some(sha.as_str())));
        trail.push(format!(
            "{short}: git ls-remote {remote} (live): {}",
            match listing {
                None => "unreadable",
                Some(_) if tip => "the commit is a branch tip",
                Some(_) => "the commit is not a branch tip",
            }
        ));
        if !tip {
            return (None, trail);
        }
        match look.ci_green(sha) {
            Ok(run) => {
                trail.push(format!("{short}: {CI_WORKFLOW} run {run} is complete and green"));
                let proof = Proof::ci_run(
                    CheckId::new(format!("ci:{CI_WORKFLOW}")),
                    CI_WORKFLOW,
                    paddock_cli::outcome::RunId(run),
                    Sha::new(sha.as_str()),
                    ToolVersion::new("paddock-dev ci verdict"),
                    UnixSeconds::now(),
                );
                match Proof::adopt(proof, &GitRepo(root)) {
                    outcome @ Outcome::KnownCommit(_) => all.push(Evidence::CiRun { run, outcome }),
                    other => {
                        trail.push(format!("{short}: the CI run could not be adopted ({})", other.detail()));
                        return (None, trail);
                    }
                }
            }
            Err(why) => {
                trail.push(format!("{short}: no complete green CI run ({why})"));
                return (None, trail);
            }
        }
    }
    (Some(all), trail)
}

/// The verdict `known_commit`: text and JSON say that nothing was re-checked and by what evidence, never "passed".
pub fn report(pushed: &[String], remote: Option<&str>, ev: &[Evidence]) -> Report {
    let what: Vec<String> = pushed
        .iter()
        .zip(ev)
        .map(|(s, e)| format!("{} by {}", &s[..s.len().min(12)], e.text()))
        .collect();
    let data = json!({
        "verdict": "known_commit", "not_rechecked": true, "gates": [], "changed": 0, "remote": remote,
        "commits": pushed.iter().zip(ev).map(|(s, e)| json!({"sha": s, "evidence": {"kind": e.kind(), "id": e.id()}, "outcome": e.outcome().json()})).collect::<Vec<_>>(),
        "outcome": ev.first().map(|e| e.outcome().json()),
    });
    Report::new(data, format!("pre-push: not re-checked: known commit, {}.", what.join("; "))).with_exit(Exit::Ok)
}

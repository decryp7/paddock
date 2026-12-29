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
use crate::git::Git;
use crate::git_ask::Ancestry;
use crate::subject::GitRepo;
use paddock_approvals::Stage;
use paddock_cli::outcome::Sha;
use paddock_cli::{CheckId, Evidence as Proof, Exit, Outcome, Report, ToolVersion, UnixSeconds};
use paddock_env::{There, there};
use serde_json::{Value, json};
use std::path::Path;

/// The field of a record that says how strict its run was about a missing approval: the name of a [`Stage`]. `./dev land` takes only a
/// record of the landing for its push check; an older record names none.
pub const STAGE: &str = "approval_stage";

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
        /// The rows the record covers: a record of the land set left the host tests and `conformance-tests` to the landing CI run.
        scope: Scope,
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
            Evidence::Record {
                id, scope: Scope::Land, ..
            } => format!(
                "this tool's own pass record {id} (scope land: the host tests and `conformance-tests` are left to the landing CI run, not run for it)"
            ),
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

/// Which rows a pass record covers. A `./dev land` push check (`--set land`) runs the fast rows and shows the slow ones (the host tests) and
/// `conformance-tests` as skipped, left to the landing CI run. That record stands for a developer's push of the same commit (known
/// commit, [`Evidence::text`] names the rows left to CI), for the push to main that follows it and for the landing's own re-check; it is no
/// full-set pass for anything else (ER-33).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Every row of the plan ran or was skipped by the plan itself.
    Full,
    /// The landing push check: every row but the slow ones (the host tests) and `conformance-tests`, which the landing CI run runs. A
    /// developer's push of the same commit accepts it too (`find_for`, `need` = this scope), as do `./dev land` and the push to main.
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
    match args.rows() {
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
    /// Whether this program is the tool that origin/main holds; `Err` says why not, or why that is not known.
    fn mains_tool(&self) -> Result<(), String>;
}

/// Whether this run may use evidence at all: the hook's push of commits, with no override of what is measured.
pub fn applicable(args: &PrePushArgs, pushed: &[String]) -> bool {
    args.refs_from_stdin
        && args.files.is_empty()
        && args.base.is_none()
        && args.only.is_empty()
        && args.rows() == super::train_split::RowSet::All
        && !args.dry_run
        && !args.all_apps
        && !pushed.is_empty()
}

fn record_path(state: &Path, sha: &str) -> std::path::PathBuf {
    state.join("records").join(format!("{sha}.json"))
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
    let one = read_for(root, state, sha, need)?
        .ok_or("no valid pass record that covers the rows this push runs (a record of the land set covers only a developer's push)")?;
    covers(root, state, &one.from, base, MAX_CHAIN, need)?;
    Ok(Evidence::Record {
        id: one.id,
        outcome: one.outcome,
        scope: one.scope,
    })
}

/// The answer, or `None` and why a record is not used: what it would have proven is then run or looked for elsewhere.
fn or_unused<T>(sha: &str, answer: Result<T, String>) -> Option<T> {
    let say = |why: &String| {
        crate::log_text::eline(&format!(
            "pre-push: the pass record of {} is not used: {why}",
            crate::git::short(sha)
        ))
    };
    // conformance: dropped-error — said in the line before
    answer.inspect_err(say).ok()
}

/// Whether `sha` has a valid pass record (the push gate passed on it): evidence a later push may be measured from.
pub fn has_record(root: &Path, state: &Path, sha: &str) -> bool {
    or_unused(sha, read_for(root, state, sha, Scope::Full)).flatten().is_some()
}

/// What a landing record lets a push to main skip: the record's id, the rows it lists as passed, the generator ids its `goldens` row
/// checked.
#[derive(Debug, Clone)]
pub struct Reusable {
    /// The record's id.
    pub id: String,
    /// The rows it lists.
    pub rows: Vec<String>,
    /// The generator ids its `goldens` row checked; `None` for a record that names none.
    pub generators: Option<Vec<String>>,
    /// The stage its run judged the approvals at; `None` for a record that names none.
    pub stage: Option<Stage>,
}

impl Reusable {
    /// The rows this push may skip, given the generators it finds due (`facts.goldens`): `goldens` stands only for the generators the
    /// record's run checked, so a push that finds another due, cannot tell, or reads a record that names none runs it (ER-33). `conformance`
    /// stands only when the record's run was a landing's: elsewhere a missing approval, or a base that nobody could read, is a warning.
    pub fn rows_for(&self, due: &Result<Vec<String>, String>) -> Vec<String> {
        let goldens_hold = match (due, &self.generators) {
            (Ok(due), Some(ran)) => due.iter().all(|g| ran.contains(g)),
            // conformance: dropped-error — the row runs then and says it
            _ => false,
        };
        self.rows
            .iter()
            .filter(|r| r.as_str() != "goldens" || goldens_hold)
            .filter(|r| r.as_str() != "conformance" || self.stage == Some(Stage::Landing))
            .cloned()
            .collect()
    }
}

/// The rows a pass record of at least `need` passed on this exact commit, measured from `base` or older (see [`Reusable`]). A push to
/// main does not run them again (ER-8); `None` when there is no such record, and the push runs its rows.
pub fn reusable_rows(root: &Path, state: &Path, sha: &str, base: &str, need: Scope) -> Option<Reusable> {
    let one = or_unused(sha, read_for(root, state, sha, need))??;
    or_unused(sha, covers(root, state, &one.from, base, MAX_CHAIN, need))?;
    Some(Reusable {
        id: one.id,
        rows: one.rows,
        generators: one.generators,
        stage: one.stage,
    })
}

/// The id of the record that proves `sha`, measured from `base` or older, with every row; `None` when there is no record.
///
/// # Errors
/// One is there and does not count, or could not be read.
pub(super) fn record_of(root: &Path, state: &Path, sha: &str, base: &str) -> Result<Option<String>, String> {
    let Some(one) = read_one(root, state, sha)? else {
        return Ok(None);
    };
    if one.scope != Scope::Full {
        return Err("its push check left the host tests to the landing's CI run".into());
    }
    covers(root, state, &one.from, base, MAX_CHAIN, Scope::Full)?;
    Ok(Some(one.id))
}

/// One pass record, adopted.
struct Adopted {
    id: String,
    outcome: Outcome,
    scope: Scope,
    /// The commit it was measured from.
    from: String,
    /// The rows it passed.
    rows: Vec<String>,
    /// The generator ids its `goldens` row checked (`goldens_ids`); `None` when it names none.
    generators: Option<Vec<String>>,
    /// The stage its run judged the approvals at ([`STAGE`]); `None` when it names none.
    stage: Option<Stage>,
}

/// The record of `sha` when it covers `need`. One that covers less is an ordinary thing, and nothing to say in a push.
fn read_for(root: &Path, state: &Path, sha: &str, need: Scope) -> Result<Option<Adopted>, String> {
    Ok(read_one(root, state, sha)?.filter(|one| one.scope.covers(need)))
}

/// The record of `sha`, when it proves this commit. `Err` says why one that is there cannot be used.
fn read_one(root: &Path, state: &Path, sha: &str) -> Result<Option<Adopted>, String> {
    let path = record_path(state, sha);
    let unread = |e: &dyn std::fmt::Display| format!("the pass record {} cannot be read: {e}", path.display());
    let v: Value = match there(std::fs::read_to_string(&path)) {
        There::Yes(text) => serde_json::from_str(&text).map_err(|e| unread(&e))?,
        There::No => return Ok(None),
        There::NotKnown(e) => return Err(unread(&e)),
    };
    // A record made with another set of rows says nothing about a row added since (ER-33).
    if v["gate_rows"].as_str() != Some(row_set().as_str()) {
        return Err("the push check has other rows now than when its pass record was made".into());
    }
    let evidence = v.get("evidence").ok_or_else(|| unread(&"it holds no evidence"))?;
    let proof = Proof::from_json(evidence).map_err(|e| unread(&e))?;
    let texts = |of: &Value| -> Option<Vec<String>> { Some(of.as_array()?.iter().filter_map(|g| g.as_str().map(String::from)).collect()) };
    let of_it = matches!(proof.subject(), paddock_cli::Subject::Commit { sha: s, .. } if s.as_str() == sha);
    let scope = Scope::of_record(&v).ok_or_else(|| unread(&format!("this tool does not know its scope {}", v["scope"])))?;
    let from = v["base_commit"]
        .as_str()
        .ok_or_else(|| unread(&"it does not name the commit it was measured from"))?;
    let rows = texts(&v["gates"]).ok_or_else(|| unread(&"it does not name its rows"))?;
    if v["sha"] != sha || !of_it {
        return Err(unread(&"it is about another commit"));
    }
    match Proof::adopt(proof, &GitRepo(root)) {
        outcome @ Outcome::KnownCommit(_) => Ok(Some(Adopted {
            id: v["id"].as_str().unwrap_or_default().to_string(),
            outcome,
            scope,
            from: from.to_string(),
            rows,
            generators: texts(&v["goldens_ids"]),
            stage: v[STAGE].as_str().and_then(Stage::parse),
        })),
        other => Err(format!("the pass record does not prove this commit: {}", other.detail())),
    }
}

/// Whether a record measured from `from` covers a push measured from `base`: `from` is `base` or one of its ancestors, or `from`
/// has a valid record of its own that covers `base` (at most `depth` more records).
fn covers(root: &Path, state: &Path, from: &str, base: &str, depth: usize, need: Scope) -> Result<(), String> {
    let short = |s: &str| s[..s.len().min(12)].to_string();
    let git = Git::new(root);
    let base_sha = git.known_commit(base).map_err(|e| format!("the push's base {base}: {e}"))?;
    if git.is_ancestor(from, &base_sha)? == Ancestry::Yes {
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
    match read_for(root, state, from, need).map_err(|e| format!("{refused}; its own record: {e}"))? {
        Some(own) => covers(root, state, &own.from, base, depth - 1, need).map_err(|e| format!("{refused}; through its own record: {e}")),
        None => Err(format!("{refused}, and {} has no valid pass record of its own", short(from))),
    }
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
/// stands for).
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
    let git = Git::new(root);
    let tree = git
        .object_id(&format!("{sha}^{{tree}}"))?
        .ok_or_else(|| format!("{sha} is not a commit here"))?;
    let base_commit = git.known_commit(base).map_err(|e| format!("the base {base}: {e}"))?;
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
        let holding = Git::new(root).text(&[
            "for-each-ref",
            "--count=1",
            "--contains",
            base,
            "--format=%(refname)",
            &format!("refs/remotes/{tracking}/"),
        ]);
        let on_remote = match holding {
            Ok(refs) => !refs.trim().is_empty(),
            Err(why) => {
                trail.push(format!("{short}: whether the remote has the base {base} is not known: {why}"));
                false
            }
        };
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

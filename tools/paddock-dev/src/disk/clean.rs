//! `disk clean`: removes folders that are merged or stale-pushed and not live, and nothing else.
//!
//! Dry run is the default; only `--apply` removes. The state is worked out again right before each removal, never taken from
//! the index. Worktrees go through `git worktree remove` (no force: git itself refuses a locked or modified one); other
//! folders are removed only when they carry an owner record and lie under a configured root. Orphans, unsaved and live folders,
//! CI slot folders, user folders, runners, sccache, VMs and Docker (none of which carry a record) are never touched. The one exception is
//! an orphan build output (user decision 168): [`super::orphan`].

use super::config::{CommonArgs, Settings, gib};
use super::index::Index;
use super::measure::folder_size;
use super::record::{self, Kind};
use super::scan::{Found, Sizes, discover, scan};
use super::state::{Context, State, inspect};
use crate::safe_remove;
use crate::worktree::inventory;
use clap::Args;
use paddock_ci_config::settings::PADDOCK_DF;
use paddock_cli::{CliError, Report};
use serde_json::json;
use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// `disk clean`'s arguments.
#[derive(Args, Debug, Clone)]
pub struct CleanArgs {
    #[command(flatten)]
    /// The shared settings flags.
    pub common: CommonArgs,
    /// Remove what is reclaimable. Without it nothing is removed.
    #[arg(long, conflicts_with = "dry_run")]
    pub apply: bool,
    /// Say what would be removed and remove nothing (the default).
    #[arg(long)]
    pub dry_run: bool,
    /// Started by the self-scheduler ([`super::self_clean`]): takes the machine's one clean lock, stamps its start and logs. Not
    /// for typing.
    #[arg(long, hide = true, requires = "apply")]
    pub scheduled: bool,
}

/// Why a folder may not be removed, `None` when it may. `kind` and `state` are the freshly worked-out ones.
pub fn refusal(f: &Found, state: State) -> Option<String> {
    let Some(rec) = &f.record else {
        return Some("no owner record".to_string());
    };
    if !state.reclaimable() {
        return Some(format!("it is {}", state.word()));
    }
    match rec.kind {
        Kind::Slot => Some("a CI slot folder: the CI kit sweeps those itself".to_string()),
        Kind::Worktree | Kind::Build | Kind::Scratch => None,
    }
}

/// Releases the locked worktrees of every repository the records name whose owner is gone and whose work is pushed
/// ([`crate::worktree::inventory::release_expired`]); one call per repository, never per worktree. Returns the JSON of what was
/// removed or kept and the report text. A repository that cannot be read is said, never fatal.
fn release_expired_locks(s: &Settings, apply: bool, note: &mut dyn FnMut(&str)) -> (serde_json::Value, String) {
    let mut repos: Vec<String> = discover(s)
        .found
        .into_iter()
        .filter_map(|f| f.record)
        .filter(|r| r.kind == Kind::Worktree && !r.repo.is_empty())
        .map(|r| r.repo)
        .collect();
    repos.sort();
    repos.dedup();
    let (mut data, mut text) = (Vec::new(), String::new());
    for common in repos {
        // per-item: one release pass per repository, which lists its worktrees once (a handful of repositories, never one per folder)
        let repo = match crate::worktree::git::Repo::discover(Path::new(&common)) {
            Ok(r) => r,
            Err(e) => {
                text.push_str(&format!(
                    "lock release: {common} cannot be read ({e}). Next step: mount its disk; when the repository is gone for good, each folder \
                     below that names it says what to do\n"
                ));
                continue;
            }
        };
        match inventory::release_expired(&repo, crate::worktree::REMOTE_MAIN, !apply) {
            Ok(r) => {
                for line in r
                    .text
                    .lines()
                    .filter(|l| ["removed ", "would remove ", "failed "].iter().any(|w| l.starts_with(w)))
                {
                    note(&format!("disk clean: {line}"));
                }
                text.push_str(&r.text);
                data.push(r.data);
            }
            Err(e) => text.push_str(&format!("lock release: {common}: {} {}\n", e.message, e.hint)),
        }
    }
    (json!(data), text)
}

/// Runs `clean`.
pub fn run(a: &CleanArgs, env: &dyn Fn(&str) -> Option<String>, note: &mut dyn FnMut(&str)) -> Result<Report, CliError> {
    run_with(a, env, note, &mut |_| {})
}

/// How the clean learns what running processes use: the current folders, and every open path (the slow one).
pub struct Probes<'a> {
    /// [`crate::worktree::procs::process_folders`].
    pub processes: &'a dyn Fn() -> safe_remove::ProcessFolders,
    /// [`crate::worktree::procs::open_paths`].
    pub open: &'a dyn Fn() -> super::idle::OpenPaths,
}

/// [`run`] with a hook called for each folder after it was judged removable and before the removal is tried (tests change the
/// folder there, to show that the judgement is made again).
pub fn run_with(
    a: &CleanArgs,
    env: &dyn Fn(&str) -> Option<String>,
    note: &mut dyn FnMut(&str),
    before_remove: &mut dyn FnMut(&Path),
) -> Result<Report, CliError> {
    let probes = Probes {
        processes: &crate::worktree::procs::process_folders,
        open: &crate::worktree::procs::open_paths,
    };
    run_probed(a, env, note, before_remove, &probes)
}

/// The end of one phase of the clean: how long it took (ER-27), and the start of the next.
fn phase(name: &str, since: &mut Instant, note: &mut dyn FnMut(&str)) {
    note(&format!("disk clean: phase {name} took {:.1} s", since.elapsed().as_secs_f64()));
    *since = Instant::now();
}

/// Why nothing may go by its age now: the clock may have jumped ahead ([`super::self_clean::clock_jump`]). An `apply` notes when that
/// was first seen.
fn clock_refusal(index: &Path, apply: bool) -> Option<CliError> {
    use super::self_clean::{JUMP_SECS, KEY_JUMP, clock_jump, read_stamps};
    let now = crate::worktree::note::now_secs();
    let stamps = match read_stamps(index) {
        Ok(s) => s,
        Err(why) => {
            return Some(
                CliError::refused(format!(
                    "When the last clean ran is not known ({why}), so a clock that jumped ahead would not be seen."
                ))
                .with_hint("Next step: run `./dev disk scan`, which sets a damaged index aside, then the clean again."),
            );
        }
    };
    let days = clock_jump(now, stamps.done, stamps.jump)?;
    let mut hint =
        "Next step: check the date of this machine. When it is right, run the clean again tomorrow: it goes ahead then.".to_string();
    if apply && stamps.jump.is_none_or(|t| t > now || now - t > JUMP_SECS) {
        let noted = Index::open(index).and_then(|i| i.set_meta(KEY_JUMP, now));
        if let Err(why) = noted {
            hint.push_str(&format!(" (This could not be noted in the index: {why}.)"));
        }
    }
    Some(
        CliError::refused(format!(
            "The clock says that the last clean was {days} days ago. If it jumped ahead, everything looks old, so nothing is removed."
        ))
        .with_hint(hint),
    )
}

fn context_of(s: &Settings, processes: &safe_remove::ProcessFolders) -> Context {
    Context {
        now: crate::worktree::note::now_secs(),
        live_secs: s.live_secs,
        process_folders: processes.as_ref().ok().cloned(),
    }
}

/// [`run_with`] with the process probes given. The process list is read once for the whole pass and again only right before a
/// removal: it was read once for every folder, about 1300 times in the 23.7 minutes of 23 December 2026.
pub fn run_probed(
    a: &CleanArgs,
    env: &dyn Fn(&str) -> Option<String>,
    note: &mut dyn FnMut(&str),
    before_remove: &mut dyn FnMut(&Path),
    probes: &Probes<'_>,
) -> Result<Report, CliError> {
    let s = Settings::resolve(&a.common, env);
    s.located_roots()?;
    let index_path = s.index_file()?.to_path_buf();
    let seen = (probes.processes)();
    let open_seen: OnceCell<super::idle::OpenPaths> = OnceCell::new();
    let opened = || open_seen.get_or_init(|| (probes.open)()).clone();
    if a.apply && seen.is_err() {
        return Err(
            CliError::refused("The processes' current folders cannot be read here, so whether a folder is in use is not known.").with_hint(
                "Run `./dev disk clean --apply` on a machine where they can be read (Linux, macOS); `--dry-run` works everywhere.",
            ),
        );
    }
    let mut text = String::new();
    if let Some(e) = clock_refusal(&index_path, a.apply) {
        if a.apply {
            return Err(e);
        }
        let line = format!("::warning::disk clean: {} {}", e.message, e.hint);
        note(&line);
        text.push_str(&format!("{line}\n"));
    }
    let mut cached = Index::open_read_only(&index_path)
        .and_then(|i| i.latest_sizes())
        .unwrap_or_default();
    let (mut removed, mut kept, mut failed) = (Vec::new(), Vec::new(), Vec::new());
    let mut total = 0u64;
    note(&format!(
        "disk clean: {} (state is worked out fresh; {} thread(s))",
        if a.apply { "APPLY" } else { "dry run, nothing is removed" },
        s.jobs
    ));
    // User decision 380: the locks whose owner is proven gone are released first (the same checks as `./dev worktree clean`), so the
    // worktrees they held are folders this pass can judge.
    let mut since = Instant::now();
    let (released, released_text) = release_expired_locks(&s, a.apply, note);
    text.push_str(&released_text);
    phase("release locks", &mut since, note);
    // What that pass left part way counts with the rest.
    let earlier = released.as_array().into_iter().flatten();
    failed.extend(earlier.flat_map(|r| r["failed"].as_array().cloned().unwrap_or_default()));
    let super::scan::Listing { found, unread } = discover(&s);
    for (p, why) in &unread {
        let line = format!("not read: {} ({why})", p.display());
        note(&format!("disk clean: {line}"));
        text.push_str(&format!("{line}\n"));
    }
    let mut lists = Listed::default();
    // The worktrees this pass removes (or would): their build output goes with them and is not listed twice.
    let (worktrees, folders) = with_released(&released);
    let mut gone: Vec<PathBuf> = worktrees.iter().map(PathBuf::from).collect();
    for f in &found {
        // Named above already: in a dry run it is still there.
        let listed = f.path.display().to_string();
        if worktrees.contains(&listed) || folders.contains(&listed) {
            continue;
        }
        // The clock is read for every folder; what may go is looked at again, afresh, right before its removal.
        let ctx = context_of(&s, &seen);
        let state = inspect(&f.path, f.record.as_ref(), &ctx).state;
        // An orphan build output (no owner record, cargo or node markers, idle seven days, open in no process): user decision 168.
        if f.record.is_none() && f.record_error.is_none() {
            if super::orphan::ours(&f.path, &s.roots, None).is_err() {
                if let Some(why) = interrupted(&f.path) {
                    refused(&listed, &why.into(), note, &mut text, &mut kept, &mut failed);
                }
                continue;
            }
            let p = f.path.display().to_string();
            let kind = safe_remove::Kind::Orphan { worktree: None };
            let seen_now = safe_remove::Seen {
                open: &opened,
                ..safe_remove::Seen::with(seen.clone())
            };
            // Ours but not to go now: said, with the reason, like every folder that is kept.
            if let Err(why) = safe_remove::check_kind(&kind, &f.path, &s.roots, &seen_now) {
                refused(&p, &why.into(), note, &mut text, &mut kept, &mut failed);
                continue;
            }
            let bytes = cached
                .remove(&p)
                .map(|r| r.bytes)
                .unwrap_or_else(|| folder_size(&f.path, s.folder_timeout).bytes);
            if !a.apply {
                text.push_str(&format!("would remove {p} ({}, orphan build output, idle 7+ days)\n", gib(bytes)));
                removed.push(json!({"path": p, "bytes": bytes, "state": "orphan", "kind": "orphan-build", "owner": "", "dry_run": true}));
                total += bytes;
                continue;
            }
            before_remove(&f.path);
            // Again, right before acting: processes, open files and the clock afresh.
            let fresh = safe_remove::Seen {
                open: probes.open,
                ..safe_remove::Seen::with((probes.processes)())
            };
            match safe_remove::remove_kind(&kind, &f.path, &s.roots, &fresh) {
                Ok(_) => {
                    note(&format!(
                        "disk clean: removed {p} ({}, orphan build output, idle 7+ days)",
                        gib(bytes)
                    ));
                    text.push_str(&format!("removed {p} ({}, orphan build output, idle 7+ days)\n", gib(bytes)));
                    removed.push(json!({"path": p, "bytes": bytes, "state": "orphan", "kind": "orphan-build", "owner": ""}));
                    total += bytes;
                }
                Err(why) => refused(&p, &why, note, &mut text, &mut kept, &mut failed),
            }
            continue;
        }
        if let Some(e) = &f.record_error {
            let why = format!("its owner record is unreadable ({e})");
            refused(&f.path.display().to_string(), &why.into(), note, &mut text, &mut kept, &mut failed);
            continue;
        }
        if let Some(why) = refusal(f, state) {
            // Orphans and non-reclaimable states are the bulk: only the reclaimable-but-refused ones are worth a line, and a worktree's
            // record on a folder that is none: nothing else would name it again.
            let named = |r: &record::Record| {
                let lost = r.kind == Kind::Worktree && inventory::is_lost(&f.path);
                lists
                    .no_worktree(&f.path, r)
                    .or_else(|| serves_unknown(r))
                    .or_else(|| lost.then(|| inventory::LOST.to_string()))
                    .or_else(|| interrupted(&f.path))
            };
            if let Some(why) = f.record.as_ref().and_then(named) {
                refused(&f.path.display().to_string(), &why.into(), note, &mut text, &mut kept, &mut failed);
                continue;
            }
            if state.reclaimable() {
                kept.push(json!({"path": f.path.display().to_string(), "reason": why}));
                text.push_str(&format!("keep {} ({why})\n", f.path.display()));
            }
            continue;
        }
        let p = f.path.display().to_string();
        let (kind, owner) = f.record.as_ref().map_or(("", String::new()), |r| (r.kind.word(), r.owner.clone()));
        let result = if a.apply {
            before_remove(&f.path);
            // Again, right before acting: state, processes and the clock afresh, then the shared check inside `remove_with`.
            let fresh = (probes.processes)();
            let ctx = context_of(&s, &fresh);
            let again = inspect(&f.path, record::read(&f.path).ok().flatten().as_ref(), &ctx).state;
            if again.reclaimable() {
                // The size is read before the folder goes.
                let bytes = cached
                    .remove(&p)
                    .map(|r| r.bytes)
                    .unwrap_or_else(|| folder_size(&f.path, s.folder_timeout).bytes);
                safe_remove::remove_with(&f.path, &s.roots, fresh).map(|_| bytes)
            } else {
                Err(format!("it became {} while cleaning", again.word()).into())
            }
        } else {
            let bytes = cached
                .remove(&p)
                .map(|r| r.bytes)
                .unwrap_or_else(|| folder_size(&f.path, s.folder_timeout).bytes);
            safe_remove::check_with(&f.path, &s.roots, seen.clone())
                .map(|_| bytes)
                .map_err(safe_remove::Refusal::from)
        };
        if result.is_ok() {
            gone.push(f.path.clone());
        }
        match result {
            Ok(bytes) if !a.apply => {
                text.push_str(&format!(
                    "would remove {p} ({}, {kind}, {}, owner {owner})\n",
                    gib(bytes),
                    state.word()
                ));
                removed.push(json!({"path": p, "bytes": bytes, "state": state.word(), "kind": kind, "owner": owner, "dry_run": true}));
                total += bytes;
            }
            Ok(bytes) => {
                note(&format!(
                    "disk clean: removed {p} ({}, {kind}, {}, owner {owner})",
                    gib(bytes),
                    state.word()
                ));
                text.push_str(&format!("removed {p} ({}, {kind}, {}, owner {owner})\n", gib(bytes), state.word()));
                removed.push(json!({"path": p, "bytes": bytes, "state": state.word(), "kind": kind, "owner": owner}));
                total += bytes;
            }
            Err(why) => refused(&p, &why, note, &mut text, &mut kept, &mut failed),
        }
    }
    phase("folders", &mut since, note);
    let idle = idle_build_output(a.apply, &s, &found, &gone, &mut cached, &seen, &opened, probes, before_remove, note);
    text.push_str(&idle.text);
    total += idle.bytes;
    failed.extend(idle.failed.iter().cloned());
    phase("idle build output", &mut since, note);
    text.push_str(&format!(
        "{} {} folder(s), {}\n",
        if a.apply { "Removed" } else { "Would remove" },
        removed.len() + idle.removed.len(),
        gib(total)
    ));
    if !worktrees.is_empty() {
        text.push_str(&format!(
            "Not in that number: {} worktree(s) and {} folder(s) of theirs, named first above\n",
            worktrees.len(),
            folders.len()
        ));
    }
    if !failed.is_empty() {
        text.push_str(&format!(
            "::warning::disk clean: {} folder(s) were partly removed; each line above says what to do\n",
            failed.len()
        ));
    }
    // ER-24: the disk stays under 70% full. Said after a real clean (a dry run changes nothing), with the next step when it is not.
    if a.apply
        && let Some(root) = s.roots.iter().find(|r| r.is_dir())
    {
        let df = env(PADDOCK_DF.name).filter(|v| !v.is_empty()).unwrap_or_else(|| "df".to_string());
        match super::check::used_percent(root, &df) {
            Ok(p) if p > super::check::TARGET_USED_PERCENT => {
                let line = format!(
                    "::warning::disk clean: {} is {p}% used, above the {}% target (ER-24). Next step: `./dev disk report` shows the largest folders; drop merged worktrees and unused apps' build folders.",
                    root.display(),
                    super::check::TARGET_USED_PERCENT
                );
                note(&line);
                text.push_str(&format!("{line}\n"));
            }
            Ok(p) => text.push_str(&format!(
                "disk: {p}% used on {} (target under {}%)\n",
                root.display(),
                super::check::TARGET_USED_PERCENT
            )),
            Err(why) => {
                let line = format!(
                    "::warning::disk clean: how full {} is was not measured ({why}); the 70% target is not checked",
                    root.display()
                );
                note(&line);
                text.push_str(&format!("{line}\n"));
            }
        }
    }
    if a.apply {
        let (index, _) = Index::open_or_recover(&index_path, crate::worktree::note::now_secs());
        if let Some(mut i) = index {
            let _ = scan(&s, Sizes::Skip, Some(&mut i), &mut |_| {});
            // A finished clean, manual or scheduled, moves the next scheduled one a week away (self_clean).
            let _ = i.set_meta(super::self_clean::KEY_DONE, crate::worktree::note::now_secs());
        }
    }
    // The temp folder's declared leftovers go with the same command (ER-51, one clean-up): only the folder the environment names, never
    // a fallback (a caller whose environment names none, a test, sweeps nothing).
    let temp = match super::temp::named_root(env) {
        Some(root) => {
            let t = super::temp::TempArgs {
                apply: a.apply,
                dry_run: !a.apply,
                root: Some(root),
            };
            match super::temp::run(&t, env, note) {
                Ok(r) => {
                    text.push_str(&format!("{}\n", r.text));
                    r.data
                }
                Err(e) => {
                    note(&format!("::warning::disk clean: the temp folder was not swept: {e}"));
                    json!({"error": e.to_string()})
                }
            }
        }
        None => json!({"skipped": "no TMPDIR, TEMP or TMP: the temp folder is not swept here (`./dev disk temp --root <folder>`)"}),
    };
    phase("temp folder", &mut since, note);
    Ok(Report::new(
        json!({"apply": a.apply, "removed": removed, "kept": kept, "failed": failed, "bytes": total, "temp": temp, "released_locks": released,
               "not_read": unread.iter().map(|(p, why)| json!({"path": p.display().to_string(), "reason": why})).collect::<Vec<_>>(),
               "idle": {"removed": idle.removed, "kept": idle.kept, "bytes": idle.bytes}}),
        text,
    ))
}

/// The worktrees of the repositories the records name, each repository read once.
#[derive(Default)]
struct Listed(std::collections::HashMap<String, Result<Vec<String>, String>>);

impl Listed {
    /// Why a folder whose record says it is a worktree is none, or may be none: its repository does not list it, as after a removal
    /// that stopped part way, or cannot be asked. The folder's own `.git` says which repository that is, also when the record names the
    /// place it had before; the record speaks for a folder without one.
    fn no_worktree(&mut self, path: &Path, rec: &record::Record) -> Option<String> {
        use crate::worktree::git::{Repo, key};
        if rec.kind != Kind::Worktree {
            return None;
        }
        let me = key(path);
        if self.of(&rec.repo).as_ref().is_ok_and(|l| l.contains(&me)) {
            return None;
        }
        let own = path.join(".git").symlink_metadata().is_ok().then(|| Repo::discover(path));
        let repo = match own {
            Some(Ok(r)) => r.common_dir.display().to_string(),
            _ => rec.repo.clone(),
        };
        match self.of(&repo) {
            Ok(l) if l.contains(&me) => None,
            Ok(_) => Some(safe_remove::NOT_LISTED.to_string()),
            Err(why) => Some(format!(
                "its record says it is a worktree of {repo}, whose worktrees cannot be listed ({why}); mount its disk when that is away; \
                 when the repository is gone for good, look whether the folder holds something you need, then delete it"
            )),
        }
    }

    /// The worktrees the repository at `repo` lists.
    fn of(&mut self, repo: &str) -> &Result<Vec<String>, String> {
        use crate::worktree::git::{Repo, key, worktrees};
        self.0.entry(repo.to_string()).or_insert_with(|| {
            // per-item: one list per repository (a handful), never one per folder
            let repo = Repo::discover(Path::new(repo)).map_err(|e| e.to_string())?;
            let list = worktrees(&repo).map_err(|e| e.to_string())?;
            Ok(list.iter().map(|w| key(Path::new(&w.path))).collect())
        })
    }
}

/// Why a folder that serves a worktree stays when that worktree cannot be found and may still be there.
fn serves_unknown(rec: &record::Record) -> Option<String> {
    use crate::worktree::expiry::{Place, place};
    // Judged by its own age, whatever became of its worktree.
    if crate::kept_folders::declared_scratch(&rec.owner) {
        return None;
    }
    match place(Path::new(&rec.link)) {
        Place::Unknown(why) if !rec.link.is_empty() => Some(format!(
            "whether the worktree it serves is gone is not known ({}: {why}); mount its disk, or delete this folder when that worktree \
             is gone for good",
            rec.link
        )),
        _ => None,
    }
}

/// What is left of a worktree whose removal was killed, said when deleted files are all that git finds changed in it.
fn interrupted(path: &Path) -> Option<String> {
    if !path.join(".git").is_file() {
        return None;
    }
    let state = crate::worktree::git::WorkState::files(path).ok()?;
    state.only_deleted().then(|| state.holds()).flatten()
}

/// The worktrees the first pass removed (or would), and the folders that go with them, by path.
fn with_released(released: &serde_json::Value) -> (Vec<String>, Vec<String>) {
    let rows = |v: &serde_json::Value| v.as_array().cloned().unwrap_or_default();
    let path = |r: &serde_json::Value| r["path"].as_str().map(str::to_string);
    let worktrees: Vec<_> = rows(released).iter().flat_map(|r| rows(&r["removed"])).collect();
    let folders = worktrees.iter().flat_map(|w| rows(&w["evicted"]["removed"]));
    (
        worktrees.iter().filter_map(path).collect(),
        folders.filter_map(|f| path(&f)).collect(),
    )
}

/// A folder that did not go: `kept` when nothing of it was touched, `failed` when the removal stopped part way.
fn refused(
    p: &str,
    why: &safe_remove::Refusal,
    note: &mut dyn FnMut(&str),
    text: &mut String,
    kept: &mut Vec<serde_json::Value>,
    failed: &mut Vec<serde_json::Value>,
) {
    let (done, list) = match why {
        safe_remove::Refusal::Kept(_) => ("kept", kept),
        safe_remove::Refusal::Partly(_) => ("failed on", failed),
    };
    note(&format!("disk clean: {done} {p} ({why})"));
    text.push_str(&format!("{} {p} ({why})\n", why.word()));
    list.push(json!({"path": p, "reason": why.to_string()}));
}

/// What the pass over idle worktrees did.
#[derive(Default)]
struct IdleOut {
    removed: Vec<serde_json::Value>,
    kept: Vec<serde_json::Value>,
    failed: Vec<serde_json::Value>,
    bytes: u64,
    text: String,
}

impl IdleOut {
    fn keep(&mut self, path: &Path, why: &safe_remove::Refusal, bytes: u64) {
        let p = path.display().to_string();
        let list = match why {
            safe_remove::Refusal::Kept(_) => &mut self.kept,
            safe_remove::Refusal::Partly(_) => &mut self.failed,
        };
        self.text
            .push_str(&format!("{} {p} ({}, build output: {why})\n", why.word(), gib(bytes)));
        list.push(json!({"path": p, "reason": why.to_string(), "bytes": bytes}));
    }
}

/// Removes (or names) the build output of idle worktrees ([`super::idle`]).
#[allow(clippy::too_many_arguments)]
fn idle_build_output(
    apply: bool,
    s: &Settings,
    found: &[Found],
    gone: &[PathBuf],
    cached: &mut std::collections::HashMap<String, super::index::SizeRow>,
    seen: &safe_remove::ProcessFolders,
    opened: &dyn Fn() -> super::idle::OpenPaths,
    probes: &Probes<'_>,
    before_remove: &mut dyn FnMut(&Path),
    note: &mut dyn FnMut(&str),
) -> IdleOut {
    use super::idle;
    let mut out = IdleOut::default();
    let now = crate::worktree::note::now_secs();
    let mut size = |p: &Path| {
        cached
            .remove(&p.display().to_string())
            .map(|r| r.bytes)
            .unwrap_or_else(|| folder_size(p, s.folder_timeout).bytes)
    };
    let staying = found.iter().filter(|f| !gone.contains(&f.path));
    for (worktree, outputs) in idle::candidates(staying, now) {
        // per-item: one judgement, size and removal per idle output (a handful a worktree)
        for path in outputs {
            let p = path.display().to_string();
            let kind = safe_remove::Kind::BuildOutput { worktree: &worktree };
            let roots = std::slice::from_ref(&worktree);
            let bytes = size(&path);
            let result = if apply {
                before_remove(&worktree);
                // Again for each output, right before acting: a build or a process that came meanwhile keeps it.
                let open = || (probes.open)();
                let fresh = safe_remove::Seen {
                    open: &open,
                    ..safe_remove::Seen::with((probes.processes)())
                };
                safe_remove::remove_kind(&kind, &path, roots, &fresh).map(|_| ())
            } else {
                let seen_now = safe_remove::Seen {
                    open: opened,
                    now,
                    ..safe_remove::Seen::with(seen.clone())
                };
                safe_remove::check_kind(&kind, &path, roots, &seen_now)
                    .map(|_| ())
                    .map_err(safe_remove::Refusal::from)
            };
            if let Err(why) = result {
                out.keep(&path, &why, bytes);
                continue;
            }
            if apply {
                note(&format!(
                    "disk clean: removed {p} ({}, build output of an idle worktree)",
                    gib(bytes)
                ));
                out.text
                    .push_str(&format!("removed {p} ({}, build output, idle 7+ days)\n", gib(bytes)));
            } else {
                out.text
                    .push_str(&format!("would remove {p} ({}, build output, idle 7+ days)\n", gib(bytes)));
            }
            out.bytes += bytes;
            out.removed.push(json!({"path": p, "bytes": bytes, "dry_run": !apply}));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::record::Record;

    fn found(kind: Option<Kind>) -> Found {
        Found {
            path: "/r/x".into(),
            record: kind.map(|k| Record::new(k, "a:b")),
            record_error: None,
        }
    }

    #[test]
    fn only_merged_and_stale_pushed_folders_with_a_record_may_go() {
        assert!(refusal(&found(Some(Kind::Worktree)), State::Merged).is_none());
        assert!(refusal(&found(Some(Kind::Build)), State::StalePushed).is_none());
        for state in [State::Live, State::Unsaved, State::Orphan] {
            assert!(refusal(&found(Some(Kind::Build)), state).is_some(), "{state:?}");
        }
        assert!(refusal(&found(None), State::Merged).unwrap().contains("no owner record"));
        assert!(refusal(&found(Some(Kind::Slot)), State::Merged).unwrap().contains("CI kit"));
    }

    fn old_record(dir: &Path, kind: Kind, link: &str) {
        let mut r = Record::new(kind, "implementer:t");
        r.created = 1_000_000;
        r.last_used = 1_000_000;
        r.link = link.to_string();
        record::write(dir, &r).unwrap();
        // The folder's own time counts as use too: age it.
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        paddock_testkit::file_time::set_folder_time(dir, old);
    }

    fn setup() -> (tempfile::TempDir, CleanArgs) {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("dev-targets");
        for n in ["stale-build", "fresh-build", "stale-slot", "stale-orphan"] {
            std::fs::create_dir_all(root.join(n)).unwrap();
            std::fs::write(root.join(n).join("data"), vec![0u8; 10_000]).unwrap();
        }
        old_record(&root.join("stale-build"), Kind::Build, "");
        record::write(&root.join("fresh-build"), &Record::new(Kind::Build, "implementer:t")).unwrap();
        old_record(&root.join("stale-slot"), Kind::Slot, "");
        // stale-orphan has no record at all.
        let a = CleanArgs {
            common: CommonArgs {
                roots: vec![root],
                index: Some(d.path().join("i.sqlite")),
                jobs: Some(2),
                ..CommonArgs::default()
            },
            apply: false,
            dry_run: false,
            scheduled: false,
        };
        (d, a)
    }

    // Reading other processes' folders is not implemented on Windows (ADR 0083 §1), so it never judges a folder unused: see the test below.
    #[cfg(not(windows))]
    #[test]
    fn the_default_is_a_dry_run_that_removes_nothing_and_names_what_it_would() {
        let (d, a) = setup();
        let r = run(&a, &|_| None, &mut |_| {}).unwrap();
        assert!(r.text.contains("would remove") && r.text.contains("stale-build"), "{}", r.text);
        assert!(r.text.contains("Would remove 1 folder(s)"), "{}", r.text);
        for n in ["stale-build", "fresh-build", "stale-slot", "stale-orphan"] {
            assert!(d.path().join("dev-targets").join(n).is_dir(), "{n} must still be there");
        }
    }

    // Reading other processes' folders is not implemented on Windows (ADR 0083 §1), so it never judges a folder unused: see the test below.
    #[cfg(not(windows))]
    #[test]
    fn a_real_clean_stamps_its_end_in_the_index_and_a_dry_run_does_not() {
        let (_d, mut a) = setup();
        let index = a.common.index.clone().unwrap();
        run(&a, &|_| None, &mut |_| {}).unwrap();
        assert!(
            !index.exists()
                || Index::open_read_only(&index)
                    .unwrap()
                    .meta(super::super::self_clean::KEY_DONE)
                    .unwrap()
                    .is_none()
        );
        a.apply = true;
        let before = crate::worktree::note::now_secs();
        run(&a, &|_| None, &mut |_| {}).unwrap();
        let done = Index::open_read_only(&index)
            .unwrap()
            .meta(super::super::self_clean::KEY_DONE)
            .unwrap()
            .expect("stamped");
        assert!(done >= before);
    }

    /// A repository that cannot be asked is named with what a person does.
    #[test]
    fn a_repository_that_cannot_be_read_gets_a_next_step() {
        let (d, a) = setup();
        let away = d.path().join("no-such-disk/repo/.git");
        let rec = Record {
            repo: away.display().to_string(),
            ..Record::new(Kind::Worktree, "implementer:t")
        };
        record::write(&d.path().join("dev-targets/fresh-build"), &rec).unwrap();
        let r = run(&a, &|_| None, &mut |_| {}).unwrap();
        let line = r.text.lines().find(|l| l.starts_with("lock release: ")).unwrap_or_default();
        assert!(line.contains(&rec.repo) && line.contains("Next step: mount its disk"), "{}", r.text);
    }

    /// A clock that jumped ahead makes everything old. The last clean's stamp shows it: nothing goes, and a day later the clock is
    /// believed.
    #[cfg(not(windows))]
    #[test]
    fn a_clock_that_jumped_ahead_removes_nothing() {
        use super::super::self_clean::{KEY_DONE, KEY_JUMP};
        let (d, mut a) = setup();
        let now = crate::worktree::note::now_secs();
        let index = Index::open(a.common.index.as_ref().unwrap()).unwrap();
        index.set_meta(KEY_DONE, now - 40 * 86_400).unwrap();
        let build = d.path().join("dev-targets/stale-build");
        let dry = run(&a, &|_| None, &mut |_| {}).unwrap();
        assert!(dry.text.contains("::warning::") && dry.text.contains("40 days"), "{}", dry.text);
        assert!(index.meta(KEY_JUMP).unwrap().is_none(), "a dry run writes nothing");
        a.apply = true;
        for _ in 0..2 {
            let e = run(&a, &|_| None, &mut |_| {}).unwrap_err();
            assert!(
                e.message.contains("40 days") && e.hint.contains("tomorrow"),
                "{} {}",
                e.message,
                e.hint
            );
            assert!(build.is_dir());
        }
        // The clock still says so a day after it was first seen: the machine was off that long.
        index.set_meta(KEY_JUMP, now - 86_400).unwrap();
        let r = run(&a, &|_| None, &mut |_| {}).unwrap();
        assert!(!build.exists(), "{}", r.text);
        // An index that cannot be read is no proof that the clock is right.
        drop(index);
        std::fs::write(a.common.index.as_ref().unwrap(), "no database").unwrap();
        assert!(run(&a, &|_| None, &mut |_| {}).unwrap_err().message.contains("not known"));
    }

    /// A root or container that cannot be looked at is said, never taken for an empty one.
    #[test]
    fn a_folder_that_cannot_be_listed_is_named_by_the_clean() {
        let (d, mut a) = setup();
        let away = d.path().join("no-such-disk");
        a.common.roots.push(away.clone());
        #[allow(unused_mut)]
        let mut unread = vec![away];
        #[cfg(unix)]
        let shut = |mode: u32| {
            use std::os::unix::fs::PermissionsExt;
            let wt = d.path().join("dev-targets/wt");
            std::fs::create_dir_all(&wt).unwrap();
            std::fs::set_permissions(&wt, std::fs::Permissions::from_mode(mode)).unwrap();
            wt
        };
        #[cfg(unix)]
        if paddock_testkit::denied::modes_bind() {
            unread.push(shut(0o000));
        }
        let r = run(&a, &|_| None, &mut |_| {}).unwrap();
        #[cfg(unix)]
        shut(0o755);
        assert_eq!(r.data["not_read"].as_array().map_or(0, Vec::len), unread.len(), "{}", r.data);
        for p in unread {
            let line = r.text.lines().find(|l| l.contains(&p.display().to_string()));
            assert!(
                line.is_some_and(|l| l.contains("not known") && l.contains("Next step")),
                "{}: {}",
                p.display(),
                r.text
            );
        }
    }

    // Reading other processes' folders is not implemented on Windows (ADR 0083 §1), so it never judges a folder unused: see the test below.
    #[cfg(not(windows))]
    #[test]
    fn apply_removes_only_the_stale_recorded_build_folder_and_logs_its_path_and_size() {
        let (d, mut a) = setup();
        a.apply = true;
        let mut logged = Vec::new();
        let r = run(&a, &|_| None, &mut |l| logged.push(l.to_string())).unwrap();
        let root = d.path().join("dev-targets");
        assert!(!root.join("stale-build").exists());
        for keep in ["fresh-build", "stale-slot", "stale-orphan"] {
            assert!(root.join(keep).is_dir(), "{keep} must be kept");
        }
        assert!(
            logged
                .iter()
                .any(|l| l.contains("removed") && l.contains("stale-build") && l.contains("GiB")),
            "{logged:?}"
        );
        assert_eq!(r.data["removed"].as_array().unwrap().len(), 1);
    }

    /// An unrecorded cargo target whose newest entry is `days` old, under the setup's root.
    #[cfg(not(windows))]
    fn orphan_target(root: &Path, name: &str, days: u64) -> std::path::PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(dir.join("debug/out")).unwrap();
        std::fs::write(dir.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55").unwrap();
        std::fs::write(dir.join("debug/out/lib.rlib"), vec![0u8; 10_000]).unwrap();
        let t = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400 + 3600);
        std::fs::File::options()
            .write(true)
            .open(dir.join("debug/out/lib.rlib"))
            .unwrap()
            .set_modified(t)
            .unwrap();
        std::fs::File::options()
            .write(true)
            .open(dir.join("CACHEDIR.TAG"))
            .unwrap()
            .set_modified(t)
            .unwrap();
        for d in [dir.join("debug/out"), dir.join("debug"), dir.clone()] {
            paddock_testkit::file_time::set_folder_time(&d, t);
        }
        dir
    }

    /// User decision 168: an orphan build output idle for seven days goes with `--apply`; a younger one and one without markers stay.
    #[cfg(not(windows))]
    #[test]
    fn apply_removes_an_old_orphan_build_output_and_keeps_a_young_one_and_one_without_markers() {
        let (d, mut a) = setup();
        let root = d.path().join("dev-targets");
        let old = orphan_target(&root, "old-target", 8);
        let young = orphan_target(&root, "young-target", 6);
        let mut dry = a.clone();
        dry.apply = false;
        let r = run(&dry, &|_| None, &mut |_| {}).unwrap();
        assert!(
            r.text.lines().any(|l| l.starts_with("would remove") && l.contains("old-target")),
            "{}",
            r.text
        );
        let young_line = r.text.lines().find(|l| l.contains("young-target")).unwrap_or_default();
        assert!(
            young_line.starts_with("keep") && young_line.contains("in the last 7 days") && young_line.contains("a clean takes it once"),
            "{young_line}"
        );
        assert!(old.is_dir(), "a dry run removes nothing");
        a.apply = true;
        let r = run(&a, &|_| None, &mut |_| {}).unwrap();
        assert!(!old.exists(), "{}", r.text);
        assert!(young.is_dir(), "six days is too young");
        assert!(root.join("stale-orphan").is_dir(), "no markers: kept");
        assert!(
            r.data["removed"].as_array().unwrap().iter().any(|e| e["kind"] == "orphan-build"),
            "{}",
            r.data
        );
    }

    /// A build folder that serves a worktree on a disk that is not mounted stays, and the clean says so: it was silent about it.
    #[cfg(not(windows))]
    #[test]
    fn a_folder_that_serves_a_worktree_on_a_missing_disk_is_kept_and_named() {
        let (d, mut a) = setup();
        let served = d.path().join("no-such-disk/wt/w").display().to_string();
        old_record(&d.path().join("dev-targets/stale-build"), Kind::Build, &served);
        // A test temp folder goes by its own age, whatever became of its worktree: a young one is no news.
        let mut young = Record::new(Kind::Scratch, crate::kept_folders::TEST_TMP_OWNER);
        young.link = served.clone();
        let tmp = d.path().join("dev-targets/tt/1a2b3c4d");
        std::fs::create_dir_all(&tmp).unwrap();
        record::write(&tmp, &young).unwrap();
        for apply in [false, true] {
            a.apply = apply;
            let r = run(&a, &|_| None, &mut |_| {}).unwrap();
            assert!(tmp.is_dir() && !r.text.contains("1a2b3c4d"), "{}", r.text);
            let line = r.text.lines().find(|l| l.contains("stale-build")).unwrap_or_default();
            assert!(line.starts_with("keep ") && line.contains("its disk may be away"), "{}", r.text);
            assert!(line.contains(&served) && line.contains("mount"), "it says what to do: {line}");
        }
        assert!(d.path().join("dev-targets/stale-build").is_dir());
    }

    /// A `gen-check` folder without a record that is named like a worktree's key was asked by nobody: its worktree went before the record
    /// existed. The clean asks it the orphan row; what is named otherwise there stays.
    #[cfg(not(windows))]
    #[test]
    fn an_unrecorded_folder_of_gen_check_with_a_worktrees_key_is_judged_as_an_orphan() {
        let (d, mut a) = setup();
        let gen_check = d.path().join("dev-targets/gen-check");
        let old = orphan_target(&gen_check, "gone-1a2b3c4d", 8);
        let young = orphan_target(&gen_check, "young-1a2b3c4d", 6);
        let others: Vec<_> = ["libduckdb", "gone-AABBCCDD", "gone-1a2b3c4", "gone-1a2b3c4d5", "-1a2b3c4d"]
            .iter()
            .map(|n| orphan_target(&gen_check, n, 30))
            .collect();
        let deeper = orphan_target(&gen_check.join("libduckdb"), "gone-1a2b3c4d", 30);
        // Only `gen-check` holds folders of that name: elsewhere it is somebody's folder.
        let elsewhere = orphan_target(&d.path().join("dev-targets/other"), "gone-1a2b3c4d", 30);
        let r = run(&a, &|_| None, &mut |_| {}).unwrap();
        let line = |r: &Report, p: &Path| {
            let named = format!("{} ", p.display());
            r.text.lines().find(|l| l.contains(&named)).unwrap_or_default().to_string()
        };
        assert!(line(&r, &old).starts_with("would remove"), "{}", r.text);
        assert!(
            line(&r, &young).starts_with("keep") && line(&r, &young).contains("in the last 7 days"),
            "{}",
            r.text
        );
        a.apply = true;
        let r = run(&a, &|_| None, &mut |_| {}).unwrap();
        assert!(!old.exists() && young.is_dir(), "{}", r.text);
        for p in others.iter().chain([&deeper, &elsewhere]) {
            assert!(p.is_dir(), "{} must stay\n{}", p.display(), r.text);
        }
    }

    /// D3: the orphan pass asks the removal in the dry run too, and says what it keeps: a repository inside, a process, an unreadable
    /// record. It asked only its own three questions and wrote the folder a record to pass the rest.
    #[cfg(not(windows))]
    #[test]
    fn an_orphan_is_kept_with_its_reason_by_the_dry_run_and_by_the_clean() {
        let (d, a) = setup();
        let root = d.path().join("dev-targets");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(20 * 86_400);
        let clone = orphan_target(&root, "with-clone", 20);
        // A repository git cannot read: whether it holds work is not known.
        std::fs::create_dir(clone.join("debug/.git")).unwrap();
        for p in ["debug/.git", "debug", ""] {
            paddock_testkit::file_time::set_folder_time(&clone.join(p), old);
        }
        let busy = orphan_target(&root, "busy", 20);
        let garbled = orphan_target(&root, "garbled", 20);
        std::fs::write(record::path_of(&garbled), "not a record").unwrap();
        for apply in [false, true] {
            let a = CleanArgs { apply, ..a.clone() };
            let (busy_in, open) = (busy.join("debug"), || Ok(Vec::new()));
            let probes = Probes {
                processes: &|| Ok(vec![busy_in.clone()]),
                open: &open,
            };
            let r = run_probed(&a, &|_| None, &mut |_| {}, &mut |_| {}, &probes).unwrap();
            for (dir, word) in [(&clone, "git could not say"), (&busy, "current folder"), (&garbled, "unreadable")] {
                let row = r.data["kept"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|k| k["path"] == dir.display().to_string());
                let why = row.map(|r| r["reason"].to_string()).unwrap_or_default();
                assert!(
                    why.contains(word) && dir.is_dir(),
                    "apply {apply}, {}: {why}\n{}",
                    dir.display(),
                    r.text
                );
            }
            assert!(
                record::read(&clone) == Ok(None) && record::read(&busy) == Ok(None),
                "no record was written"
            );
        }
    }

    /// ER-51, one clean-up: `disk clean` also sweeps the temp folder the environment names (`disk temp`), dry run and apply alike, and
    /// a caller whose environment names none sweeps nothing (the control: the in-memory environment of the tests above).
    #[cfg(not(windows))]
    #[test]
    fn clean_sweeps_the_named_temp_folder_and_none_without_one() {
        let (d, mut a) = setup();
        let tmp = d.path().join("os-tmp");
        std::fs::create_dir(&tmp).unwrap();
        // The declared limit of the prefix plus two: the two oldest are past it.
        let limit = crate::disk::temp::declared().unwrap().claim("x9-fixture-aaaaaa").unwrap().max_count;
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(48 * 3600);
        let planted: Vec<_> = (0..limit + 2)
            .map(|i| {
                let p = tmp.join(format!("x9-fixture-{i:06}"));
                std::fs::create_dir(&p).unwrap();
                paddock_testkit::file_time::set_folder_time(&p, old + std::time::Duration::from_secs(i as u64));
                p
            })
            .collect();
        std::fs::write(tmp.join("not-ours"), "x").unwrap();
        let named = tmp.display().to_string();
        let env = move |k: &str| (k == "TMPDIR").then(|| named.clone());
        let none = run(&a, &|_| None, &mut |_| {}).unwrap();
        assert!(none.data["temp"]["skipped"].is_string(), "{}", none.data);
        let dry = run(&a, &env, &mut |_| {}).unwrap();
        assert_eq!(dry.data["temp"]["entries"], limit + 3, "{}", dry.data);
        assert!(planted.iter().all(|p| p.exists()), "a dry run removes nothing");
        a.apply = true;
        let applied = run(&a, &env, &mut |_| {}).unwrap();
        let gone: Vec<&str> = applied.data["temp"]["removed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["name"].as_str().unwrap())
            .collect();
        assert_eq!(gone, ["x9-fixture-000000", "x9-fixture-000001"], "{}", applied.data);
        assert!(!planted[0].exists() && !planted[1].exists() && planted[2].exists());
        assert!(tmp.join("not-ours").exists());
    }

    #[test]
    fn a_partly_removed_folder_is_counted_as_failed_not_kept() {
        let (mut text, mut kept, mut failed) = (String::new(), Vec::new(), Vec::new());
        let partly = || {
            safe_remove::Refusal::Partly(safe_remove::Partly {
                dir: "/a".into(),
                at: "/a/b".into(),
                why: "denied".into(),
                left: 1,
                next: "look".into(),
            })
        };
        for why in [partly(), "it is in use".to_string().into()] {
            refused("/a", &why, &mut |_| {}, &mut text, &mut kept, &mut failed);
        }
        assert_eq!((kept.len(), failed.len()), (1, 1), "{text}");
        assert!(
            text.starts_with("failed /a (partly removed") && text.contains("\nkeep /a (it is in use)"),
            "{text}"
        );
        let mut idle = IdleOut::default();
        idle.keep(Path::new("a"), &partly(), 1);
        assert_eq!((idle.kept.len(), idle.failed.len()), (0, 1), "{}", idle.text);
    }

    // Reading other processes' folders is not implemented on Windows (ADR 0083 §1), so it never judges a folder unused: see the test below.
    #[cfg(not(windows))]
    #[test]
    fn a_folder_used_after_it_was_judged_removable_is_judged_again_and_kept() {
        let (d, mut a) = setup();
        a.apply = true;
        let victim = d.path().join("dev-targets/stale-build");
        let mut logged = Vec::new();
        // Between the first judgement and the removal someone uses the folder: its record is touched.
        let r = run_with(&a, &|_| None, &mut |l| logged.push(l.to_string()), &mut |p| {
            if p == victim {
                let mut rec = record::read(p).unwrap().unwrap();
                rec.last_used = crate::worktree::note::now_secs();
                record::write(p, &rec).unwrap();
            }
        })
        .unwrap();
        assert!(victim.is_dir(), "it became live while cleaning and must stay");
        assert!(logged.iter().any(|l| l.contains("became live")), "{logged:?}");
        assert_eq!(r.data["removed"].as_array().unwrap().len(), 0);
    }

    /// Reading what other processes use is not implemented on Windows (ADR 0083 §1), so a dry run would remove nothing and `--apply` is refused: no folder is ever
    /// removed on a guess (the cleaning tests above run where the process list can be read).
    #[cfg(windows)]
    #[test]
    fn on_windows_a_dry_run_would_remove_nothing_and_apply_is_refused() {
        let (d, mut a) = setup();
        let r = run(&a, &|_| None, &mut |_| {}).unwrap();
        assert!(r.text.contains("Would remove 0 folder(s)"), "{}", r.text);
        assert!(r.text.contains("not implemented on this OS"), "{}", r.text);
        a.apply = true;
        let e = run(&a, &|_| None, &mut |_| {}).unwrap_err();
        assert!(e.message.contains("cannot be read here"), "{}", e.message);
        for n in ["stale-build", "fresh-build", "stale-slot", "stale-orphan"] {
            assert!(d.path().join("dev-targets").join(n).is_dir(), "{n} must still be there");
        }
    }

    #[test]
    fn a_missing_root_is_not_measured_in_the_report() {
        let d = tempfile::tempdir().unwrap();
        let args = crate::disk::report::ReportArgs {
            common: CommonArgs {
                roots: vec![d.path().join("not-mounted")],
                index: Some(d.path().join("i.sqlite")),
                ..CommonArgs::default()
            },
            all: false,
            summary: false,
        };
        let r = crate::disk::report::run(&args, &|_| None, &mut |_| {}).unwrap();
        assert!(r.text.contains("not measured (the folder does not exist"), "{}", r.text);
    }
}

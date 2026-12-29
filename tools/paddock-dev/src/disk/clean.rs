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
    /// The gen-check cap in bytes, for a test that cannot make 200 GiB (the production cap is
    /// [`crate::kept_folders::gen_check::CAP_BYTES`]). Not for typing.
    #[arg(long, hide = true, value_name = "BYTES")]
    pub gen_check_cap: Option<u64>,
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
                text.push_str(&format!("lock release: {common} cannot be read ({e})\n"));
                continue;
            }
        };
        match crate::worktree::inventory::release_expired(&repo, crate::worktree::REMOTE_MAIN, !apply) {
            Ok(r) => {
                for line in r
                    .text
                    .lines()
                    .filter(|l| l.starts_with("removed ") || l.starts_with("would remove "))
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

/// Brings the gen-check kept folders under their cap ([`crate::kept_folders::gen_check`]).
fn cap_gen_check(
    s: &Settings,
    apply: bool,
    cap: Option<u64>,
    processes: &safe_remove::ProcessFolders,
    note: &mut dyn FnMut(&str),
) -> (serde_json::Value, String) {
    use crate::kept_folders::gen_check;
    crate::gm::hit(1);
    let out = gen_check::enforce(&s.roots, cap.unwrap_or(gen_check::CAP_BYTES), !apply, processes);
    let mut text = String::new();
    let verb = if apply { "removed" } else { "would remove" };
    for (p, bytes) in &out.removed {
        text.push_str(&format!(
            "{verb} {} ({}, gen-check over its cap, least recently used)\n",
            p.display(),
            gib(*bytes)
        ));
        if apply {
            note(&format!(
                "disk clean: removed {} ({}, gen-check over its cap)",
                p.display(),
                gib(*bytes)
            ));
        }
    }
    for (p, why) in &out.kept {
        text.push_str(&format!("keep {} ({why})\n", p.display()));
    }
    if out.still_over {
        text.push_str(&format!(
            "::warning::gen-check is still over its {} cap after the unheld folders went: the rest belong to locked worktrees with a live owner or to running processes. Next step: finish or drop those worktrees.\n",
            gib(gen_check::CAP_BYTES)
        ));
    }
    let data = json!({
        "total": out.total,
        "cap": cap.unwrap_or(gen_check::CAP_BYTES),
        "removed": out.removed.iter().map(|(p, b)| json!({"path": p.display().to_string(), "bytes": b})).collect::<Vec<_>>(),
        "kept": out.kept.iter().map(|(p, w)| json!({"path": p.display().to_string(), "reason": w})).collect::<Vec<_>>(),
        "still_over": out.still_over,
    });
    (data, text)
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
    crate::gm::hit(2);
    let probes = Probes {
        processes: &crate::worktree::procs::process_folders,
        open: &crate::worktree::procs::open_paths,
    };
    crate::gm::hit(3);
    run_probed(a, env, note, before_remove, &probes)
}

/// The end of one phase of the clean: how long it took (ER-27), and the start of the next.
fn phase(name: &str, since: &mut Instant, note: &mut dyn FnMut(&str)) {
    crate::gm::hit(4);
    note(&format!("disk clean: phase {name} took {:.1} s", since.elapsed().as_secs_f64()));
    crate::gm::hit(5);
    *since = Instant::now();
}

fn context_of(s: &Settings, processes: &safe_remove::ProcessFolders) -> Context {
    crate::gm::hit(6);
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
    crate::gm::hit(7);
    let seen = (probes.processes)();
    crate::gm::hit(8);
    let open_seen: OnceCell<super::idle::OpenPaths> = OnceCell::new();
    crate::gm::hit(9);
    let opened = || open_seen.get_or_init(|| (probes.open)()).clone();
    crate::gm::hit(10);
    if crate::gm::c(11, crate::gm::c(12, a.apply) && crate::gm::c(13, seen.is_err())) {
        return Err(
            CliError::refused("The processes' current folders cannot be read here, so whether a folder is in use is not known.").with_hint(
                "Run `./dev disk clean --apply` on a machine where they can be read (Linux, macOS); `--dry-run` works everywhere.",
            ),
        );
    }
    let mut cached = Index::open_read_only(&index_path)
        .and_then(|i| i.latest_sizes())
        .unwrap_or_default();
    let mut text = String::new();
    let (mut removed, mut kept) = (Vec::new(), Vec::new());
    let mut total = 0u64;
    note(&format!(
        "disk clean: {} (state is worked out fresh; {} thread(s))",
        if a.apply { "APPLY" } else { "dry run, nothing is removed" },
        s.jobs
    ));
    // User decision 380: the locks whose owner is proven gone are released first (the same checks as `./dev worktree clean`), so the
    // worktrees they held are folders this pass can judge; then the gen-check container is brought under its cap.
    crate::gm::hit(14);
    let mut since = Instant::now();
    let (released, released_text) = release_expired_locks(&s, a.apply, note);
    text.push_str(&released_text);
    crate::gm::hit(15);
    if crate::gm::on(16) {
        phase("release locks", &mut since, note);
    }
    crate::gm::hit(17);
    let (capped, capped_text) = cap_gen_check(&s, a.apply, a.gen_check_cap, &seen, note);
    text.push_str(&capped_text);
    crate::gm::hit(18);
    if crate::gm::on(19) {
        phase("gen-check cap", &mut since, note);
    }
    crate::gm::hit(20);
    let found = discover(&s);
    // The worktrees this pass removes (or would): their build output goes with them and is not listed twice.
    crate::gm::hit(21);
    let mut gone: Vec<PathBuf> = Vec::new();
    crate::gm::hit(22);
    for f in &found {
        // The clock is read for every folder; what may go is looked at again, afresh, right before its removal.
        crate::gm::hit(23);
        let ctx = context_of(&s, &seen);
        let state = inspect(&f.path, f.record.as_ref(), &ctx).state;
        // An orphan build output (no owner record, cargo or node markers, idle seven days, open in no process): user decision 168.
        if f.record.is_none() && f.record_error.is_none() {
            let now = crate::worktree::note::now_secs();
            crate::gm::hit(24);
            if crate::gm::c(25, super::orphan::judge(&f.path, &s.roots, now, &opened).is_err()) {
                continue;
            }
            let p = f.path.display().to_string();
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
            match super::orphan::remove(&f.path, &s.roots, crate::worktree::note::now_secs()) {
                Ok(()) => {
                    note(&format!(
                        "disk clean: removed {p} ({}, orphan build output, idle 7+ days)",
                        gib(bytes)
                    ));
                    text.push_str(&format!("removed {p} ({}, orphan build output, idle 7+ days)\n", gib(bytes)));
                    removed.push(json!({"path": p, "bytes": bytes, "state": "orphan", "kind": "orphan-build", "owner": ""}));
                    total += bytes;
                }
                Err(why) => {
                    note(&format!("disk clean: kept {p} ({why})"));
                    text.push_str(&format!("keep {p} ({why})\n"));
                    kept.push(json!({"path": p, "reason": why}));
                }
            }
            continue;
        }
        crate::gm::hit(26);
        if let Some(why) = refusal(f, state)
            && crate::gm::c(27, true)
        {
            // Orphans and non-reclaimable states are the bulk: only the reclaimable-but-refused ones are worth a line.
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
            crate::gm::hit(28);
            let fresh = (probes.processes)();
            crate::gm::hit(29);
            let ctx = context_of(&s, &fresh);
            let again = inspect(&f.path, record::read(&f.path).ok().flatten().as_ref(), &ctx).state;
            if again.reclaimable() {
                // The size is read before the folder goes.
                let bytes = cached
                    .remove(&p)
                    .map(|r| r.bytes)
                    .unwrap_or_else(|| folder_size(&f.path, s.folder_timeout).bytes);
                crate::gm::hit(30);
                safe_remove::remove_with(&f.path, &s.roots, fresh).map(|_| bytes)
            } else {
                Err(format!("it became {} while cleaning", again.word()))
            }
        } else {
            let bytes = cached
                .remove(&p)
                .map(|r| r.bytes)
                .unwrap_or_else(|| folder_size(&f.path, s.folder_timeout).bytes);
            crate::gm::hit(31);
            safe_remove::check_with(&f.path, &s.roots, seen.clone()).map(|_| bytes)
        };
        crate::gm::hit(32);
        if crate::gm::c(33, result.is_ok()) {
            crate::gm::hit(34);
            if crate::gm::on(35) {
                gone.push(f.path.clone());
            }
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
            Err(why) => {
                note(&format!("disk clean: kept {p} ({why})"));
                text.push_str(&format!("keep {p} ({why})\n"));
                kept.push(json!({"path": p, "reason": why}));
            }
        }
    }
    crate::gm::hit(36);
    if crate::gm::on(37) {
        phase("folders", &mut since, note);
    }
    crate::gm::hit(38);
    let idle = idle_build_output(a.apply, &s, &found, &gone, &mut cached, &seen, &opened, probes, before_remove, note);
    crate::gm::hit(39);
    if crate::gm::on(40) {
        text.push_str(&idle.text);
    }
    crate::gm::hit(41);
    total += idle.bytes;
    crate::gm::hit(42);
    if crate::gm::on(43) {
        phase("idle build output", &mut since, note);
    }
    if crate::gm::on(44) {
        text.push_str(&format!(
            "{} {} folder(s), {}\n",
            if a.apply { "Removed" } else { "Would remove" },
            removed.len() + idle.removed.len(),
            gib(total)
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
    crate::gm::hit(45);
    if crate::gm::on(46) {
        phase("temp folder", &mut since, note);
    }
    Ok(Report::new(
        json!({"apply": a.apply, "removed": removed, "kept": kept, "bytes": total, "temp": temp, "released_locks": released,
               "gen_check": capped, "idle": {"removed": idle.removed, "kept": idle.kept, "bytes": idle.bytes}}),
        text,
    ))
}

/// What the pass over idle worktrees did.
#[derive(Default)]
struct IdleOut {
    removed: Vec<serde_json::Value>,
    kept: Vec<serde_json::Value>,
    bytes: u64,
    text: String,
}

impl IdleOut {
    fn keep(&mut self, path: &Path, why: &str, bytes: u64) {
        crate::gm::hit(47);
        let p = path.display().to_string();
        crate::gm::hit(48);
        if crate::gm::on(49) {
            self.text.push_str(&format!("keep {p} ({}, build output: {why})\n", gib(bytes)));
        }
        crate::gm::hit(50);
        if crate::gm::on(51) {
            self.kept.push(json!({"path": p, "reason": why, "bytes": bytes}));
        }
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
    crate::gm::hit(52);
    let mut out = IdleOut::default();
    crate::gm::hit(53);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    crate::gm::hit(54);
    let now = crate::worktree::note::now_secs();
    crate::gm::hit(55);
    let mut size = |p: &Path| {
        crate::gm::hit(56);
        cached
            .remove(&p.display().to_string())
            .map(|r| r.bytes)
            .unwrap_or_else(|| folder_size(p, s.folder_timeout).bytes)
    };
    crate::gm::hit(57);
    let staying = found.iter().filter(|f| crate::gm::c(58, !gone.contains(&f.path)));
    // per-item: one judgement per idle worktree (two git calls); sizes and removals per output (a handful each)
    crate::gm::hit(59);
    for (worktree, outputs) in idle::candidates(staying, now) {
        crate::gm::hit(60);
        let judged = idle::held(&worktree, seen, &opened()).and_then(|()| idle::regenerable(&worktree, &outputs));
        crate::gm::hit(61);
        let (may, stay) = match judged {
            Ok(v) => {
                crate::gm::hit(62);
                v
            }
            Err(why) => {
                crate::gm::hit(63);
                crate::gm::hit(64);
                let bytes = outputs.iter().map(|o| size(o)).sum();
                crate::gm::hit(65);
                if crate::gm::on(66) {
                    out.keep(&worktree, &why, bytes);
                }
                crate::gm::hit(67);
                continue;
            }
        };
        crate::gm::hit(68);
        for (path, why) in stay {
            crate::gm::hit(69);
            let bytes = size(&path);
            crate::gm::hit(70);
            if crate::gm::on(71) {
                out.keep(&path, &why, bytes);
            }
        }
        crate::gm::hit(72);
        if crate::gm::c(73, may.is_empty()) {
            crate::gm::hit(74);
            continue;
        }
        crate::gm::hit(75);
        let sized: Vec<(PathBuf, u64)> = may
            .into_iter()
            .map(|p| {
                crate::gm::hit(76);
                let bytes = size(&p);
                crate::gm::hit(77);
                (p, bytes)
            })
            .collect();
        // Again, right before acting: a build or a process that came meanwhile keeps the whole worktree's output.
        crate::gm::hit(78);
        let held_now = apply.then(|| {
            crate::gm::hit(79);
            if crate::gm::on(80) {
                before_remove(&worktree);
            }
            crate::gm::hit(81);
            idle::idle_outputs(&worktree, crate::worktree::note::now_secs())
                .ok_or_else(|| "it was written to while cleaning".to_string())
                .and_then(|_| {
                    if crate::gm::c(82, crate::gm::on(11001)) {
                        crate::gm::hit(83);
                        idle::claim(&worktree, &(probes.processes)(), &(probes.open)())
                    } else {
                        crate::gm::hit(84);
                        idle::claim(&worktree, &Ok(Vec::new()), &Ok(Vec::new()))
                    }
                })
        });
        // A landing or `ready-check` lane stays held until the end of this removal.
        crate::gm::hit(85);
        let _lane = match held_now.transpose() {
            Ok(lane) => {
                crate::gm::hit(86);
                lane
            }
            Err(why) => {
                crate::gm::hit(87);
                crate::gm::hit(88);
                if crate::gm::on(89) {
                    out.keep(&worktree, &why, sized.iter().map(|(_, b)| b).sum());
                }
                crate::gm::hit(90);
                continue;
            }
        };
        crate::gm::hit(91);
        for (path, bytes) in sized {
            crate::gm::hit(92);
            let p = path.display().to_string();
            crate::gm::hit(93);
            if crate::gm::c(94, apply) {
                crate::gm::hit(95);
                if let Err(e) = safe_remove::remove_under(&worktree, &path, home.as_deref())
                    && crate::gm::c(96, true)
                {
                    crate::gm::hit(97);
                    if crate::gm::on(98) {
                        out.keep(&path, &e.to_string(), bytes);
                    }
                    crate::gm::hit(99);
                    continue;
                }
                crate::gm::hit(100);
                note(&format!(
                    "disk clean: removed {p} ({}, build output of an idle worktree)",
                    gib(bytes)
                ));
                crate::gm::hit(101);
                if crate::gm::on(102) {
                    out.text
                        .push_str(&format!("removed {p} ({}, build output, idle 7+ days)\n", gib(bytes)));
                }
            } else {
                crate::gm::hit(103);
                if crate::gm::on(104) {
                    out.text
                        .push_str(&format!("would remove {p} ({}, build output, idle 7+ days)\n", gib(bytes)));
                }
            }
            crate::gm::hit(105);
            out.bytes += bytes;
            crate::gm::hit(106);
            if crate::gm::on(107) {
                out.removed.push(json!({"path": p, "bytes": bytes, "dry_run": !apply}));
            }
        }
    }
    crate::gm::hit(108);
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
            gen_check_cap: None,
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
            r.text.contains("would remove") && r.text.contains("old-target") && !r.text.contains("young-target"),
            "{}",
            r.text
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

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
use super::scan::{Found, Sizes, context, discover, scan};
use super::state::{State, inspect};
use crate::safe_remove;
use clap::Args;
use paddock_ci_config::settings::PADDOCK_DF;
use paddock_cli::{CliError, Report};
use serde_json::json;
use std::path::Path;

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

/// Runs `clean`.
pub fn run(a: &CleanArgs, env: &dyn Fn(&str) -> Option<String>, note: &mut dyn FnMut(&str)) -> Result<Report, CliError> {
    run_with(a, env, note, &mut |_| {})
}

/// [`run`] with a hook called for each folder after it was judged removable and before the removal is tried (tests change the
/// folder there, to show that the judgement is made again).
pub fn run_with(
    a: &CleanArgs,
    env: &dyn Fn(&str) -> Option<String>,
    note: &mut dyn FnMut(&str),
    before_remove: &mut dyn FnMut(&Path),
) -> Result<Report, CliError> {
    let s = Settings::resolve(&a.common, env);
    s.located_roots()?;
    let index_path = s.index_file()?.to_path_buf();
    if a.apply && context(&s, crate::worktree::note::now_secs()).process_folders.is_none() {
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
    for f in discover(&s) {
        // The clock and the processes are read again for every folder: a long clean must not judge by what it saw minutes ago.
        let ctx = context(&s, crate::worktree::note::now_secs());
        let state = inspect(&f.path, f.record.as_ref(), &ctx).state;
        // An orphan build output (no owner record, cargo or node markers, idle seven days, open in no process): user decision 168.
        if f.record.is_none() && f.record_error.is_none() {
            let now = crate::worktree::note::now_secs();
            if super::orphan::judge(&f.path, &s.roots, now, &crate::worktree::procs::open_paths).is_err() {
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
        if let Some(why) = refusal(&f, state) {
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
            // Again, right before acting: state, processes and the clock afresh, then the shared check inside `remove`.
            let ctx = context(&s, crate::worktree::note::now_secs());
            let again = inspect(&f.path, record::read(&f.path).ok().flatten().as_ref(), &ctx).state;
            if again.reclaimable() {
                // The size is read before the folder goes.
                let bytes = cached
                    .remove(&p)
                    .map(|r| r.bytes)
                    .unwrap_or_else(|| folder_size(&f.path, s.folder_timeout).bytes);
                safe_remove::remove(&f.path, &s.roots).map(|_| bytes)
            } else {
                Err(format!("it became {} while cleaning", again.word()))
            }
        } else {
            let bytes = cached
                .remove(&p)
                .map(|r| r.bytes)
                .unwrap_or_else(|| folder_size(&f.path, s.folder_timeout).bytes);
            safe_remove::check(&f.path, &s.roots).map(|_| bytes)
        };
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
    text.push_str(&format!(
        "{} {} folder(s), {}\n",
        if a.apply { "Removed" } else { "Would remove" },
        removed.len(),
        gib(total)
    ));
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
    Ok(Report::new(
        json!({"apply": a.apply, "removed": removed, "kept": kept, "bytes": total, "temp": temp}),
        text,
    ))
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

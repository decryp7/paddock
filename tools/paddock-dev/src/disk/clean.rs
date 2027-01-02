//! `disk clean`: removes what builds and tests leave behind once nothing was written to it for 7 days and nobody uses it, and nothing else.
//! Dry run is the default; only `--apply` removes.
//!
//! - **Build output:** the build folders of our tools, and `target` and `node_modules` inside worktrees nobody has used for 7 days.
//! - **Test leftovers:** the folders of temp folders that tests ran in (`tt`), and the declared leftovers in the system's temp folder
//!   ([`super::temp`]).
//!
//! It never removes a worktree, a branch or a source: it lists old worktrees with their size, and a person removes them with
//! `./dev worktree drop`. This module only finds folders. Whether one may go is asked by the function that deletes it,
//! [`crate::safe_remove::leftover::remove`]; its text has the questions, and what it can't see.

use super::config::{CommonArgs, Settings, WORKTREES, gib};
use super::index::Index;
use super::record::Kind;
use super::scan::{Sizes, discover, scan};
use super::self_clean;
use crate::kept_folders::TEST_TMP_CONTAINER;
use crate::look::listing;
use crate::safe_remove::away::Gone;
use crate::safe_remove::leftover::{self, Look, Stays, What};
use crate::safe_remove::{ProcessFolders, REMOVING};
use crate::worktree::note::now_secs;
use crate::worktree::procs;
use clap::Args;
use paddock_cli::{CliError, Report};
use paddock_env::{There, there};
use serde_json::{Value, json};
use std::cell::OnceCell;
use std::path::{Path, PathBuf};

/// `disk clean`'s arguments.
#[derive(Args, Debug, Clone)]
pub struct CleanArgs {
    #[command(flatten)]
    /// The shared settings flags.
    pub common: CommonArgs,
    /// Remove what may go. Without it nothing is removed.
    #[arg(long, conflicts_with = "dry_run")]
    pub apply: bool,
    /// Say what would be removed and remove nothing (the default).
    #[arg(long)]
    pub dry_run: bool,
    /// Started by the self-scheduler ([`super::self_clean`]): stamps its start and logs. Not for typing.
    #[arg(long, hide = true, requires = "apply")]
    pub scheduled: bool,
}

/// How deep the search for build output looks: `apps/<app>/app/src-tauri/target` is five below the worktree.
const DEPTH: usize = 7;

/// The build output below `worktree`, sorted: folders named `node_modules`, and folders named `target` with cargo's mark. Links are not
/// followed, neither `.git` nor a repository inside is entered, and an output is not looked into.
/// Second: the folders that can't be listed and those that may be a repository, with why that is not known; they are not entered either.
fn build_outputs(worktree: &Path) -> (Vec<PathBuf>, Vec<(PathBuf, String)>) {
    let (mut out, mut unread) = (Vec::new(), Vec::new());
    let mut stack = vec![(worktree.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let entries = match there(listing(&dir)) {
            There::Yes(entries) => entries,
            There::No => continue,
            There::NotKnown(e) => {
                unread.push((dir, format!("what is in it cannot be listed ({e}), so build output in it stays")));
                continue;
            }
        };
        for e in entries {
            match there(e.file_type()) {
                There::Yes(kind) if kind.is_dir() => {}
                There::Yes(_) | There::No => continue,
                There::NotKnown(why) => {
                    unread.push((e.path(), format!("whether it is a folder is not known ({why})")));
                    continue;
                }
            }
            let (path, name) = (e.path(), e.file_name());
            // A mark that cannot be looked at proves nothing: then the folder is not taken for cargo's, and stays.
            let marked = |m: &str| matches!(there(path.join(m).metadata()), There::Yes(m) if m.is_file());
            if name == "node_modules" || (name == "target" && ["CACHEDIR.TAG", ".rustc_info.json"].into_iter().any(marked)) {
                out.push(path);
            } else if name != ".git" && depth < DEPTH {
                match there(path.join(".git").symlink_metadata()) {
                    There::Yes(_) => {}
                    There::No => stack.push((path, depth + 1)),
                    There::NotKnown(e) => unread.push((path, format!("whether it is a repository of its own is not known ({e})"))),
                }
            }
        }
    }
    out.sort();
    (out, unread)
}

/// What a clean did so far.
struct Tally<'a> {
    apply: bool,
    roots: &'a [PathBuf],
    /// The list of open files of a dry run, which reads it once; a real clean reads it before every removal.
    open: OnceCell<ProcessFolders>,
    note: &'a mut dyn FnMut(&str),
    text: String,
    removed: Vec<Value>,
    kept: Vec<Value>,
    old_worktrees: Vec<Value>,
    /// Folders without an owner record that are no build output: somebody's.
    unrecorded: Vec<String>,
    /// The bytes that went of folders that did not go whole.
    partly: u64,
    /// The bytes of `node_modules` among those that went.
    npm: u64,
    /// Folders of which it is not known how much went.
    unknown: usize,
    looked: usize,
    young: usize,
    /// What an earlier removal moved away and did not finish, too young for this clean: path and size.
    unfinished: Vec<(String, Option<u64>)>,
    empty: usize,
}

/// The most unfinished removals the text names; the JSON has all.
const NAMED: usize = 20;

/// A size, or that it is not known.
fn size(bytes: Option<u64>) -> String {
    bytes.map_or("a size that is not known".into(), gib)
}

impl Tally<'_> {
    fn open(&self) -> ProcessFolders {
        if self.apply {
            procs::open_paths()
        } else {
            self.open.get_or_init(procs::open_paths).clone()
        }
    }

    fn keep(&mut self, path: &Path, why: &str) {
        self.text.push_str(&format!("keep {} ({why})\n", path.display()));
        self.kept.push(json!({"path": path.display().to_string(), "reason": why}));
    }

    /// One folder. The bytes that went (or would).
    fn one(&mut self, what: What<'_>, kind: &str, path: &Path, recorded: bool) -> Option<u64> {
        self.looked += 1;
        let look = Look {
            now: now_secs(),
            open: &|| self.open(),
            step: &|_| {},
        };
        let done = if self.apply {
            leftover::remove(what, path, self.roots, &look)
        } else {
            leftover::check(what, path, self.roots, &look).map(|b| Gone {
                freed: Some(b),
                left: Some(0),
            })
        };
        match done {
            Ok(Gone { freed, left }) => {
                let verb = if self.apply { "removed" } else { "would remove" };
                // `./dev deps install` clones it from a cache: the disk counts a shared block once, and nothing here can tell which are shared.
                let npm = path.ends_with("node_modules");
                self.npm += if npm { freed.unwrap_or(0) } else { 0 };
                let most = if npm { "at most " } else { "" };
                let mut line = format!("{verb} {} ({most}{}, {kind})", path.display(), size(freed));
                if left != Some(0) {
                    line.push_str(&format!("; {} is in the folder now (cargo's lock files and marks stay, and so does what was written meanwhile)", size(left)));
                }
                if self.apply {
                    (self.note)(&format!("disk clean: {line}"));
                }
                self.text.push_str(&format!("{line}\n"));
                self.unknown += usize::from(freed.is_none());
                self.removed
                    .push(json!({"path": path.display().to_string(), "bytes": freed, "left": left, "kind": kind, "dry_run": !self.apply}));
                return freed;
            }
            Err(Stays::Young) => {
                self.young += 1;
                if path.file_name().is_some_and(|n| n.to_string_lossy().starts_with(REMOVING)) {
                    self.unfinished.push((path.display().to_string(), leftover::bytes_in(path)));
                }
            }
            Err(Stays::Empty) if recorded => self.empty += 1,
            Err(Stays::Empty) => self.keep(
                path,
                "only cargo's locks and marks are in it, and without an owner record nothing removes it: delete it when nobody builds there",
            ),
            Err(Stays::NotOurs(_)) if !recorded => self.unrecorded.push(path.display().to_string()),
            Err(Stays::NotOurs(why) | Stays::Kept(why)) => self.keep(path, &why),
            Err(Stays::Partly { freed, left, why }) => {
                let line = format!("only {} of {} went, {} is left: {why}", size(freed), path.display(), size(left));
                (self.note)(&format!("::warning::disk clean: {line}"));
                self.text.push_str(&format!("keep {line}\n"));
                self.partly += freed.unwrap_or(0);
                self.unknown += usize::from(freed.is_none());
                self.kept
                    .push(json!({"path": path.display().to_string(), "reason": why, "freed": freed, "left": left}));
                return freed;
            }
        }
        Some(0)
    }

    /// The build output of a worktree nobody has used for 7 days; the worktree itself is only listed.
    fn worktree(&mut self, path: &Path) {
        self.looked += 1;
        let bytes = match leftover::idle_worktree(path, path, now_secs()) {
            Ok(Some(w)) => w.bytes,
            Ok(None) => {
                self.young += 1;
                return;
            }
            Err(why) => return self.keep(path, &why),
        };
        let mut bytes = Some(bytes);
        let (outputs, unread) = build_outputs(path);
        for (dir, why) in unread {
            self.keep(&dir, &why);
        }
        for output in outputs {
            let freed = self.one(What::InWorktree(path), "build output in a worktree", &output, true);
            bytes = bytes.zip(freed).map(|(b, f)| b.saturating_sub(f));
        }
        self.text.push_str(&format!(
            "old worktree {} ({} without the build output of it that goes)\n",
            path.display(),
            size(bytes)
        ));
        self.old_worktrees.push(json!({"path": path.display().to_string(), "bytes": bytes}));
    }

    /// The sums: what went for each kind, what was looked at and what a person can do.
    fn sums(&mut self) -> u64 {
        let bytes_of = |v: &[Value]| v.iter().filter_map(|r| r["bytes"].as_u64()).sum::<u64>();
        let verb = if self.apply { "Removed" } else { "Would remove" };
        for kind in [
            "build folder",
            "build output in a worktree",
            "test leftovers",
            "rest of a removed worktree",
        ] {
            let of: Vec<Value> = self.removed.iter().filter(|r| r["kind"] == kind).cloned().collect();
            self.text
                .push_str(&format!("{verb} {} folder(s), {}: {kind}\n", of.len(), gib(bytes_of(&of))));
        }
        let total = bytes_of(&self.removed) + self.partly;
        self.text.push_str(&format!(
            "{verb} {} folder(s), {}, of {} looked at; {} were written to in the last 7 days, {} hold only cargo's locks and marks, {} stay for another reason\n",
            self.removed.len(),
            gib(total),
            self.looked,
            self.young,
            self.empty,
            self.kept.len()
        ));
        if self.npm > 0 {
            self.text.push_str(&format!(
                "{} of it is node_modules: how much of that comes free is not known, since they may share their space with the npm cache\n",
                gib(self.npm)
            ));
        }
        if self.unknown > 0 {
            self.text
                .push_str(&format!("The size of {} of them is not known and not in the sums\n", self.unknown));
        }
        if !self.unfinished.is_empty() {
            let of = &self.unfinished;
            let known = of.iter().filter_map(|(_, b)| *b).sum();
            let unknown = of.iter().filter(|(_, b)| b.is_none()).count();
            let named: Vec<&str> = of.iter().take(NAMED).map(|(p, _)| p.as_str()).collect();
            self.text.push_str(&format!(
                "{} folder(s), {}{}, are left from earlier removals that did not finish. The clean tries again 7 days after the last try, and names what it cannot delete: {}{}\n",
                of.len(),
                gib(known),
                if unknown > 0 { format!(" and {unknown} of a size that is not known") } else { String::new() },
                named.join(", "),
                if of.len() > NAMED { format!(" and {} more", of.len() - NAMED) } else { String::new() }
            ));
        }
        if !self.unrecorded.is_empty() {
            self.text.push_str(&format!(
                "{} folder(s) without an owner record are no build output and stay, whatever their age: {}\n",
                self.unrecorded.len(),
                self.unrecorded.join(", ")
            ));
        }
        if !self.old_worktrees.is_empty() {
            self.text.push_str(&format!(
                "{} worktree(s) with nothing written for 7 days, {}. The clean leaves them. Remove one that nobody needs with `./dev worktree drop <path>`; a locked one first needs `./dev worktree release <path>`.\n",
                self.old_worktrees.len(),
                gib(bytes_of(&self.old_worktrees))
            ));
        }
        total
    }
}

/// Runs `clean`; a real one under the one lock that it, the scheduled clean and the scheduled prune share.
pub fn run(a: &CleanArgs, env: &dyn Fn(&str) -> Option<String>, note: &mut dyn FnMut(&str)) -> Result<Report, CliError> {
    if !a.apply {
        return run_locked(a, env, note);
    }
    use crate::wait_lock::LockError;
    let s = Settings::resolve(
        crate::kept_names::For::Kept(crate::kept_names::Kept::DiskCleanSchedule),
        &a.common,
        env,
    );
    only_a_tests_folders(&s)?;
    let index = s.index_file()?.to_path_buf();
    let _lock = self_clean::take_lock(&self_clean::lock_dir_of(&index)).map_err(|e| match e {
        LockError::Held { pid, .. } => CliError::refused(format!("Another clean or prune is running (pid {pid})."))
            .with_hint("Run this again when it has ended; its log is disk-clean-last.log or health-prune-last.log beside the index."),
        LockError::NotKnown(why) => CliError::refused(format!("Nothing was cleaned: {}.", crate::wait_lock::held_unread(&why))),
        LockError::Io(e) => CliError::failure(format!("The clean's lock cannot be taken: {e}")),
    })?;
    run_locked(a, env, note)
}

/// Under a test run a real clean works only in folders below the temp folder, whatever named them: `./dev run` names the machine's real
/// ones to every command. The removals ask this too; here the clean also writes no index and takes no lock beside a real one.
pub(super) fn only_a_tests_folders(s: &Settings) -> Result<(), CliError> {
    for p in s.roots.iter().chain(&s.index) {
        crate::safe_remove::only_a_tests_own(p)
            .map_err(|why| CliError::refused(format!("{why}.")).with_hint("Give --root and --index with folders of the test."))?;
    }
    Ok(())
}

/// [`run`] for a caller that holds the lock (or removes nothing).
pub(super) fn run_locked(a: &CleanArgs, env: &dyn Fn(&str) -> Option<String>, note: &mut dyn FnMut(&str)) -> Result<Report, CliError> {
    let s = Settings::resolve(
        crate::kept_names::For::Kept(crate::kept_names::Kept::DiskCleanSchedule),
        &a.common,
        env,
    );
    s.located_roots()?;
    let index_path = s.index_file()?.to_path_buf();
    if a.apply
        && let Err(why) = procs::open_paths()
    {
        return Err(CliError::refused(format!(
            "What other processes use cannot be read here ({why}), so whether a folder is in use is not known."
        ))
        .with_hint("Run `./dev disk clean --apply` on a machine where it can be read (Linux, macOS); `--dry-run` works everywhere."));
    }
    note(&format!(
        "disk clean: {}",
        if a.apply { "APPLY" } else { "dry run, nothing is removed" }
    ));
    let mut t = Tally {
        apply: a.apply,
        roots: &s.roots,
        open: OnceCell::new(),
        note,
        text: String::new(),
        removed: Vec::new(),
        kept: Vec::new(),
        old_worktrees: Vec::new(),
        unrecorded: Vec::new(),
        partly: 0,
        npm: 0,
        unknown: 0,
        looked: 0,
        young: 0,
        unfinished: Vec::new(),
        empty: 0,
    };
    let found = discover(&s);
    for (path, why) in &found.unread {
        t.keep(path, why);
    }
    for f in found.folders {
        let test_tmp = f.path.parent().is_some_and(|p| p.ends_with(TEST_TMP_CONTAINER));
        match (&f.record, &f.record_error) {
            (_, Some(why)) => t.keep(&f.path, why),
            // The record can have gone first; the name says that it may go.
            (None, None) if test_tmp && crate::safe_remove::is_going(&f.path) => {
                t.one(What::TestTmp, "test leftovers", &f.path, false);
            }
            (None, None) if test_tmp => t.keep(&f.path, "no owner record says whose it is"),
            (None, None) => {
                let rest = crate::safe_remove::is_going(&f.path) && f.path.parent().is_some_and(|p| p.ends_with(WORKTREES));
                let kind = if rest { "rest of a removed worktree" } else { "build folder" };
                t.one(What::Build, kind, &f.path, false);
            }
            (Some(r), None) => match r.kind {
                // A delete that had asked gave it its name, so nobody needs what is left.
                Kind::Worktree if crate::safe_remove::is_going(&f.path) => {
                    t.one(What::Build, "rest of a removed worktree", &f.path, true);
                }
                Kind::Worktree => match crate::worktree::away::is_rest(&f.path, Some(r)) {
                    Ok(true) => {
                        t.one(What::Build, "rest of a removed worktree", &f.path, true);
                    }
                    Ok(false) => t.worktree(&f.path),
                    Err(why) => t.keep(&f.path, &why),
                },
                Kind::Build if test_tmp => {
                    t.one(What::TestTmp, "test leftovers", &f.path, true);
                }
                Kind::Build => {
                    t.one(What::Build, "build folder", &f.path, true);
                }
                // CI sweeps its slots itself.
                Kind::Slot => {}
                Kind::Scratch => t.keep(
                    &f.path,
                    &format!(
                        "it is a scratch folder of {}, which removes it; delete it by hand when that has ended",
                        r.owner
                    ),
                ),
            },
        }
    }
    let total = t.sums();
    let unfinished: Vec<Value> = t.unfinished.iter().map(|(p, b)| json!({"path": p, "bytes": b})).collect();
    let Tally {
        mut text,
        removed,
        kept,
        old_worktrees,
        unrecorded,
        ..
    } = t;
    if a.apply {
        let (index, mut wrong) = Index::open_or_recover(&index_path, now_secs());
        if let Some(mut i) = index {
            wrong.extend(scan(&s, Sizes::Skip, Some(&mut i), &mut |_| {}).notes);
            // A finished clean, manual or scheduled, moves the next scheduled one a day away (self_clean).
            let done = i.set_meta(self_clean::KEY_DONE, now_secs());
            wrong.extend(
                done.err()
                    .map(|e| format!("that it has finished could not be written, so the next one starts too early: {e}")),
            );
        }
        for why in wrong {
            note(&format!("::warning::disk clean: {why}"));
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
        json!({"apply": a.apply, "removed": removed, "kept": kept, "bytes": total, "temp": temp, "old_worktrees": old_worktrees, "without_record": unrecorded, "unfinished": unfinished}),
        text,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::record::{self, Record};
    use paddock_ci_config::settings::PADDOCK_DEV_TARGETS;
    use paddock_ci_config::settings::declared::PADDOCK_DISK_ROOTS;

    /// A folder that can't be listed is named and hides none of the others (a name with a zero byte, for root too).
    #[test]
    fn build_output_that_cannot_be_looked_for_is_named() {
        let (found, unread) = build_outputs(Path::new("a\0b"));
        assert!(found.is_empty());
        assert!(
            matches!(&unread[..], [(dir, why)] if dir == Path::new("a\0b") && why.contains("cannot be listed")),
            "{unread:?}"
        );
    }

    /// The same beside others that can: in the middle of a worktree.
    #[cfg(unix)]
    #[test]
    fn one_folder_that_cannot_be_listed_does_not_hide_the_others() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may list a folder without the right to", "run it as another user");
        }
        let d = tempfile::tempdir().unwrap();
        for f in ["a/node_modules", "shut", "z/node_modules"] {
            std::fs::create_dir_all(d.path().join(f)).unwrap();
        }
        // It may be entered and not listed, so that whether a `.git` is in it is known.
        let shut = paddock_testkit::shut_folder(&d.path().join("shut"), 0o111);
        let (found, unread) = build_outputs(d.path());
        drop(shut);
        assert_eq!(found, [d.path().join("a/node_modules"), d.path().join("z/node_modules")]);
        assert!(matches!(&unread[..], [(dir, _)] if dir == &d.path().join("shut")), "{unread:?}");
        assert_eq!(build_outputs(d.path()).1, []);
    }

    /// A cargo output, a test leftover and a folder of somebody, eight days old, and an output of today.
    fn setup() -> (tempfile::TempDir, CleanArgs) {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("dev-targets");
        for (n, owner) in [
            ("old-build", "implementer:t"),
            ("tt/keyed", crate::kept_folders::TEST_TMP_OWNER),
            ("new-build", "implementer:t"),
        ] {
            std::fs::create_dir_all(root.join(n).join("debug")).unwrap();
            std::fs::write(root.join(n).join("debug/data"), vec![0u8; 10_000]).unwrap();
            record::write(&root.join(n), &Record::new(Kind::Build, owner)).unwrap();
        }
        std::fs::create_dir_all(root.join("somebodys")).unwrap();
        let at = std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 86_400);
        for f in [
            "old-build/debug/data",
            "old-build/debug",
            "old-build/.paddock-owner.toml",
            "old-build",
            "tt/keyed/debug/data",
            "tt/keyed/debug",
            "tt/keyed/.paddock-owner.toml",
            "tt/keyed",
            "somebodys",
        ] {
            paddock_env::file_time::set_modified(&root.join(f), at).unwrap();
        }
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

    /// The third is what a clean leaves of a build folder: its owner record.
    const ALL: [&str; 5] = ["old-build/debug", "tt/keyed", "old-build", "new-build", "somebodys"];

    fn there(a: &CleanArgs) -> Vec<&'static str> {
        ALL.into_iter()
            .filter(|n| paddock_testkit::path::is_dir(a.common.roots[0].join(n)))
            .collect()
    }

    /// Whether a folder is a repository of its own is not known: it is not entered, and the clean says so.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_may_be_a_repository_is_not_entered() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let d = tempfile::tempdir().unwrap();
        for shut in ["open", "shut"] {
            std::fs::create_dir_all(d.path().join(shut).join("node_modules")).unwrap();
        }
        // Its names can be read, and nothing in it can be looked at.
        let shut = paddock_testkit::shut_folder(&d.path().join("shut"), 0o400);
        let (outputs, unread) = build_outputs(d.path());
        drop(shut);
        assert_eq!(outputs, [d.path().join("open/node_modules")]);
        assert_eq!(unread.len(), 1, "{unread:?}");
        assert!(unread[0].0.ends_with("shut") && unread[0].1.contains("is not known"), "{unread:?}");
    }

    /// A worktree whose age nobody can tell stays with the reason and isn't listed as an old one.
    #[cfg(not(windows))]
    #[test]
    fn a_worktree_whose_age_is_not_known_is_kept_and_not_called_old() {
        let (_d, a) = setup();
        let wt = a.common.roots[0].join("no-git");
        std::fs::create_dir_all(&wt).unwrap();
        record::write(&wt, &Record::new(Kind::Worktree, "implementer:t")).unwrap();
        let r = run(&a, &|_| None, &mut |_| {}).unwrap();
        assert!(
            r.text.contains(&format!("keep {}", wt.display())) && r.text.contains("its age is not known"),
            "{}",
            r.text
        );
        assert_eq!(r.data["old_worktrees"], json!([]), "{}", r.text);
    }

    /// What a removal of a worktree could not delete goes, with our record in it or without, and also under the name that it had until git forgot
    /// it. A folder with a `.git` stays, wherever that leads, and so does one of that name without our record.
    #[cfg(not(windows))]
    #[test]
    fn the_rest_of_a_removed_worktree_goes() {
        let (d, mut a) = setup();
        a.apply = true;
        let wt = d.path().join("dev-targets").join(WORKTREES);
        let at = std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 86_400);
        for (name, recorded, git) in [
            ("a.leaving.going", true, false),
            ("b.leaving.going", false, false),
            ("c.leaving.going", true, true),
            ("d.leaving", true, true),
            ("e.leaving", true, false),
            ("f.leaving", false, false),
        ] {
            let folder = wt.join(name);
            std::fs::create_dir_all(folder.join("src")).unwrap();
            std::fs::write(folder.join("src/f"), "x").unwrap();
            if recorded {
                record::write(&folder, &Record::new(Kind::Worktree, "implementer:t")).unwrap();
            }
            if git {
                std::fs::write(folder.join(".git"), "gitdir: /no/such/entry\n").unwrap();
            }
            for f in ["src/f", "src", ".git", ".paddock-owner.toml", ""] {
                if folder.join(f).try_exists().unwrap() {
                    paddock_env::file_time::set_modified(&folder.join(f), at).unwrap();
                }
            }
        }
        let r = run(&a, &|_| None, &mut |_| {}).unwrap();
        let stay: Vec<bool> = [
            "a.leaving.going",
            "b.leaving.going",
            "c.leaving.going",
            "d.leaving",
            "e.leaving",
            "f.leaving",
        ]
        .map(|n| wt.join(n).join("src/f").try_exists().unwrap())
        .to_vec();
        assert_eq!(stay, [false, false, true, true, false, true], "{}", r.text);
        assert!(
            r.text.contains("Removed 3 folder(s), 0.0 GiB: rest of a removed worktree") && r.text.contains("it is a repository"),
            "{}",
            r.text
        );
    }

    /// Only `--apply` removes, and only a finished real clean moves the next scheduled one.
    #[cfg(not(windows))]
    #[test]
    fn a_dry_run_names_what_a_real_clean_then_removes() {
        let (_d, mut a) = setup();
        let index = a.common.index.clone().unwrap();
        let done = || {
            Index::open_read_only(&index)
                .ok()
                .and_then(|i| i.meta(self_clean::KEY_DONE).unwrap())
        };
        let dry = run(&a, &|_| None, &mut |_| {}).unwrap();
        assert_eq!((there(&a), done()), (ALL.to_vec(), None));
        for line in [
            "Would remove 1 folder(s), 0.0 GiB: build folder\n",
            "Would remove 1 folder(s), 0.0 GiB: test leftovers\n",
            "of 4 looked at; 1 were written to in the last 7 days",
        ] {
            assert!(dry.text.contains(line), "{line}: {}", dry.text);
        }
        a.apply = true;
        let mut logged = Vec::new();
        let r = run(&a, &|_| None, &mut |l| logged.push(l.to_string())).unwrap();
        assert_eq!(there(&a), ["old-build", "new-build", "somebodys"]);
        let left = |r: &Report| {
            r.data["removed"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f["left"].as_u64().unwrap())
                .sum::<u64>()
        };
        assert!(left(&r) > 0 && left(&dry) == 0);
        assert_eq!(r.data["bytes"].as_u64().unwrap() + left(&r), dry.data["bytes"].as_u64().unwrap());
        assert!(
            logged.iter().any(|l| l.contains("removed") && l.contains("old-build")),
            "{logged:?}"
        );
        assert!(done().is_some());
    }

    /// A stop can take the owner record and cargo's marks first. Then the name is all that says what it is, and nothing of it stays, no empty
    /// folder with cargo's locks either. The same folders under another name are somebody's.
    #[cfg(not(windows))]
    #[test]
    fn what_a_stopped_delete_left_goes_whole_in_every_place() {
        let (_d, mut a) = setup();
        let root = a.common.roots[0].clone();
        let at = std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 86_400);
        let rests = ["x.going", "gen-check/x.going", "tt/x.going"].map(|n| root.join(n));
        let others = ["x", "gen-check/x", "tt/x"].map(|n| root.join(n));
        for dir in rests.iter().chain(&others) {
            std::fs::create_dir_all(dir.join("debug")).unwrap();
            for f in ["debug/data", "notes"] {
                std::fs::write(dir.join(f), "x").unwrap();
            }
            for f in ["debug/data", "notes", "debug", ""] {
                paddock_env::file_time::set_modified(&dir.join(f), at).unwrap();
            }
        }
        a.apply = true;
        let r = run(&a, &|_| None, &mut |_| {}).unwrap();
        assert_eq!(rests.map(|p| p.try_exists().unwrap()), [false; 3], "{}", r.text);
        assert_eq!(others.map(|p| p.join("notes").try_exists().unwrap()), [true; 3], "{}", r.text);
    }

    /// The message of the clean that could not finish is gone the next day, and for a week the folder is only a young one.
    #[test]
    fn what_an_earlier_removal_left_is_named_while_it_is_young() {
        let (_d, a) = setup();
        let tt = a.common.roots[0].join("tt");
        for i in 0..22 {
            let at = tt.join(format!("{REMOVING}1-{i:02}"));
            std::fs::create_dir_all(at.join("it")).unwrap();
            std::fs::write(at.join("it/f"), vec![1u8; 10_000]).unwrap();
            record::write(&at, &Record::new(Kind::Build, crate::kept_folders::TEST_TMP_OWNER)).unwrap();
        }
        let r = run(&a, &|_| None, &mut |_| {}).unwrap();
        let line = r.text.lines().find(|l| l.contains("did not finish")).unwrap();
        assert!(
            line.starts_with("22 folder(s), 0.0 GiB, are left") && line.ends_with(" and 2 more"),
            "{line}"
        );
        assert_eq!(line.matches(REMOVING).count(), 20, "{line}");
        let all = r.data["unfinished"].as_array().unwrap();
        assert!(
            all.len() == 22 && all.iter().all(|f| f["bytes"].as_u64().unwrap() >= 10_000),
            "{all:?}"
        );
        // The control: other young folders are only counted.
        assert!(!r.text.contains("new-build"), "{}", r.text);
    }

    /// Its maker removes it, but one that was killed does not: the report says that it is there.
    #[test]
    fn a_scratch_folder_stays_and_is_named() {
        let (_d, a) = setup();
        record::write(&a.common.roots[0].join("somebodys"), &Record::new(Kind::Scratch, "dev:x")).unwrap();
        let r = run(&a, &|_| None, &mut |_| {}).unwrap();
        assert!(r.text.contains("it is a scratch folder of dev:x"), "{}", r.text);
    }

    #[test]
    fn a_real_clean_waits_for_nobody_and_never_runs_beside_another() {
        let (d, mut a) = setup();
        a.apply = true;
        let _other = self_clean::take_lock(&self_clean::lock_dir_of(&d.path().join("i.sqlite"))).unwrap();
        let e = run(&a, &|_| None, &mut |_| {}).unwrap_err();
        assert!(e.message.contains("Another clean or prune is running"), "{}", e.message);
        assert_eq!(there(&a), ALL);
    }

    /// The night of 24 December 2026: a test's clean found the machine's own folders. Whatever names a folder, an option or a variable, it must
    /// lie below the temp folder; the ones here are never there, so nothing could go even without the guard.
    #[test]
    fn a_test_run_cleans_only_below_the_temp_folder() {
        let (d, a) = setup();
        let of = |a: &CleanArgs, set: &dyn Fn(&str) -> Option<String>| {
            only_a_tests_folders(&Settings::resolve(
                crate::kept_names::For::Kept(crate::kept_names::Kept::DiskCleanSchedule),
                &a.common,
                set,
            ))
        };
        assert!(of(&a, &|_| None).is_ok());
        let elsewhere = Path::new(env!("CARGO_MANIFEST_DIR")).join("no-such-folder");
        let set = |name: &'static str, p: &Path| {
            let p = p.display().to_string();
            move |k: &str| (k == name).then(|| p.clone())
        };
        let none = || CleanArgs {
            common: CommonArgs::default(),
            ..a.clone()
        };
        for name in [PADDOCK_DEV_TARGETS.name, PADDOCK_DISK_ROOTS.name] {
            let mut a = none();
            a.common.index.clone_from(&Some(d.path().join("i.sqlite")));
            assert!(of(&a, &set(name, d.path())).is_ok(), "{name}");
            assert!(of(&a, &set(name, &elsewhere)).is_err(), "{name}");
        }
        for (root, index) in [(&elsewhere, d.path()), (&d.path().join("dev-targets"), elsewhere.as_path())] {
            let mut a = none();
            a.apply = true;
            a.common.roots = vec![root.join("x")];
            a.common.index = Some(index.join("i.sqlite"));
            for run in [run, self_clean::run_scheduled] {
                let e = run(&a, &|_| None, &mut |_| {}).unwrap_err();
                assert!(e.message.contains("is outside the temp folder"), "{}", e.message);
            }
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
        assert!(planted.iter().all(|p| p.try_exists().unwrap()), "a dry run removes nothing");
        a.apply = true;
        let applied = run(&a, &env, &mut |_| {}).unwrap();
        let gone: Vec<&str> = applied.data["temp"]["removed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["name"].as_str().unwrap())
            .collect();
        assert_eq!(gone, ["x9-fixture-000000", "x9-fixture-000001"], "{}", applied.data);
        assert!(!planted[0].try_exists().unwrap() && !planted[1].try_exists().unwrap() && planted[2].try_exists().unwrap());
        assert!(tmp.join("not-ours").try_exists().unwrap());
    }

    /// Reading what other processes use is not implemented on Windows (ADR 0083 §1), so a dry run would remove nothing and `--apply` is refused: no folder is ever
    /// removed on a guess (the cleaning tests above run where the process list can be read).
    #[cfg(windows)]
    #[test]
    fn on_windows_a_dry_run_would_remove_nothing_and_apply_is_refused() {
        let (_d, mut a) = setup();
        let r = run(&a, &|_| None, &mut |_| {}).unwrap();
        assert!(r.text.contains("Would remove 0 folder(s)"), "{}", r.text);
        assert!(r.text.contains("not implemented on this OS"), "{}", r.text);
        a.apply = true;
        let e = run(&a, &|_| None, &mut |_| {}).unwrap_err();
        assert!(e.message.contains("cannot be read here"), "{}", e.message);
        assert_eq!(there(&a), ALL);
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

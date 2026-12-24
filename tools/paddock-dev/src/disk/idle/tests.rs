//! The idle worktree rules on throw-away repositories: what goes, and each reason something stays.

use super::*;
use crate::disk::clean::{CleanArgs, Probes, run_probed};
use crate::disk::config::CommonArgs;
use crate::disk::record::Record;
use paddock_testkit::file_time::set_folder_time;
use std::cell::Cell;
use std::time::{Duration, SystemTime};

struct World {
    _dir: tempfile::TempDir,
    root: PathBuf,
    primary: PathBuf,
}

fn git(dir: &Path, args: &[&str]) {
    assert!(crate::git::git_text(dir, args).is_some(), "git {args:?} in {dir:?}");
}

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let base = paddock_env::winpath::real(dir.path()).unwrap();
    let primary = base.join("primary");
    std::fs::create_dir_all(&primary).unwrap();
    git(&primary, &["init", "-q", "-b", "main"]);
    paddock_testkit::git_fixture::lf_only(&primary);
    git(&primary, &["config", "user.email", "t@t"]);
    git(&primary, &["config", "user.name", "t"]);
    std::fs::write(primary.join(".gitignore"), "target/\nnode_modules\n.paddock-owner.toml\n").unwrap();
    std::fs::create_dir_all(primary.join("vendored/node_modules")).unwrap();
    std::fs::write(primary.join("vendored/node_modules/kept.js"), "tracked").unwrap();
    git(&primary, &["add", "-f", ".gitignore", "vendored/node_modules/kept.js"]);
    git(&primary, &["commit", "-q", "-m", "one"]);
    let root = base.join("dev-targets");
    std::fs::create_dir_all(root.join("wt")).unwrap();
    World { _dir: dir, root, primary }
}

/// Gives everything at and below `path` the time `at`; a link is left.
fn age(path: &Path, at: SystemTime) {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return };
    if meta.is_dir() {
        for e in std::fs::read_dir(path).unwrap().flatten() {
            age(&e.path(), at);
        }
        set_folder_time(path, at);
    } else if meta.is_file() {
        let mut p = meta.permissions();
        use std::os::unix::fs::PermissionsExt;
        p.set_mode(p.mode() | 0o200);
        std::fs::set_permissions(path, p).unwrap();
        std::fs::File::options().write(true).open(path).unwrap().set_modified(at).unwrap();
    }
}

fn days_ago(days: u64) -> SystemTime {
    SystemTime::now() - Duration::from_secs(days * 86_400 + 3600)
}

/// A linked worktree `name` with a cargo target, a node_modules, a source folder called `target` and a linked node_modules, all
/// written `days` ago, with a worktree record of that age.
fn worktree(w: &World, name: &str, days: u64) -> PathBuf {
    let dir = w.root.join("wt").join(name);
    git(&w.primary, &["worktree", "add", "-q", "--detach", dir.to_str().unwrap()]);
    for (sub, file) in [
        ("apps/x/src-tauri/target/debug", "lib.rlib"),
        ("node_modules/pkg", "index.js"),
        ("src/target", "mine.rs"),
    ] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
        std::fs::write(dir.join(sub).join(file), vec![0u8; 5000]).unwrap();
    }
    std::fs::write(dir.join("apps/x/src-tauri/target/CACHEDIR.TAG"), "Signature").unwrap();
    // Deep enough that the link's own time (it cannot be set back) is not read as a use.
    std::os::unix::fs::symlink(dir.join("src"), dir.join("apps/x/src-tauri/node_modules")).unwrap();
    let mut r = Record::new(Kind::Worktree, "implementer:t");
    r.repo = w.primary.join(".git").to_string_lossy().into_owned();
    r.created = 1_000_000;
    r.last_used = 1_000_000;
    record::write(&dir, &r).unwrap();
    // A repository of its own inside the worktree: what it builds is its business.
    std::fs::create_dir_all(dir.join("nested/node_modules/pkg")).unwrap();
    std::fs::write(dir.join("nested/.git"), "gitdir: elsewhere\n").unwrap();
    let at = days_ago(days);
    age(&dir, at);
    age(&w.primary.join(".git/worktrees").join(name), at);
    dir
}

fn target_of(dir: &Path) -> PathBuf {
    dir.join("apps/x/src-tauri/target")
}

fn args(w: &World, apply: bool) -> CleanArgs {
    CleanArgs {
        common: CommonArgs {
            roots: vec![w.root.clone()],
            index: Some(w.root.join("i.sqlite")),
            jobs: Some(1),
            ..CommonArgs::default()
        },
        apply,
        dry_run: !apply,
        scheduled: false,
        gen_check_cap: None,
    }
}

fn clean(w: &World, apply: bool, processes: &[PathBuf], open: &[PathBuf]) -> (paddock_cli::Report, Vec<String>) {
    let processes = || Ok(processes.to_vec());
    let open = || Ok(open.to_vec());
    let mut lines = Vec::new();
    let r = run_probed(
        &args(w, apply),
        &|_| None,
        &mut |l| lines.push(l.to_string()),
        &mut |_| {},
        &Probes {
            processes: &processes,
            open: &open,
        },
    )
    .unwrap();
    (r, lines)
}

#[test]
fn an_idle_worktree_loses_its_build_output_and_nothing_else_and_a_dry_run_only_names_it() {
    let w = world();
    let dir = worktree(&w, "idle", 8);
    let (r, _) = clean(&w, false, &[], &[]);
    let named: Vec<String> = r.data["idle"]["removed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["path"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        named,
        [
            target_of(&dir).display().to_string(),
            dir.join("node_modules").display().to_string()
        ],
        "{}",
        r.text
    );
    assert!(
        target_of(&dir).is_dir() && dir.join("node_modules").is_dir(),
        "a dry run removes nothing"
    );
    let (r, lines) = clean(&w, true, &[], &[]);
    assert!(!target_of(&dir).exists() && !dir.join("node_modules").exists(), "{}", r.text);
    assert!(
        dir.join("src/target/mine.rs").is_file(),
        "a source folder called target is not cargo's"
    );
    assert!(dir.join("vendored/node_modules/kept.js").is_file(), "tracked files stay");
    assert!(
        dir.join("apps/x/src-tauri/node_modules").symlink_metadata().is_ok(),
        "a link is left"
    );
    assert!(dir.join(".git").is_file(), "the worktree stays");
    assert!(
        dir.join("nested/node_modules/pkg").is_dir(),
        "a repository of its own is not looked into"
    );
    assert!(r.text.contains("git tracks files in it"), "{}", r.text);
    assert!(
        lines.iter().any(|l| l.contains("removed") && l.contains("node_modules")),
        "{lines:?}"
    );
}

#[test]
fn a_worktree_used_in_the_last_seven_days_keeps_everything() {
    let w = world();
    let young = worktree(&w, "young", 6);
    let old_but_built = worktree(&w, "built", 30);
    std::fs::write(target_of(&old_but_built).join("debug/fresh.o"), "x").unwrap();
    let old_but_committed = worktree(&w, "committed", 30);
    std::fs::write(w.primary.join(".git/worktrees/committed/logs/HEAD"), "now\n").unwrap();
    clean(&w, true, &[], &[]);
    for dir in [young, old_but_built, old_but_committed] {
        assert!(target_of(&dir).is_dir() && dir.join("node_modules").is_dir(), "{dir:?}");
    }
}

#[test]
fn a_process_inside_a_live_lock_or_an_output_git_does_not_ignore_keeps_it() {
    let w = world();
    let busy = worktree(&w, "busy", 30);
    let reading = worktree(&w, "reading", 30);
    let locked = worktree(&w, "locked", 30);
    let note = crate::worktree::note::Note {
        role: "implementer".to_string(),
        task: "t".to_string(),
        branch: "detached".to_string(),
        base: "0".to_string(),
        created: Some(1),
        by: "coordinator".to_string(),
        session: paddock_proc::ProcessId::of(std::process::id()),
    };
    git(
        &w.primary,
        &["worktree", "lock", "--reason", &note.render(), locked.to_str().unwrap()],
    );
    let seen = worktree(&w, "seen", 30);
    std::fs::write(seen.join(".gitignore"), ".paddock-owner.toml\n").unwrap();
    age(&seen.join(".gitignore"), days_ago(30));
    // The dry run, whose list a person reads, does not name them either.
    let (dry, _) = clean(&w, false, &[busy.join("src")], &[reading.join("src/target/mine.rs")]);
    assert!(dry.data["idle"]["removed"].as_array().unwrap().is_empty(), "{}", dry.text);
    let (r, _) = clean(&w, true, &[busy.join("src")], &[reading.join("src/target/mine.rs")]);
    for dir in [&busy, &reading, &locked, &seen] {
        assert!(target_of(dir).is_dir() && dir.join("node_modules").is_dir(), "{dir:?}: {}", r.text);
    }
    for why in [
        "a process works in the worktree",
        "a process has a folder or file inside",
        "locked",
        "git does not ignore it",
    ] {
        assert!(r.text.contains(why), "{why}: {}", r.text);
    }
}

/// The look right before the removal: something written between the judgement and the removal keeps the worktree's outputs.
#[test]
fn an_output_written_after_it_was_judged_is_judged_again_and_kept() {
    let w = world();
    let dir = worktree(&w, "woken", 30);
    let processes = || Ok(Vec::new());
    let open = || Ok(Vec::new());
    let woken = Cell::new(false);
    let r = run_probed(
        &args(&w, true),
        &|_| None,
        &mut |_| {},
        &mut |p| {
            if p == dir {
                std::fs::write(target_of(&dir).join("debug/fresh.o"), "x").unwrap();
                woken.set(true);
            }
        },
        &Probes {
            processes: &processes,
            open: &open,
        },
    )
    .unwrap();
    assert!(woken.get(), "{}", r.text);
    assert!(target_of(&dir).is_dir() && dir.join("node_modules").is_dir(), "{}", r.text);
}

/// The profile of 23 December: the process list was read once for every folder, about 1300 times. It is read once for the pass and
/// again only right before a removal, and each phase says how long it took.
#[test]
fn the_process_list_is_read_once_a_pass_and_again_only_before_a_removal_and_each_phase_is_timed() {
    let w = world();
    for name in ["one", "two", "three"] {
        let dir = w.root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let mut r = Record::new(Kind::Build, "implementer:t");
        r.created = 1_000_000;
        r.last_used = 1_000_000;
        record::write(&dir, &r).unwrap();
        age(&dir, days_ago(30));
    }
    let reads = Cell::new(0);
    let processes = || {
        reads.set(reads.get() + 1);
        Ok(Vec::new())
    };
    let open = || Ok(Vec::new());
    let probes = Probes {
        processes: &processes,
        open: &open,
    };
    let mut lines = Vec::new();
    let dry = run_probed(
        &args(&w, false),
        &|_| None,
        &mut |l| lines.push(l.to_string()),
        &mut |_| {},
        &probes,
    )
    .unwrap();
    assert_eq!(dry.data["removed"].as_array().unwrap().len(), 3, "{}", dry.text);
    assert_eq!(reads.get(), 1, "a dry run reads the list once");
    reads.set(0);
    run_probed(&args(&w, true), &|_| None, &mut |_| {}, &mut |_| {}, &probes).unwrap();
    assert_eq!(reads.get(), 4, "once for the pass and once before each of the three removals");
    for phase in ["release locks", "gen-check cap", "folders", "idle build output", "temp folder"] {
        assert!(
            lines.iter().any(|l| l.contains(&format!("phase {phase} took"))),
            "{phase}: {lines:?}"
        );
    }
}

/// A landing slot or a `ready-check` lane is held for the removal, so no run starts in it meanwhile.
#[test]
fn a_lane_is_held_from_the_last_look_to_the_end_of_the_removal() {
    use crate::kept_folders::lanes::{Hold, hold};
    let w = world();
    let slot = worktree(&w, "land-1", 30);
    let guard = hold_for_removal(&slot).unwrap();
    assert!(matches!(hold(&slot), Ok(Hold::Held)), "nobody else takes it");
    drop(guard);
    assert!(matches!(hold(&slot), Ok(Hold::Taken(_))), "control");
}

/// Review P2-2: an agent's clone inside an ignored output, with a commit nothing else holds, is the only copy of it.
#[test]
fn an_output_holding_a_repository_with_unsaved_work_is_kept() {
    let w = world();
    let dir = worktree(&w, "clone", 30);
    let mine = target_of(&dir).join("copies/mine");
    std::fs::create_dir_all(&mine).unwrap();
    git(&mine, &["init", "-q"]);
    paddock_testkit::git_fixture::lf_only(&mine);
    std::fs::write(mine.join("a.rs"), "work").unwrap();
    git(&mine, &["add", "a.rs"]);
    git(
        &mine,
        &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "-m", "only copy"],
    );
    age(&dir, days_ago(30));
    let (r, _) = clean(&w, true, &[], &[]);
    assert!(mine.join("a.rs").is_file(), "{}", r.text);
    assert!(!dir.join("node_modules").exists(), "the control: the other output goes: {}", r.text);
}

/// Review P2-3: a worktree an agent claimed is held, locked or not.
#[test]
fn a_claimed_worktree_keeps_its_build_output() {
    let w = world();
    let dir = worktree(&w, "claimed", 30);
    let repo = crate::worktree::git::Repo::discover(&w.primary).unwrap();
    crate::worktree::owners::OwnerStore::open(&repo.common_dir)
        .update(|m| m.claim(&crate::worktree::git::key(&dir), "agent-1", "", "2026-01-01T00:00:00Z"))
        .unwrap();
    let (r, _) = clean(&w, true, &[], &[]);
    assert!(target_of(&dir).is_dir() && dir.join("node_modules").is_dir(), "{}", r.text);
    assert!(r.text.contains("claimed"), "{}", r.text);
}

// The guards a later question seems to cover, each asked for by its own answer (review P2-4).

#[test]
fn the_main_checkout_has_no_build_output_that_is_ours() {
    let w = world();
    std::fs::create_dir_all(w.primary.join("node_modules")).unwrap();
    record::write(&w.primary, &Record::new(Kind::Worktree, "implementer:t")).unwrap();
    let got = ours(&w.primary, &w.primary.join("node_modules"), false);
    assert_eq!(got, Err("it is not in a linked worktree".to_string()));
}

#[test]
fn only_a_worktree_record_makes_a_build_output_ours() {
    let w = world();
    let dir = worktree(&w, "recorded", 30);
    assert_eq!(ours(&dir, &dir.join("node_modules"), false), Ok(()), "control");
    record::write(&dir, &Record::new(Kind::Build, "dev:worktree-build")).unwrap();
    let got = ours(&dir, &dir.join("node_modules"), false);
    assert_eq!(got, Err("its worktree has no worktree record".to_string()));
}

/// Without git's answer on what it tracks, nothing is known to be made again by a build.
#[test]
fn a_git_that_cannot_say_what_it_tracks_keeps_the_output() {
    let w = world();
    let dir = worktree(&w, "broken", 30);
    std::fs::write(w.primary.join(".git/worktrees/broken/index"), "not an index").unwrap();
    let got = regenerable(&dir, &[dir.join("node_modules")]);
    assert_eq!(got, Err("git could not say what it tracks in them".to_string()));
}

#[test]
fn apply_is_refused_as_a_whole_where_the_processes_cannot_be_read() {
    let w = world();
    let dir = worktree(&w, "idle", 30);
    let processes = || Err("no list".to_string());
    let open = || Ok(Vec::new());
    let got = run_probed(
        &args(&w, true),
        &|_| None,
        &mut |_| {},
        &mut |_| {},
        &Probes {
            processes: &processes,
            open: &open,
        },
    );
    assert!(got.is_err(), "{:?}", got.map(|r| r.text));
    assert!(dir.join("node_modules").is_dir());
}

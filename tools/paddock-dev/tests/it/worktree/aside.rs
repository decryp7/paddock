//! What may hold somebody's work is set aside, not deleted (`safe_remove::aside`): the way there, the view, the way back and the delete a
//! week later, with the real binary in throw-away repositories.

use super::removal_rules::{age_tree, long_ago, unused};
use super::{Fixture, Run};
use paddock_dev::disk::record::{self, Kind as RecordKind, Record};
use paddock_dev::worktree::note::{format_utc, now_secs};
use paddock_testkit::TestCommand;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) const DAY: u64 = 86_400;

pub(super) fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// `dev disk <args>` over the fixture's folder as the only root, with a temp folder of its own.
pub(super) fn disk(fx: &Fixture, args: &[&str]) -> Run {
    super::run_of(command(fx, args, "0").arg("--json").output().unwrap())
}

/// The same as a person reads it, both streams.
pub(super) fn said(fx: &Fixture, args: &[&str]) -> String {
    let out = command(fx, args, "0").output().unwrap();
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

/// The command of [`disk`], where a folder used in the last `live` hours is in use.
pub(super) fn command(fx: &Fixture, args: &[&str], live: &str) -> TestCommand {
    let mut c = fx.cmd_text(
        &fx.primary,
        &all_args(fx, args, live).iter().map(String::as_str).collect::<Vec<_>>(),
    );
    c.env("TMPDIR", fx.root.join("os-tmp"));
    c
}

pub(super) fn all_args(fx: &Fixture, args: &[&str], live: &str) -> Vec<String> {
    std::fs::create_dir_all(fx.root.join("os-tmp")).unwrap();
    let index = fx.root.join("i.sqlite");
    let common = ["--root", s(&fx.root), "--index", s(&index), "--live-hours", live];
    [&["disk"], args, &common].concat().iter().map(|a| (*a).to_string()).collect()
}

/// The worktree `w` with a pushed commit and a file git ignores, unlocked.
pub(super) fn pushed(fx: &Fixture) -> PathBuf {
    std::fs::write(fx.primary.join(".git/info/exclude"), "node_modules/\n*.local\n").unwrap();
    let w = fx.add("w");
    fx.commit_in(&w, "mine.txt");
    fx.git(&w, &["push", "-q", "origin", "HEAD:refs/heads/w"]);
    fx.git(&fx.primary, &["fetch", "-q", "origin"]);
    assert_eq!(fx.dev(&["worktree", "release", s(&w)]).code, 0);
    std::fs::write(w.join("notes.local"), "only here\n").unwrap();
    w
}

/// Drops `w` and gives back what `disk aside` says of it.
pub(super) fn dropped(fx: &Fixture, w: &Path) -> Value {
    let got = fx.dev(&["worktree", "drop", s(w)]);
    assert!(got.code == 0 && !w.exists(), "{} {}", got.json, got.err);
    only(fx)
}

/// The one thing that is set aside.
pub(super) fn only(fx: &Fixture) -> Value {
    let view = disk(fx, &["aside"]);
    let items = view.json["items"]
        .as_array()
        .unwrap_or_else(|| panic!("{} {}", view.json, view.err));
    assert_eq!(items.len(), 1, "{}", view.json);
    items[0].clone()
}

pub(super) fn id(item: &Value) -> &str {
    item["id"].as_str().unwrap()
}

/// Makes `item` one that was set aside and named `days` ago, and its files (of a worktree git's own too) old.
pub(super) fn as_if(item: &Value, days: u64) {
    let at = Path::new(item["at"].as_str().unwrap());
    let note = at.with_file_name("note.toml");
    let then = format_utc(now_secs() - days * DAY);
    let text = std::fs::read_to_string(&note).unwrap();
    let mut lines: Vec<String> = text
        .lines()
        .filter(|l| !["at = ", "named = "].iter().any(|k| l.starts_with(k)))
        .map(str::to_string)
        .collect();
    lines.extend(["at", "named"].map(|k| format!("{k} = \"{then}\"")));
    std::fs::write(&note, lines.join("\n")).unwrap();
    age_tree(at, long_ago());
    if let Some(git) = std::fs::read_to_string(at.join(".git"))
        .ok()
        .and_then(|t| t.strip_prefix("gitdir: ").map(str::to_string))
    {
        age_tree(Path::new(git.trim()), long_ago());
    }
}

#[test]
fn a_dropped_worktree_comes_back_whole_with_its_branch() {
    let fx = Fixture::new();
    let w = pushed(&fx);
    let head = fx.git(&w, &["rev-parse", "HEAD"]);
    let item = dropped(&fx, &w);
    // Out of everybody's way: no list of worktrees shows it, and its branch is free.
    let listed = fx.dev(&["worktree", "list"]).json["worktrees"].to_string();
    assert!(!listed.contains(id(&item)), "{listed}");
    let other = fx.root.join("other");
    fx.git(&fx.primary, &["worktree", "add", "-q", s(&other), "w"]);
    fx.git(&fx.primary, &["worktree", "remove", s(&other)]);

    let back = disk(&fx, &["back", id(&item)]);
    assert_eq!(back.code, 0, "{} {}", back.json, back.err);
    assert_eq!(std::fs::read_to_string(w.join("notes.local")).unwrap(), "only here\n");
    assert_eq!(fx.git(&w, &["status", "--porcelain", "--branch"]).lines().next(), Some("## w"));
    assert_eq!(fx.git(&w, &["rev-parse", "HEAD"]), head);
    assert_eq!(disk(&fx, &["aside"]).json["items"], serde_json::json!([]));
    // It is a worktree like any other, and nothing takes it again at once.
    fx.commit_in(&w, "more.txt");
    fx.git(&w, &["push", "-q", "origin", "HEAD:refs/heads/w"]);
    let clean = disk(&fx, &["clean", "--apply"]);
    assert!(w.is_dir() && clean.code == 0, "{} {}", clean.json, clean.err);
}

#[test]
fn a_branch_that_went_or_moved_on_does_not_stop_the_way_back() {
    for (what, change, branch) in [
        ("deleted", &["update-ref", "-d", "refs/heads/w"][..], "w"),
        ("moved on", &["update-ref", "refs/heads/w", "refs/heads/main"], ""),
        ("in use", &["checkout", "-q", "w"], ""),
    ] {
        let fx = Fixture::new();
        let w = pushed(&fx);
        let head = fx.git(&w, &["rev-parse", "HEAD"]);
        let item = dropped(&fx, &w);
        fx.git(&fx.primary, change);
        let to = fx.wt.join("elsewhere");
        let back = disk(&fx, &["back", id(&item), "--to", s(&to)]);
        assert_eq!(back.code, 0, "{what}: {} {}", back.json, back.err);
        assert_eq!(fx.git(&to, &["rev-parse", "HEAD"]), head, "{what}");
        assert_eq!(fx.git(&to, &["branch", "--show-current"]), branch, "{what}");
        assert_eq!(fx.git(&to, &["status", "--porcelain"]), "", "{what}");
        assert_eq!(back.json["branch"].as_str().unwrap_or(""), branch, "{what}: {}", back.json);
        assert!(
            branch == "w" || back.json["note"].as_str().unwrap().contains("without its branch"),
            "{}",
            back.json
        );
    }
}

/// A recorded folder at `rel`, 20 days old; with `cargo` it is a build folder and nothing else.
pub(super) fn folder(fx: &Fixture, rel: &str, cargo: bool) -> PathBuf {
    let dir = fx.root.join(rel);
    std::fs::create_dir_all(dir.join("debug/.fingerprint")).unwrap();
    std::fs::write(dir.join(".rustc_info.json"), "{}").unwrap();
    if !cargo {
        std::fs::write(dir.join("REPORT.md"), "the only one\n").unwrap();
    }
    let mut r = Record::new(RecordKind::Build, "dev:worktree-build");
    (r.created, r.last_used) = (1_000_000, 1_000_000);
    record::write(&dir, &r).unwrap();
    age_tree(&dir, long_ago());
    dir
}

/// The rule in one line: only what cargo and npm make again is deleted at once; whatever else a folder holds is set aside and comes back.
#[test]
fn a_clean_deletes_a_build_folder_and_sets_aside_one_that_holds_anything_else() {
    let fx = Fixture::new();
    let (cargo, mixed) = (folder(&fx, "plain", true), folder(&fx, "mixed", false));
    for apply in ["--dry-run", "--apply"] {
        let got = disk(&fx, &["clean", apply]);
        let fate = |p: &Path| {
            let rows = got.json["removed"].as_array().unwrap();
            rows.iter()
                .find(|r| r["path"] == s(p))
                .map(|r| r["fate"].as_str().unwrap().to_string())
        };
        assert_eq!(fate(&cargo).as_deref(), Some("deleted"), "{apply}: {} {}", got.json, got.err);
        assert_eq!(fate(&mixed).as_deref(), Some("set aside"), "{apply}: {} {}", got.json, got.err);
        assert_eq!((cargo.exists(), mixed.exists()), (apply == "--dry-run", apply == "--dry-run"));
    }
    let item = only(&fx);
    assert_eq!(disk(&fx, &["back", id(&item)]).code, 0);
    assert_eq!(std::fs::read_to_string(mixed.join("REPORT.md")).unwrap(), "the only one\n");
}

/// The delete a week later asks four things, all about what this tool did itself. Each row fails one of them.
#[test]
fn what_was_set_aside_goes_a_week_after_it_was_named_and_not_before() {
    type Change = fn(&Fixture, &Path);
    let rows: [(&str, u64, Change, bool); 7] = [
        ("named eight days ago", 8, |_, _| {}, true),
        (
            "with a folder in it that denies its delete",
            8,
            |_, at| {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(at.join("debug"), std::fs::Permissions::from_mode(0o500)).unwrap();
            },
            true,
        ),
        ("named six days ago", 6, |_, _| {}, false),
        (
            "never named",
            8,
            |_, at| {
                let note = at.with_file_name("note.toml");
                let text = std::fs::read_to_string(&note).unwrap();
                let without: Vec<&str> = text.lines().filter(|l| !l.starts_with("named")).collect();
                std::fs::write(&note, without.join("\n")).unwrap();
            },
            false,
        ),
        (
            "written in since",
            8,
            |_, at| std::fs::write(at.join("debug/new"), "x").unwrap(),
            false,
        ),
        (
            "a note that cannot be read",
            8,
            |_, at| std::fs::write(at.with_file_name("note.toml"), "no note").unwrap(),
            false,
        ),
        (
            "brought back",
            8,
            |fx, at| {
                let id = at.parent().unwrap().file_name().unwrap().to_str().unwrap().to_string();
                assert_eq!(disk(fx, &["back", &id]).code, 0);
            },
            false,
        ),
    ];
    for (what, days, change, goes) in rows {
        let fx = Fixture::new();
        let mixed = folder(&fx, "mixed", false);
        disk(&fx, &["clean", "--apply"]);
        let item = only(&fx);
        as_if(&item, days);
        let at = PathBuf::from(item["at"].as_str().unwrap());
        change(&fx, &at);
        let dry = disk(&fx, &["clean"]);
        assert_eq!(
            dry.json["finished"].as_array().map(Vec::len),
            Some(usize::from(goes)),
            "{what}: {}",
            dry.json
        );
        // What came back counts as used, so it is left alone as long as any folder is.
        let live = if what == "brought back" { "48" } else { "0" };
        let got = super::run_of(command(&fx, &["clean", "--apply"], live).arg("--json").output().unwrap());
        assert_eq!(!at.exists() && !mixed.exists(), goes, "{what}: {} {}", got.json, got.err);
        let stays = if what == "brought back" {
            mixed.join("REPORT.md").is_file()
        } else {
            at.exists()
        };
        assert!(goes || stays, "{what}: {} {}", got.json, got.err);
    }
}

/// A process that works in it is asked for real: the clean reads this machine's list.
#[test]
fn what_a_process_uses_is_not_deleted_a_week_later() {
    let fx = Fixture::new();
    folder(&fx, "mixed", false);
    disk(&fx, &["clean", "--apply"]);
    let item = only(&fx);
    as_if(&item, 8);
    let at = PathBuf::from(item["at"].as_str().unwrap());
    let mut sleeper = paddock_testkit::TestCommand::new("sleep")
        .arg("600")
        .current_dir(&at)
        .spawn()
        .unwrap();
    let got = disk(&fx, &["clean", "--apply"]);
    sleeper.kill().unwrap();
    sleeper.wait().unwrap();
    assert!(at.is_dir(), "{} {}", got.json, got.err);
    // Nothing but the process kept it.
    let got = disk(&fx, &["clean", "--apply"]);
    assert!(!at.exists(), "{} {}", got.json, got.err);
}

/// After its week a worktree is gone for git too, and its `target` and `node_modules` did not wait for that.
#[test]
fn a_worktree_that_had_its_week_is_gone_for_git_too() {
    let fx = Fixture::new();
    let w = pushed(&fx);
    std::fs::create_dir_all(w.join("node_modules/pkg")).unwrap();
    std::fs::write(w.join("node_modules/.package-lock.json"), "{}").unwrap();
    std::fs::create_dir_all(w.join("other/node_modules")).unwrap();
    std::fs::write(w.join("other/node_modules/mine.js"), "no lock file of npm\n").unwrap();
    unused(&fx, &w);
    let item = dropped(&fx, &w);
    let at = PathBuf::from(item["at"].as_str().unwrap());
    assert!(!at.join("node_modules").exists() && at.join("other/node_modules/mine.js").is_file());
    assert!(fx.porcelain().contains(id(&item)));
    as_if(&item, 8);
    let got = disk(&fx, &["clean", "--apply"]);
    assert!(!at.exists() && !fx.porcelain().contains(id(&item)), "{} {}", got.json, got.err);
    assert!(
        fx.git_ok(&fx.primary, &["rev-parse", "--verify", "-q", "refs/heads/w"]),
        "the branch stays"
    );
}

/// What cannot be renamed stays whole in its place, and the next clean takes it.
#[test]
fn a_folder_that_cannot_be_set_aside_stays_whole() {
    use std::os::unix::fs::PermissionsExt;
    if !paddock_testkit::denied::modes_bind() {
        paddock_testkit::not_measured!(paddock_testkit::denied::NOT_BOUND);
    }
    let fx = Fixture::new();
    let cargo = folder(&fx, "plain", true);
    let home = fx.root.join(".paddock-set-aside");
    std::fs::create_dir(&home).unwrap();
    let mode = |m: u32| std::fs::set_permissions(&home, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o500);
    let got = disk(&fx, &["clean", "--apply"]);
    mode(0o700);
    assert!(cargo.join(".rustc_info.json").is_file(), "{} {}", got.json, got.err);
    let got = disk(&fx, &["clean", "--apply"]);
    assert!(!cargo.exists(), "{} {}", got.json, got.err);
    assert_eq!(std::fs::read_dir(&home).unwrap().flatten().filter(|e| e.path().is_dir()).count(), 0);
}

/// A delete that was killed: the thing has its second name, so nobody can bring half of it back, and the next clean goes on with it,
/// whatever its week says. Git's entry goes before the first file, so it stopped before both or between them.
#[test]
fn a_delete_that_stopped_is_finished_by_the_next_clean() {
    for git_forgot in [false, true] {
        let fx = Fixture::new();
        let w = pushed(&fx);
        let item = dropped(&fx, &w);
        let at = PathBuf::from(item["at"].as_str().unwrap());
        std::fs::rename(&at, at.with_file_name(".going")).unwrap();
        if git_forgot {
            fx.git(&fx.primary, &["worktree", "unlock", s(&at)]);
            fx.git(&fx.primary, &["worktree", "remove", s(&at)]);
            std::fs::remove_file(at.with_file_name(".going").join("README.md")).unwrap();
        }
        let back = disk(&fx, &["back", id(&item)]);
        assert!(back.code != 0 && back.err.contains("being deleted") && !w.exists(), "{}", back.err);
        let dry = disk(&fx, &["clean"]);
        assert_eq!(dry.json["finished"][0]["id"], item["id"], "{}", dry.json);
        let got = disk(&fx, &["clean", "--apply"]);
        assert!(!at.parent().unwrap().exists(), "{} {}", got.json, got.err);
        assert!(!fx.porcelain().contains(id(&item)), "{}", fx.porcelain());
    }
}

/// It stopped before git let go, and somebody changed something in it since: it is no delete any more. The dry run says so too, and it
/// gets its name back, so it can come back.
#[test]
fn a_stopped_delete_somebody_worked_in_is_given_up() {
    let fx = Fixture::new();
    let w = pushed(&fx);
    let item = dropped(&fx, &w);
    let at = PathBuf::from(item["at"].as_str().unwrap());
    let going = at.with_file_name(".going");
    std::fs::rename(&at, &going).unwrap();
    std::fs::write(going.join("README.md"), "mine\n").unwrap();
    let dry = disk(&fx, &["clean"]);
    let none = dry.json["finished"].as_array().is_some_and(Vec::is_empty);
    assert!(none && dry.err.contains("somebody worked in it"), "{} {}", dry.json, dry.err);
    let got = disk(&fx, &["clean", "--apply"]);
    assert!(at.is_dir() && got.err.contains("somebody worked in it"), "{} {}", got.json, got.err);
    let back = disk(&fx, &["back", id(&item)]);
    assert_eq!(back.code, 0, "{}", back.err);
    assert_eq!(std::fs::read_to_string(w.join("README.md")).unwrap(), "mine\n");
}

/// A CI runner sweeps its temp folder with `disk temp` alone: what that sets aside has its week there, and the same command ends it.
#[test]
fn the_temp_sweep_names_and_ends_its_own() {
    let fx = Fixture::new();
    let tmp = fx.root.join("runner-tmp");
    let limit = paddock_dev::disk::temp::declared()
        .unwrap()
        .claim("x9-fixture-aaaaaa")
        .unwrap()
        .max_count;
    for i in 0..=limit {
        std::fs::create_dir_all(tmp.join(format!("x9-fixture-{i:06}"))).unwrap();
    }
    age_tree(&tmp, long_ago());
    let sweep = || fx.dev(&["disk", "temp", "--apply", "--root", s(&tmp)]);
    let got = sweep();
    let home = tmp.join(".paddock-set-aside");
    let waits = || std::fs::read_dir(&home).unwrap().flatten().filter(|e| e.path().is_dir()).count();
    assert!(got.code == 0 && waits() == 1, "{} {}", got.json, got.err);
    let entry = std::fs::read_dir(&home)
        .unwrap()
        .flatten()
        .find(|e| e.path().is_dir())
        .unwrap()
        .path();
    let thing = std::fs::read_dir(&entry)
        .unwrap()
        .flatten()
        .find(|e| e.file_name() != "note.toml")
        .unwrap();
    as_if(&serde_json::json!({"at": thing.path()}), 8);
    let got = sweep();
    assert!(
        got.json["finished"][0]["id"].is_string() && waits() == 0,
        "{} {}",
        got.json,
        got.err
    );
}

/// A worktree may stand outside every root (`.claude/worktrees`): the repository the command stands in knows it.
#[test]
fn a_worktree_outside_the_roots_is_named_and_comes_back() {
    let fx = Fixture::new();
    let w = pushed(&fx);
    let got = fx.dev(&["worktree", "drop", s(&w)]);
    let aside = got.json["aside"]
        .as_str()
        .unwrap_or_else(|| panic!("{} {}", got.json, got.err))
        .to_string();
    let index = fx.root.join("i.sqlite");
    let empty = fx.root.join("empty");
    std::fs::create_dir(&empty).unwrap();
    let args = ["disk", "back", &aside, "--root", s(&empty), "--index", s(&index)];
    let back = super::run_of(fx.cmd(&fx.primary, &args).env_remove("TMPDIR").output().unwrap());
    assert!(back.code == 0 && w.join("notes.local").is_file(), "{} {}", back.json, back.err);
}

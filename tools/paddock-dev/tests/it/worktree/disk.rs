//! `dev disk` end to end against the throw-away repositories of [`Fixture`] (ER-14): the owner record `worktree add` writes,
//! the states of real worktrees, what `clean` leaves of an old worktree, and `adopt`.
use super::{Fixture, Run};
use paddock_testkit::Actions;
use std::path::{Path, PathBuf};

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// `dev disk <args>` over the fixture's folder as the only root, a private index, no live window (so only real signals
/// make a folder live), and a fake free-space program.
fn disk(fx: &Fixture, args: &[&str]) -> Run {
    let index = fx.root.join("index.sqlite");
    let mut all: Vec<&str> = vec!["disk"];
    all.extend_from_slice(args);
    all.extend(["--root", s(&fx.root), "--index", s(&index), "--live-hours", "0", "--jobs", "2"]);
    super::run_of(fx.cmd(&fx.primary, &all).output().unwrap())
}

fn state_of(report: &Run, path: &Path) -> String {
    for d in report.json["disks"].as_array().unwrap() {
        for f in d["folders"].as_array().unwrap() {
            if f["path"] == s(path) {
                return f["state"].as_str().unwrap().to_string();
            }
        }
    }
    panic!("{path:?} is not in the report: {}", report.json);
}

/// A worktree with one commit, released (unlocked, unowned).
fn released(fx: &Fixture, name: &str) -> PathBuf {
    let p = fx.add(name);
    fx.commit_in(&p, &format!("{name}.txt"));
    assert_eq!(fx.dev(&["worktree", "release", s(&p)]).code, 0);
    p
}

#[test]
fn worktree_add_writes_an_owner_record_that_git_does_not_show_as_untracked() {
    let fx = Fixture::new();
    let p = fx.add("rec");
    let text = std::fs::read_to_string(p.join(".paddock-owner.toml")).unwrap();
    assert!(
        text.contains("kind = \"worktree\"") && text.contains("owner = \"implementer:rec\""),
        "{text}"
    );
    assert!(text.contains("branch = \"rec\""), "{text}");
    assert_eq!(
        fx.git(&p, &["status", "--porcelain"]),
        "",
        "the record must not make the worktree dirty"
    );
}

#[test]
fn claim_touches_last_use_but_not_created() {
    let fx = Fixture::new();
    let p = fx.add("touched");
    let rec = p.join(".paddock-owner.toml");
    let old = std::fs::read_to_string(&rec).unwrap().replace(|c: char| c.is_ascii_digit(), "0");
    // Age both times, then claim: last_used moves, created does not.
    let aged = std::fs::read_to_string(&rec)
        .unwrap()
        .lines()
        .map(|l| {
            if l.starts_with("last_used") || l.starts_with("created") {
                format!("{} = \"2020-01-01T00:00:00Z\"", l.split(' ').next().unwrap())
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let _ = old;
    std::fs::write(&rec, aged).unwrap();
    assert_eq!(fx.claim(&p, "implementer:touched").code, 0);
    let after = std::fs::read_to_string(&rec).unwrap();
    assert!(after.contains("created = \"2020-01-01T00:00:00Z\""), "{after}");
    assert!(!after.contains("last_used = \"2020-01-01"), "{after}");
}

#[test]
fn report_gives_each_worktree_its_state() {
    let fx = Fixture::new();
    // merged: its commit is in origin/main.
    let merged = released(&fx, "merged-one");
    fx.land("merged-one");
    // stale-pushed: clean, pushed to a branch of origin, not merged.
    let pushed = released(&fx, "pushed-one");
    fx.git(&pushed, &["push", "-q", "origin", "pushed-one"]);
    // unsaved: an unpushed commit; another with a dirty file.
    let unpushed = released(&fx, "unpushed-one");
    // Pushed first, so that only the dirty file can make it unsaved (the dirty check must stand on its own).
    let dirty = released(&fx, "dirty-one");
    fx.git(&dirty, &["push", "-q", "origin", "dirty-one"]);
    std::fs::write(dirty.join("scratch.txt"), "wip\n").unwrap();
    // live: still locked.
    let locked = fx.add("locked-one");

    let r = disk(&fx, &["report"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert_eq!(state_of(&r, &merged), "merged");
    assert_eq!(state_of(&r, &pushed), "stale-pushed");
    assert_eq!(state_of(&r, &unpushed), "unsaved");
    assert_eq!(state_of(&r, &dirty), "unsaved");
    assert_eq!(state_of(&r, &locked), "live");
    assert_eq!(state_of(&r, &fx.primary), "orphan", "the primary has no record");
}

/// Build output in `wt`, and a file that nobody committed.
#[cfg(unix)]
fn with_build_output(wt: &Path) {
    std::fs::write(wt.join("wip.txt"), "wip\n").unwrap();
    std::fs::write(wt.join(".gitignore"), "target\n").unwrap();
    std::fs::create_dir_all(wt.join("target/debug")).unwrap();
    std::fs::write(wt.join("target/CACHEDIR.TAG"), "Signature").unwrap();
    std::fs::write(wt.join("target/debug/lib.rlib"), "x").unwrap();
}

/// The tool itself, run as the scheduler and a person run it: a merged, pushed, unlocked worktree that nobody has used for years loses
/// its build output and nothing else; a locked one keeps that too, whatever became of its owner. Both are listed for a person.
#[cfg(unix)]
#[test]
fn a_clean_takes_the_build_output_of_old_worktrees_and_never_a_worktree() {
    let fx = Fixture::new();
    let merged = released(&fx, "merged-one");
    fx.land("merged-one");
    let locked = fx.add("locked-one");
    for wt in [&merged, &locked] {
        with_build_output(wt);
    }
    age_all(&fx.root);
    let before = fx.porcelain();
    for (args, stays) in [(&["clean"][..], true), (&["clean", "--apply"], false)] {
        let r = disk(&fx, args);
        assert_eq!(r.code, 0, "{} {}", r.json, r.err);
        for (list, len) in [("removed", 1), ("old_worktrees", 2)] {
            let found = r.json[list].as_array().unwrap();
            assert_eq!(found.len(), len, "{list}: {}", r.json);
        }
        assert_eq!(merged.join("target/debug").try_exists().unwrap(), stays);
    }
    assert!(locked.join("target/debug/lib.rlib").try_exists().unwrap());
    for wt in [&merged, &locked] {
        assert!(
            wt.join("wip.txt").try_exists().unwrap() && wt.join(".git").try_exists().unwrap(),
            "{wt:?}"
        );
    }
    assert_eq!(fx.porcelain(), before, "git lists the same worktrees, with the same locks");
    fx.git(&fx.primary, &["rev-parse", "--verify", "merged-one"]);
}

/// Everything below `dir` was last written in 1970; a link is left. `dir` itself stays as it is: on macOS a folder that says it is old also
/// counts as made then, so the folder of a test would no longer be the test's own (ER-14).
#[cfg(unix)]
fn age_all(dir: &Path) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let m = e.metadata().unwrap();
        if m.is_dir() {
            age_all(&e.path());
            age(&e.path());
        } else if m.is_file() {
            let mut open = m.permissions();
            std::os::unix::fs::PermissionsExt::set_mode(&mut open, 0o644);
            std::fs::set_permissions(e.path(), open).unwrap();
            age(&e.path());
        }
    }
}

/// A program that a test starts is younger than the folder of the test. It deletes there only because the test kit tells it when the test
/// started; without that, and with a moment that can't be right, it goes by its own start.
#[cfg(unix)]
#[test]
fn a_program_of_a_test_deletes_what_the_test_made_and_nothing_older() {
    use paddock_env::test_own::STARTED_VAR;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    let fx = Fixture::new();
    let wt = released(&fx, "merged-one");
    fx.land("merged-one");
    let data = wt.join("target/debug/lib.rlib");
    let index = fx.root.join("index.sqlite");
    let clean = |started: Option<String>| {
        let root = ["--root", s(&fx.root), "--index", s(&index), "--live-hours", "0", "--jobs", "2"];
        let mut cmd = fx.cmd(&fx.primary, &[&["disk", "clean", "--apply"][..], &root].concat());
        match started {
            Some(at) => cmd.env(STARTED_VAR, at),
            None => cmd.env_remove(STARTED_VAR),
        };
        super::run_of(cmd.output().unwrap())
    };
    let micros = |at: SystemTime| Some(at.duration_since(UNIX_EPOCH).unwrap().as_micros().to_string());
    let refused = |said: &Run| format!("{} {}", said.json, said.err).contains("was there before this test");
    let made = fx.root.symlink_metadata().unwrap().created().unwrap();
    // The guard forgives two seconds. So the folder counts as the program's own at first, and its content goes; then it is too old.
    loop {
        with_build_output(&wt);
        age_all(&fx.root);
        let said = clean(None);
        if refused(&said) && data.try_exists().unwrap() {
            break;
        }
        // clock: matter — the guard goes by the age of the folder
        let old = made.elapsed().unwrap() > Duration::from_secs(60);
        assert!(!old, "a minute old, and still not refused: {} {}", said.json, said.err);
    }
    let (now, hour) = (SystemTime::now(), Duration::from_secs(3600));
    for started in [micros(now - hour), micros(now + hour), Some("soon".to_string())] {
        let said = clean(started.clone());
        assert!(
            refused(&said) && data.try_exists().unwrap(),
            "{started:?}: {} {}",
            said.json,
            said.err
        );
    }
    let said = clean(micros(made));
    assert!(!data.try_exists().unwrap(), "{} {}", said.json, said.err);
}

/// The night of 24 December 2026: a program that a test started cleaned folders of the machine, which the environment had named to it (`./dev
/// run` names the real ones to every command). Here the folder outside the temp folder is made up and holds one old build folder, so
/// nothing real could go even without the guard.
#[cfg(unix)]
#[test]
fn a_program_of_a_test_deletes_nothing_outside_the_temp_folder_whatever_named_it() {
    let fx = Fixture::new();
    let outside = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let targets = outside.path().join("dev-targets");
    let build = targets.join("old-build");
    std::fs::create_dir_all(build.join("debug")).unwrap();
    std::fs::write(build.join("CACHEDIR.TAG"), "Signature").unwrap();
    std::fs::write(build.join("debug/data"), "x").unwrap();
    let mut record = paddock_dev::disk::record::Record::new(paddock_dev::disk::record::Kind::Build, "implementer:t");
    record.last_used = 1;
    paddock_dev::disk::record::write(&build, &record).unwrap();
    age_all(&targets);
    paddock_testkit::StandIn::new(outside.path(), "df")
        .answers(Actions::new().stdout("Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/x 1000 990 10 99% /\n"))
        .install()
        .unwrap();
    let (root, index) = (targets.clone(), outside.path().join("index.sqlite"));
    for (args, around) in [
        &["disk", "clean", "--apply"][..],
        &["disk", "clean", "--apply", "--scheduled"],
        &["disk", "clean", "--apply", "--root", s(&root), "--index", s(&index)],
        &["health", "check"],
        &["health", "check", "--scheduled"],
    ]
    .into_iter()
    .flat_map(|args| [(args, false), (args, true)])
    {
        let mut cmd = fx.cmd(&fx.primary, args);
        cmd.env("PADDOCK_DEV_TARGETS", &targets)
            .env("PADDOCK_DF", outside.path().join("df"));
        if around {
            // Named to git by a person, and not around the temp folder of the program: it allows nothing.
            cmd.env("GIT_CEILING_DIRECTORIES", outside.path());
        }
        let r = super::run_of(cmd.output().unwrap());
        assert!(build.join("debug/data").try_exists().unwrap(), "{args:?}: {} {}", r.json, r.err);
        assert!(!index.try_exists().unwrap(), "{args:?}: {} {}", r.json, r.err);
        assert_eq!(std::fs::read_dir(&targets).unwrap().count(), 1, "{args:?}: {} {}", r.json, r.err);
        assert!(
            format!("{} {}", r.json, r.err).contains("is outside the temp folder, and this is a test run"),
            "{args:?}: {} {}",
            r.json,
            r.err
        );
    }
}

/// The branch of a worktree that goes, in a repository outside the temp folder of the test: a made-up one, with a remote that holds the
/// branch. The worktree itself lies in the temp folder, so it goes, and the branch is what has to stay.
#[test]
fn a_program_of_a_test_deletes_no_branch_of_a_repository_outside_the_temp_folder() {
    let fx = Fixture::new();
    let outside = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let repo = PathBuf::from(paddock_env::winpath::real_for_tools(outside.path()).unwrap());
    let done = fx.wt.join("done");
    let one = [
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "one",
    ];
    fx.git(&repo, &["init", "-q", "-b", "main"]);
    fx.git(&repo, &one);
    fx.git(&repo, &["worktree", "add", "-q", "-b", "done", s(&done)]);
    fx.git(&done, &one);
    fx.git(&repo, &["update-ref", "refs/remotes/origin/main", "done"]);
    let r = super::run_of(fx.cmd(&repo, &["worktree", "clean"]).output().unwrap());
    let said = format!("{} {}", r.json, r.err);
    assert!(
        !done.try_exists().unwrap(),
        "the control: the clean came as far as the branch: {said}"
    );
    assert_eq!(fx.git(&repo, &["branch", "--list", "done"]), "done", "{said}");
}

#[test]
fn a_worktree_an_agent_still_owns_is_live_even_when_unlocked() {
    let fx = Fixture::new();
    let p = fx.add("owned");
    fx.commit_in(&p, "owned.txt");
    fx.land("owned");
    assert_eq!(fx.claim(&p, "implementer:other").code, 0);
    // Unlocked behind the tool's back (raw git): the owner map still names the agent.
    fx.git(&fx.primary, &["worktree", "unlock", s(&p)]);
    let r = disk(&fx, &["report"]);
    assert_eq!(state_of(&r, &p), "live");
}

/// An owner record that cannot be read is not replaced, on the worktree and on its build folder: both are named, and the others are recorded. The
/// step that the text names works: without the damaged record, adopt writes one.
#[test]
fn adopt_names_a_record_it_cannot_read_and_goes_on() {
    let fx = Fixture::new();
    let [bad, good] = ["raw-bad", "raw-good"].map(|n| {
        let at = fx.wt.join(n);
        fx.git(&fx.primary, &["worktree", "add", "-q", "-b", n, s(&at), "origin/main"]);
        at
    });
    let build = fx.root.join("raw-good-target");
    std::fs::create_dir_all(&build).unwrap();
    for dir in [&bad, &build] {
        std::fs::write(dir.join(".paddock-owner.toml"), "= = =").unwrap();
    }

    let r = disk(&fx, &["adopt"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert_eq!(written(&r), [s(&good).to_string()]);
    for dir in [&bad, &build] {
        assert_eq!(std::fs::read_to_string(dir.join(".paddock-owner.toml")).unwrap(), "= = =");
        std::fs::remove_file(dir.join(".paddock-owner.toml")).unwrap();
    }
    let mut again = written(&disk(&fx, &["adopt"]));
    again.sort();
    let mut both = [s(&bad).to_string(), s(&build).to_string()];
    both.sort();
    assert_eq!(again, both);
}

/// The folders that an `adopt` gave a record.
fn written(r: &Run) -> Vec<String> {
    let list = r.json["written"].as_array().unwrap();
    list.iter().map(|w| w["path"].as_str().unwrap().to_string()).collect()
}

#[test]
fn adopt_records_existing_worktrees_and_build_folders_named_after_them_and_leaves_the_rest_orphans() {
    let fx = Fixture::new();
    // A worktree made with raw git (no record), a build folder named after it, and a folder nobody can name.
    let raw = fx.wt.join("raw-one");
    fx.git(&fx.primary, &["worktree", "add", "-q", "-b", "raw-one", s(&raw), "origin/main"]);
    let build = fx.root.join("raw-one-target");
    std::fs::create_dir_all(&build).unwrap();
    std::fs::write(build.join("blob"), vec![0u8; 2000]).unwrap();
    let mystery = fx.root.join("mystery");
    std::fs::create_dir_all(&mystery).unwrap();

    let dry = disk(&fx, &["adopt", "--dry-run"]);
    assert_eq!(dry.code, 0, "{} {}", dry.json, dry.err);
    assert!(!raw.join(".paddock-owner.toml").try_exists().unwrap(), "a dry run writes nothing");

    let r = disk(&fx, &["adopt"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    let wt_rec = std::fs::read_to_string(raw.join(".paddock-owner.toml")).unwrap();
    assert!(
        wt_rec.contains("kind = \"worktree\"") && wt_rec.contains("branch = \"raw-one\""),
        "{wt_rec}"
    );
    assert_eq!(fx.git(&raw, &["status", "--porcelain"]), "", "the adopted record is ignored by git");
    let b_rec = std::fs::read_to_string(build.join(".paddock-owner.toml")).unwrap();
    assert!(
        b_rec.contains("kind = \"build\"") && b_rec.contains(&format!("link = \"{}\"", raw.display())),
        "{b_rec}"
    );
    assert!(!mystery.join(".paddock-owner.toml").try_exists().unwrap());

    let rep = disk(&fx, &["report"]);
    assert_eq!(state_of(&rep, &mystery), "orphan");
    assert_ne!(state_of(&rep, &build), "orphan");
    // Adopting twice writes nothing new.
    assert_eq!(disk(&fx, &["adopt"]).json["written"].as_array().unwrap().len(), 0);
}

#[test]
fn a_corrupt_index_does_not_stop_the_report_it_is_set_aside_and_rebuilt_from_the_records() {
    let fx = Fixture::new();
    let p = released(&fx, "survivor");
    fx.land("survivor");
    std::fs::write(
        fx.root.join("index.sqlite"),
        b"definitely not a database, just some text to fill the header bytes",
    )
    .unwrap();
    let r = disk(&fx, &["report"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert_eq!(state_of(&r, &p), "merged");
    assert!(
        r.json["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n.as_str().unwrap().contains("unusable")),
        "{}",
        r.json
    );
    assert!(
        std::fs::read_dir(&fx.root)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().contains("index.sqlite.corrupt-"))
    );
}

/// A folder under the fixture's root with a build record (no link) holding a clone of the origin.
fn build_with_clone(fx: &Fixture, name: &str) -> PathBuf {
    let dir = fx.root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let r = fx.dev(&["disk", "record", s(&dir), "--kind", "build", "--owner", "implementer:probe"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    // The record is old: only real facts may keep it.
    let rec = dir.join(".paddock-owner.toml");
    let aged = std::fs::read_to_string(&rec)
        .unwrap()
        .lines()
        .map(|l| {
            if l.starts_with("last_used") || l.starts_with("created") {
                format!("{} = \"2020-01-01T00:00:00Z\"", l.split(' ').next().unwrap())
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&rec, aged).unwrap();
    fx.git(&fx.root, &["clone", "-q", "origin.git", &format!("{name}/inner")]);
    age(&dir);
    dir
}

/// The folder's own time counts as use: make it old.
fn age(dir: &Path) {
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    std::fs::File::open(dir).unwrap().set_modified(old).unwrap();
}

#[test]
fn a_build_folder_with_no_link_that_holds_a_repository_with_an_unpushed_commit_is_kept() {
    // The reviewer's probe: no link, an old record, a clone inside with a commit that is on no remote.
    let fx = Fixture::new();
    let dir = build_with_clone(&fx, "probe-build");
    fx.commit_in(&dir.join("inner"), "unsaved.txt");
    age(&dir);
    let e = paddock_dev::safe_remove::check_with(&dir, std::slice::from_ref(&fx.root), Ok(vec![])).unwrap_err();
    assert!(e.contains("no remote"), "{e}");
}

#[test]
fn nested_repositories_with_a_dirty_file_a_stash_or_no_remote_are_kept_and_a_clean_pushed_one_may_go() {
    let fx = Fixture::new();
    let clean = build_with_clone(&fx, "nested-clean");
    let dirty = build_with_clone(&fx, "nested-dirty");
    std::fs::write(dirty.join("inner/wip.txt"), "wip\n").unwrap();
    let stash = build_with_clone(&fx, "nested-stash");
    std::fs::write(stash.join("inner/README.md"), "changed\n").unwrap();
    fx.git(&stash.join("inner"), &["stash", "push", "-q"]);
    let damaged = build_with_clone(&fx, "nested-damaged-stash");
    std::fs::write(damaged.join("inner/.git/refs/stash"), "").unwrap();
    let local = fx.root.join("nested-local");
    std::fs::create_dir_all(&local).unwrap();
    assert_eq!(
        fx.dev(&["disk", "record", s(&local), "--kind", "scratch", "--owner", "implementer:probe"])
            .code,
        0
    );
    fx.git(&local, &["init", "-q"]);
    for d in [&clean, &dirty, &stash, &damaged, &local] {
        let rec = d.join(".paddock-owner.toml");
        let t = std::fs::read_to_string(&rec).unwrap();
        let aged: Vec<String> = t
            .lines()
            .map(|l| {
                if l.starts_with("last_used") || l.starts_with("created") {
                    format!("{} = \"2020-01-01T00:00:00Z\"", l.split(' ').next().unwrap())
                } else {
                    l.to_string()
                }
            })
            .collect();
        std::fs::write(&rec, aged.join("\n")).unwrap();
        age(d);
    }
    let check = |d: &Path| paddock_dev::safe_remove::check_with(d, std::slice::from_ref(&fx.root), Ok(vec![]));
    assert!(check(&clean).is_ok(), "{:?}", check(&clean));
    for kept in [&dirty, &stash, &local] {
        assert!(check(kept).is_err(), "{kept:?} must be kept");
    }
    let unsaid = |d: &Path| {
        let why = check(d).unwrap_err();
        assert!(why.contains("git could not say whether"), "{why}");
    };
    unsaid(&damaged);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let file = stash.join("inner/.git/refs/stash");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&file).is_err() {
            unsaid(&stash);
        } else {
            paddock_testkit::not_measured!("this user may read a file without rights", "run it as another user");
        }
    }
}

#[test]
fn a_build_folder_linked_to_a_dirty_worktree_is_unsaved() {
    let fx = Fixture::new();
    let wt = released(&fx, "linked-wt");
    fx.git(&wt, &["push", "-q", "origin", "linked-wt"]);
    std::fs::write(wt.join("wip.txt"), "wip\n").unwrap();
    let build = fx.root.join("linked-wt-target");
    std::fs::create_dir_all(&build).unwrap();
    let r = fx.dev(&[
        "disk",
        "record",
        s(&build),
        "--kind",
        "build",
        "--owner",
        "implementer:t",
        "--link",
        s(&wt),
    ]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    let rec = build.join(".paddock-owner.toml");
    let t = std::fs::read_to_string(&rec).unwrap();
    let aged: Vec<String> = t
        .lines()
        .map(|l| {
            if l.starts_with("last_used") || l.starts_with("created") {
                format!("{} = \"2020-01-01T00:00:00Z\"", l.split(' ').next().unwrap())
            } else {
                l.to_string()
            }
        })
        .collect();
    std::fs::write(&rec, aged.join("\n")).unwrap();
    age(&build);
    let rep = disk(&fx, &["report"]);
    assert_eq!(
        state_of(&rep, &build),
        "unsaved",
        "a build folder follows the state of the worktree it serves"
    );
}

#[test]
fn safe_remove_refuses_a_locked_or_claimed_worktree_even_with_an_old_record() {
    let fx = Fixture::new();
    let wt = fx.add("proof-locked");
    let roots = vec![fx.root.clone()];
    let e = paddock_dev::safe_remove::check_with(&wt, &roots, Ok(vec![])).unwrap_err();
    assert!(e.contains("locked"), "{e}");
    assert_eq!(fx.claim(&wt, "implementer:x").code, 0);
    fx.git(&fx.primary, &["worktree", "unlock", s(&wt)]);
    let e = paddock_dev::safe_remove::check_with(&wt, &roots, Ok(vec![])).unwrap_err();
    assert!(e.contains("claimed"), "{e}");
    assert!(paddock_testkit::path::is_dir(&wt));
}

#[test]
fn every_git_call_of_a_scan_runs_without_optional_locks() {
    let fx = Fixture::new();
    let _wt = fx.add("locks-wt");
    let log = fx.root.join("git-env.log");
    let path_env = fx.fake_git(
        "locks",
        Actions::new().appends_with(&log.display().to_string(), "{env:GIT_OPTIONAL_LOCKS|unset}\n"),
        vec![],
    );
    let index = fx.root.join("index.sqlite");
    let out = fx
        .cmd(
            &fx.primary,
            &["disk", "scan", "--no-sizes", "--root", s(&fx.root), "--index", s(&index)],
        )
        .path_first(&path_env)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let seen = std::fs::read_to_string(&log).unwrap();
    assert!(seen.lines().count() > 3, "the scan asked git something: {seen}");
    assert!(
        seen.lines().all(|l| l == "0"),
        "every git call must set GIT_OPTIONAL_LOCKS=0: {seen}"
    );
}

#[test]
fn a_missing_root_is_not_measured_in_the_report_not_an_empty_disk() {
    let fx = Fixture::new();
    let index = fx.root.join("index.sqlite");
    let gone = fx.root.join("not-mounted");
    let r = super::run_of(
        fx.cmd(
            &fx.primary,
            &["disk", "report", "--root", s(&fx.root), "--root", s(&gone), "--index", s(&index)],
        )
        .output()
        .unwrap(),
    );
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    let disk = r.json["disks"].as_array().unwrap().iter().find(|d| d["root"] == s(&gone)).unwrap();
    assert_eq!(disk["measured"], false);
    assert!(disk["free_bytes"].is_null());
}

/// A worktree's test temp folder (`tt/<hash>`, owner `dev:test-tmp`) holding a git fixture the test kit marked (an origin-less clone
/// with commits, as `paddock_testkit::git_fixture` templates are) is removable: the fixture is the kit's own scratch, rebuilt from its
/// recipe. Landings kept such folders with "it has N commits that are on no remote" (ab77ced8, 39cf86be, 2026-12-18).
fn test_tmp_with_fixture(fx: &Fixture, name: &str, owner: &str, marked: bool) -> PathBuf {
    let dir = fx.root.join("tt").join(name);
    let repo = dir.join("paddock-git-fixture-templates/shard/demo-1/clone");
    std::fs::create_dir_all(&repo).unwrap();
    paddock_dev::disk::record::write(
        &dir,
        &paddock_dev::disk::record::Record::new(paddock_dev::disk::record::Kind::Build, owner),
    )
    .unwrap();
    fx.git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    fx.git(&repo, &["add", "a.txt"]);
    fx.git(&repo, &["commit", "-qm", "fixture"]);
    if marked {
        paddock_env::test_fixture::mark(&repo).unwrap();
    }
    dir
}

#[test]
fn a_test_temp_folder_whose_only_repository_is_a_marked_fixture_may_be_removed() {
    let fx = Fixture::new();
    let dir = test_tmp_with_fixture(&fx, "a1", paddock_dev::kept_folders::TEST_TMP_OWNER, true);
    let proof = paddock_dev::safe_remove::check_with(&dir, std::slice::from_ref(&fx.root), Ok(Vec::new()));
    assert!(proof.is_ok(), "{proof:?}");
}

/// Positive controls: the same repository unmarked is kept (it could be anyone's work), and a marked one is honoured only in a test
/// temp folder, never under another owner's folder.
#[test]
fn an_unmarked_repository_or_a_marker_outside_a_test_temp_folder_is_still_kept() {
    let fx = Fixture::new();
    let unmarked = test_tmp_with_fixture(&fx, "b1", paddock_dev::kept_folders::TEST_TMP_OWNER, false);
    let r = paddock_dev::safe_remove::check_with(&unmarked, std::slice::from_ref(&fx.root), Ok(Vec::new()));
    assert!(r.as_ref().is_err_and(|e| e.contains("no remote")), "{r:?}");
    let elsewhere = test_tmp_with_fixture(&fx, "b2", "implementer:probe", true);
    let r = paddock_dev::safe_remove::check_with(&elsewhere, std::slice::from_ref(&fx.root), Ok(Vec::new()));
    assert!(r.as_ref().is_err_and(|e| e.contains("no remote")), "{r:?}");
}

use super::*;
use std::fs::File;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};

const MARK: Markers<'static> = &["node_modules/.package-lock.json"];

fn cache(dir: &Path) -> Cache {
    Cache::with_cap_bytes(dir.join("cache"), u64::MAX)
}

/// A tree with what an install leaves: a marker, a package, a relative link as in `.bin` and a second workspace folder.
fn fake_install(tree: &Path) -> Result<Vec<String>, String> {
    let nm = tree.join("node_modules");
    std::fs::create_dir_all(nm.join(".bin")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(nm.join("pkg")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(tree.join("ui/node_modules/own")).map_err(|e| e.to_string())?;
    std::fs::write(nm.join(".package-lock.json"), "{}").map_err(|e| e.to_string())?;
    std::fs::write(nm.join("pkg/index.js"), "module.exports = 1;").map_err(|e| e.to_string())?;
    std::fs::write(tree.join("ui/node_modules/own/x.js"), "x").map_err(|e| e.to_string())?;
    #[cfg(unix)]
    std::os::unix::fs::symlink("../pkg/index.js", nm.join(".bin/tool")).map_err(|e| e.to_string())?;
    Ok(vec!["node_modules".into(), "ui/node_modules".into()])
}

fn never() -> Result<Vec<String>, String> {
    panic!("a hit must not build")
}

/// The records of `worktree ready` lie in the git folder of the tree.
fn git_repo(tree: &Path) {
    crate::git::Git::new(tree).text(&["init", "-q"]).unwrap();
}

fn trees() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let a = d.path().join("a");
    let b = d.path().join("b");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    (d, a, b)
}

#[test]
fn the_key_follows_the_lockfile_the_node_version_and_the_platform() {
    let k = node_modules_key(b"lock", "v24.1.0", "macos", "aarch64");
    assert_eq!(
        k,
        node_modules_key(b"lock", "v24.1.0", "macos", "aarch64"),
        "the same inputs name the same entry"
    );
    for other in [
        node_modules_key(b"lock2", "v24.1.0", "macos", "aarch64"),
        node_modules_key(b"lock", "v24.2.0", "macos", "aarch64"),
        node_modules_key(b"lock", "v24.1.0", "linux", "aarch64"),
        node_modules_key(b"lock", "v24.1.0", "macos", "x86_64"),
    ] {
        assert_ne!(k, other);
    }
    let u = ui_key("d", "c", &k, "o");
    for other in [
        ui_key("d2", "c", &k, "o"),
        ui_key("d", "c2", &k, "o"),
        ui_key("d", "c", "other-deps", "o"),
        ui_key("d", "c", &k, "o2"),
    ] {
        assert_ne!(u, other);
    }
}

#[test]
fn the_second_tree_gets_a_clone_and_no_install_runs() {
    let (d, a, b) = trees();
    let c = cache(d.path());
    assert_eq!(c.fetch("node-modules-k", MARK, &a, || fake_install(&a)).unwrap(), Fetched::Built);
    // An earlier install here was stopped while it deleted the folder.
    let rest = b.join("node_modules.going");
    std::fs::create_dir_all(rest.join("half")).unwrap();
    assert_eq!(c.fetch("node-modules-k", MARK, &b, never).unwrap(), Fetched::Hit);
    assert!(!rest.try_exists().unwrap());
    assert!(
        paddock_testkit::path::is_file(b.join("node_modules/pkg/index.js"))
            && paddock_testkit::path::is_file(b.join("ui/node_modules/own/x.js"))
    );
    let meta = std::fs::symlink_metadata(b.join("node_modules")).unwrap();
    assert!(
        meta.is_dir() && !meta.file_type().is_symlink(),
        "a clone is a real folder, never a link into the cache"
    );
    #[cfg(unix)]
    {
        let link = std::fs::read_link(b.join("node_modules/.bin/tool")).unwrap();
        assert_eq!(
            link,
            Path::new("../pkg/index.js"),
            "relative links stay relative, so they resolve inside the clone"
        );
        assert_eq!(
            std::fs::read_to_string(b.join("node_modules/.bin/tool")).unwrap(),
            "module.exports = 1;"
        );
    }
}

#[test]
fn a_clone_is_independent_of_the_entry_and_of_other_clones() {
    let (d, a, b) = trees();
    let c = cache(d.path());
    c.fetch("node-modules-k", MARK, &a, || fake_install(&a)).unwrap();
    c.fetch("node-modules-k", MARK, &b, never).unwrap();
    std::fs::write(b.join("node_modules/pkg/index.js"), "changed").unwrap();
    assert_eq!(
        std::fs::read_to_string(a.join("node_modules/pkg/index.js")).unwrap(),
        "module.exports = 1;"
    );
    let third = d.path().join("c");
    std::fs::create_dir_all(&third).unwrap();
    c.fetch("node-modules-k", MARK, &third, never).unwrap();
    assert_eq!(
        std::fs::read_to_string(third.join("node_modules/pkg/index.js")).unwrap(),
        "module.exports = 1;",
        "the entry is untouched"
    );
}

#[test]
fn a_hit_replaces_what_the_tree_already_has() {
    let (d, a, b) = trees();
    let c = cache(d.path());
    c.fetch("node-modules-k", MARK, &a, || fake_install(&a)).unwrap();
    std::fs::create_dir_all(b.join("node_modules/old")).unwrap();
    std::fs::write(b.join("node_modules/old/partial.js"), "partial").unwrap();
    c.fetch("node-modules-k", MARK, &b, never).unwrap();
    assert!(!b.join("node_modules/old").try_exists().unwrap() && paddock_testkit::path::is_file(b.join("node_modules/pkg/index.js")));
}

#[test]
fn a_changed_lockfile_is_a_miss() {
    let (d, a, b) = trees();
    let c = cache(d.path());
    let built = AtomicUsize::new(0);
    for (name, tree) in [("node-modules-one", &a), ("node-modules-two", &b)] {
        let r = c.fetch(name, MARK, tree, || {
            built.fetch_add(1, Ordering::SeqCst);
            fake_install(tree)
        });
        assert_eq!(r.unwrap(), Fetched::Built, "{name}");
    }
    assert_eq!(built.load(Ordering::SeqCst), 2);
}

#[test]
fn concurrent_builders_of_one_key_build_once() {
    let d = tempfile::tempdir().unwrap();
    let c = Arc::new(cache(d.path()));
    let built = Arc::new(AtomicUsize::new(0));
    let start = Arc::new(Barrier::new(6));
    let handles: Vec<_> = (0..6)
        .map(|i| {
            let (c, built, start) = (c.clone(), built.clone(), start.clone());
            let tree = d.path().join(format!("t{i}"));
            std::fs::create_dir_all(&tree).unwrap();
            std::thread::spawn(move || {
                start.wait();
                let r = c
                    .fetch("node-modules-k", MARK, &tree, || {
                        built.fetch_add(1, Ordering::SeqCst);
                        fake_install(&tree)
                    })
                    .unwrap();
                assert!(paddock_testkit::path::is_file(tree.join("node_modules/pkg/index.js")));
                r
            })
        })
        .collect();
    let results: Vec<Fetched> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(built.load(Ordering::SeqCst), 1, "{results:?}");
    assert_eq!(results.iter().filter(|r| **r == Fetched::Hit).count(), 5);
}

#[test]
fn a_damaged_or_partial_entry_is_rebuilt() {
    for damage in [
        "a file is gone",
        "entry.json is gone",
        "the marker is gone",
        "entry.json is garbage",
        "a root is a path out of the entry",
    ] {
        let (d, a, b) = trees();
        let c = cache(d.path());
        c.fetch("node-modules-k", MARK, &a, || fake_install(&a)).unwrap();
        let entry = d.path().join("cache/node-modules-k");
        match damage {
            "a file is gone" => std::fs::remove_file(entry.join("payload/node_modules/pkg/index.js")).unwrap(),
            "entry.json is gone" => std::fs::remove_file(entry.join("entry.json")).unwrap(),
            "the marker is gone" => std::fs::remove_file(entry.join("payload/node_modules/.package-lock.json")).unwrap(),
            "entry.json is garbage" => std::fs::write(entry.join("entry.json"), "{ not json").unwrap(),
            _ => {
                let t = std::fs::read_to_string(entry.join("entry.json"))
                    .unwrap()
                    .replace("\"node_modules\"", "\"../../x\"");
                std::fs::write(entry.join("entry.json"), t).unwrap();
            }
        }
        let built = AtomicUsize::new(0);
        let r = c.fetch("node-modules-k", MARK, &b, || {
            built.fetch_add(1, Ordering::SeqCst);
            fake_install(&b)
        });
        assert_eq!(r.unwrap(), Fetched::Built, "{damage}");
        assert_eq!(built.load(Ordering::SeqCst), 1, "{damage}");
        // The rebuilt entry is sound: the next tree hits.
        let third = d.path().join("c");
        std::fs::create_dir_all(&third).unwrap();
        assert_eq!(c.fetch("node-modules-k", MARK, &third, never).unwrap(), Fetched::Hit, "{damage}");
    }
}

/// A look that failed is not "damaged": the entry stays as it is, the tree gets its build and nothing is stored. The marker, a root and the
/// entry's own file are each a link to itself, which nobody can follow, root included. With the thing back the entry hits again.
#[cfg(unix)]
#[test]
fn an_entry_that_cannot_be_looked_at_stays_and_the_tree_is_built() {
    for hidden in ["payload/node_modules/.package-lock.json", "payload/ui/node_modules", "entry.json"] {
        let (d, a, b) = trees();
        let c = cache(d.path());
        c.fetch("node-modules-k", MARK, &a, || fake_install(&a)).unwrap();
        let entry = d.path().join("cache/node-modules-k");
        let (at, aside) = (entry.join(hidden), d.path().join("aside"));
        std::fs::rename(&at, &aside).unwrap();
        std::os::unix::fs::symlink(&at, &at).unwrap();
        let how = c.fetch("node-modules-k", MARK, &b, || fake_install(&b)).unwrap();
        assert!(entry.join("payload/node_modules/pkg/index.js").try_exists().unwrap(), "{hidden}");
        assert!(at.symlink_metadata().unwrap().is_symlink(), "{hidden}: the entry is as it was");
        assert_eq!(how, Fetched::BuiltOnly, "{hidden}");
        assert!(b.join("node_modules/pkg/index.js").try_exists().unwrap(), "{hidden}");
        assert!(c.try_hit("node-modules-k", MARK, &b).is_err(), "{hidden}");
        std::fs::remove_file(&at).unwrap();
        std::fs::rename(&aside, &at).unwrap();
        let third = d.path().join("c");
        std::fs::create_dir_all(&third).unwrap();
        assert_eq!(c.fetch("node-modules-k", MARK, &third, never).unwrap(), Fetched::Hit, "{hidden}");
    }
}

/// A folder in the entry that cannot be read is not a missing file.
#[cfg(unix)]
#[test]
fn an_entry_whose_files_cannot_be_counted_stays() {
    if !paddock_testkit::file_rights_hold() {
        paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
    }
    let (d, a, b) = trees();
    let c = cache(d.path());
    c.fetch("node-modules-k", MARK, &a, || fake_install(&a)).unwrap();
    let pkg = d.path().join("cache/node-modules-k/payload/node_modules/pkg");
    let shut = paddock_testkit::shut_folder(&pkg, 0o000);
    let how = c.fetch("node-modules-k", MARK, &b, || fake_install(&b));
    drop(shut);
    assert!(pkg.join("index.js").try_exists().unwrap());
    assert_eq!(how.unwrap(), Fetched::BuiltOnly);
}

#[test]
fn a_build_that_leaves_no_marker_is_not_stored_and_leaves_no_staging() {
    let (d, a, _) = trees();
    let c = cache(d.path());
    let r = c.fetch("node-modules-k", MARK, &a, || {
        std::fs::create_dir_all(a.join("node_modules")).unwrap();
        std::fs::write(a.join("node_modules/x"), "x").unwrap();
        Ok(vec!["node_modules".into()])
    });
    assert!(r.unwrap_err().contains("incomplete"));
    assert!(!d.path().join("cache/node-modules-k").try_exists().unwrap());
    let left: Vec<_> = std::fs::read_dir(d.path().join("cache"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert!(left.iter().all(|n| !n.starts_with(".staging-")), "{left:?}");
}

#[test]
fn a_failed_build_stores_nothing() {
    let (d, a, _) = trees();
    let c = cache(d.path());
    assert!(c.fetch("node-modules-k", MARK, &a, || Err("npm ci failed".into())).is_err());
    assert!(!d.path().join("cache/node-modules-k").try_exists().unwrap());
}

fn age(dir: &Path, secs_ago: u64) {
    File::open(dir)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(secs_ago))
        .unwrap();
}

/// An entry of about `kib` KiB.
fn big_entry(c: &Cache, d: &Path, name: &str, kib: usize) {
    let tree = d.join(format!("t-{name}"));
    std::fs::create_dir_all(&tree).unwrap();
    c.fetch(name, MARK, &tree, || {
        fake_install(&tree)?;
        std::fs::write(tree.join("node_modules/big.bin"), vec![7u8; kib * 1024]).map_err(|e| e.to_string())?;
        Ok(vec!["node_modules".into()])
    })
    .unwrap();
}

#[test]
fn eviction_removes_the_least_recently_used_until_the_cap_holds() {
    let d = tempfile::tempdir().unwrap();
    let c = Cache::with_cap_bytes(d.path().join("cache"), 250 * 1024);
    big_entry(&c, d.path(), "node-modules-old", 100);
    big_entry(&c, d.path(), "node-modules-mid", 100);
    age(&d.path().join("cache/node-modules-old"), 3000);
    age(&d.path().join("cache/node-modules-mid"), 2000);
    big_entry(&c, d.path(), "node-modules-new", 100); // 300 KiB in all: over the cap by one entry
    let there = |n: &str| paddock_testkit::path::is_dir(d.path().join("cache").join(n));
    assert!(!there("node-modules-old"), "the least recently used goes");
    assert!(there("node-modules-mid") && there("node-modules-new"));
    // Somebody may have it open and wait for it.
    assert!(d.path().join("cache/node-modules-old.lock").try_exists().unwrap());
}

/// What cannot be deleted still takes up room, so the next entry goes as well, and the fetch that stored its result ends well. Nobody finds
/// the half entry under its name.
#[cfg(unix)]
#[test]
fn eviction_passes_by_an_entry_that_cannot_be_removed() {
    if !paddock_testkit::file_rights_hold() {
        paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
    }
    let d = tempfile::tempdir().unwrap();
    let c = Cache::with_cap_bytes(d.path().join("cache"), 250 * 1024);
    big_entry(&c, d.path(), "node-modules-old", 100);
    big_entry(&c, d.path(), "node-modules-mid", 100);
    let at = |n: &str| d.path().join("cache").join(n);
    age(&at("node-modules-old"), 3000);
    age(&at("node-modules-mid"), 2000);
    let shut = paddock_testkit::shut_folder(&at("node-modules-old").join("payload"), 0o555);
    big_entry(&c, d.path(), "node-modules-new", 100);
    let there = |n: &str| at(n).try_exists().unwrap();
    let (rest, whole) = (there("node-modules-old.going/payload"), there("node-modules-old"));
    if rest {
        // Its rights come back by the path they were taken at.
        std::fs::rename(at("node-modules-old.going"), at("node-modules-old")).unwrap();
    }
    drop(shut);
    assert!(rest && !whole && there("node-modules-new"));
    assert!(!there("node-modules-mid"), "the next one goes instead");
}

#[test]
fn eviction_never_removes_the_entry_just_used_or_one_that_is_locked() {
    let d = tempfile::tempdir().unwrap();
    let c = Cache::with_cap_bytes(d.path().join("cache"), 1); // every entry is over the cap
    big_entry(&c, d.path(), "node-modules-held", 10);
    age(&d.path().join("cache/node-modules-held"), 5000);
    let holder = OpenOptions::new()
        .read(true)
        .write(true)
        .open(d.path().join("cache/node-modules-held.lock"))
        .unwrap();
    let holder = HeldLock::try_lock(holder, Mode::Shared).unwrap().expect("free"); // another run is cloning it out
    big_entry(&c, d.path(), "node-modules-fresh", 10);
    assert!(
        paddock_testkit::path::is_dir(d.path().join("cache/node-modules-fresh")),
        "the entry just built stays though it is over the cap"
    );
    assert!(
        paddock_testkit::path::is_dir(d.path().join("cache/node-modules-held")),
        "a locked entry stays"
    );
    drop(holder);
    // evict reads the lock once by design; the test waits until the dropped handle reads free (lessons.md, "A just-released lock can look held").
    paddock_testkit::lock::await_free("the entry's lock is free once its holder lets go", || {
        paddock_proc::is_held_now(&d.path().join("cache/node-modules-held.lock"))
    });
    c.evict("node-modules-fresh").unwrap();
    assert!(!d.path().join("cache/node-modules-held").try_exists().unwrap(), "once free it goes");
    assert!(paddock_testkit::path::is_dir(d.path().join("cache/node-modules-fresh")));
}

#[test]
fn eviction_takes_what_a_stopped_removal_left_a_day_later() {
    let d = tempfile::tempdir().unwrap();
    let c = cache(d.path());
    big_entry(&c, d.path(), "node-modules-new", 10);
    let [old, young] = ["node-modules-old.going", "node-modules-young.going"].map(|n| d.path().join("cache").join(n));
    std::fs::create_dir_all(old.join("payload")).unwrap();
    std::fs::create_dir_all(young.join("payload")).unwrap();
    age(&old, 25 * 3600);
    c.evict("node-modules-new").unwrap();
    assert!(!old.try_exists().unwrap() && young.try_exists().unwrap());
}

/// Such a rest in a worktree must not look like somebody's work: `./dev worktree drop` would keep the worktree, a landing its slot. Git
/// itself is asked, for every folder that `./dev deps` puts there.
#[test]
fn git_ignores_what_a_stopped_removal_leaves_in_a_worktree() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut roots: Vec<String> = UI_ROOTS.map(String::from).to_vec();
    roots.extend(["node_modules", "ui/node_modules", "apps/dyno/app/node_modules"].map(String::from));
    let rests: Vec<String> = roots
        .iter()
        .map(|r| format!("{}/", crate::safe_remove::going(Path::new(r)).to_string_lossy().replace('\\', "/")))
        .collect();
    let mut asked = vec!["check-ignore", "--no-index"];
    asked.extend(rests.iter().map(String::as_str));
    let said = crate::git::Git::new(&repo).text(&asked).unwrap();
    assert_eq!(said.lines().collect::<Vec<_>>(), rests);
}

#[test]
fn try_hit_never_waits_and_never_builds() {
    let (d, a, b) = trees();
    let c = cache(d.path());
    assert!(!c.try_hit("node-modules-k", MARK, &b).unwrap(), "no entry: no hit");
    c.fetch("node-modules-k", MARK, &a, || fake_install(&a)).unwrap();
    let builder = OpenOptions::new()
        .read(true)
        .write(true)
        .open(d.path().join("cache/node-modules-k.lock"))
        .unwrap();
    let builder = HeldLock::try_lock(builder, Mode::Exclusive).unwrap().expect("free"); // someone holds it exclusively
    assert!(!c.try_hit("node-modules-k", MARK, &b).unwrap());
    assert!(!b.join("node_modules").try_exists().unwrap());
    drop(builder);
    paddock_testkit::lock::await_free("the entry's lock is free once its builder lets go", || {
        paddock_proc::is_held_now(&d.path().join("cache/node-modules-k.lock"))
    });
    assert!(c.try_hit("node-modules-k", MARK, &b).unwrap());
    assert!(paddock_testkit::path::is_file(b.join("node_modules/pkg/index.js")));
}

#[test]
fn a_waiter_gives_up_with_the_cause_and_the_next_step() {
    let (d, a, b) = trees();
    let mut c = Cache::with_cap_bytes(d.path().join("cache"), u64::MAX);
    c.at_most = Some(Duration::ZERO);
    c.fetch("node-modules-k", MARK, &a, || fake_install(&a)).unwrap();
    let builder = OpenOptions::new()
        .read(true)
        .write(true)
        .open(d.path().join("cache/node-modules-k.lock"))
        .unwrap();
    let _builder = HeldLock::try_lock(builder, Mode::Exclusive).unwrap().expect("free");
    let e = c.fetch("node-modules-k", MARK, &b, never).unwrap_err();
    assert!(e.contains("node-modules-k.lock") && e.contains("Next:"), "{e}");
}

#[test]
fn the_cache_declares_its_owner_cap_and_eviction_rule() {
    let (d, a, _) = trees();
    let c = Cache::new(d.path().join("cache"), 7);
    c.fetch("node-modules-k", MARK, &a, || fake_install(&a)).unwrap();
    let owner: Value = serde_json::from_str(&std::fs::read_to_string(d.path().join("cache/owner.json")).unwrap()).unwrap();
    assert_eq!(owner["cap_bytes"], 7u64 << 30);
    assert!(owner["owner"].as_str().unwrap().contains("./dev deps") && owner["eviction"].as_str().unwrap().contains("least recently used"));
}

#[test]
fn workspace_folders_come_from_package_json() {
    let d = tempfile::tempdir().unwrap();
    let r = d.path();
    std::fs::write(r.join("package.json"), r#"{"workspaces": ["ui", "apps/*/app", "gone"]}"#).unwrap();
    for dir in [
        "node_modules",
        "ui/node_modules",
        "apps/one/app/node_modules",
        "apps/two/app",
        "apps/three/app/node_modules",
    ] {
        std::fs::create_dir_all(r.join(dir)).unwrap();
    }
    assert_eq!(
        node_roots(r),
        [
            "apps/one/app/node_modules",
            "apps/three/app/node_modules",
            "node_modules",
            "ui/node_modules"
        ]
    );
}

/// A folder that cannot be looked at stays in the list, so that its copy fails and says why. Without it, the entry would count as whole.
#[cfg(unix)]
#[test]
fn a_workspace_folder_that_cannot_be_looked_at_stays_in_the_list() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("package.json"), r#"{"workspaces": ["ui", "gone"]}"#).unwrap();
    std::fs::create_dir(d.path().join("ui")).unwrap();
    let modules = d.path().join("ui/node_modules");
    std::os::unix::fs::symlink(&modules, &modules).unwrap();
    assert_eq!(node_roots(d.path()), ["ui/node_modules"]);
}

#[test]
fn clone_tree_keeps_links_and_refuses_nothing_it_can_copy() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("src");
    std::fs::create_dir_all(src.join("sub")).unwrap();
    std::fs::write(src.join("sub/f"), "f").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("sub/f", src.join("l")).unwrap();
    let dest = d.path().join("dest");
    clone_tree(d.path(), &src, &dest).unwrap();
    assert_eq!(std::fs::read_to_string(dest.join("sub/f")).unwrap(), "f");
    #[cfg(unix)]
    assert_eq!(std::fs::read_link(dest.join("l")).unwrap(), Path::new("sub/f"));
    assert!(clone_tree(d.path(), &d.path().join("missing"), &d.path().join("dest2")).is_err());
    assert!(!d.path().join("dest2").try_exists().unwrap());
}

/// `deps` started by hand replaces what `worktree ready` made, so what `ready` recorded about it goes first, whatever comes after.
#[test]
fn a_set_up_by_hand_leaves_no_record_of_the_one_that_ready_made() {
    use paddock_testkit::{Actions, StandIn};
    let (d, tree, bin) = trees();
    git_repo(&tree);
    std::fs::write(tree.join("package-lock.json"), "{}").unwrap();
    let state = tree.join(".git/paddock-ready");
    std::fs::create_dir_all(&state).unwrap();
    let (node, ui) = (state.join("node-modules.key"), state.join("ui-dist.key"));
    for stamp in [&node, &ui] {
        std::fs::write(stamp, "key\n").unwrap();
    }
    let env: HashMap<String, String> = [("PATH".to_string(), bin.display().to_string())].into();
    StandIn::new(&bin, "node")
        .stdout("dist\ncss\n")
        .when_args(&["--version"], Actions::new().stdout("v24.0.0\n"))
        .install()
        .unwrap();
    StandIn::new(&bin, "npm").exit(1).install().unwrap();
    let cache = cache(d.path());

    assert!(install(&tree, &cache, &env).unwrap_err().contains("npm ci failed"));
    assert!(!node.try_exists().unwrap() && ui.try_exists().unwrap());
    assert!(build_ui(&tree, &cache, &env).unwrap_err().contains("the ui build failed"));
    assert!(!ui.try_exists().unwrap());

    // A record that can't be removed: nothing is started, so it stays true.
    std::fs::create_dir(&node).unwrap();
    let why = install(&tree, &cache, &env).unwrap_err();
    assert!(why.contains("not started") && why.contains("node-modules"), "{why}");
}

/// A ui build for other sources that ended half way has replaced what the last good one left, so the old sources need a build too.
#[test]
fn a_ui_build_that_did_not_end_well_leaves_no_stamp_of_the_one_before() {
    use paddock_testkit::{Actions, StandIn};
    let (d, tree, bin) = trees();
    for (rel, text) in [
        ("package-lock.json", "{}"),
        ("ui/dist/.source-hash", "dist1"),
        ("ui/projects/paddock-ui/css/.source-hash", "css1"),
        ("ui/projects/paddock-ui/css/tokens.css", ""),
    ] {
        let file = tree.join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    git_repo(&tree);
    let env: HashMap<String, String> = [("PATH".to_string(), bin.display().to_string())].into();
    let sources = |hashes: &str| {
        StandIn::new(&bin, "node")
            .stdout(hashes)
            .when_args(&["--version"], Actions::new().stdout("v24.0.0\n"))
            .install()
            .unwrap();
    };
    StandIn::new(&bin, "npm").exit(1).install().unwrap();
    let cache = cache(d.path());
    sources("dist1\ncss1\n");
    assert_eq!(build_ui(&tree, &cache, &env).unwrap().0, Fetched::Hit, "control");
    sources("dist2\ncss2\n");
    assert!(build_ui(&tree, &cache, &env).unwrap_err().contains("the ui build failed"));
    sources("dist1\ncss1\n");
    assert!(build_ui(&tree, &cache, &env).unwrap_err().contains("the ui build failed"));
}

/// `cp` copies in any order, so what it leaves when it is stopped may hold every file but one.
#[test]
fn a_copy_of_the_ui_that_stopped_half_way_is_not_taken_for_a_build() {
    use paddock_testkit::{Actions, StandIn};
    let (d, a, b) = trees();
    let bin = d.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    for tree in [&a, &b] {
        std::fs::write(tree.join("package-lock.json"), "{}").unwrap();
        git_repo(tree);
    }
    let env: HashMap<String, String> = [("PATH".to_string(), bin.display().to_string())].into();
    StandIn::new(&bin, "node")
        .stdout("dist1\ncss1\n")
        .when_args(&["--version"], Actions::new().stdout("v24.0.0\n"))
        .install()
        .unwrap();
    let files = [
        ("ui/dist/paddock-ui/package.json", "{}"),
        ("ui/dist/paddock-ui/index.js", "x"),
        ("ui/dist/.source-hash", "dist1"),
        ("ui/projects/paddock-ui/css/tokens.css", ""),
        ("ui/projects/paddock-ui/css/.source-hash", "css1"),
    ];
    let mut npm = StandIn::new(&bin, "npm");
    for (rel, text) in files {
        std::fs::create_dir_all(a.join(rel).parent().unwrap()).unwrap();
        npm = npm.writes(&a.join(rel), text);
    }
    npm.install().unwrap();
    let cache = cache(d.path());
    let (how, name) = build_ui(&a, &cache, &env).unwrap();
    assert_eq!(how, Fetched::Built);
    StandIn::new(&bin, "npm").exit(1).install().unwrap();
    assert_eq!(
        build_ui(&a, &cache, &env).unwrap().0,
        Fetched::Hit,
        "the stamps of the build are back"
    );

    let payload = d.path().join("cache").join(name).join("payload/ui");
    clone_tree(&b, &payload, &b.join("ui")).unwrap();
    let lost = b.join("ui/dist/paddock-ui/index.js");
    std::fs::remove_file(&lost).unwrap();
    assert_eq!(build_ui(&b, &cache, &env).unwrap().0, Fetched::Hit);
    assert!(lost.try_exists().unwrap(), "the copy was made again");
    assert!(stamp_is(&b, UI_STAMPS[0], "dist1") && stamp_is(&b, UI_STAMPS[1], "css1"));
}

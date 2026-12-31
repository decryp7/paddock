//! [`template`] and [`copy_tree`]: a git fixture built once per machine and copied per test (ER-20, rule 85, rule 102).
//!
//! A test that needs a git repository (an origin with a few commits, a landed train, a worktree) used to build it itself, and the
//! dozens of `git` starts of a fixture (about 45 ms each on the Windows runner) were paid by every test. nextest runs each test in
//! its own process, so a per-binary `OnceLock` shares nothing. A template is built once per machine and recipe in a folder under
//! the kit's temp folder, and each test copies it with [`copy_tree`], which starts no process.
//!
//! - **Owner:** this module; the tests of the crate that names a template are its users, and none of them writes into one.
//! - **Where:** `<temp>/paddock-git-fixture-templates/<shard>/<name>-<hash of recipe>`, in the temp folder the kit captured
//!   ([`crate::ambient::Ambient::temp_dir`]), never the user's folders. The shard is the build folder of the running test binary
//!   ([`shard_of`], user decision 695): the tests of one build share their templates, and a checkout with another recipe or inputs
//!   (another worktree, another CI job on the machine) never evicts a template this build's tests are copying.
//! - **Size limit:** [`MAX_TEMPLATE_BYTES`] per template; a builder that makes more panics, so a fixture that grows into a data set
//!   is noticed.
//! - **Mark:** every working repository of a template carries `paddock_env::test_fixture::MARKER`, so `./dev worktree clean` frees the
//!   worktree's test temp folder that holds it (no remote and commits of its own read as unpushed work otherwise).
//! - **Removal:** plain `std::fs::remove_dir_all` of the kit's own temp templates, as `private_temp` does; the `safe_remove` of paddock-dev needs an owner record and is not reachable from a crate (accepted, user).
//! - **Several tests that need it at once:** one builds, the others wait. The builder holds the lock of the template's name (`<name>.lock`
//!   beside the templates, an empty file that stays: a lock file that is removed while others wait for it locks nothing). The system frees
//!   it however the builder ends, and the next one builds. A wait is no judgement of the builder's speed ([`LONGEST_WAIT`]); it names the
//!   template and the lock, and says so when it takes longer than a minute.
//! - **A builder that dies halfway:** it builds in a `building-*` folder of its own, and one rename makes the folder with its ready marker
//!   the template. Nothing is ever built, or deleted, under a template's own name.
//! - **Eviction:** building a template removes every template of the same name and another hash (the recipe changed), and every
//!   half-built `building-*` folder an interrupted builder left behind that is older than [`STALE_BUILDING`]; the OS clears the temp
//!   folder as it does for any other.

use crate::ambient::ambient;
use crate::path::{is_dir, is_file};
use crate::wait::poll_for;
use paddock_env::held_lock::{Attempt, HeldLock, Mode};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The folder under the temp folder that holds every template.
pub const ROOT_NAME: &str = "paddock-git-fixture-templates";

/// The most bytes a template may hold; a bigger one is a data set, not a fixture.
pub const MAX_TEMPLATE_BYTES: u64 = 4 * 1024 * 1024;

/// How old a half-built `building-*` folder must be before a later builder removes it (an interrupted builder left it).
pub const STALE_BUILDING: Duration = Duration::from_secs(60 * 60);

/// The settings every fixture repository carries, so its files check out with LF on every OS whatever the machine's git says (ER-61:
/// the Windows runner's git converts to CRLF by default, and a template's `checkout` wrote `a\r\n` where the test wanted `a\n`, run
/// 9143). And no git tidies up in it in the background: such a git took folders of a template away while a test copied it (run 13108,
/// docs/lessons.md, 2026-12-29). Every git of a test hears that from the root `.cargo/config.toml` already, but not the one that receives a
/// local push. Appended to a repository's own config file: it outranks the global and system ones, and no process starts.
pub const REPO_CONFIG: &str =
    "[core]\n\tautocrlf = false\n\teol = lf\n[maintenance]\n\tauto = false\n[gc]\n\tauto = 0\n";

/// The longest a test waits for the one that builds its template: just under the 15 minutes after which nextest ends a test that hangs
/// (`slow-timeout`, conformance C114). The system frees the lock of a builder that is gone and nextest ends one that hangs, so a wait needs
/// no opinion of its own about how long a build may take; it only has to end with its own message before nextest ends it without one.
/// Nobody looks into the builder's folder for progress: on Windows a folder that somebody reads can't be renamed into place.
const LONGEST_WAIT: Duration = Duration::from_secs(14 * 60);

/// From when on a wait is worth a line in the log.
const LONG_WAIT: Duration = Duration::from_secs(60);

const READY: &str = ".ready";
const BUILDING: &str = "building-";

/// A fixture repository built once per machine and recipe, not once per test.
///
/// `recipe` is the text of the source that builds it (`include_str!` of the test file), so any change to the recipe is a new template.
/// `build` gets a scratch folder to fill and the final folder the template will have (for an absolute path it must record); the
/// scratch folder is renamed into place. Whoever asks meanwhile waits for it. Callers copy the returned folder with
/// [`copy_tree`] and never write into it. See the module for the owner, the size limit and the eviction rule.
///
/// # Panics
/// When the folder cannot be made or renamed, or the template is bigger than [`MAX_TEMPLATE_BYTES`] (the test cannot run).
#[allow(clippy::expect_used)]
pub fn template(name: &str, recipe: &str, build: fn(&Path, &Path)) -> PathBuf {
    template_in(&shard_root(), name, recipe, build)
}

/// The template folder of this build's tests: `<temp>/paddock-git-fixture-templates/<shard>` (see the module).
fn shard_root() -> PathBuf {
    ambient()
        .temp_dir
        .join(ROOT_NAME)
        .join(shard_of(std::env::current_exe().ok().as_deref()))
}

/// The shard of a test binary at `exe`: a hash of its build folder (`<target>/<profile>`, the parent of `deps`), so two checkouts,
/// two worktrees or two CI jobs never share one; `unknown` when the binary's path cannot be read.
pub fn shard_of(exe: Option<&Path>) -> String {
    let Some(build) = exe.and_then(Path::parent).map(|d| {
        if d.ends_with("deps") {
            d.parent().unwrap_or(d)
        } else {
            d
        }
    }) else {
        return "unknown".to_string();
    };
    let mut h = std::collections::hash_map::DefaultHasher::new();
    build.hash(&mut h);
    format!("{:016x}", h.finish())
}

/// [`template`] for a builder that puts text from outside `recipe` into the repository: a file read at run time (docs/rules.md), a
/// constant of another file, a parameter. The key covers `recipe` and the content of every one of `inputs`, so a changed input is a new
/// template, never the old copy (the stale `docs/rules.md` of `append_merge`'s template made a ready-check red in four trains). A builder
/// that uses such text and passes it nowhere here is the mistake this exists for: pass it. `build` is a plain function pointer, so a
/// closure that captures a value does not compile: outside content reaches the builder only as `inputs` (its third argument). Not
/// covered: a builder that reads a file by itself at run time, or calls a function that does.
///
/// Doctests are off in this repository, so the refusal is shown as text; the compiler is the control (a capturing closure fails with
/// "expected fn pointer, found closure"):
///
/// ```text
/// let text = String::from("outside");
/// paddock_testkit::git_fixture::template_with("x", "r", &[], |dir, _, _| {
///     std::fs::write(dir.join("f"), &text).unwrap(); // captures `text`
/// });
/// ```
///
/// # Panics
/// As [`template`].
#[allow(clippy::expect_used)]
pub fn template_with(
    name: &str,
    recipe: &str,
    inputs: &[&str],
    build: fn(&Path, &Path, &[&str]),
) -> PathBuf {
    template_in_with(&shard_root(), name, recipe, inputs, build)
}

/// [`template`] under `root` (the kit's own tests give it a folder of their own).
///
/// # Panics
/// As [`template`].
#[allow(clippy::expect_used)]
pub fn template_in(root: &Path, name: &str, recipe: &str, build: fn(&Path, &Path)) -> PathBuf {
    keyed(root, name, recipe, &[], |scratch, ready| {
        build(scratch, ready)
    })
}

/// [`template_with`] under `root`.
///
/// # Panics
/// As [`template`].
#[allow(clippy::expect_used)]
pub fn template_in_with(
    root: &Path,
    name: &str,
    recipe: &str,
    inputs: &[&str],
    build: fn(&Path, &Path, &[&str]),
) -> PathBuf {
    keyed(root, name, recipe, inputs, |scratch, ready| {
        build(scratch, ready, inputs)
    })
}

/// The folder name of a template: its name and a hash of everything it is made of, the settings the kit itself writes into it
/// (`config`, [`REPO_CONFIG`]) included.
fn dir_name(name: &str, recipe: &str, inputs: &[&str], config: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    config.hash(&mut h);
    recipe.hash(&mut h);
    // Each input's length first, so ["ab", "c"] and ["a", "bc"] are two keys.
    for input in inputs {
        input.len().hash(&mut h);
        input.hash(&mut h);
    }
    format!("{name}-{:016x}", h.finish())
}

/// Renames the built folder to the template's name. A file there is refused before the rename, on every system alike: Unix refuses it
/// (`rename(2)`: ENOTDIR), but Windows replaces it (`std::fs::rename` is `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING`, which fails only
/// for an existing folder; run 11105), and the kit never made that file. A folder with something in it is refused by every system.
fn put_in_place(built: &Path, ready: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(ready).is_ok_and(|there| !there.is_dir()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "something that is no folder is in its place",
        ));
    }
    std::fs::rename(built, ready)
}

/// The right to build a template of `name`: `None` when `ready` is one by now, because whoever held the lock before built it.
fn turn_to_build(root: &Path, name: &str, ready: &Path, guard: Duration) -> Option<HeldLock> {
    let path = root.join(format!("{name}.lock"));
    let open = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path);
    let refused = |e: std::io::Error| -> ! { panic!("cannot lock {}: {e}", path.display()) };
    let mut free = Some(open.unwrap_or_else(|e| refused(e)));
    let began = Instant::now();
    let mut said = false;
    let held = poll_for(guard, || {
        match HeldLock::attempt(free.take()?, Mode::Exclusive) {
            Ok(Attempt::Held(held)) => Some(held),
            Ok(Attempt::Busy(file)) => {
                free = Some(file);
                if !said && began.elapsed() >= LONG_WAIT {
                    said = true;
                    eprintln!(
                        "git fixture: waiting for over {LONG_WAIT:?} until another test has built the template {name} ({})",
                        path.display()
                    );
                }
                None
            }
            Err(e) => refused(e),
        }
    })
    .unwrap_or_else(|| {
        panic!(
            "waited {guard:?} for another test to build the template {name}, which holds {}: it hangs, or the machine stands still. If a \
             build failed before, the test that made it says why",
            path.display()
        )
    });
    (!is_file(ready.join(READY))).then_some(held)
}

fn keyed(
    root: &Path,
    name: &str,
    recipe: &str,
    inputs: &[&str],
    build: impl FnOnce(&Path, &Path),
) -> PathBuf {
    let dir_name = dir_name(name, recipe, inputs, REPO_CONFIG);
    let ready = root.join(&dir_name);
    if is_file(ready.join(READY)) {
        // A template built before the mark existed gets it now (only a missing mark is written).
        mark_fixtures(&ready);
        return ready;
    }
    std::fs::create_dir_all(root).expect("cannot make the template folder");
    let Some(_held) = turn_to_build(root, name, &ready, LONGEST_WAIT) else {
        return ready;
    };
    let scratch = tempfile::Builder::new()
        .prefix(BUILDING)
        .tempdir_in(root)
        .expect("cannot make the scratch folder of a template");
    build(scratch.path(), &ready);
    // Every repository the builder made checks out with LF in each test's copy too (a builder calls [`lf_only`] right after its
    // `git init`, before its first checkout).
    // per-item: a config file append, not a process start
    for repo in repositories(scratch.path()) {
        lf_only(&repo);
    }
    mark_fixtures(scratch.path());
    let size = tree_bytes(scratch.path());
    assert!(
        size <= MAX_TEMPLATE_BYTES,
        "the template {name} holds {size} bytes, over the {MAX_TEMPLATE_BYTES} a fixture may have: build a smaller repository"
    );
    std::fs::write(scratch.path().join(READY), "").expect("cannot mark the template ready");
    evict(root, name, &dir_name);
    let built = scratch.keep();
    if let Err(e) = put_in_place(&built, &ready) {
        let _ = std::fs::remove_dir_all(&built);
        panic!(
            "the template {name} was built but could not be renamed to {}: {e}; run the test again, and if it stays, look at what \
             is there, or which program holds the folder open",
            ready.display()
        );
    }
    ready
}

/// Marks every working repository under `dir` as the kit's fixture (`paddock_env::test_fixture`), where the mark is missing, so the
/// worktree's test temp folder holding it is freed with the worktree. A bare repository has no `.git` folder and is not one that
/// safe-remove looks at.
///
/// # Panics
/// When a mark cannot be written (the template could not be freed later).
#[allow(clippy::expect_used)]
fn mark_fixtures(dir: &Path) {
    // per-item: a file write, not a process start
    for repo in repositories(dir) {
        if is_dir(repo.join(".git")) && !paddock_env::test_fixture::is_marked(&repo) {
            paddock_env::test_fixture::mark(&repo).expect("cannot mark the fixture repository");
        }
    }
}

/// Makes the repository at `repo` (a working tree with `.git`, or a bare repository) check its files out with LF and never tidy up in the
/// background: appends [`REPO_CONFIG`] to its config file once. A builder calls it right after `git init`, before anything is checked out.
///
/// # Panics
/// When `repo` has no config file (not a repository) or it cannot be written (the fixture cannot be built).
#[allow(clippy::expect_used)]
pub fn lf_only(repo: &Path) {
    let config = [repo.join(".git").join("config"), repo.join("config")]
        .into_iter()
        .find(|c| is_file(c))
        .unwrap_or_else(|| {
            panic!(
                "{} is no git repository: no .git/config or config",
                repo.display()
            )
        });
    let text = std::fs::read_to_string(&config).expect("cannot read a fixture repository's config");
    if !text.contains(REPO_CONFIG) {
        let sep = if text.is_empty() || text.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        std::fs::write(&config, format!("{text}{sep}{REPO_CONFIG}"))
            .expect("cannot write a fixture repository's config");
    }
}

/// The repositories below `dir`: working trees (a `.git` folder) and bare repositories (`HEAD`, `config` and `objects`).
fn repositories(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let bare =
        is_file(dir.join("HEAD")) && is_file(dir.join("config")) && is_dir(dir.join("objects"));
    if is_dir(dir.join(".git")) || bare {
        out.push(dir.to_path_buf());
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    // per-item: a folder read, not a process start
    for e in entries.flatten() {
        if e.file_type().is_ok_and(|t| t.is_dir()) && e.file_name() != ".git" && !bare {
            out.extend(repositories(&e.path()));
        }
    }
    out
}

/// Removes the templates of `name` with another hash than `keep`, and the stale half-built folders.
fn evict(root: &Path, name: &str, keep: &str) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for old in entries.flatten() {
        let n = old.file_name().to_string_lossy().into_owned();
        let stale_build = n.starts_with(BUILDING)
            && old
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > STALE_BUILDING);
        if stale_build {
            let _ = std::fs::remove_dir_all(old.path());
        } else if is_template_of(&n, name) && n != keep {
            // Renamed first, deleted after: a process that dies between the two leaves a `building-*` folder, never a half-deleted
            // template with its ready marker. A rename the system refuses (Windows: a file in it is open) leaves the template whole.
            let Ok(gone) = tempfile::Builder::new().prefix(BUILDING).tempdir_in(root) else {
                continue;
            };
            let _ = std::fs::rename(old.path(), gone.path().join("evicted"));
        }
    }
}

/// Whether the folder `n` is a template of `name`: `<name>-<16 hex digits>` exactly. A bare prefix test took `top-control-<hash>`
/// for a template of `top` and removed it while another test copied it (trials 10775 and 10815).
fn is_template_of(n: &str, name: &str) -> bool {
    n.strip_prefix(name)
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The bytes of the files below `dir`.
fn tree_bytes(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    // per-item: a file stat, not a process start
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => tree_bytes(&e.path()),
            _ => e.metadata().map_or(0, |m| m.len()),
        })
        .sum()
}

/// Copies a folder tree: a fixture's private copy of its template, with no git start. The template's own ready marker is not copied.
///
/// # Panics
/// When a folder cannot be made or a file cannot be copied (the test cannot run).
#[allow(clippy::expect_used)]
pub fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("cannot make the folder of the copy");
    // per-item: a file copy, not a process start
    for e in std::fs::read_dir(from).expect("cannot read the template") {
        let e = e.expect("cannot read a template entry");
        if e.file_name() == READY {
            continue;
        }
        let target = to.join(e.file_name());
        if e.file_type()
            .expect("cannot stat a template entry")
            .is_dir()
        {
            copy_tree(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), &target).expect("cannot copy a template file");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ER-61: every repository of a template, a working tree and a bare one, checks out with LF; read back through git's own parser.
    #[test]
    fn every_repository_of_a_template_has_autocrlf_off_and_eol_lf() {
        let root = crate::tempdir();
        let t = template_in(root.path(), "lf", "recipe", |s, _| {
            for (dir, bare) in [("work", false), ("origin.git", true)] {
                let mut c = crate::TestCommand::new("git");
                c.args(["init", "-q"]);
                if bare {
                    c.arg("--bare");
                }
                assert!(c.arg(s.join(dir)).status().expect("git init").success());
            }
        });
        for (dir, config) in [("work", ".git/config"), ("origin.git", "config")] {
            for (key, want) in [("core.autocrlf", "false"), ("core.eol", "lf")] {
                let out = crate::TestCommand::new("git")
                    .args(["config", "--file"])
                    .arg(t.join(dir).join(config))
                    .args(["--get", key])
                    .output()
                    .expect("git config");
                assert_eq!(
                    String::from_utf8_lossy(&out.stdout).trim(),
                    want,
                    "{dir} {key}"
                );
            }
        }
    }

    /// Every working repository of a template carries the fixture mark (`paddock_env::test_fixture`), so `./dev worktree clean`
    /// frees the worktree's test temp folder that holds it, and so does each test's copy. Landings kept those folders with "N commits
    /// that are on no remote" (ab77ced8, 39cf86be, 2026-12-18).
    #[test]
    fn every_working_repository_of_a_template_and_of_its_copy_is_marked_as_a_fixture() {
        let root = crate::tempdir();
        let t = template_in(root.path(), "mark", "recipe", |s, _| {
            for dir in ["work", "nested/clone"] {
                std::fs::create_dir_all(s.join(dir)).unwrap();
                let mut c = crate::TestCommand::new("git");
                assert!(
                    c.args(["init", "-q"])
                        .arg(s.join(dir))
                        .status()
                        .expect("git init")
                        .success()
                );
            }
        });
        for dir in ["work", "nested/clone"] {
            assert!(
                paddock_env::test_fixture::is_marked(&t.join(dir)),
                "{dir} is not marked"
            );
        }
        // A template built before the mark existed is marked when it is next reused.
        std::fs::remove_file(t.join("work/.git").join(paddock_env::test_fixture::MARKER)).unwrap();
        let again = template_in(root.path(), "mark", "recipe", |_, _| {
            unreachable!("reused, not built")
        });
        assert!(
            paddock_env::test_fixture::is_marked(&again.join("work")),
            "a reused template is marked"
        );
        let copy = crate::tempdir();
        copy_tree(&t, copy.path());
        assert!(
            paddock_env::test_fixture::is_marked(&copy.path().join("work")),
            "the copy keeps the mark"
        );
    }

    /// An input the recipe does not show: the old copy is reused with `template` (the bug), a changed input is a new template with
    /// `template_with`, and the same input reuses its template.
    #[test]
    fn a_changed_input_is_a_new_template_and_the_same_input_reuses_it() {
        let root = crate::tempdir();
        let read = |t: &Path| std::fs::read_to_string(t.join("f")).expect("read");
        // The control: text that is outside the key (here a different builder, as a file read at run time would be) gives the
        // first template back.
        let old = template_in(root.path(), "stale", "recipe", |s, _| {
            std::fs::write(s.join("f"), "old").expect("write")
        });
        let reused = template_in(root.path(), "stale", "recipe", |s, _| {
            std::fs::write(s.join("f"), "new").expect("write")
        });
        assert_eq!((read(&reused), reused == old), ("old".to_string(), true));
        // With the text as an input the key changes.
        let write =
            |s: &Path, _: &Path, i: &[&str]| std::fs::write(s.join("f"), i[0]).expect("write");
        let a = template_in_with(root.path(), "keyed", "recipe", &["old"], write);
        let b = template_in_with(root.path(), "keyed", "recipe", &["new"], write);
        assert_ne!(a, b);
        assert_eq!(read(&b), "new");
        let again = template_in_with(root.path(), "keyed", "recipe", &["new"], |_, _, _| {
            panic!("rebuilt")
        });
        assert_eq!(again, b);
        // Splits of the same bytes are different inputs.
        let ab = template_in_with(root.path(), "split", "r", &["ab", "c"], write);
        let a_bc = template_in_with(root.path(), "split", "r", &["a", "bc"], write);
        assert_ne!(ab, a_bc);
    }

    #[test]
    fn lf_only_writes_the_settings_once() {
        let dir = crate::tempdir();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join(".git/config"), "[core]\n\tbare = false").unwrap();
        lf_only(dir.path());
        lf_only(dir.path());
        let text = std::fs::read_to_string(dir.path().join(".git/config")).unwrap();
        assert_eq!(text.matches("autocrlf = false").count(), 1, "{text}");
        assert!(text.starts_with("[core]\n\tbare = false\n[core]"), "{text}");
    }

    #[test]
    fn a_template_is_built_once_and_a_second_call_reuses_it() {
        let root = crate::tempdir();
        let a = template_in(root.path(), "t", "recipe", |scratch, _| {
            std::fs::write(scratch.join("f.txt"), "x").unwrap();
        });
        let b = template_in(root.path(), "t", "recipe", |_, _| panic!("built twice"));
        assert_eq!(a, b);
        assert!(crate::path::is_file(a.join("f.txt")) && crate::path::is_file(a.join(READY)));
    }

    #[test]
    fn a_changed_recipe_is_a_new_template_and_the_old_one_of_the_name_is_evicted() {
        let root = crate::tempdir();
        let one = template_in(root.path(), "t", "v1", |s, _| {
            std::fs::write(s.join("a"), "1").unwrap()
        });
        let other = template_in(root.path(), "other", "v1", |s, _| {
            std::fs::write(s.join("a"), "1").unwrap()
        });
        let two = template_in(root.path(), "t", "v2", |s, _| {
            std::fs::write(s.join("a"), "2").unwrap()
        });
        assert_ne!(one, two);
        assert!(
            !one.try_exists().unwrap(),
            "the template of the old recipe stays"
        );
        assert!(
            crate::path::is_dir(&two) && crate::path::is_dir(&other),
            "a template of another name must be kept"
        );
    }

    /// Regression (trials 10775 and 10815, `append_merge::control_without_the_driver_...`): building `append-merge-top` evicted
    /// `append-merge-top-control-<hash>`, whose name starts with `append-merge-top-`, while another test process copied it ("cannot
    /// read the template", "cannot copy a template file: NotFound"). A template of a name whose own name extends it is not of it.
    #[test]
    fn a_template_whose_name_extends_another_name_is_not_evicted_by_it() {
        let root = crate::tempdir();
        let control = template_in(root.path(), "t-control", "v1", |s, _| {
            std::fs::write(s.join("a"), "1").unwrap()
        });
        let _t = template_in(root.path(), "t", "v1", |s, _| {
            std::fs::write(s.join("a"), "1").unwrap()
        });
        assert!(
            crate::path::is_file(control.join(READY)),
            "building t evicted t-control's template"
        );
    }

    /// User decision 695: two builds (worktrees, CI jobs on one machine) keep their templates apart, so one's eviction never
    /// removes a template the other's tests are copying; the test binaries of one build share theirs.
    #[test]
    fn each_build_folder_has_its_own_template_shard() {
        let a = crate::path::abs(["w", "a", "target", "debug", "deps", "it-1"]);
        let a2 = crate::path::abs(["w", "a", "target", "debug", "deps", "paddock_dev-2"]);
        let b = crate::path::abs(["w", "b", "target", "debug", "deps", "it-1"]);
        assert_eq!(shard_of(Some(&a)), shard_of(Some(&a2)));
        assert_ne!(shard_of(Some(&a)), shard_of(Some(&b)));
        assert_eq!(shard_of(None), "unknown");
    }

    #[test]
    fn the_builder_is_given_the_final_folder_and_the_scratch_folder_is_gone_after() {
        let root = crate::tempdir();
        let ready = template_in(root.path(), "t", "r", |scratch, ready| {
            assert_ne!(scratch, ready);
            std::fs::write(scratch.join("final"), ready.to_string_lossy().as_bytes()).unwrap();
        });
        assert_eq!(
            std::fs::read_to_string(ready.join("final")).unwrap(),
            ready.to_string_lossy()
        );
        assert_eq!(left_in(root.path()), [ready], "only the template is left");
    }

    #[test]
    #[should_panic(expected = "a fixture may have")]
    fn a_template_over_the_size_limit_is_refused() {
        let root = crate::tempdir();
        let _ = template_in(root.path(), "big", "r", |s, _| {
            std::fs::write(
                s.join("big"),
                vec![0u8; usize::try_from(MAX_TEMPLATE_BYTES).unwrap() + 1],
            )
            .unwrap();
        });
    }

    /// The marker that says a template is ready is the template's own: a copy that held it would show an untracked `.ready` to a test
    /// whose repository is the copy's root (`git add -A` committed it, a status was dirty). Red before: the copy had the marker.
    #[test]
    fn a_copy_of_a_template_has_no_ready_marker() {
        let root = crate::tempdir();
        let t = template_in(root.path(), "marker", "recipe", |b, _| {
            std::fs::write(b.join("f.txt"), "x").unwrap()
        });
        assert!(
            crate::path::is_file(t.join(READY)),
            "the template itself carries the marker"
        );
        let dst = crate::tempdir();
        copy_tree(&t, dst.path());
        assert!(crate::path::is_file(dst.path().join("f.txt")));
        assert!(
            !dst.path().join(READY).try_exists().unwrap(),
            "the copy is the repository's files only"
        );
    }

    /// The files in the template folder but the locks.
    fn left_in(root: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(root)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_none_or(|x| x != "lock"))
            .collect()
    }

    /// Tests that start together all find no template: one builds it, the others wait and get the same one. Before, each built its own, and
    /// all but one were thrown away (`merged_intake`: about 17 side by side on the Windows runner, 270 s each; job 100347). (Threads stand for
    /// the processes: the module keeps no state in the process, and each call opens the lock file for itself.)
    #[test]
    fn of_tests_that_start_together_one_builds_and_the_others_wait() {
        static BUILT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = crate::tempdir();
        let start = std::sync::Barrier::new(8);
        let got: Vec<(PathBuf, usize)> = std::thread::scope(|s| {
            let all: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        start.wait();
                        let t = template_in(root.path(), "race", "r", |b, _| {
                            BUILT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            for i in 0..50 {
                                std::fs::write(b.join(format!("f{i}")), "x").unwrap();
                            }
                        });
                        let copy = crate::tempdir();
                        copy_tree(&t, copy.path());
                        let files = std::fs::read_dir(copy.path()).unwrap().count();
                        (t, files)
                    })
                })
                .collect();
            all.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for (t, files) in &got {
            assert_eq!((t, *files), (&got[0].0, 50));
        }
        assert_eq!(left_in(root.path()), [got[0].0.clone()]);
        assert_eq!(
            BUILT.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "built once"
        );
    }

    /// Whoever waits longer than the guard says for what, and which file to look at.
    #[test]
    fn a_wait_for_a_builder_that_hangs_names_the_template_and_the_lock() {
        let root = crate::tempdir();
        let _held = turn_to_build(root.path(), "slow", Path::new("none"), Duration::ZERO).unwrap();
        let failed = std::panic::catch_unwind(|| {
            turn_to_build(root.path(), "slow", Path::new("none"), Duration::ZERO)
        })
        .unwrap_err();
        let text = failed.downcast_ref::<String>().unwrap();
        for part in ["the template slow", "slow.lock", "says why"] {
            assert!(text.contains(part), "{text}");
        }
    }

    /// The system frees the lock of a builder whose process ends in the middle: nothing of it stops the next one.
    #[test]
    fn a_builder_whose_process_ends_halfway_does_not_hold_up_the_next_one() {
        const ROOT: &str = "PADDOCK_TESTKIT_TEMPLATE_BUILDER_THAT_ENDS";
        if let Some(root) = std::env::var_os(ROOT) {
            template_in(Path::new(&root), "ends", "r", |b, _| {
                std::fs::write(b.join("a"), "half").unwrap();
                // No destructor runs, as when a process is killed.
                std::process::exit(43);
            });
        }
        let root = crate::tempdir();
        let ended = crate::TestCommand::new(std::env::current_exe().unwrap())
            .args(["--exact", "git_fixture::tests::a_builder_whose_process_ends_halfway_does_not_hold_up_the_next_one"])
            .env(ROOT, root.path())
            .output()
            .unwrap();
        assert_eq!(ended.status.code(), Some(43), "{ended:?}");
        let t = template_in(root.path(), "ends", "r", |b, _| {
            std::fs::write(b.join("a"), "whole").unwrap();
        });
        assert_eq!(std::fs::read_to_string(t.join("a")).unwrap(), "whole");
    }

    /// A builder that died halfway left a folder of its own: the next one builds a whole template beside it.
    #[test]
    fn a_builder_that_died_halfway_does_not_spoil_the_next_one() {
        let root = crate::tempdir();
        let died = std::panic::catch_unwind(|| {
            template_in(root.path(), "dead", "r", |b, _| {
                std::fs::write(b.join("a"), "half").unwrap();
                // A killed process runs no destructor: its folder stays.
                let left = b.parent().unwrap().join("building-left");
                std::fs::create_dir(&left).unwrap();
                std::fs::copy(b.join("a"), left.join("a")).unwrap();
                panic!("the builder dies");
            })
        });
        assert!(died.is_err());
        let t = template_in(root.path(), "dead", "r", |b, _| {
            for f in ["a", "b"] {
                std::fs::write(b.join(f), "whole").unwrap();
            }
        });
        assert_eq!(std::fs::read_to_string(t.join("a")).unwrap(), "whole");
        assert!(crate::path::is_file(t.join("b")) && crate::path::is_file(t.join(READY)));
        assert!(
            crate::path::is_dir(root.path().join("building-left")),
            "it may be a running builder's"
        );
    }

    /// The settings the kit writes into every repository are part of the key: with other settings the old template is not reused.
    #[test]
    fn the_kits_own_settings_are_part_of_the_key() {
        let root = crate::tempdir();
        let t = template_in(root.path(), "kit", "r", |_, _| {});
        let name = t.file_name().unwrap().to_str().unwrap();
        assert_eq!(name, dir_name("kit", "r", &[], REPO_CONFIG));
        assert_ne!(name, dir_name("kit", "r", &[], "[core]\n\teol = crlf\n"));
    }

    /// A template that could not be put in place is named with the system's reason, not handed out as a folder that is not there.
    #[test]
    fn a_template_that_cannot_be_put_in_place_says_why() {
        let root = crate::tempdir();
        let failed = std::panic::catch_unwind(|| {
            template_in(root.path(), "blocked", "r", |b, ready| {
                std::fs::write(b.join("a"), "1").unwrap();
                // A file where the template belongs: Windows would replace it (run 11105), so the kit refuses it itself.
                std::fs::write(ready, "in the way").unwrap();
            })
        })
        .unwrap_err();
        let text = failed.downcast_ref::<String>().unwrap();
        for part in [
            "blocked was built but could not be renamed",
            "no folder is in its place",
        ] {
            assert!(text.contains(part), "{text}");
        }
        let left = left_in(root.path());
        assert_eq!(left.len(), 1, "the built folder is dropped: {left:?}");
        assert_eq!(
            std::fs::read_to_string(&left[0]).unwrap(),
            "in the way",
            "the kit leaves a file it did not make"
        );
    }

    /// An eviction that stops between its two steps must leave no half-deleted template that still says it is ready: the folder leaves
    /// its name whole, so nothing is ever deleted under a template's name.
    #[cfg(unix)]
    #[test]
    fn an_eviction_that_cannot_delete_leaves_no_ready_template_under_the_old_name() {
        let root = crate::tempdir();
        let old = template_in(root.path(), "evict", "one", |b, _| {
            std::fs::create_dir(b.join("sub")).unwrap();
            std::fs::write(b.join("sub/a"), "1").unwrap();
        });
        // A folder that cannot be emptied stands for the delete that stopped halfway.
        let shut = crate::shut_folder(&old.join("sub"), 0o500);
        let made = std::panic::catch_unwind(|| {
            template_in(root.path(), "evict", "two", |b, _| {
                std::fs::write(b.join("a"), "2").unwrap()
            })
        });
        let there = old.try_exists().unwrap();
        drop(shut);
        made.unwrap();
        assert!(
            !there,
            "the old name holds nothing, not a part of a template"
        );
        root.close().unwrap();
    }

    #[test]
    fn copy_tree_copies_files_and_folders_without_changing_the_source() {
        let src = crate::tempdir();
        std::fs::create_dir_all(src.path().join("d/e")).unwrap();
        std::fs::write(src.path().join("d/e/f.txt"), "hi").unwrap();
        std::fs::write(src.path().join("top.txt"), "t").unwrap();
        let dst = crate::tempdir();
        let to = dst.path().join("copy");
        copy_tree(src.path(), &to);
        assert_eq!(std::fs::read_to_string(to.join("d/e/f.txt")).unwrap(), "hi");
        assert_eq!(std::fs::read_to_string(to.join("top.txt")).unwrap(), "t");
        assert!(crate::path::is_file(src.path().join("d/e/f.txt")));
    }

    #[test]
    fn a_half_built_folder_is_evicted_only_when_it_is_older_than_the_limit() {
        let root = crate::tempdir();
        let fresh = root.path().join("building-fresh");
        let stale = root.path().join("building-stale");
        for d in [&fresh, &stale] {
            std::fs::create_dir_all(d).unwrap();
        }
        // A folder younger than the limit may belong to a running builder; the old one is set back in time, no sleep.
        #[cfg(unix)]
        std::fs::File::open(&stale)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - STALE_BUILDING * 2)
            .unwrap();
        let _ = template_in(root.path(), "t", "r", |s, _| {
            std::fs::write(s.join("a"), "1").unwrap()
        });
        assert!(
            crate::path::is_dir(&fresh),
            "a young half-built folder must be kept"
        );
        #[cfg(unix)]
        assert!(
            !stale.try_exists().unwrap(),
            "an old half-built folder must be removed"
        );
    }
}

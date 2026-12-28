//! The guard under [`remove`](super::remove) and the CI host steps' own deletes (ER-14, ER-22): a path goes only when it lies strictly under an explicit root, and the root
//! is itself not somewhere a mistake would be a disaster. The shell scripts ran `rm -rf` on computed paths; a wrong variable
//! there could reach a home folder. Here the guard is checked on every call and refused with a message.
//!
//! A path that is not there is fine (the goal). Only the last component may be a link (a symlink, a Windows junction): it is
//! removed as a link and never followed. A link on the way between the root and the target refuses the removal. The deepest delete is `std::fs::remove_dir_all`, which does not follow links either.
//!
//! **A folder goes whole or stays whole** (roadmap 1878). A delete that stops half way left half a folder under its name, and the next reader
//! took it for a whole one. So a folder is renamed first, to its own name with [`GOING`] behind it, and deleted there. What a stopped delete
//! leaves under that name goes with the next removal of the same folder, also when the folder itself is gone. A folder whose name never comes
//! back needs a sweep that takes such a rest; the callers are listed at [`remove_under`]. When the rename
//! fails, the folder stays as it is, for example on Windows while a file in it is open. The only two reasons to delete it under its own name are
//! in [`in_place`]; a warning says so then, and until that delete is done a reader can meet half a folder.

use std::io;
use std::path::{Path, PathBuf};

/// Why a removal was refused, or what failed.
#[derive(Debug, PartialEq, Eq)]
pub enum RemoveError {
    /// The guard refused: the text says why. Nothing was touched.
    Refused(String),
    /// The OS refused: the text is its message.
    Failed(String),
}

impl std::fmt::Display for RemoveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RemoveError::Refused(t) | RemoveError::Failed(t) => f.write_str(t),
        }
    }
}

/// How paths are read: Windows spelling (drive letters, `\` separators) and whether names compare without case. The real values
/// are the host's ([`Rules::host`]); tests give the other OS's so every OS checks both.
#[derive(Debug, Clone, Copy)]
pub struct Rules {
    /// Read `C:\x`, `C:/x` and `\\?\C:\x` as a drive and folders.
    pub windows: bool,
    /// Compare names (and drive letters) without case: Windows and macOS file systems are case-insensitive by default.
    pub fold: bool,
}

impl Rules {
    /// This machine's.
    pub const fn host() -> Rules {
        Rules {
            windows: cfg!(windows),
            fold: cfg!(any(windows, target_os = "macos")),
        }
    }
}

/// A path as its drive (empty on Unix and for a drive-less path) and its folder names; `.` dropped.
#[derive(Debug, PartialEq, Eq)]
struct Parts {
    drive: String,
    absolute: bool,
    names: Vec<String>,
}

/// The parts of `p`; `None` when it has `..` (a computed path is never allowed to climb).
fn split(p: &Path, rules: Rules) -> Option<Parts> {
    let text = p.to_string_lossy();
    let mut t: &str = &text;
    let mut drive = String::new();
    let mut absolute = false;
    if rules.windows {
        t = t.strip_prefix(r"\\?\").unwrap_or(t);
        let b = t.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            drive = t[..2].to_string();
            t = &t[2..];
            absolute = t.starts_with(['/', '\\']);
        }
    } else {
        absolute = t.starts_with('/');
    }
    let sep = |c: char| c == '/' || (rules.windows && c == '\\');
    let mut names = Vec::new();
    for part in t.split(sep) {
        match part {
            "" | "." => {}
            ".." => return None,
            n => names.push(n.to_string()),
        }
    }
    if rules.fold {
        drive = drive.to_lowercase();
    }
    Some(Parts { drive, absolute, names })
}

/// Whether two names are the same (case folded when `rules` say so).
fn same(a: &str, b: &str, rules: Rules) -> bool {
    if rules.fold { a.to_lowercase() == b.to_lowercase() } else { a == b }
}

/// Whether `inner`'s names start with all of `outer`'s, on the same drive.
fn starts_with(inner: &Parts, outer: &Parts, rules: Rules) -> bool {
    inner.drive == outer.drive
        && inner.names.len() >= outer.names.len()
        && outer.names.iter().zip(&inner.names).all(|(o, i)| same(o, i, rules))
}

/// Checks that `root` is a place a clean-up may work in: absolute, at least two folders deep and not the home folder or a folder
/// above it (`home` is the home folder as the job sees it, when known).
pub fn check_root(root: &Path, home: Option<&Path>) -> Result<(), String> {
    check_root_for(root, home, Rules::host())
}

/// [`check_root`] under explicit path rules.
pub fn check_root_for(root: &Path, home: Option<&Path>, rules: Rules) -> Result<(), String> {
    let parts = split(root, rules).ok_or_else(|| format!("the root {} has a `..` in it", root.display()))?;
    if !parts.absolute {
        return Err(format!("the root {} is not an absolute path", root.display()));
    }
    if parts.names.len() < 2 {
        return Err(format!("the root {} is a drive root or a top-level folder", root.display()));
    }
    if let Some(h) = home
        && let Some(hp) = split(h, rules)
        && !hp.names.is_empty()
        && starts_with(&hp, &parts, rules)
    {
        return Err(format!("the root {} is the home folder or above it", root.display()));
    }
    Ok(())
}

/// Whether `target` lies strictly under `root`, on the same drive, with `..` in neither.
pub fn strictly_under(root: &Path, target: &Path, rules: Rules) -> Result<bool, String> {
    let rp = split(root, rules).ok_or("the root has a `..`")?;
    let tp = split(target, rules).ok_or_else(|| format!("{} has a `..` in it", target.display()))?;
    Ok(tp.names.len() > rp.names.len() && starts_with(&tp, &rp, rules))
}

/// How the name of a folder ends while it is being deleted. Nothing else ends so.
pub const GOING: &str = ".going";

/// The name that the folder `target` has while it is being deleted. Beside it, so the way there is one step.
pub fn going(target: &Path) -> PathBuf {
    beside(target, "")
}

fn beside(target: &Path, number: &str) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(number);
    name.push(GOING);
    target.with_file_name(name)
}

const NUMBERS: [&str; 3] = ["", ".2", ".3"];

/// The name that the folder called `name` had before a delete gave it another; `name` itself when none did.
pub fn before_going(name: &str) -> &str {
    let Some(name) = name.strip_suffix(GOING) else { return name };
    NUMBERS[1..].iter().find_map(|number| name.strip_suffix(number)).unwrap_or(name)
}

/// All the names that [`going`] can have.
pub fn rests(target: &Path) -> [PathBuf; 3] {
    NUMBERS.map(|number| beside(target, number))
}

/// Whether a delete gave the folder its name.
pub fn is_going(folder: &Path) -> bool {
    folder.file_name().is_some_and(|n| n.to_string_lossy().ends_with(GOING))
}

/// Deletes what a stopped removal of `target` left, and returns a name that is free now. A rest that nobody can delete must not keep every
/// later folder of this name, so there are three.
fn take_rests(target: &Path) -> io::Result<PathBuf> {
    let mut free = None;
    for rest in rests(target) {
        let there = match std::fs::symlink_metadata(&rest) {
            Ok(_) => true,
            // Not there, or there can be none.
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidFilename) => false,
            Err(e) => {
                let why = format!("whether {} is left of an earlier removal is not known: {e}", rest.display());
                return Err(io::Error::new(e.kind(), why));
            }
        };
        match if there { super::delete_folder(&rest) } else { Ok(()) } {
            Ok(()) => free = free.or(Some(rest)),
            // Somebody else has deleted it.
            Err(e) if e.kind() == io::ErrorKind::NotFound => free = free.or(Some(rest)),
            Err(e) => eprintln!(
                "::warning::safe-remove: {} is left of an earlier removal and stays: {e}. Next step: delete it by hand",
                rest.display()
            ),
        }
    }
    free.ok_or_else(|| {
        io::Error::other(format!(
            "it is as it was: what three earlier removals left beside it can't be deleted; the warnings name it. Delete {} by hand",
            going(target).display()
        ))
    })
}

/// Deletes the folder `target` by way of [`going`]. Its caller has asked whether it may go.
pub(crate) fn delete_whole_folder(target: &Path) -> io::Result<()> {
    if is_going(target) {
        return super::delete_folder(target);
    }
    super::only_a_tests_own(target).map_err(io::Error::other)?;
    let rest = take_rests(target)?;
    match std::fs::rename(target, &rest) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(e),
        Err(e) if in_place(e.kind()) => {
            eprintln!(
                "::warning::safe-remove: {} can't be renamed ({e}), so it is deleted under its own name. Whoever reads it meanwhile, or after a \
                 stop, can meet half a folder",
                target.display()
            );
            return super::delete_folder(target);
        }
        Err(e) => {
            return Err(io::Error::new(
                e.kind(),
                format!("it could not be moved away and is as it was; perhaps a program has a file in it open: {e}"),
            ));
        }
    }
    match super::delete_folder(&rest) {
        // Somebody else deleted the rest: the goal.
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done.map_err(|e| io::Error::new(e.kind(), format!("{e}; what is left of it is in {}", rest.display()))),
    }
}

/// Whether a folder whose rename failed this way is deleted under its own name: no later rename can work either, and the delete can.
/// - Its name has no room for [`GOING`].
/// - It came with the image of a container: the layers of such an image count as different disks (Linux, overlayfs, `EXDEV`).
///
/// Every other kind, also one that nobody knows, keeps the folder whole.
fn in_place(kind: io::ErrorKind) -> bool {
    matches!(kind, io::ErrorKind::InvalidFilename | io::ErrorKind::CrossesDevices)
}

/// Removes `target` (a file, a folder with everything in it, or a link) if it lies strictly under `root` and no folder on the way
/// from `root` to `target` is a link (a link in the middle would send the delete somewhere else). The last component may be a
/// link, also when the target is spelled with a trailing `/` or `/.`: it is removed as a link and its target stays. `Ok(true)`:
/// removed; `Ok(false)`: it was not there. Then what a stopped removal left of it goes too ([`GOING`]).
///
/// Most callers come back with the same name. These don't, and each has a sweep that takes the rest:
/// - A worktree's build and test folders: `./dev disk clean` (`safe_remove/leftover.rs`).
/// - An entry of the deps cache or the tool store: their own evictions.
/// - A job's socket folder: the sweep of each job (`ci_isolation/tmpdir.rs`).
/// - A run's logs, an old `incremental` folder, a job's copy of Git, a test's or CI job's temp folder: their sweeps list every folder, or go
///   by how its name begins ([`before_going`] where the end counts too).
///
/// Without a sweep, as before: the scratch folder of a mutants run that was stopped, and a download folder. Their names hold a process id
/// without its start, so nothing can tell that the process is gone.
pub fn remove_under(root: &Path, target: &Path, home: Option<&Path>) -> Result<bool, RemoveError> {
    check_root(root, home).map_err(RemoveError::Refused)?;
    remove_below(root, target, Way::ByRename)
}

/// Removes only what a stopped removal left of `target`, also while `target` is there again. For a caller that counts what is there and may
/// not remove it.
pub fn remove_rests(root: &Path, target: &Path, home: Option<&Path>) -> Result<(), RemoveError> {
    check_root(root, home).map_err(RemoveError::Refused)?;
    remove_below(root, target, Way::OnlyRests).map(drop)
}

/// [`remove_under`] that deletes a folder where it is: for a folder that has been moved away already.
pub(super) fn remove_moved(root: &Path, target: &Path, home: Option<&Path>) -> Result<bool, RemoveError> {
    check_root(root, home).map_err(RemoveError::Refused)?;
    remove_below(root, target, Way::InPlace)
}

/// [`remove_under`] for a child of a kept mount a job's own step names (a Linux runner's `/sccache`, one folder deep): the mount
/// may be a top-level folder, because the caller is the owner of that mount and removes only fixed children of it; it is still
/// refused when it is not absolute, has a `..`, or is the home folder or above it. Everything else is `remove_under`'s.
pub fn remove_in_mount(mount: &Path, target: &Path, home: Option<&Path>) -> Result<bool, RemoveError> {
    let parts =
        split(mount, Rules::host()).ok_or_else(|| RemoveError::Refused(format!("the mount {} has a `..` in it", mount.display())))?;
    if !parts.absolute || parts.names.is_empty() {
        return Err(RemoveError::Refused(format!(
            "the mount {} is not an absolute folder below a drive root",
            mount.display()
        )));
    }
    if let Some(h) = home
        && let Some(hp) = split(h, Rules::host())
        && !hp.names.is_empty()
        && starts_with(&hp, &parts, Rules::host())
    {
        return Err(RemoveError::Refused(format!(
            "the mount {} is the home folder or above it",
            mount.display()
        )));
    }
    remove_below(mount, target, Way::ByRename)
}

/// How [`remove_below`] deletes a folder.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    ByRename,
    /// It has been moved away already.
    InPlace,
    /// Not the folder, only what a stopped removal left of it.
    OnlyRests,
}

fn remove_below(root: &Path, target: &Path, way: Way) -> Result<bool, RemoveError> {
    // The path that is checked and removed is the target's names joined again: a trailing `/`, `//` or `/.` would make the OS
    // read a final link as the folder it names (`root/link/` is what `link` points at), so `symlink_metadata` would see a folder
    // and `remove_dir_all` would empty it (review of 2026-11-15; the shared parity table, tests/fixtures/safe-remove-parity.tsv).
    // A `..` is refused as the target was given, before the names are joined again: on Windows, pushing `..` onto a verbatim
    // `\\?\` path normalizes it away (`PathBuf::push`), so `root\a\..\a` would come back as `root\a` and pass (run 8209, the
    // Windows parity table's "a .. that stays inside is refused too").
    if let Err(e) = strictly_under(root, target, Rules::host()) {
        return Err(RemoveError::Refused(format!("{e}; it is not removed")));
    }
    let target: PathBuf = target.components().collect();
    let target = target.as_path();
    match strictly_under(root, target, Rules::host()) {
        Ok(true) => {}
        Ok(false) => {
            return Err(RemoveError::Refused(format!(
                "{} is not strictly under {}; it is not removed",
                target.display(),
                root.display()
            )));
        }
        Err(e) => return Err(RemoveError::Refused(format!("{e}; it is not removed"))),
    }
    super::only_a_tests_own(target).map_err(RemoveError::Refused)?;
    // Every folder between the root and the target, as the target spells it: none may be a link.
    let mut at = target.parent();
    let mut middle = Vec::new();
    while let Some(d) = at {
        if strictly_under(root, d, Rules::host()) != Ok(true) {
            break;
        }
        middle.push(d);
        at = d.parent();
    }
    for d in middle {
        match std::fs::symlink_metadata(d) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(RemoveError::Refused(format!(
                    "{} passes through the link {}; it is not removed",
                    target.display(),
                    d.display()
                )));
            }
            Ok(_) => {}
            // Not there: nothing below it is either.
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(RemoveError::Failed(e.to_string())),
        }
    }
    if way == Way::OnlyRests {
        return take_rests(target).map(|_| false).map_err(|e| RemoveError::Failed(e.to_string()));
    }
    let meta = match std::fs::symlink_metadata(target) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if way == Way::ByRename && !is_going(target) {
                // The folder is gone, which is the goal.
                if let Err(e) = take_rests(target) {
                    eprintln!(
                        "::warning::safe-remove: {} is gone, and what is left of it may stay: {e}",
                        target.display()
                    );
                }
            }
            return Ok(false);
        }
        Err(e) => return Err(RemoveError::Failed(e.to_string())),
    };
    let done: io::Result<()> = if meta.file_type().is_symlink() {
        remove_link(target)
    } else if meta.is_dir() {
        // A Windows junction is a directory to `symlink_metadata`: remove_dir_all removes the junction, not its target.
        match way {
            Way::ByRename | Way::OnlyRests => delete_whole_folder(target),
            Way::InPlace => super::delete_folder(target),
        }
    } else {
        std::fs::remove_file(target)
    };
    match done {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(RemoveError::Failed(e.to_string())),
    }
}

/// Removes a symlink: a file link on Unix, a file or directory link on Windows.
fn remove_link(p: &Path) -> io::Result<()> {
    std::fs::remove_file(p).or_else(|_| std::fs::remove_dir(p))
}

/// `root/child` for each name, for a clean-up that removes several fixed children of one root.
pub fn children(root: &Path, names: &[&str]) -> Vec<PathBuf> {
    names.iter().map(|n| root.join(n)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> (tempfile::TempDir, PathBuf) {
        let d = crate::ci_host::canonical_tempdir();
        let root = d.path().join("ci").join("home");
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("a/b/f"), b"x").unwrap();
        (d, root)
    }

    /// The parity table the guard was written against (it once also ran against the shell copy, deleted with it).
    #[cfg(unix)]
    #[test]
    fn the_shared_parity_table_holds_for_the_rust_guard() {
        let table = include_str!("../../tests/fixtures/safe-remove-parity.tsv");
        let mut rows = 0;
        for line in table
            .lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with("name\t") && !l.is_empty())
        {
            let f: Vec<&str> = line.split('\t').collect();
            let [name, root, target, result, gone] = f[..] else {
                panic!("bad row: {line}")
            };
            let d = crate::ci_host::canonical_tempdir();
            let b = d.path().to_string_lossy().to_string();
            std::fs::create_dir_all(d.path().join("root/a/b")).unwrap();
            std::fs::write(d.path().join("root/a/b/f"), b"x").unwrap();
            std::fs::create_dir_all(d.path().join("outside/keep")).unwrap();
            std::fs::write(d.path().join("outside/keep/f"), b"x").unwrap();
            std::os::unix::fs::symlink(d.path().join("outside"), d.path().join("root/link")).unwrap();
            std::os::unix::fs::symlink(d.path().join("root"), d.path().join("rootlink")).unwrap();
            let fill = |s: &str| PathBuf::from(s.replace("<B>", &b));
            let got = remove_under(&fill(root), &fill(target), None);
            let want_ok = match result {
                "ok" => true,
                "refused" => false,
                "ok-fold|refused-nofold" => Rules::host().fold,
                r => panic!("{name}: unknown result {r}"),
            };
            if want_ok {
                assert!(got.is_ok(), "{name}: {got:?}");
            } else {
                assert!(matches!(got, Err(RemoveError::Refused(_))), "{name}: {got:?}");
                assert!(
                    d.path().join("root/a/b/f").try_exists().unwrap(),
                    "{name}: a refusal removes nothing"
                );
            }
            // `gone` is what an ok row removes; a row refused here (ok-fold|refused-nofold where case matters) removes nothing.
            if want_ok && gone != "-" {
                assert!(
                    std::fs::symlink_metadata(d.path().join(gone)).is_err(),
                    "{name}: {gone} is still there"
                );
            }
            assert!(
                d.path().join("outside/keep/f").try_exists().unwrap(),
                "{name}: the folder outside the root was touched"
            );
            rows += 1;
        }
        assert!(rows >= 15, "the table was read ({rows} rows)");
    }

    /// The same table on Windows, in Windows spelling: `\\` separators, and every target once more as `\\?\\<path>`. The
    /// rows that need a link are left out (a symlink needs Developer Mode or an elevated token on Windows; junctions are
    /// covered by `a_link_is_removed_as_a_link_and_its_target_stays`), and so is the shell copy, which Windows CI does not run.
    #[cfg(windows)]
    #[test]
    fn the_shared_parity_table_holds_in_windows_spelling() {
        let table = include_str!("../../tests/fixtures/safe-remove-parity.tsv");
        let mut rows = 0;
        for line in table
            .lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with("name\t") && !l.is_empty())
        {
            let f: Vec<&str> = line.split('\t').collect();
            let [name, root, target, result, gone] = f[..] else {
                panic!("bad row: {line}")
            };
            if line.contains("link") {
                continue;
            }
            for verbatim in [false, true] {
                let d = crate::ci_host::canonical_tempdir();
                let b = d.path().to_string_lossy().trim_start_matches(r"\\?\").to_string();
                std::fs::create_dir_all(d.path().join("root/a/b")).unwrap();
                std::fs::write(d.path().join("root/a/b/f"), b"x").unwrap();
                std::fs::create_dir_all(d.path().join("outside/keep")).unwrap();
                std::fs::write(d.path().join("outside/keep/f"), b"x").unwrap();
                let fill = |s: &str| s.replace("<B>", &b).replace('/', "\\");
                let t = if verbatim { format!(r"\\?\{}", fill(target)) } else { fill(target) };
                let got = remove_under(Path::new(&fill(root)), Path::new(&t), None);
                let want_ok = matches!(result, "ok" | "ok-fold|refused-nofold");
                assert_eq!(got.is_ok(), want_ok, "{name} ({t}): {got:?}");
                if want_ok && gone != "-" {
                    assert!(
                        std::fs::symlink_metadata(d.path().join(gone)).is_err(),
                        "{name}: {gone} is still there"
                    );
                }
                assert!(
                    d.path().join("outside/keep/f").try_exists().unwrap(),
                    "{name}: the folder outside the root was touched"
                );
                rows += 1;
            }
        }
        assert!(rows >= 14, "the table was read ({rows} runs)");
    }

    #[test]
    fn a_folder_under_the_root_goes_with_its_content() {
        let (_d, root) = tree();
        assert_eq!(remove_under(&root, &root.join("a"), None), Ok(true));
        assert!(!root.join("a").try_exists().unwrap());
        assert_eq!(remove_under(&root, &root.join("a"), None), Ok(false), "not there is the goal");
    }

    /// What a stopped removal left goes with the next one, or by its own name.
    #[test]
    fn the_rest_of_a_stopped_removal_goes_with_the_next_one() {
        let (_d, root) = tree();
        let rest = going(&root.join("a"));
        assert_eq!(rest, root.join("a.going"));
        for target in [root.join("a"), rest.clone()] {
            std::fs::create_dir_all(rest.join("b")).unwrap();
            std::fs::write(rest.join("b/f"), b"x").unwrap();
            std::fs::create_dir_all(root.join("a")).unwrap();
            assert_eq!(remove_under(&root, &target, None), Ok(true));
            assert!(!rest.try_exists().unwrap());
            assert_eq!(root.join("a").try_exists().unwrap(), target == rest, "a rest goes alone");
        }
    }

    /// Nobody could look, so no rest is named that perhaps doesn't exist, and the folder stays.
    #[test]
    fn rests_that_nobody_can_look_for_are_not_known() {
        let why = take_rests(Path::new("a\0b")).unwrap_err().to_string();
        assert!(why.contains("is not known") && !why.contains("by hand"), "{why}");
    }

    /// The usual case: the folder was moved away and is gone, and nobody will make it again.
    #[test]
    fn a_rest_goes_also_when_the_folder_itself_is_gone() {
        let (_d, root) = tree();
        let gone = root.join("gone");
        let rests = [going(&gone), root.join("gone.2.going"), root.join("gone.3.going")];
        for remove in [remove_under, remove_in_mount] {
            for rest in &rests {
                std::fs::create_dir_all(rest.join("b")).unwrap();
            }
            assert_eq!(remove(&root, &gone, None), Ok(false));
            assert_eq!(rests.each_ref().map(|r| r.try_exists().unwrap()), [false; 3]);
        }
        // The folder that is there stays, and its rests go.
        let rests = super::rests(&root.join("a"));
        for rest in &rests {
            std::fs::create_dir_all(rest).unwrap();
        }
        assert_eq!(remove_rests(&root, &root.join("a"), None), Ok(()));
        assert_eq!(rests.map(|r| r.try_exists().unwrap()), [false; 3]);
        assert!(root.join("a/b/f").try_exists().unwrap());
    }

    /// A leftover that nobody can delete, and a name with no room for the ending, keep no folder.
    #[test]
    fn a_folder_goes_also_when_it_cannot_have_the_usual_name() {
        let (_d, root) = tree();
        std::fs::write(root.join("a.going"), "a file, which no folder's delete takes").unwrap();
        assert_eq!(remove_under(&root, &root.join("a"), None), Ok(true));
        let left: Vec<_> = std::fs::read_dir(&root).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["a.going"], "nothing else stays");
        for name in ["a.2.going", "a.3.going"] {
            std::fs::write(root.join(name), "one more").unwrap();
        }
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        let got = remove_under(&root, &root.join("a"), None);
        assert!(
            matches!(&got, Err(RemoveError::Failed(why)) if why.contains("it is as it was")),
            "{got:?}"
        );
        assert!(root.join("a/b").try_exists().unwrap());
        let long = root.join("n".repeat(252));
        std::fs::create_dir(&long).unwrap();
        assert_eq!(remove_under(&root, &long, None), Ok(true));
        assert!(!long.try_exists().unwrap());
    }

    #[test]
    fn only_two_kinds_of_error_let_a_folder_go_under_its_own_name() {
        use io::ErrorKind as K;
        let kept = [
            K::PermissionDenied,
            K::ResourceBusy,
            K::ReadOnlyFilesystem,
            K::DirectoryNotEmpty,
            K::Other,
        ];
        assert!(kept.iter().all(|kind| !in_place(*kind)));
        assert!(in_place(K::InvalidFilename) && in_place(K::CrossesDevices));
        #[cfg(unix)]
        let unknown = io::Error::from_raw_os_error(9999);
        #[cfg(windows)]
        let unknown = io::Error::from_raw_os_error(29999);
        assert!(!in_place(unknown.kind()), "{unknown}");
    }

    /// The rename is refused, so nothing in the folder goes.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_moved_stays_whole() {
        use std::os::unix::fs::PermissionsExt;
        let (_d, root) = tree();
        let rights = |mode| std::fs::set_permissions(&root, std::fs::Permissions::from_mode(mode)).unwrap();
        rights(0o555);
        if std::fs::write(root.join("probe"), "").is_ok() {
            rights(0o755);
            paddock_testkit::not_measured!("this user may write everywhere (root)", "run it as an ordinary user");
        }
        let got = remove_under(&root, &root.join("a"), None);
        rights(0o755);
        assert!(
            matches!(&got, Err(RemoveError::Failed(why)) if why.contains("is as it was")),
            "{got:?}"
        );
        assert!(root.join("a/b/f").try_exists().unwrap());
    }

    /// Windows deletes the other files of a folder in which one is open, and then stops.
    #[cfg(windows)]
    #[test]
    fn a_folder_with_an_open_file_stays_whole() {
        let (_d, root) = tree();
        std::fs::write(root.join("a/open"), "o").unwrap();
        let open = std::fs::File::open(root.join("a/open")).unwrap();
        let Err(RemoveError::Failed(why)) = remove_under(&root, &root.join("a"), None) else {
            panic!("it went")
        };
        assert!(why.contains("is as it was"), "{why}");
        assert!(root.join("a/b/f").try_exists().unwrap() && root.join("a/open").try_exists().unwrap());
        drop(open);
        assert_eq!(remove_under(&root, &root.join("a"), None), Ok(true));
    }

    /// A file that can't be deleted: the folder is gone under its name, and the message says where the rest is.
    #[cfg(unix)]
    #[test]
    fn what_cannot_be_deleted_is_left_under_the_other_name() {
        use std::os::unix::fs::PermissionsExt;
        let (_d, root) = tree();
        let rights = |p: &Path, mode| std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode));
        rights(&root.join("a/b"), 0o555).unwrap();
        if std::fs::write(root.join("a/b/probe"), "").is_ok() {
            paddock_testkit::not_measured!("this user may write everywhere (root)", "run it as an ordinary user");
        }
        let got = remove_under(&root, &root.join("a"), None);
        assert!(!root.join("a").try_exists().unwrap(), "{got:?}");
        rights(&root.join("a.going/b"), 0o755).unwrap();
        assert!(
            matches!(&got, Err(RemoveError::Failed(why)) if why.contains("what is left of it is in")),
            "{got:?}"
        );
        assert_eq!(remove_under(&root, &root.join("a.going"), None), Ok(true));
    }

    #[test]
    fn the_root_itself_and_paths_outside_or_climbing_are_refused() {
        let (d, root) = tree();
        std::fs::create_dir(d.path().join("outside")).unwrap();
        for bad in [
            root.clone(),
            d.path().join("outside"),
            root.join("a/../../outside"),
            root.parent().unwrap().to_path_buf(),
        ] {
            assert!(
                matches!(remove_under(&root, &bad, None), Err(RemoveError::Refused(_))),
                "{}",
                bad.display()
            );
        }
        assert!(d.path().join("outside").try_exists().unwrap() && root.join("a/b/f").try_exists().unwrap());
    }

    #[test]
    fn a_root_that_is_shallow_or_a_home_folder_is_refused_before_anything_is_touched() {
        let (d, root) = tree();
        for bad in [Path::new("/"), Path::new("/Users"), Path::new("relative/dir")] {
            assert!(check_root(bad, None).is_err(), "{}", bad.display());
        }
        let home = d.path().join("ci");
        assert!(check_root(&home, Some(&home)).unwrap_err().contains("home folder"));
        assert!(
            check_root(d.path(), Some(&home)).unwrap_err().contains("home folder"),
            "above the home"
        );
        assert!(check_root(&root, Some(&home)).is_ok(), "below the home is fine");
        assert!(matches!(
            remove_under(Path::new("/"), Path::new("/tmp"), None),
            Err(RemoveError::Refused(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_removed_as_a_link_and_its_target_stays() {
        let (d, root) = tree();
        let outside = d.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep"), b"x").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        assert_eq!(remove_under(&root, &root.join("link"), None), Ok(true));
        assert!(!root.join("link").try_exists().unwrap() && outside.join("keep").try_exists().unwrap());
        std::os::unix::fs::symlink(&outside, root.join("l2")).unwrap();
        assert_eq!(remove_under(&root, &root.join("l2"), None), Ok(true));
        assert!(outside.join("keep").try_exists().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_middle_of_the_path_refuses_the_removal_and_touches_nothing() {
        let (d, root) = tree();
        let outside = d.path().join("outside");
        std::fs::create_dir_all(outside.join("deep")).unwrap();
        std::fs::write(outside.join("deep/keep"), b"x").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        let r = remove_under(&root, &root.join("link/deep"), None);
        assert!(
            matches!(&r, Err(RemoveError::Refused(m)) if m.contains("passes through the link")),
            "{r:?}"
        );
        assert!(
            outside.join("deep/keep").try_exists().unwrap(),
            "what the link points at is untouched"
        );
        // A missing middle folder is just "not there".
        assert_eq!(remove_under(&root, &root.join("none/deeper"), None), Ok(false));
    }

    #[test]
    fn another_drive_is_not_under_the_root_and_names_compare_without_case_where_the_file_system_does() {
        let win = Rules { windows: true, fold: true };
        let (c, d) = (Path::new(r"C:\ci\home\x"), Path::new(r"D:\ci\home\x\y"));
        assert_eq!(
            strictly_under(c, d, win),
            Ok(false),
            "D:\\ is not under C:\\ even with the same folder names"
        );
        assert_eq!(
            strictly_under(c, Path::new(r"c:/CI/Home/x/y"), win),
            Ok(true),
            "drive letter, case and separators"
        );
        assert_eq!(
            strictly_under(c, Path::new(r"\\?\C:\ci\home\x\y"), win),
            Ok(true),
            "a verbatim prefix"
        );
        assert_eq!(strictly_under(c, c, win), Ok(false), "the root itself");
        assert!(strictly_under(c, Path::new(r"C:\ci\home\x\..\y"), win).is_err());
        let unix = Rules {
            windows: false,
            fold: false,
        };
        assert_eq!(
            strictly_under(Path::new("/ci/Home"), Path::new("/ci/home/x"), unix),
            Ok(false),
            "case counts on a case-sensitive file system"
        );
        assert_eq!(
            strictly_under(
                Path::new("/ci/Home"),
                Path::new("/ci/home/x"),
                Rules {
                    windows: false,
                    fold: true
                }
            ),
            Ok(true)
        );
    }

    #[test]
    fn a_home_folder_that_differs_only_in_case_is_still_the_home_folder_where_names_fold() {
        let fold = Rules {
            windows: false,
            fold: true,
        };
        let exact = Rules {
            windows: false,
            fold: false,
        };
        let (root, home) = (Path::new("/users/me/ci"), Path::new("/Users/Me"));
        assert!(
            check_root_for(Path::new("/users/me"), Some(home), fold)
                .unwrap_err()
                .contains("home folder")
        );
        assert!(
            check_root_for(Path::new("/users/me"), Some(home), exact).is_ok(),
            "another folder on a case-sensitive file system"
        );
        assert!(check_root_for(root, Some(home), fold).is_ok(), "below the home is fine");
        let win = Rules { windows: true, fold: true };
        assert!(
            check_root_for(Path::new(r"c:\users\me"), Some(Path::new(r"C:\Users\Me")), win)
                .unwrap_err()
                .contains("home folder")
        );
        assert!(
            check_root_for(Path::new(r"D:\users\me"), Some(Path::new(r"C:\Users\Me")), win).is_ok(),
            "another drive"
        );
        assert!(check_root_for(Path::new(r"C:\"), None, win).is_err(), "a drive root");
        assert!(
            check_root_for(Path::new(r"ci\home"), None, win)
                .unwrap_err()
                .contains("not an absolute path")
        );
    }

    #[test]
    fn a_file_goes_too() {
        let (_d, root) = tree();
        assert_eq!(remove_under(&root, &root.join("a/b/f"), None), Ok(true));
        assert!(root.join("a/b").try_exists().unwrap());
    }
}

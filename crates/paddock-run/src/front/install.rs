//! `run front install <dir> [names]` and `run front remove <dir>`. The front is the folder's own: a copy of the installing program lies
//! in `<dir>` under its hash, and the names (`cargo`, `git`, ...) point at it, so nothing outside `<dir>` is needed to run them. A copy
//! is written beside its place, started once, and only then renamed and pointed at: a cut leaves no name on a half-written program, and
//! a program that does not start leaves the names as they were. A file this module did not write is never replaced or removed.
//!
//! A name is a link on Unix, so one whose copy is gone leads nowhere and a search along `PATH` passes over it; on Windows it is a hard
//! link, or a copy where the disk has none.

use std::hash::{DefaultHasher, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};

/// The names installed when none is given and the folder has none yet. Not git: a front costs each call of it over 5 ms (docs/benchmarks.md), and it is called often and by
/// other programs. Who wants it names it.
pub const DEFAULT_NAMES: &[&str] = &["cargo", "npm", "npx", "node", "rustup"];

/// The start of the file name of a copy.
const COPY: &str = "front-";
/// The start of the name of anything that is being made.
const NEW: &str = ".front-";

/// What happened to one name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installed {
    /// The name was made, or moved to this copy.
    Made(PathBuf),
    /// The name already runs this copy.
    Present(PathBuf),
    /// Left alone, and why.
    Refused(String),
}

/// What an install did.
#[derive(Debug)]
pub struct Done {
    /// The copy the names run.
    pub copy: PathBuf,
    /// The result of each name, in the order given.
    pub names: Vec<(String, Installed)>,
}

fn file_name(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// The name of the copy of the program `exe`: by its content, so that another build is another file.
fn copy_name(exe: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(exe)?;
    let (mut hash, mut piece) = (DefaultHasher::new(), vec![0; 1 << 16]);
    loop {
        let n = file.read(&mut piece)?;
        if n == 0 {
            return Ok(file_name(&format!("{COPY}{:016x}", hash.finish())));
        }
        hash.write(&piece[..n]);
    }
}

fn same_content(a: &Path, b: &Path) -> bool {
    matches!((copy_name(a), copy_name(b)), (Ok(x), Ok(y)) if x == y)
}

/// The files in `dir` whose names begin with `prefix`.
fn beginning(dir: &Path, prefix: &str) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
        .map(|e| e.path())
        .collect()
}

/// Whether the name `link` is one this module wrote: a link to a copy in its own folder (or to `exe`, as an earlier install made it); on
/// Windows a file with the content of such a copy or of `exe`.
fn ours(dir: &Path, link: &Path, exe: &Path) -> bool {
    #[cfg(unix)]
    {
        let _ = dir;
        std::fs::read_link(link).is_ok_and(|to| {
            let beside = to.parent().is_some_and(|p| p.as_os_str().is_empty());
            (beside && to.to_string_lossy().starts_with(COPY)) || to == exe
        })
    }
    #[cfg(not(unix))]
    {
        beginning(dir, COPY)
            .iter()
            .any(|copy| same_content(copy, link))
            || same_content(exe, link)
    }
}

/// Whether the name `link` runs the copy `copy` now.
fn runs(link: &Path, copy: &Path) -> bool {
    #[cfg(unix)]
    {
        std::fs::read_link(link).is_ok_and(|to| Some(to.as_os_str()) == copy.file_name())
    }
    #[cfg(not(unix))]
    {
        same_content(link, copy)
    }
}

/// Makes the new name `at` run `copy`, which lies in the same folder.
fn point(copy: &Path, at: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(copy.file_name().unwrap_or_default(), at)
    }
    #[cfg(not(unix))]
    {
        paddock_env::program_file::place(copy, at).map(drop)
    }
}

/// The names in `dir` that this module wrote, without the program's own.
pub fn names_in(dir: &Path, exe: &Path) -> Vec<String> {
    let names = super::FRONTED.iter().filter(|name| {
        let link = dir.join(file_name(name));
        std::fs::symlink_metadata(&link).is_ok() && ours(dir, &link, exe)
    });
    names.map(ToString::to_string).collect()
}

/// Puts a copy of `exe` into `dir` that `starts` has started, unless one is there.
fn copy_into(
    dir: &Path,
    exe: &Path,
    starts: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let said = |what: &str, e: std::io::Error| format!("cannot {what} {}: {e}", dir.display());
    let copy = dir.join(copy_name(exe).map_err(|e| format!("cannot read {}: {e}", exe.display()))?);
    if same_content(&copy, exe) && starts(&copy).is_ok() {
        return Ok(copy);
    }
    let new = dir.join(file_name(&format!("{NEW}new-{}", std::process::id())));
    let _ = std::fs::remove_file(&new);
    paddock_env::program_file::place(exe, &new).map_err(|e| said("write into", e))?;
    let done = starts(&new)
        .map_err(|why| format!("the copy does not start: {why}; the names are left as they were"))
        .and_then(|()| std::fs::rename(&new, &copy).map_err(|e| said("rename in", e)));
    let _ = std::fs::remove_file(&new);
    done.map(|()| copy)
}

/// Installs the front of `exe` into `dir` (created if missing) under each of `names` (bulk: one call, one result per name), and removes
/// the copies no name runs any more. `starts` starts a copy and says why it did not.
///
/// # Errors
///
/// When there is no copy that starts: then no name is changed.
pub fn install(
    dir: &Path,
    exe: &Path,
    names: &[&str],
    starts: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<Done, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let copy = copy_into(dir, exe, starts)?;
    let names = names
        .iter()
        .map(|name| {
            let link = dir.join(file_name(name));
            let there = std::fs::symlink_metadata(&link).is_ok();
            let result = if there && !ours(dir, &link, exe) {
                Installed::Refused(format!(
                    "{} exists and is not a name of the front",
                    link.display()
                ))
            } else if there && runs(&link, &copy) {
                Installed::Present(link)
            } else {
                // Beside its place and renamed onto it: the name is never missing.
                let new = dir.join(file_name(&format!("{NEW}name-{}", std::process::id())));
                let _ = std::fs::remove_file(&new);
                match point(&copy, &new).and_then(|()| std::fs::rename(&new, &link)) {
                    Ok(()) => Installed::Made(link),
                    Err(e) => {
                        let _ = std::fs::remove_file(&new);
                        Installed::Refused(format!(
                            "cannot point {} at the copy: {e}",
                            link.display()
                        ))
                    }
                }
            };
            ((*name).to_string(), result)
        })
        .collect();
    let done = Done { copy, names };
    prune(dir, &done.copy);
    Ok(done)
}

/// Removes the copies no name runs: all but `keep` and those a name still points at. One that runs on Windows stays.
fn prune(dir: &Path, keep: &Path) {
    let entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    for old in beginning(dir, COPY) {
        let used = entries
            .iter()
            .any(|link| *link != old && !beginning(dir, COPY).contains(link) && runs(link, &old));
        if old != keep && !used {
            let _ = std::fs::remove_file(old);
        }
    }
}

/// Removes the front from `dir`: the names among `names` that are ours, then the copies. What else is there stays. Returns what was
/// removed.
///
/// # Errors
///
/// When a name or a copy of ours cannot be removed.
pub fn remove(dir: &Path, names: &[&str]) -> Result<Vec<PathBuf>, String> {
    let copies = beginning(dir, COPY);
    let mut gone = Vec::new();
    let links = names.iter().map(|n| dir.join(file_name(n)));
    let ours: Vec<PathBuf> = links
        .filter(|l| copies.iter().any(|c| runs(l, c)) || ours(dir, l, Path::new("")))
        .collect();
    for file in ours.into_iter().chain(copies).chain(beginning(dir, NEW)) {
        match std::fs::remove_file(&file) {
            Ok(()) => gone.push(file),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot remove {}: {e}", file.display())),
        }
    }
    // Only when nothing of anyone else is left.
    let _ = std::fs::remove_dir(dir);
    Ok(gone)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn starts(_: &Path) -> Result<(), String> {
        Ok(())
    }

    struct Folder {
        t: tempfile::TempDir,
        dir: PathBuf,
    }

    impl Folder {
        fn new() -> Folder {
            let t = tempfile::tempdir().unwrap();
            let dir = t.path().join("front");
            Folder { t, dir }
        }
        fn program(&self, content: &str) -> PathBuf {
            let exe = self.t.path().join(content);
            std::fs::write(&exe, content).unwrap();
            exe
        }
        fn read(&self, name: &str) -> String {
            std::fs::read_to_string(self.dir.join(name)).unwrap_or_default()
        }
        fn copies(&self) -> usize {
            beginning(&self.dir, COPY).len()
        }
    }

    #[test]
    fn the_names_run_a_copy_in_the_folder_and_a_foreign_file_is_never_replaced() {
        let f = Folder::new();
        let exe = f.program("one");
        std::fs::create_dir_all(&f.dir).unwrap();
        std::fs::write(f.dir.join("npm"), "mine").unwrap();
        let first = install(&f.dir, &exe, &["cargo", "npm"], &starts).unwrap();
        assert!(matches!(first.names[0].1, Installed::Made(_)), "{first:?}");
        assert!(
            matches!(first.names[1].1, Installed::Refused(_)),
            "{first:?}"
        );
        assert_eq!(f.read("npm"), "mine");
        // The folder needs nothing outside itself.
        std::fs::remove_file(&exe).unwrap();
        assert_eq!(f.read("cargo"), "one");
        let again = install(&f.dir, &f.program("one"), &["cargo"], &starts).unwrap();
        assert!(
            matches!(again.names[0].1, Installed::Present(_)),
            "{again:?}"
        );
    }

    #[test]
    fn a_renewal_moves_the_names_and_removes_the_copy_no_name_runs() {
        let f = Folder::new();
        install(&f.dir, &f.program("one"), &["cargo", "git"], &starts).unwrap();
        // Only one name is renewed: the copy the other still runs stays.
        install(&f.dir, &f.program("two"), &["cargo"], &starts).unwrap();
        assert_eq!(
            (f.read("cargo"), f.read("git"), f.copies()),
            ("two".into(), "one".into(), 2)
        );
        install(&f.dir, &f.program("two"), &["cargo", "git"], &starts).unwrap();
        assert_eq!((f.read("git"), f.copies()), ("two".into(), 1));
    }

    #[test]
    fn a_copy_that_does_not_start_leaves_the_names_as_they_were() {
        let f = Folder::new();
        install(&f.dir, &f.program("one"), &["cargo"], &starts).unwrap();
        let broken = |_: &Path| Err("exec format error".to_string());
        let why = install(&f.dir, &f.program("two"), &["cargo"], &broken).unwrap_err();
        assert!(why.contains("does not start"), "{why}");
        assert_eq!((f.read("cargo"), f.copies()), ("one".into(), 1));
    }

    #[test]
    fn a_damaged_copy_is_written_again() {
        let f = Folder::new();
        let exe = f.program("one");
        let done = install(&f.dir, &exe, &["cargo"], &starts).unwrap();
        std::fs::remove_file(&done.copy).unwrap();
        std::fs::write(&done.copy, "cut").unwrap();
        install(&f.dir, &exe, &["cargo"], &starts).unwrap();
        assert_eq!(f.read("cargo"), "one");
    }

    #[test]
    fn remove_takes_what_the_install_wrote_and_nothing_else() {
        let f = Folder::new();
        install(&f.dir, &f.program("one"), &["cargo", "git"], &starts).unwrap();
        std::fs::write(f.dir.join("npm"), "mine").unwrap();
        assert_eq!(names_in(&f.dir, Path::new("")), ["cargo", "git"]);
        let gone = remove(&f.dir, &["cargo", "npm", "git"]).unwrap();
        assert_eq!(gone.len(), 3, "{gone:?}");
        assert!(names_in(&f.dir, Path::new("")).is_empty());
        let left: Vec<String> = beginning(&f.dir, "")
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["npm"]);
    }
}

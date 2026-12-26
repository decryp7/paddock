//! `run front install <dir> [names]` and `run front remove <dir>`. The front is the folder's own: a copy of the installing program lies
//! in `<dir>` under its hash, and the names (`cargo`, `git`, ...) point at it, so nothing outside `<dir>` is needed to run them. A file
//! this module did not write is never replaced or removed.
//!
//! **Program and rules change together or not at all.** Everything is made ready and tried beside the old ones; then the names move, the
//! program's own name (`run`, which judges) last, and right behind it the caller's last step, the rename of the rules. When a step fails,
//! the names point back at the old program, which goes at the very end.
//!
//! A name is a link on Unix, so one whose copy is gone leads nowhere and a search along `PATH` passes over it; on Windows it is a hard
//! link, or a copy where the disk has none.

use paddock_env::held_lock::{Attempt, HeldLock, Mode};
use paddock_env::{There, there};
use paddock_proc::cleanup;
use std::hash::{DefaultHasher, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The names installed when none is given and the folder has none yet. Not git: a front costs each call of it over 5 ms (docs/benchmarks.md), and it is called often and by
/// other programs. Who wants it names it.
pub const DEFAULT_NAMES: &[&str] = &["cargo", "npm", "npx", "node", "rustup"];

/// The start of the file name of a copy.
const COPY: &str = "front-";
/// The start of the name of anything that is being made.
const NEW: &str = ".front-";

/// How long an install waits for another one. Both write a few files and ask a program three questions, which takes seconds.
const LONGEST_WAIT: Duration = Duration::from_secs(120);

/// What an install did.
#[derive(Debug)]
pub struct Done<T> {
    /// The copy the names run.
    pub copy: PathBuf,
    /// Each name in the order given, with whether it was moved to this copy.
    pub names: Vec<(PathBuf, bool)>,
    /// What the last step gave.
    pub last: T,
    /// Older copies that could not be deleted (on Windows one that still runs): the next install tries again.
    pub stay: Vec<String>,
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

/// Whether `name` is one that [`copy_name`] gives. Anything else is somebody's own file.
fn is_copy(name: &str) -> bool {
    let hash = name
        .strip_prefix(COPY)
        .and_then(|rest| rest.strip_suffix(std::env::consts::EXE_SUFFIX));
    hash.is_some_and(|hash| hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The copies in `dir`.
fn copies(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut found = beginning(dir, COPY)?;
    found.retain(|file| is_copy(&file.file_name().unwrap_or_default().to_string_lossy()));
    Ok(found)
}

/// Whether a copy lies in `dir`, as an install leaves it.
///
/// # Errors
///
/// When the folder cannot be looked through.
pub fn holds_a_copy(dir: &Path) -> std::io::Result<bool> {
    Ok(!copies(dir)?.is_empty())
}

/// Whether the copy `name` in `dir` is the program at `exe`.
///
/// # Errors
///
/// When one of them cannot be read, here and in every look below: that is no answer, and nothing is replaced or deleted on it.
pub fn is_the_copy(dir: &Path, name: &str, exe: &Path) -> std::io::Result<bool> {
    let by_name = exe.file_name().is_some_and(|own| own == name);
    Ok(by_name || same_content(&dir.join(name), exe)?)
}

/// Whether both are files, with the same content.
fn same_content(a: &Path, b: &Path) -> std::io::Result<bool> {
    let content = |file: &Path| match there(std::fs::metadata(file)) {
        There::Yes(what) if what.is_file() => copy_name(file).map(Some),
        There::Yes(_) | There::No => Ok(None),
        There::NotKnown(e) => Err(e),
    };
    let a = content(a)?;
    Ok(a.is_some() && a == content(b)?)
}

/// The files in `dir` whose names begin with `prefix`; none where there is no such folder.
fn beginning(dir: &Path, prefix: &str) -> std::io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let entries = match there(std::fs::read_dir(dir)) {
        There::Yes(entries) => entries,
        There::No => return Ok(found),
        There::NotKnown(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(prefix) {
            found.push(entry.path());
        }
    }
    Ok(found)
}

/// Where the link `link` leads; `None`: there is nothing, or something that is no link.
#[cfg(unix)]
fn leads_to(link: &Path) -> std::io::Result<Option<PathBuf>> {
    match there(std::fs::read_link(link)) {
        There::Yes(to) => Ok(Some(to)),
        There::No => Ok(None),
        There::NotKnown(e) if e.kind() == std::io::ErrorKind::InvalidInput => Ok(None),
        There::NotKnown(e) => Err(e),
    }
}

/// Whether the name `link` is one this module wrote: a link to a copy in its own folder (or to `exe`, as an earlier install made it); on
/// Windows a file with the content of such a copy or of `exe`.
fn ours(dir: &Path, link: &Path, exe: &Path) -> std::io::Result<bool> {
    #[cfg(unix)]
    {
        let _ = dir;
        Ok(leads_to(link)?.is_some_and(|to| {
            let beside = to.parent().is_some_and(|p| p.as_os_str().is_empty());
            (beside && is_copy(&to.to_string_lossy())) || to == exe
        }))
    }
    #[cfg(not(unix))]
    {
        Ok(target(dir, link)?.is_some() || same_content(exe, link)?)
    }
}

/// Whether the name `link` runs the copy `copy` now.
fn runs(link: &Path, copy: &Path) -> std::io::Result<bool> {
    #[cfg(unix)]
    {
        Ok(leads_to(link)?.is_some_and(|to| Some(to.as_os_str()) == copy.file_name()))
    }
    #[cfg(not(unix))]
    {
        same_content(link, copy)
    }
}

/// What the name `link` of ours runs now, in the form [`point`] takes; `None`: there is no such name.
fn target(dir: &Path, link: &Path) -> std::io::Result<Option<PathBuf>> {
    #[cfg(unix)]
    {
        let _ = dir;
        leads_to(link)
    }
    #[cfg(not(unix))]
    {
        for copy in copies(dir)? {
            if same_content(&copy, link)? {
                return Ok(Some(copy));
            }
        }
        Ok(None)
    }
}

/// Makes the name `link` in `dir` run `copy`. Beside its place and renamed onto it: the name is never missing.
fn point(dir: &Path, copy: &Path, link: &Path) -> std::io::Result<()> {
    let new = dir.join(file_name(&format!("{NEW}name-{}", std::process::id())));
    if let There::NotKnown(why) = there(std::fs::remove_file(&new)) {
        return Err(why);
    }
    #[cfg(unix)]
    let made = {
        // By its bare name, so that the folder can be moved.
        let beside = copy.parent() == Some(dir);
        let to = copy.file_name().filter(|_| beside).map(Path::new);
        std::os::unix::fs::symlink(to.unwrap_or(copy), &new)
    };
    #[cfg(not(unix))]
    let made = paddock_env::program_file::place(copy, &new).map(drop);
    let done = made.and_then(|()| std::fs::rename(&new, link));
    if done.is_err() {
        cleanup::remove_file_warn(&new);
    }
    done
}

/// Points each name back at what it ran before, and says for the error whether that went well.
fn put_back(dir: &Path, moved: &[(PathBuf, Option<PathBuf>)]) -> String {
    let mut said = String::new();
    for (link, before) in moved.iter().rev() {
        let done = match before {
            Some(copy) => point(dir, copy, link),
            None => std::fs::remove_file(link),
        };
        if let Err(e) = done {
            said += &format!(
                ". {} could NOT be put back and runs the new program: {e}",
                link.display()
            );
        }
    }
    if said.is_empty() {
        said = ". The program and the command rules are as they were".into();
    }
    said
}

/// The lock of the folder `dir`, held for a whole install or removal. Its file lies beside `dir` and stays there, empty: one that is removed
/// could be locked by two.
///
/// Whoever holds it may be killed at any step. Before the names move, the old pair holds; after the rules are renamed, the new one. Between
/// the two the new program judges by the old rules, or, when it does not understand them, refuses everything and names the line that
/// repairs it: never less than before. That line, or the next landing, ends the install; `run rules status` says that it did not end.
///
/// # Errors
///
/// When it cannot be locked, or another one holds it for too long.
pub fn lock(dir: &Path) -> Result<HeldLock, String> {
    let mut name = dir.file_name().unwrap_or_default().to_os_string();
    name.push(".lock");
    let path = dir.with_file_name(name);
    let said = |e: std::io::Error| format!("cannot lock {}: {e}", path.display());
    std::fs::create_dir_all(path.parent().unwrap_or(dir)).map_err(said)?;
    let mut options = std::fs::File::options();
    options.read(true).write(true).create(true).truncate(false);
    let mut file = options.open(&path).map_err(said)?;
    let started = Instant::now();
    let mut told = false;
    loop {
        match HeldLock::attempt(file, Mode::Exclusive).map_err(said)? {
            Attempt::Held(held) => return Ok(held),
            Attempt::Busy(_) if started.elapsed() > LONGEST_WAIT => {
                return Err(format!(
                    "another install or removal has held {} for {} s. Next: wait until it has ended, then run this again",
                    path.display(),
                    LONGEST_WAIT.as_secs()
                ));
            }
            Attempt::Busy(back) => file = back,
        }
        if !told {
            eprintln!(
                "run: waiting for another install or removal in {} (at most {} s)",
                dir.display(),
                LONGEST_WAIT.as_secs()
            );
            told = true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The names in `dir` that this module wrote, without the program's own.
///
/// # Errors
///
/// When one of them cannot be looked at.
pub fn names_in(dir: &Path, exe: &Path) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    for name in super::FRONTED {
        if ours(dir, &dir.join(file_name(name)), exe)? {
            names.push((*name).to_string());
        }
    }
    Ok(names)
}

/// Puts a copy of `exe` into `dir` that `works`, unless one is there.
fn copy_into(
    dir: &Path,
    exe: &Path,
    works: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let said = |what: &str, e: std::io::Error| format!("cannot {what} {}: {e}", dir.display());
    let copy = dir.join(copy_name(exe).map_err(|e| format!("cannot read {}: {e}", exe.display()))?);
    // conformance: dropped-error — a copy that cannot be read is written again
    if matches!(same_content(&copy, exe), Ok(true)) && works(&copy).is_ok() {
        return Ok(copy);
    }
    let new = dir.join(file_name(&format!("{NEW}new-{}", std::process::id())));
    paddock_env::program_file::place(exe, &new).map_err(|e| said("write into", e))?;
    let done = works(&new)
        .map_err(|why| format!("the new program does not work: {why}"))
        .and_then(|()| std::fs::rename(&new, &copy).map_err(|e| said("rename in", e)));
    // Under its new name it is not there any more.
    cleanup::remove_file_warn(&new);
    done.map(|()| copy)
}

/// Installs the front of `exe` into `dir` under each of `names`, all of them or none, and does the caller's `last` step behind them. `works`
/// tries a copy before a name runs it and says what is wrong with it. The caller holds the [`lock`].
///
/// # Errors
///
/// Why nothing has changed: the names run what they ran before.
pub fn install<T>(
    dir: &Path,
    exe: &Path,
    names: &[&str],
    works: &dyn Fn(&Path) -> Result<(), String>,
    last: impl FnOnce() -> Result<T, String>,
) -> Result<Done<T>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let mut stay = clear(dir);
    let links: Vec<PathBuf> = names.iter().map(|n| dir.join(file_name(n))).collect();
    let mut foreign = Vec::new();
    for link in &links {
        let looked = match there(std::fs::symlink_metadata(link)) {
            There::Yes(_) => ours(dir, link, exe).map(|ours| !ours),
            There::No => Ok(false),
            There::NotKnown(e) => Err(e),
        };
        let name = link.display().to_string();
        match looked {
            Ok(false) => {}
            Ok(true) => foreign.push(name),
            Err(e) => {
                return Err(format!(
                    "{name} could not be looked at, so it may be somebody's own file: {e}. Next: make it readable or move it away, and run this again"
                ));
            }
        }
    }
    if !foreign.is_empty() {
        return Err(format!(
            "not a name of the front, so it is left alone: {}. Next: move it out of the folder and run this again",
            foreign.join(", ")
        ));
    }
    let copy = copy_into(dir, exe, works)?;
    // The names that were moved, with what each ran before.
    let mut before = Vec::new();
    let steps = links.iter().try_for_each(|link| {
        let said = |e: std::io::Error| {
            format!(
                "cannot point {} at the new program: {e}. Next: end what runs through that folder, if the file is in use, and run this again",
                link.display()
            )
        };
        if runs(link, &copy).map_err(said)? {
            return Ok(());
        }
        let was = target(dir, link).map_err(said)?;
        point(dir, &copy, link).map_err(said)?;
        before.push((link.clone(), was));
        Ok(())
    });
    let last = steps.and_then(|()| last()).map_err(|why| {
        let left = put_back(dir, &before);
        // conformance: dropped-error — a copy that may be in use stays
        if matches!(used(dir, &copy, &runs), Ok(false)) {
            cleanup::remove_file_warn(&copy);
        }
        why + &left
    })?;
    let moved = |link: &PathBuf| before.iter().any(|(b, _)| b == link);
    let names = links.iter().map(|l| (l.clone(), moved(l))).collect();
    stay.extend(prune(dir, &runs));
    Ok(Done {
        copy,
        names,
        last,
        stay,
    })
}

/// Removes what an install that was killed has left half made, and says what stays and why.
fn clear(dir: &Path) -> Vec<String> {
    let said = |at: &Path, e: std::io::Error| format!("{}: {e}", at.display());
    let left = match beginning(dir, NEW) {
        Ok(left) => left,
        Err(e) => return vec![said(dir, e)],
    };
    let stays = left.iter().filter_map(|left| {
        // Of a link, the link itself.
        let gone = match there(left.symlink_metadata()) {
            There::Yes(of) if of.is_dir() => std::fs::remove_dir_all(left),
            There::Yes(_) => std::fs::remove_file(left),
            There::No => Ok(()),
            There::NotKnown(why) => Err(why),
        };
        Some(said(left, gone.err()?))
    });
    stays.collect()
}

/// How [`prune`] asks whether a name runs a copy: [`runs`], but for a test.
type Asks<'a> = &'a dyn Fn(&Path, &Path) -> std::io::Result<bool>;

/// Whether a name in `dir` runs `copy`.
fn used(dir: &Path, copy: &Path, runs: Asks<'_>) -> std::io::Result<bool> {
    let copies = copies(dir)?;
    for name in beginning(dir, "")? {
        if !copies.contains(&name) && runs(&name, copy)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Removes the copies that no name runs, and says what stays and why. All stay when one look fails: a name could still run any of them, and
/// one whose copy is gone lets the next tool on `PATH` run, without the rules.
fn prune(dir: &Path, runs: Asks<'_>) -> Vec<String> {
    let unused = || {
        let mut free = Vec::new();
        for copy in copies(dir)? {
            if !used(dir, &copy, runs)? {
                free.push(copy);
            }
        }
        std::io::Result::Ok(free)
    };
    match unused() {
        Ok(old) => {
            let stays = old.iter().filter_map(|copy| {
                let e = std::fs::remove_file(copy).err()?;
                Some(format!("{}: {e}", copy.display()))
            });
            stays.collect()
        }
        Err(e) => vec![format!(
            "every program in {}, because it is not known which of them the names run: {e}",
            dir.display()
        )],
    }
}

/// Removes the front from `dir`: the names among `names` that are ours, then the copies, then the file of the settings. What else is there
/// stays. Returns what was removed.
///
/// # Errors
///
/// When something cannot be looked at (then nothing is removed), or something of ours cannot be removed.
pub fn remove(dir: &Path, names: &[&str]) -> Result<Vec<PathBuf>, String> {
    let find = || {
        let mut found = Vec::new();
        for name in names {
            let link = dir.join(file_name(name));
            if ours(dir, &link, Path::new(""))? {
                found.push(link);
            }
        }
        found.extend(copies(dir)?);
        found.push(dir.join(super::settings::FILE));
        std::io::Result::Ok(found)
    };
    let found = find().map_err(|e| {
        format!(
            "nothing was removed: {} cannot be looked through: {e}. Next: make it readable and run this again",
            dir.display()
        )
    })?;
    let mut gone = Vec::new();
    let mut stays = clear(dir);
    for file in found {
        match there(std::fs::remove_file(&file)) {
            There::Yes(()) => gone.push(file),
            There::No => {}
            There::NotKnown(e) => stays.push(format!("{}: {e}", file.display())),
        }
    }
    if !stays.is_empty() {
        return Err(format!(
            "not all of the front could be removed. These stay: {}. Next: end what runs through that folder and run this again",
            stays.join("; ")
        ));
    }
    match there(std::fs::remove_dir(dir)) {
        There::Yes(()) | There::No => {}
        // It holds a file of somebody else.
        There::NotKnown(why) if why.kind() == std::io::ErrorKind::DirectoryNotEmpty => {}
        There::NotKnown(why) => log::warn!(
            "The front is removed, and its empty folder {} stays: {why}",
            dir.display()
        ),
    }
    Ok(gone)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn works(_: &Path) -> Result<(), String> {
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
        fn install(&self, content: &str, names: &[&str]) -> Result<Done<()>, String> {
            install(&self.dir, &self.program(content), names, &works, || Ok(()))
        }
        fn at(&self, name: &str) -> PathBuf {
            self.dir.join(file_name(name))
        }
        fn read(&self, name: &str) -> String {
            std::fs::read_to_string(self.at(name)).unwrap_or_default()
        }
        /// The contents of the programs that lie there.
        fn copies(&self) -> Vec<String> {
            let copies = copies(&self.dir).unwrap();
            let read = |c: &PathBuf| std::fs::read_to_string(c).unwrap();
            let mut all: Vec<String> = copies.iter().map(read).collect();
            all.sort();
            all
        }
    }

    #[test]
    fn the_names_run_a_copy_in_the_folder_which_needs_nothing_outside() {
        let f = Folder::new();
        let first = f.install("one", &["cargo", "run"]).unwrap();
        assert!(first.names.iter().all(|n| n.1), "{first:?}");
        std::fs::remove_file(f.t.path().join("one")).unwrap();
        assert_eq!(
            (f.read("cargo"), f.read("run")),
            ("one".into(), "one".into())
        );
        let again = f.install("one", &["cargo", "run"]).unwrap();
        assert!(again.names.iter().all(|n| !n.1), "{again:?}");
    }

    /// A foreign file under one name: nothing is changed, not even the other names.
    #[test]
    fn a_foreign_file_is_never_replaced_and_stops_the_whole_install() {
        let f = Folder::new();
        f.install("one", &["cargo"]).unwrap();
        std::fs::write(f.at("run"), "mine").unwrap();
        let why = install(
            &f.dir,
            &f.program("two"),
            &["cargo", "run"],
            &works,
            || -> Result<(), String> { panic!("the last step is not reached") },
        )
        .unwrap_err();
        assert!(
            why.contains("run") && why.contains("Next: move it"),
            "{why}"
        );
        assert_eq!(
            (f.read("run"), f.read("cargo")),
            ("mine".into(), "one".into())
        );
        assert_eq!(f.copies(), ["one"]);
    }

    #[test]
    fn a_renewal_leaves_no_older_program() {
        let f = Folder::new();
        for content in ["one", "two", "three", "three"] {
            f.install(content, &["cargo", "run"]).unwrap();
        }
        assert_eq!(
            (f.read("cargo"), f.copies()),
            ("three".into(), vec!["three".into()])
        );
        // One that cannot be deleted (here: a folder) is named, and stops nothing.
        std::fs::create_dir_all(f.dir.join(file_name("front-0000000000000000")).join("x")).unwrap();
        let done = f.install("four", &["cargo", "run"]).unwrap();
        let [stays] = &done.stay[..] else {
            panic!("{done:?}")
        };
        assert!(stays.contains("front-0000000000000000"), "{stays}");
    }

    /// Somebody's own file whose name only begins like a copy's.
    #[test]
    fn a_file_that_is_named_like_a_copy_stays_and_makes_no_front() {
        let f = Folder::new();
        std::fs::create_dir_all(&f.dir).unwrap();
        let own = ["front-end.sh", "front-0123456789abcdeg"].map(|n| f.dir.join(n));
        own.iter().for_each(|o| std::fs::write(o, "mine").unwrap());
        assert!(!holds_a_copy(&f.dir).unwrap());
        f.install("one", &["cargo"]).unwrap();
        f.install("two", &["cargo"]).unwrap();
        remove(&f.dir, &["cargo"]).unwrap();
        assert!(own.iter().all(|o| o.try_exists().unwrap()));
    }

    #[test]
    fn a_program_that_does_not_work_leaves_the_names_as_they_were() {
        let f = Folder::new();
        f.install("one", &["cargo"]).unwrap();
        let broken = |_: &Path| Err("exec format error".to_string());
        let why = install(&f.dir, &f.program("two"), &["cargo"], &broken, || Ok(())).unwrap_err();
        assert!(why.contains("exec format error"), "{why}");
        assert_eq!(
            (f.read("cargo"), f.copies()),
            ("one".into(), vec!["one".into()])
        );
    }

    /// The last step fails, or the way to one name is blocked: all names run the old program again, and a name that is new is gone.
    #[test]
    fn a_step_that_fails_puts_every_name_back() {
        let f = Folder::new();
        f.install("one", &["cargo", "run"]).unwrap();
        let names = ["cargo", "npm", "run"];
        let full = || -> Result<(), String> {
            assert_eq!(f.read("run"), "two", "the last step comes behind the names");
            Err("the disk is full".into())
        };
        let why = install(&f.dir, &f.program("two"), &names, &works, full).unwrap_err();
        assert_eq!(
            why,
            "the disk is full. The program and the command rules are as they were"
        );
        assert_eq!(
            (f.read("cargo"), f.read("run")),
            ("one".into(), "one".into())
        );
        assert!(std::fs::symlink_metadata(f.at("npm")).is_err() && f.copies() == ["one"]);

        // The program is ready, and then a folder stands where the name is renamed to.
        let block =
            |_: &Path| std::fs::create_dir_all(f.at("npm").join("x")).map_err(|e| e.to_string());
        let why = install(&f.dir, &f.program("two"), &names, &block, || Ok(())).unwrap_err();
        assert!(why.contains("npm") && why.contains("Next:"), "{why}");
        assert_eq!(
            (f.read("cargo"), f.read("run")),
            ("one".into(), "one".into())
        );
        assert_eq!(f.copies(), ["one"]);
    }

    #[test]
    fn a_damaged_copy_is_written_again_and_what_a_killed_install_left_goes() {
        let f = Folder::new();
        let done = f.install("one", &["cargo"]).unwrap();
        std::fs::remove_file(&done.copy).unwrap();
        std::fs::write(&done.copy, "cut").unwrap();
        std::fs::create_dir_all(f.dir.join(".front-check-1/.git")).unwrap();
        std::fs::write(f.dir.join(".front-new-1"), "half").unwrap();
        f.install("one", &["cargo"]).unwrap();
        assert_eq!(std::fs::read_to_string(&done.copy).unwrap(), "one");
        assert!(beginning(&f.dir, NEW).unwrap().is_empty());
    }

    #[test]
    fn remove_takes_what_the_install_wrote_and_nothing_else() {
        let f = Folder::new();
        f.install("one", &["cargo", "git"]).unwrap();
        std::fs::write(f.at("npm"), "mine").unwrap();
        let names = || names_in(&f.dir, Path::new("")).unwrap();
        assert_eq!(names(), ["cargo", "git"]);
        std::fs::write(f.dir.join(crate::front::settings::FILE), "{}").unwrap();
        let gone = remove(&f.dir, &["cargo", "npm", "git"]).unwrap();
        assert_eq!(gone.len(), 4, "{gone:?}");
        assert!(names().is_empty());
        assert_eq!(beginning(&f.dir, "").unwrap(), [f.at("npm")]);
    }

    /// A name that cannot be looked at may run the older program, so none goes. (No right makes a link unreadable and its folder writable, so
    /// the look is a stand-in here.)
    #[test]
    fn a_name_that_cannot_be_looked_at_keeps_every_program() {
        let f = Folder::new();
        f.install("one", &["cargo"]).unwrap();
        std::fs::write(f.dir.join(file_name("front-0000000000000001")), "old").unwrap();
        let fails = |link: &Path, copy: &Path| match link.ends_with(file_name("cargo")) {
            true => Err(std::io::Error::other("the disk does not answer")),
            false => runs(link, copy),
        };
        let stays = prune(&f.dir, &fails).join("\n");
        assert!(stays.contains("the disk does not answer"), "{stays}");
        assert_eq!(f.copies(), ["old", "one"]);
        assert!(prune(&f.dir, &runs).is_empty(), "the control");
        assert_eq!(f.copies(), ["one"]);
    }

    /// Gives `dir` the rights `mode` for the time of `then`; `None` for a user whom no right stops.
    #[cfg(unix)]
    fn with_rights<T>(dir: &Path, mode: u32, then: impl FnOnce() -> T) -> Option<T> {
        use std::os::unix::fs::PermissionsExt;
        let set = |mode| std::fs::set_permissions(dir, PermissionsExt::from_mode(mode)).unwrap();
        set(0o000);
        let stops = std::fs::read_dir(dir).is_err();
        set(mode);
        let said = stops.then(then);
        set(0o700);
        said
    }

    /// The folder may be entered and not listed: the names are renewed, and what could not be cleaned up is said.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_listed_is_said() {
        let f = Folder::new();
        f.install("one", &["cargo"]).unwrap();
        let Some((done, removed)) = with_rights(&f.dir, 0o300, || {
            (f.install("two", &["cargo"]), remove(&f.dir, &["cargo"]))
        }) else {
            paddock_testkit::not_measured!(
                "this user may read every folder. Next: run it as another user than root"
            );
        };
        let stay = done.unwrap().stay.join("\n");
        assert!(stay.contains("not known which of them"), "{stay}");
        let why = removed.unwrap_err();
        assert!(why.contains("nothing was removed"), "{why}");
        assert_eq!(
            (f.read("cargo"), f.copies()),
            ("two".into(), vec!["one".into(), "two".into()])
        );
    }

    /// The folder may be listed and nothing in it looked at.
    #[cfg(unix)]
    #[test]
    fn a_name_that_cannot_be_looked_at_is_not_free() {
        let f = Folder::new();
        f.install("one", &["cargo"]).unwrap();
        let Some((why, names)) = with_rights(&f.dir, 0o600, || {
            (
                f.install("two", &["cargo"]).unwrap_err(),
                names_in(&f.dir, Path::new("")),
            )
        }) else {
            paddock_testkit::not_measured!(
                "this user may read every folder. Next: run it as another user than root"
            );
        };
        assert!(
            why.contains("cargo") && why.contains("could not be looked at"),
            "{why}"
        );
        assert!(names.is_err(), "{names:?}");
    }
}

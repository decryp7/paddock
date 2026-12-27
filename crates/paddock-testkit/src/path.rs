//! Comparing and spelling paths in tests (ADR 0099), on [`paddock_env::winpath`].
//!
//! A test that builds an expected path as text, or compares path text, in the spelling of the OS it was written on fails on
//! another OS although the product is right: Windows spells one place with `\` or `/`, with or without `\\?\`, as `C:` or `c:`,
//! and Git bash prints it as `/c/...`. Compare with [`same_path`] or [`assert_same_path!`], build expected text with [`text`]
//! and expected paths with [`under`]; never with `format!("{}/x", p.display())` or `.replace('\\', "/")`.
//!
//! A `PATH`-like list is not covered: build it with `std::env::join_paths`, never by hand with `:` (Windows uses `;`).

use paddock_env::winpath;
use paddock_env::{Os, There, there};
use std::io;
use std::path::{Path, PathBuf};

/// Whether a file is at `path` (a link is followed). A look that fails is no answer: it panics with its cause, so that a test which
/// expects "no file" does not pass because nobody could look. For any kind: `path.try_exists().unwrap()`.
#[track_caller]
pub fn is_file(path: impl AsRef<Path>) -> bool {
    kind_at(path.as_ref()).is_some_and(|k| k.is_file())
}

/// Whether a folder is at `path` (a link is followed); a look that fails panics, as in [`is_file`].
#[track_caller]
pub fn is_dir(path: impl AsRef<Path>) -> bool {
    kind_at(path.as_ref()).is_some_and(|k| k.is_dir())
}

/// Whether a file is at `path`, for a search through folders that the kit did not choose (`PATH`): a place that cannot be looked at is no
/// hit, as for a shell, and is said on the errors.
pub(crate) fn finds_file(path: &Path) -> bool {
    found(path).is_some_and(|k| k.is_file())
}

/// [`finds_file`] for a folder.
pub(crate) fn finds_dir(path: &Path) -> bool {
    found(path).is_some_and(|k| k.is_dir())
}

fn found(path: &Path) -> Option<std::fs::FileType> {
    match there(path.metadata()) {
        There::Yes(found) => Some(found.file_type()),
        There::No => None,
        // A part of the way is a file: then nothing is below it.
        There::NotKnown(why) if why.kind() == std::io::ErrorKind::NotADirectory => None,
        There::NotKnown(why) => {
            eprintln!("{} could not be looked at: {why}", path.display());
            None
        }
    }
}

#[track_caller]
fn kind_at(path: &Path) -> Option<std::fs::FileType> {
    match there(path.metadata()) {
        There::Yes(found) => Some(found.file_type()),
        There::No => None,
        There::NotKnown(why) => panic!("{} could not be looked at: {why}", path.display()),
    }
}

/// A Git bash spelling (`/c/x`) read as `C:/x` on Windows, a path read as it is elsewhere.
fn read_bash(p: &Path, os: Os) -> PathBuf {
    match p.to_str() {
        Some(t) => PathBuf::from(winpath::from_git_bash(t, os)),
        None => p.to_path_buf(),
    }
}

/// Whether `actual` and `expected` name the same place on `os`: [`winpath::same`] (separators, `\\?\`, case). Only the EXPECTED
/// side may be written as a Git bash path (`/c/x` reads as `C:/x` on Windows): the product's own output in that spelling is a bug
/// this must show (run 8034: a path that Windows cannot open), so an `actual` of `/c/x` is not `C:/x`. For output that really comes
/// from Git bash use [`same_path_from_shell`]. Off Windows the comparison is exact. Lexical: nothing is opened.
pub fn same_path_on(actual: impl AsRef<Path>, expected: impl AsRef<Path>, os: Os) -> bool {
    winpath::same(actual.as_ref(), &read_bash(expected.as_ref(), os), os)
}

/// [`same_path_on`] for the running OS.
pub fn same_path(actual: impl AsRef<Path>, expected: impl AsRef<Path>) -> bool {
    same_path_on(actual, expected, Os::current())
}

/// [`same_path_on`] for an `actual` that a shell printed (Git bash's `pwd`, `$HOME`, `$RUNNER_TOOL_CACHE`): its Git bash spelling is
/// read as the drive path too.
pub fn same_path_from_shell_on(
    actual_from_shell: impl AsRef<Path>,
    expected: impl AsRef<Path>,
    os: Os,
) -> bool {
    same_path_on(read_bash(actual_from_shell.as_ref(), os), expected, os)
}

/// [`same_path_from_shell_on`] for the running OS.
pub fn same_path_from_shell(
    actual_from_shell: impl AsRef<Path>,
    expected: impl AsRef<Path>,
) -> bool {
    same_path_from_shell_on(actual_from_shell, expected, Os::current())
}

/// `path` as the tools print it on `os`: `/` separators and no `\\?\` prefix on Windows ([`winpath::lexical_text`]), a drive's root as
/// `C:/` (never the drive-relative `C:`), the text itself elsewhere.
pub fn text_on(path: impl AsRef<Path>, os: Os) -> String {
    let t = winpath::lexical_text(path.as_ref(), os);
    if os == Os::Windows && t.len() == 2 && t.ends_with(':') {
        format!("{t}/")
    } else {
        t
    }
}

/// [`text_on`] for the running OS. For building an expected line that a program printed.
pub fn text(path: impl AsRef<Path>) -> String {
    text_on(path, Os::current())
}

/// `base` joined with `rel` component by component; `rel` is written with `/` on every OS (`"a/b"`), and empty parts are skipped.
pub fn under(base: impl AsRef<Path>, rel: &str) -> PathBuf {
    rel.split('/')
        .filter(|c| !c.is_empty())
        .fold(base.as_ref().to_path_buf(), |p, c| p.join(c))
}

/// Every file below `dir`, in the order of their paths, for a look at a folder that another program works in: a file or folder that is gone
/// before it is read is left out, and `dir` itself may not be there yet. Every other error is a fault, so a folder that can't be read
/// never looks empty. A link is a file here and is not followed.
///
/// # Errors
///
/// What could not be read, with its path.
pub fn files_below(dir: impl AsRef<Path>) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut folders = vec![dir.as_ref().to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Some(entries) = unless_gone(&folder, std::fs::read_dir(&folder))? else {
            continue;
        };
        for entry in entries {
            let Some(entry) = unless_gone(&folder, entry)? else {
                continue;
            };
            let path = entry.path();
            match unless_gone(&path, entry.file_type())? {
                Some(kind) if kind.is_dir() => folders.push(path),
                Some(_) => found.push(path),
                None => {}
            }
        }
    }
    found.sort();
    Ok(found)
}

/// The files of [`files_below`] with what they hold; one that is gone before it is read is left out too.
///
/// # Errors
///
/// What could not be read, with its path.
pub fn contents_below(dir: impl AsRef<Path>) -> io::Result<Vec<(PathBuf, Vec<u8>)>> {
    contents_of(files_below(dir)?)
}

fn contents_of(files: Vec<PathBuf>) -> io::Result<Vec<(PathBuf, Vec<u8>)>> {
    let mut all = Vec::new();
    for file in files {
        if let Some(bytes) = unless_gone(&file, std::fs::read(&file))? {
            all.push((file, bytes));
        }
    }
    Ok(all)
}

/// `None` when there is nothing at `path` any more; every other error names the path.
fn unless_gone<T>(path: &Path, looked: io::Result<T>) -> io::Result<Option<T>> {
    match looked {
        Ok(found) => Ok(Some(found)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io::Error::new(
            e.kind(),
            format!("cannot read {}: {e}", path.display()),
        )),
    }
}

/// An absolute path on `os` made of `parts`, one folder name each: the drive root `C:\` on Windows, `/` elsewhere. For a test that
/// needs an invented absolute folder and no real one (a path validator, a pure function of path text): a Unix literal such as `"/srv/dt"`
/// is not absolute on Windows (no drive), so a test that passes one to `is_absolute` or `dev_targets_of` fails only there. No parts is the
/// root itself. Names only: a part holding a separator is a mistake, never split. Compare the result with [`same_path`], never as text.
pub fn abs_on<I, S>(parts: I, os: Os) -> PathBuf
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let root = if os == Os::Windows { "C:\\" } else { "/" };
    parts
        .into_iter()
        .fold(PathBuf::from(root), |p, c| p.join(c.as_ref()))
}

/// [`abs_on`] for the running OS. Where a real folder is wanted, build it under a [`crate::tempdir`] with [`under`] instead.
pub fn abs<I, S>(parts: I) -> PathBuf
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    abs_on(parts, Os::current())
}

/// The panic message of [`assert_same_path!`]: both spellings as given and as compared.
#[doc(hidden)]
pub fn mismatch(actual: &Path, expected: &Path, os: Os) -> String {
    format!(
        "paths differ\n  actual:   {}  (as text: {})\n  expected: {}  (as text: {})",
        actual.display(),
        winpath::lexical_text(actual, os),
        expected.display(),
        winpath::lexical_text(expected, os),
    )
}

/// Asserts that two paths name the same place ([`same_path`]); on failure prints both spellings and the normalised forms.
#[macro_export]
macro_rules! assert_same_path {
    ($actual:expr, $expected:expr $(,)?) => {{
        let actual = &$actual;
        let expected = &$expected;
        let a: &::std::path::Path = ::std::convert::AsRef::as_ref(actual);
        let e: &::std::path::Path = ::std::convert::AsRef::as_ref(expected);
        if !$crate::path::same_path(a, e) {
            panic!(
                "{}",
                $crate::path::mismatch(a, e, ::paddock_env::Os::current())
            );
        }
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_gone_before_it_is_read_is_left_out() {
        let d = crate::tempdir();
        assert!(files_below(d.path().join("not-yet")).unwrap().is_empty());
        std::fs::create_dir_all(d.path().join("a/b")).unwrap();
        let (one, two) = (d.path().join("a/b/one"), d.path().join("two"));
        std::fs::write(&one, "1").unwrap();
        std::fs::write(&two, "2").unwrap();
        let listed = files_below(d.path()).unwrap();
        assert_eq!(listed, [one.clone(), two.clone()]);
        std::fs::remove_file(&one).unwrap();
        assert_eq!(contents_of(listed).unwrap(), [(two, b"2".to_vec())]);
    }

    #[cfg(unix)]
    #[test]
    fn what_can_not_be_read_is_an_error_and_never_an_empty_folder() {
        let d = crate::tempdir();
        let folder = d.path().join("shut");
        std::fs::create_dir(&folder).unwrap();
        let file = folder.join("file");
        std::fs::write(&file, "x").unwrap();
        {
            let _shut = crate::shut_folder(&folder, 0o000);
            if std::fs::read_dir(&folder).is_ok() {
                crate::not_measured!(
                    "this account may read every folder",
                    "run it as a normal user"
                );
            }
            let why = files_below(d.path()).unwrap_err();
            assert_eq!(why.kind(), io::ErrorKind::PermissionDenied);
            assert!(why.to_string().contains("shut"), "{why}");
        }
        let _shut = crate::shut_folder(&file, 0o000);
        let why = contents_below(d.path()).unwrap_err();
        assert_eq!(why.kind(), io::ErrorKind::PermissionDenied);
        assert!(why.to_string().contains("file"), "{why}");
    }
}

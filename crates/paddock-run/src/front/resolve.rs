//! Finding the real tool: the first match for the name along `PATH` that is not the shim itself (the rustup way).

use paddock_env::{There, there};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// Names the fronts a call has come through already (their files, as a list like `PATH`). Two builds of the front are two files, and neither
/// knows the other as itself: without this they start each other for ever.
pub const PASSED_VAR: &str = "DEVKIT_FRONT_PASSED";

/// What identifies the running shim and the ones before it, so none is found as the "real" tool.
#[derive(Debug, Clone)]
pub struct Own {
    /// The program files of the fronts of this call: the running one ([`std::env::current_exe`]) first.
    exes: Vec<PathBuf>,
    /// The same as one text: what the next front of this call is told in [`PASSED_VAR`].
    passed: OsString,
    /// The folder the shim was started from when its path was explicit (`<dir>/cargo` and not a bare `cargo`).
    invoked_dir: Option<PathBuf>,
}

impl Own {
    /// The running front `exe`, behind the ones that `passed` ([`PASSED_VAR`]) names.
    ///
    /// # Errors
    ///
    /// When the front doesn't know its own file, or the next front could not be told of it: then it can't be told from the real tool, and
    /// fronts could start each other again and again.
    pub fn new(
        exe: std::io::Result<PathBuf>,
        invoked_dir: Option<PathBuf>,
        passed: Option<&OsStr>,
    ) -> Result<Own, String> {
        let exe = exe.map_err(|why| {
            format!(
                "this front does not know its own file, so it could start itself instead of the real tool: {why}. Next: run the tool by its full path, and install the front again"
            )
        })?;
        let mut exes = vec![paddock_env::winpath::real_or_given(&exe)];
        for p in passed.map(std::env::split_paths).into_iter().flatten() {
            if !p.as_os_str().is_empty() && !exes.contains(&p) {
                exes.push(p);
            }
        }
        let passed = std::env::join_paths(&exes).map_err(|why| {
            format!(
                "the next front could not be told of {}, so the two could start each other instead of the real tool: {why}. Next: run the tool by its full path, and install the front in a folder whose name is without that character",
                exes[0].display()
            )
        })?;
        Ok(Own {
            exes,
            passed,
            invoked_dir,
        })
    }

    /// What the next front of this call is told in [`PASSED_VAR`].
    pub fn passed(&self) -> &OsStr {
        &self.passed
    }
}

/// The file names a tool may have in a folder on this OS.
fn names(tool: &str) -> Vec<String> {
    if cfg!(windows) {
        ["exe", "cmd", "bat", "com"]
            .iter()
            .map(|e| format!("{tool}.{e}"))
            .collect()
    } else {
        vec![tool.to_string()]
    }
}

/// Whether `p` is a program. A file on the way to it is an answer too: then nothing is there.
fn is_runnable(p: &Path) -> std::io::Result<bool> {
    let of = match there(std::fs::metadata(p)) {
        There::Yes(of) => of,
        There::No => return Ok(false),
        There::NotKnown(why) if why.kind() == std::io::ErrorKind::NotADirectory => {
            return Ok(false);
        }
        There::NotKnown(why) => return Err(why),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Ok(of.is_file() && of.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    Ok(of.is_file())
}

/// Whether two paths are the same file: the same device and inode on Unix (a link or a hard link to the shim), the same real path or
/// the same size and bytes on Windows (the shim there is a copy). One that is not there is no other's.
///
/// # Errors
///
/// When one of the two cannot be looked at: then nobody knows.
pub(crate) fn same_file(a: &Path, b: &Path) -> std::io::Result<bool> {
    #[cfg(not(unix))]
    if paddock_env::winpath::real_or_given(a) == paddock_env::winpath::real_or_given(b) {
        return Ok(true);
    }
    let of = |path: &Path| match there(std::fs::metadata(path)) {
        There::Yes(of) => Ok(Some(of)),
        There::No => Ok(None),
        There::NotKnown(why) => Err(why),
    };
    let (Some(x), Some(y)) = (of(a)?, of(b)?) else {
        return Ok(false);
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(x.dev() == y.dev() && x.ino() == y.ino())
    }
    #[cfg(not(unix))]
    Ok(x.len() == y.len() && std::fs::read(a)? == std::fs::read(b)?)
}

/// The program that `tool` runs when it is found in the folder `dir`.
pub(super) fn tool_in(dir: &Path, tool: &str) -> Option<PathBuf> {
    names(tool)
        .into_iter()
        .map(|n| dir.join(n))
        // conformance: dropped-error — a file that nobody can look at is passed over, as the system passes it over when it starts a program by name
        .find(|file| is_runnable(file).is_ok_and(|yes| yes))
}

/// The real `tool`: the first runnable file with its name in a `path` folder that is neither the shim's own folder nor a shim of this call.
///
/// # Errors
///
/// When there is none, which the caller says with the next step: the files that were passed over because nobody could look at them, or tell
/// whether they are this shim again, each with the reason.
pub fn find_real(tool: &str, path: &OsStr, own: &Own) -> Result<PathBuf, Vec<String>> {
    let mut unsure = Vec::new();
    let skip = own
        .invoked_dir
        .as_deref()
        .map(paddock_env::winpath::real_or_given);
    for dir in std::env::split_paths(path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if skip
            .as_deref()
            .is_some_and(|s| paddock_env::winpath::real_or_given(&dir) == s)
        {
            continue;
        }
        for n in names(tool) {
            let cand = dir.join(n);
            match is_runnable(&cand) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(why) => {
                    unsure.push(format!("{} cannot be looked at: {why}", cand.display()));
                    continue;
                }
            }
            let own = own.exes.iter().try_fold(false, |own, exe| {
                Ok::<_, std::io::Error>(own || same_file(&cand, exe)?)
            });
            match own {
                Ok(true) => {}
                Ok(false) => return Ok(cand),
                // Taken for the shim: one that starts itself would never end.
                Err(why) => unsure.push(format!(
                    "whether {} is this front is not known: {why}",
                    cand.display()
                )),
            }
        }
    }
    Err(unsure)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn exe_in(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn joined(dirs: &[&Path]) -> std::ffi::OsString {
        std::env::join_paths(dirs).unwrap()
    }

    #[test]
    fn a_front_that_does_not_know_its_own_file_is_no_front() {
        let gone = std::io::Error::other("it was deleted");
        let why = Own::new(Err(gone), None, None).unwrap_err();
        assert!(why.contains("it was deleted"), "{why}");
    }

    #[test]
    fn the_real_tool_is_found_past_the_shims_folder() {
        let t = tempfile::tempdir().unwrap();
        let (shims, real) = (t.path().join("shims"), t.path().join("real"));
        std::fs::create_dir_all(&shims).unwrap();
        std::fs::create_dir_all(&real).unwrap();
        let me = exe_in(t.path(), "run");
        symlink(&me, shims.join("cargo")).unwrap();
        let want = exe_in(&real, "cargo");
        let own = Own::new(Ok(me.clone()), Some(shims.clone()), None).unwrap();
        assert_eq!(
            find_real("cargo", &joined(&[&shims, &real]), &own),
            Ok(want)
        );
    }

    #[test]
    fn a_link_to_the_shim_is_never_the_real_tool_even_when_its_folder_is_not_known() {
        let t = tempfile::tempdir().unwrap();
        let (shims, real) = (t.path().join("shims"), t.path().join("real"));
        std::fs::create_dir_all(&shims).unwrap();
        std::fs::create_dir_all(&real).unwrap();
        let me = exe_in(t.path(), "run");
        symlink(&me, shims.join("cargo")).unwrap();
        let want = exe_in(&real, "cargo");
        let own = Own::new(Ok(me.clone()), None, None).unwrap();
        assert_eq!(
            find_real("cargo", &joined(&[&shims, &real]), &own),
            Ok(want)
        );
    }

    #[test]
    fn nothing_but_the_shim_on_the_path_finds_nothing() {
        let t = tempfile::tempdir().unwrap();
        let shims = t.path().join("shims");
        std::fs::create_dir_all(&shims).unwrap();
        let me = exe_in(t.path(), "run");
        symlink(&me, shims.join("cargo")).unwrap();
        let own = Own::new(Ok(me.clone()), None, None).unwrap();
        assert_eq!(
            find_real("cargo", &joined(&[&shims]), &own),
            Err(Vec::new())
        );
        // A file that is not executable is not a tool either.
        let plain = t.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::write(plain.join("cargo"), "x").unwrap();
        assert_eq!(
            find_real("cargo", &joined(&[&plain]), &own),
            Err(Vec::new())
        );
    }

    /// Whether it is the shim itself nobody can tell: started, it could start itself without an end.
    #[test]
    fn a_tool_that_may_be_the_shim_is_passed_over_and_named() {
        let t = tempfile::tempdir().unwrap();
        let round = t.path().join("round");
        symlink(&round, &round).unwrap();
        let cargo = exe_in(t.path(), "cargo");
        let own = Own::new(Ok(round.clone()), None, None).unwrap();
        let unsure = find_real("cargo", &joined(&[t.path()]), &own).unwrap_err();
        assert_eq!(unsure.len(), 1, "{unsure:?}");
        assert!(
            unsure[0].contains(&cargo.display().to_string()),
            "{unsure:?}"
        );
        // A tool that nobody can look at is named too, and the search goes on behind it.
        let blind = t.path().join("npm");
        symlink(&blind, &blind).unwrap();
        let unsure = find_real("npm", &joined(&[t.path()]), &own).unwrap_err();
        assert!(
            unsure[0].contains("npm cannot be looked at: "),
            "{unsure:?}"
        );
        let behind = t.path().join("behind");
        std::fs::create_dir(&behind).unwrap();
        let npm = exe_in(&behind, "npm");
        let own = Own::new(Ok(t.path().join("gone")), None, None).unwrap();
        assert_eq!(
            find_real("npm", &joined(&[&cargo, t.path(), &behind]), &own),
            Ok(npm)
        );
        // One that is gone is no other's.
        let own = Own::new(Ok(t.path().join("gone")), None, None).unwrap();
        assert_eq!(find_real("cargo", &joined(&[t.path()]), &own), Ok(cargo));
    }
}

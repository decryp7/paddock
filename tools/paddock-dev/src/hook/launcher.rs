//! `dev hooks install-launcher`: put `scripts/run-latest.sh` at one fixed machine-local place, `<PADDOCK_DEV_HOME or ~/.paddock-dev>/bin/
//! run-latest.sh` (build decision 801). Agent hooks, git hooks and CI steps call that path, so a main checkout that is not updated no
//! longer decides which hook version runs: the launcher then exports the script it is asked for from `origin/main` itself.
//!
//! The text is read from `base:scripts/run-latest.sh` (default `origin/main`), never from the working tree, unless `--local`. It is
//! written by an atomic rename and executable, and a stamp beside it (`run-latest.stamp.json`) names its source: the base, the commit
//! and the git object id of the file. Running it again replaces both. Kept file `run-latest-launcher` of docs/kept-folders.toml.
//!
//! The launcher takes its lock through `scripts/shell-lock.sh` (decision 871), which it finds beside itself, so the installed folder
//! gets that file too, read and written the same way and placed before the launcher: a launcher is never installed without it.

use crate::input_hash::{Exec, Real};
use clap::Args;
use paddock_cli::{CliError, Report};
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The launcher's path in the repository.
pub const SOURCE_PATH: &str = "scripts/run-latest.sh";
/// The shared kernel lock the launcher sources from the folder beside it.
pub const HELPER_PATH: &str = "scripts/shell-lock.sh";
/// The installed helper's name.
pub const HELPER_NAME: &str = "shell-lock.sh";
/// The installed file's name.
pub const FILE_NAME: &str = "run-latest.sh";
/// The stamp's file name.
pub const STAMP_NAME: &str = "run-latest.stamp.json";

/// Arguments of `hooks install-launcher`.
#[derive(Args)]
pub struct LauncherArgs {
    /// Install the working tree's file instead of the one at the base revision. The stamp says so.
    #[arg(long)]
    local: bool,
    /// The repository root (default: the top level of the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// The revision the launcher is read from.
    #[arg(long, default_value = "origin/main")]
    base: String,
}

/// Where the launcher goes: `<home>/bin/run-latest.sh`.
pub fn dest_of(home: &Path) -> PathBuf {
    home.join("bin").join(FILE_NAME)
}

/// Runs the command for the real machine: the repository from `--root` or the current folder, the home from the environment.
pub fn command(a: &LauncherArgs) -> Result<Report, CliError> {
    let cwd = std::env::current_dir().unwrap_or_default();
    let root = match &a.root {
        Some(r) => r.clone(),
        None => PathBuf::from(
            Real.run("git", &["rev-parse", "--show-toplevel"], &cwd, None)
                .map_err(|e| e.with_hint("Run ./dev hooks install-launcher inside the Paddock repository."))?
                .trim(),
        ),
    };
    let env: HashMap<String, String> = paddock_env::vars().collect();
    let home = crate::tool_cache::home(&env)
        .map_err(|e| CliError::failure(e).with_hint("Set PADDOCK_DEV_HOME or HOME, then run ./dev hooks install-launcher."))?;
    install(&Real, &root, &a.base, a.local, &home)
}

/// Installs the launcher into `home` and returns what was done.
pub fn install(exec: &dyn Exec, root: &Path, base: &str, local: bool, home: &Path) -> Result<Report, CliError> {
    let next = "Run git fetch origin, or pass --local to install the working tree's file.";
    // (text, object id) of a repository file: the working tree's with --local, else the base revision's.
    let read = |path: &str| -> Result<(String, String), CliError> {
        if local {
            let text = std::fs::read_to_string(root.join(path))
                .map_err(|e| CliError::failure(format!("{path} cannot be read in {}: {e}.", root.display())).with_hint(next))?;
            let blob = exec.run("git", &["hash-object", path], root, None)?;
            Ok((text, blob.trim().to_string()))
        } else {
            let spec = format!("{base}:{path}");
            let text = exec
                .run("git", &["show", &spec], root, None)
                .map_err(|e| CliError::failure(format!("{spec} cannot be read ({}).", e.message.trim())).with_hint(next))?;
            let blob = exec.run("git", &["rev-parse", "--verify", &spec], root, None)?;
            Ok((text, blob.trim().to_string()))
        }
    };
    let (text, blob) = read(SOURCE_PATH)?;
    let (helper, helper_blob) = read(HELPER_PATH)?;
    let commit = if local {
        String::new()
    } else {
        exec.run("git", &["rev-parse", "--verify", &format!("{base}^{{commit}}")], root, None)?
            .trim()
            .to_string()
    };
    if !text.starts_with("#!") {
        return Err(CliError::failure(format!(
            "{SOURCE_PATH} does not start with a shebang line, so it is not the launcher."
        ))
        .with_hint("Check the path and the base revision."));
    }
    let dest = dest_of(home);
    let dir = dest.parent().unwrap_or(home);
    std::fs::create_dir_all(dir)
        .map_err(|e| CliError::failure(format!("cannot make {}: {e}.", dir.display())).with_hint("Fix the folder's permissions."))?;
    let helper_dest = dir.join(HELPER_NAME);
    super::install::place_bytes(helper.as_bytes(), &helper_dest, false).map_err(|e| {
        CliError::failure(format!("cannot write {}: {e}.", helper_dest.display())).with_hint("Fix the folder's permissions.")
    })?;
    super::install::place_bytes(text.as_bytes(), &dest, true)
        .map_err(|e| CliError::failure(format!("cannot write {}: {e}.", dest.display())).with_hint("Fix the folder's permissions."))?;
    let stamp_path = dir.join(STAMP_NAME);
    let stamp = json!({ "source": SOURCE_PATH, "base": if local { "working tree" } else { base }, "commit": commit, "blob": blob, "helper": HELPER_PATH, "helper_blob": helper_blob });
    paddock_env::write_atomic(&stamp_path, format!("{stamp:#}\n").as_bytes(), false).map_err(|e| {
        CliError::failure(format!("cannot write {}: {e}.", stamp_path.display())).with_hint("Fix the folder's permissions.")
    })?;
    let kind = if local {
        "working tree".to_string()
    } else {
        format!("{base} ({})", commit.get(..9).unwrap_or(&commit))
    };
    Ok(Report::new(
        json!({ "launcher": dest.display().to_string(), "helper": helper_dest.display().to_string(), "stamp": stamp_path.display().to_string(), "blob": blob, "commit": commit, "local": local }),
        format!(
            "launcher  {} ({} bytes, from {kind}, object {}), with {}\n",
            dest.display(),
            text.len(),
            blob.get(..9).unwrap_or(&blob),
            helper_dest.display()
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository with the launcher committed on `main`, and a home of its own: nothing outside the temporary folder is read or written.
    fn repo(text: &str) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("repo");
        let home = d.path().join("home");
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::write(root.join(SOURCE_PATH), text).unwrap();
        std::fs::write(root.join(HELPER_PATH), "shell_lock_take() { :; }\n").unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["add", "-A"],
            vec!["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "x"],
        ] {
            let ok = crate::git_env::git()
                .args(&args)
                .current_dir(&root)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        }
        (d, root, home)
    }

    #[test]
    fn it_installs_the_committed_text_executable_with_a_stamp_and_a_rerun_replaces_it() {
        let (_d, root, home) = repo("#!/bin/bash\necho one\n");
        install(&Real, &root, "main", false, &home).unwrap();
        let dest = dest_of(&home);
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "#!/bin/bash\necho one\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&dest).unwrap().permissions().mode() & 0o111, 0o111);
        }
        let stamp: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(home.join("bin").join(STAMP_NAME)).unwrap()).unwrap();
        assert_eq!(stamp["blob"].as_str().unwrap().len(), 40);
        assert_eq!(stamp["base"], "main");
        // the working tree changes without a commit: the installed text is still the committed one
        std::fs::write(root.join(SOURCE_PATH), "#!/bin/bash\necho edited\n").unwrap();
        install(&Real, &root, "main", false, &home).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "#!/bin/bash\necho one\n");
        // --local takes the working tree and says so
        install(&Real, &root, "main", true, &home).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "#!/bin/bash\necho edited\n");
        let stamp: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(home.join("bin").join(STAMP_NAME)).unwrap()).unwrap();
        assert_eq!(stamp["base"], "working tree");
        assert_eq!(
            std::fs::read_to_string(home.join("bin").join(HELPER_NAME)).unwrap(),
            "shell_lock_take() { :; }\n",
            "the helper the launcher sources is installed beside it"
        );
        assert_eq!(std::fs::read_dir(home.join("bin")).unwrap().count(), 3, "no temporary file is left");
    }

    #[test]
    fn a_missing_revision_or_a_file_that_is_no_script_is_refused_with_a_next_step() {
        let (_d, root, home) = repo("not a script\n");
        let e = install(&Real, &root, "origin/main", false, &home).unwrap_err();
        assert!(e.to_string().contains("cannot be read"), "{e}");
        let e = install(&Real, &root, "main", false, &home).unwrap_err();
        assert!(e.to_string().contains("shebang"), "{e}");
        assert!(!dest_of(&home).exists());
    }
}

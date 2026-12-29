//! Where this machine keeps its development folders, derived and never named (rule 40). On 2026-11-14 the dev data moved to
//! another disk and every hard-coded disk path went stale: `./dev disk` and
//! `./dev load` looked at disks that were gone.
//!
//! - The dev-targets folder (worktrees, build folders, scratch, the disk index): `PADDOCK_DEV_TARGETS`, else the parent of the
//!   worktree root (git config `paddock.worktreeRoot`, then `PADDOCK_WORKTREE_ROOT`, as [`crate::worktree::ops::resolve_root`]).
//! - The dev disk: the parent of the dev-targets folder; the test VMs (`PADDOCK_VM_DATA`, else `<dev disk>/vm-data`) and the test
//!   machines' lock (`PADDOCK_VM_LOCK_ROOT`, else `<dev disk>/ci/locks/test-machines`) are below it.
//! - The main checkout: the folder that holds the git common directory ([`Repo::discover`]).
//!
//! `./dev places` prints them for the scripts (vm-lock, wp0-run); `--pinned` reads only the
//! repository's own git config (`git config --local`) and ignores every variable `./dev places` itself reads. Its trust, said
//! plainly: on Unix git runs with an otherwise empty environment and a fixed PATH of `/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin`,
//! so no variable picks the git or the config it reads; `/usr/local/bin` and `/opt/homebrew/bin` are writable by the user, so a
//! program the user put there is trusted. It guards against mistakes, not against the user (the Windows test VM's guards: the
//! user's own VMs must never be targeted by accident). On Windows `--pinned` is refused: nothing runs it there (its callers are
//! the Mac host's VM scripts) and Windows has no fixed system folder to take git from.
//! Each fails closed with the next step when it cannot be derived. Nothing is created here: the caller says what it asks for
//! ([`For`]), and makes its folder itself. The one other copy of the rule is the hooks'
//! `.claude/hooks/lib/paddockpaths.py` (hooks run before any binary is built; docs/known-copies.toml, `dev-places`;
//! .claude/hooks/paddockpaths-parity.test.sh runs both on one table). The layout itself is described once, in docs/dev-setup.md.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::kept_names::For;
use crate::worktree::git::Repo;
use clap::Args;
use paddock_ci_config::settings::{PADDOCK_DEV_TARGETS, PADDOCK_TRIAL_DIR, PADDOCK_VM_DATA, PADDOCK_VM_LOCK_ROOT, PADDOCK_WORKTREE_ROOT};
use paddock_cli::{CliError, Report};
use serde_json::json;
use std::path::{Path, PathBuf};

/// The environment variable that names the dev-targets folder outright.
pub const DEV_TARGETS_ENV: &str = PADDOCK_DEV_TARGETS.name;

const HINT: &str = "Run `git config paddock.worktreeRoot <dev-targets>/wt` once in the main checkout (docs/dev-setup.md), or set \
                    PADDOCK_DEV_TARGETS to the folder that holds the worktrees, build folders and scratch.";

/// The environment variable that names the trial scratch folder outright (`ci dispatch --trial`, `ci trial-prune`, `merge sync-member`).
pub const TRIAL_DIR_ENV: &str = PADDOCK_TRIAL_DIR.name;

/// The trial scratch folder (the tool's own clone and askpass program for trial refs): `--trial-dir`, then git config
/// `paddock.trialDir`, then `PADDOCK_TRIAL_DIR`, then `<dev-targets>/trials` ([`dev_targets`]); the one resolver every command that
/// pushes or prunes trial refs uses. Refused only when no source resolves.
pub fn trial_dir(purpose: For, from: &Path, flag: Option<&Path>, env: &dyn Fn(&str) -> Option<String>) -> Result<PathBuf, CliError> {
    let not_known =
        |why: String| CliError::failure(format!("The folder for trials is not known: {why}.")).with_hint("Pass --trial-dir <folder>.");
    let config = match Repo::discover(from) {
        // The flag comes first, so git's setting is not asked for: it helps where git cannot say it.
        _ if flag.is_some_and(|f| !f.as_os_str().is_empty()) => None,
        Ok(repo) => repo
            .git()
            .setting(&[], "paddock.trialDir")
            .map_err(|why| not_known(why.to_string()))?,
        Err(why) if crate::git::repository_above(from).is_some() => {
            return Err(not_known(format!("git cannot say its setting: {why}")));
        }
        // conformance: dropped-error — there is no repository here, so there is no setting of one
        Err(_) => None,
    };
    trial_dir_of(flag, config, env(TRIAL_DIR_ENV), || {
        dev_targets(purpose, from, env).map(|d| d.join("trials"))
    })
}

/// The pure rule of [`trial_dir`]: the first of the flag, the git config value and the variable that is set and not empty, else `default`.
fn trial_dir_of(
    flag: Option<&Path>,
    config: Option<String>,
    env: Option<String>,
    default: impl FnOnce() -> Result<PathBuf, CliError>,
) -> Result<PathBuf, CliError> {
    if let Some(f) = flag.filter(|f| !f.as_os_str().is_empty()) {
        return Ok(f.to_path_buf());
    }
    if let Some(v) = [config, env].into_iter().flatten().find(|v| !v.trim().is_empty()) {
        return Ok(PathBuf::from(v.trim()));
    }
    default().map_err(|e| {
        CliError::usage(
            "The trial folder cannot be resolved: no --trial-dir, no `paddock.trialDir`, no PADDOCK_TRIAL_DIR and no dev-targets folder.",
        )
        .with_hint(format!(
            "{} Or set PADDOCK_TRIAL_DIR / `git config paddock.trialDir` to a folder on a data drive.",
            e.message
        ))
    })
}

/// The dev-targets folder of the repository at `from`, for the `purpose` named (see the module doc), or why it cannot be derived.
pub fn dev_targets(purpose: For, from: &Path, env: &dyn Fn(&str) -> Option<String>) -> Result<PathBuf, CliError> {
    match Repo::discover(from) {
        Ok(repo) => dev_targets_in(purpose, &repo, env),
        Err(outside) => dev_targets_of(
            set(env),
            env(PADDOCK_WORKTREE_ROOT.name).filter(|v| !v.is_empty()).map(PathBuf::from),
        )
        .map_err(|mut e| {
            e.message = format!("{} (no repository was asked: {outside})", e.message);
            e
        }),
    }
}

/// What [`DEV_TARGETS_ENV`] names.
fn set(env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    env(DEV_TARGETS_ENV).filter(|v| !v.trim().is_empty())
}

/// [`dev_targets`] of the repository itself. A setting that cannot be read is an error, not one that is missing.
pub fn dev_targets_in(purpose: For, repo: &Repo, env: &dyn Fn(&str) -> Option<String>) -> Result<PathBuf, CliError> {
    let set = set(env);
    let root = match &set {
        Some(_) => None,
        None => crate::worktree::ops::root_setting(purpose, repo, env)?,
    };
    dev_targets_of(set, root)
}

/// The dev-targets folder from the repository's own git config alone (`git config --local`; on Unix git runs with an empty
/// environment and the fixed PATH of the module doc, whose `/usr/local/bin` and `/opt/homebrew/bin` the user can write to). No
/// variable of `./dev places` moves it. For the guards of the Windows test VM, which run on the Mac host; refused on Windows.
fn dev_targets_pinned(from: &Path) -> Result<PathBuf, CliError> {
    if let Some(why) = pinned_unsupported() {
        return Err(CliError::usage(why));
    }
    dev_targets_of(None, pinned_worktree_root(from)?)
}

/// Why `--pinned` is refused on this platform: on Windows, with the cause and the next step; elsewhere `None`.
pub fn pinned_unsupported() -> Option<&'static str> {
    cfg!(windows).then_some(
        "`./dev places --pinned` is not supported on Windows: it runs git from fixed system folders, which Windows does not have, \
         and its only callers (the Windows test VM's guards) run on the Mac host. Next step: run it on the Mac host, or use \
         `./dev places` without --pinned.",
    )
}

#[cfg(not(windows))]
fn root_not_known(why: &str) -> CliError {
    CliError::failure(format!("The worktree root is not known: {why}."))
        .with_hint("Look at `git config --local --get paddock.worktreeRoot`, then run this again.")
}

#[cfg(not(windows))]
fn pinned_worktree_root(from: &Path) -> Result<Option<PathBuf>, CliError> {
    let mut ask = |args: &[&str]| {
        let mut cmd = crate::git_env::git();
        paddock_env::clear_env(&mut cmd, &[]);
        cmd.env("PATH", "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin");
        cmd.arg("-C").arg(from).args(args);
        let limits = paddock_proc::Limits::hang_guarded().max_output(1 << 16);
        let out = paddock_proc::run_bounded(cmd, limits).map_err(|e| format!("git cannot be run: {e}"))?;
        crate::git_ask::Said::of(&out).map_err(|cut| cut.to_string())
    };
    let set = crate::git_ask::setting(&mut ask, &["--local"], "paddock.worktreeRoot").map_err(|why| root_not_known(&why))?;
    Ok(set.filter(|v| !v.is_empty()).map(PathBuf::from))
}

#[cfg(windows)]
fn pinned_worktree_root(_from: &Path) -> Result<Option<PathBuf>, CliError> {
    Ok(None)
}

/// Where a release of a program that is never installed is kept by hand: `<dev-targets>/tools-local/<name>-<version>/<name>`. `None`: the
/// dev-targets folder is not known.
pub fn local_tool(from: &Path, env: &dyn Fn(&str) -> Option<String>, name: &str, version: &str) -> Option<PathBuf> {
    let targets = crate::log_text::or_warn(
        dev_targets(For::Reading("a program that a person keeps there by hand"), from, env),
        &format!("whether {name} is kept on this machine is not known"),
    )?;
    let kept = targets.join("tools-local").join(format!("{name}-{version}"));
    Some(kept.join(name).with_extension(std::env::consts::EXE_EXTENSION))
}

/// The pure rule (the hooks' copy is `paddockpaths.dev_targets_of`, heavy's is `heavy::capture::dev_targets_of`): the named folder
/// (absolute, not `/`, no `..`), else the parent of the worktree root (absolute, no `..`, and the parent is not `/`); a trailing `/` is dropped.
fn dev_targets_of(set: Option<String>, worktree_root: Option<PathBuf>) -> Result<PathBuf, CliError> {
    let (path, from) = match (set, worktree_root) {
        (Some(v), _) => (PathBuf::from(trim_slash(v.trim())), DEV_TARGETS_ENV.to_string()),
        (None, Some(root)) => {
            let parent = root
                .parent()
                .filter(|p| p.parent().is_some())
                .map(Path::to_path_buf)
                .ok_or_else(|| {
                    CliError::usage(format!(
                        "The worktree root {} has no parent folder to serve as the dev-targets folder.",
                        root.display()
                    ))
                    .with_hint(HINT)
                })?;
            (parent, format!("the parent of the worktree root {}", root.display()))
        }
        (None, None) => {
            return Err(CliError::usage("The dev-targets folder cannot be derived: no worktree root is set.").with_hint(HINT));
        }
    };
    if !path.is_absolute() || path.parent().is_none() || path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(CliError::usage(format!(
            "The dev-targets folder {} ({from}) is not an absolute folder below the filesystem root.",
            path.display()
        ))
        .with_hint(HINT));
    }
    Ok(path)
}

fn trim_slash(v: &str) -> &str {
    let t = v.trim_end_matches('/');
    if t.is_empty() && !v.is_empty() { "/" } else { t }
}

/// The dev disk: the parent of the dev-targets folder, refused when that is the filesystem root.
pub fn dev_disk_of(dev_targets: &Path) -> Result<PathBuf, CliError> {
    dev_targets
        .parent()
        .filter(|p| p.parent().is_some())
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            CliError::usage(format!(
                "The dev-targets folder {} has no dev disk above it (it is directly under the filesystem root).",
                dev_targets.display()
            ))
            .with_hint(HINT)
        })
}

/// The main checkout of the repository at `from`: the folder that holds the git common directory.
pub fn main_checkout(from: &Path) -> Result<PathBuf, CliError> {
    Repo::discover(from).map(|r| r.primary).map_err(|e| {
        CliError::usage(format!("The main checkout cannot be derived: {e}."))
            .with_hint("Run the command inside a checkout of the repository.")
    })
}

/// The folders `./dev places` prints, each derived or refused.
pub struct Layout {
    /// `dev-targets`.
    pub dev_targets: Result<PathBuf, CliError>,
    /// `dev-disk`.
    pub dev_disk: Result<PathBuf, CliError>,
    /// `vm-data`.
    pub vm_data: Result<PathBuf, CliError>,
    /// `lock-root`.
    pub lock_root: Result<PathBuf, CliError>,
    /// `main-checkout`.
    pub main_checkout: Result<PathBuf, CliError>,
}

/// The names `--get` takes, in print order.
pub const NAMES: [&str; 5] = ["dev-targets", "dev-disk", "vm-data", "lock-root", "main-checkout"];

impl Layout {
    /// The layout of the repository at `from`; with `pinned`, every environment variable is ignored and git config is read alone.
    pub fn derive(from: &Path, env: &dyn Fn(&str) -> Option<String>, pinned: bool) -> Layout {
        let none = |_: &str| None;
        let env: &dyn Fn(&str) -> Option<String> = if pinned { &none } else { env };
        let dev_targets = if pinned {
            dev_targets_pinned(from)
        } else {
            dev_targets(For::Reading("`./dev places` prints it"), from, env)
        };
        let dev_disk = dev_targets.as_ref().map_err(clone_err).and_then(|d| dev_disk_of(d));
        let below = |var: &str, rel: &str| match env(var).filter(|v| !v.trim().is_empty()) {
            Some(v) => dev_targets_of(Some(v), None).map_err(|e| CliError::usage(format!("{var}: {}", e.text()))),
            None => dev_disk.as_ref().map_err(clone_err).map(|d| d.join(rel)),
        };
        Layout {
            vm_data: below(PADDOCK_VM_DATA.name, "vm-data"),
            lock_root: below(PADDOCK_VM_LOCK_ROOT.name, "ci/locks/test-machines"),
            main_checkout: main_checkout(from),
            dev_targets,
            dev_disk,
        }
    }

    /// The folder of one name, or why it cannot be derived (an unknown name is a usage error).
    pub fn get(&self, name: &str) -> Result<&Path, CliError> {
        let r = match name {
            "dev-targets" => &self.dev_targets,
            "dev-disk" => &self.dev_disk,
            "vm-data" => &self.vm_data,
            "lock-root" => &self.lock_root,
            "main-checkout" => &self.main_checkout,
            other => {
                return Err(CliError::usage(format!("`{other}` is not a place.")).with_hint(format!("Use one of: {}.", NAMES.join(", "))));
            }
        };
        r.as_deref().map_err(clone_err)
    }
}

fn clone_err(e: &CliError) -> CliError {
    CliError::usage(e.text())
}

/// Arguments of `places`.
#[derive(Args)]
pub struct PlacesArgs {
    /// Print only this folder (dev-targets, dev-disk, vm-data, lock-root, main-checkout); fails when it cannot be derived.
    #[arg(long)]
    get: Option<String>,
    /// Read the repository's own git config alone, ignoring every environment variable (the Windows test VM's guards).
    #[arg(long)]
    pinned: bool,
    /// The repository (default: the current folder's).
    #[arg(long)]
    repo: Option<PathBuf>,
}

/// The refusal of `--pinned`: one `::error::` line with the cause and the next step on `err`, nothing on standard output, exit 2.
fn pinned_refused(why: &str, err: &mut dyn std::io::Write) -> Report {
    paddock_cli::note(err, &format!("::error::{why}"));
    Report::new(json!({ "error": why }), String::new()).with_exit(paddock_cli::Exit::Usage)
}

/// `places`: the folders, or the one `--get` names.
pub fn command(a: &PlacesArgs) -> Result<Report, CliError> {
    let from = match &a.repo {
        Some(r) => r.clone(),
        None => std::env::current_dir().map_err(|e| CliError::failure(format!("cannot read the current folder: {e}.")))?,
    };
    if a.pinned
        && let Some(why) = pinned_unsupported()
    {
        return Ok(pinned_refused(why, &mut std::io::stderr()));
    }
    let layout = Layout::derive(&from, &crate::process_env::var, a.pinned);
    if let Some(name) = &a.get {
        let p = layout.get(name)?;
        return Ok(Report::new(
            json!({ name.as_str(): p.display().to_string() }),
            p.display().to_string(),
        ));
    }
    let mut data = serde_json::Map::new();
    let mut text = String::new();
    for name in NAMES {
        match layout.get(name) {
            Ok(p) => {
                data.insert(name.into(), json!(p.display().to_string()));
                text.push_str(&format!("{name}\t{}\n", p.display()));
            }
            Err(e) => {
                data.insert(name.into(), json!({ "error": e.text() }));
                text.push_str(&format!("{name}\tnot derived: {}\n", e.text()));
            }
        }
    }
    Ok(Report::new(serde_json::Value::Object(data), text.trim_end().to_string()))
}

/// Test helper: an invented folder that is absolute on this platform, the path itself on Unix and on drive `C:` on Windows (`/srv`
/// is not absolute there). Tests name invented folders only (rule 40). Train 14 moves it to `paddock_testkit::path`.
#[cfg(test)]
pub(crate) fn test_abs(unix: &str) -> String {
    if cfg!(windows) { format!("C:{unix}") } else { unix.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The setting of a repository that git cannot read may name another folder than the variable does.
    #[test]
    fn a_repository_that_cannot_be_read_is_not_one_without_a_trial_folder() {
        let t = tempfile::tempdir().unwrap();
        let trials = t.path().join("trials");
        let env = |k: &str| (k == TRIAL_DIR_ENV).then(|| trials.display().to_string());
        assert_eq!(trial_dir(For::Reading("a test"), t.path(), None, &env).unwrap(), trials);
        std::fs::write(t.path().join(".git"), "no git file").unwrap();
        let why = trial_dir(For::Reading("a test"), t.path(), None, &env).unwrap_err().to_string();
        assert!(why.contains("The folder for trials is not known"), "{why}");
        assert_eq!(
            trial_dir(For::Reading("a test"), t.path(), Some(&trials), &env).unwrap(),
            trials,
            "the way out that it names"
        );
    }

    /// Only git's exit 1 says that nobody set the root; a git that fails (here a folder that is not there) says nothing.
    #[cfg(not(windows))]
    #[test]
    fn a_git_that_fails_is_not_a_root_that_nobody_set() {
        let t = tempfile::tempdir().unwrap();
        let why = pinned_worktree_root(&t.path().join("gone")).unwrap_err().to_string();
        assert!(why.contains("The worktree root is not known"), "{why}");
        let made = paddock_testkit::TestCommand::new("git")
            .args(["init", "-q"])
            .arg(t.path())
            .output()
            .unwrap();
        assert!(made.status.success());
        assert_eq!(pinned_worktree_root(t.path()).unwrap(), None);
    }

    /// The same for the folder of the builds: a setting that git cannot read is not a missing one. The variable goes before both.
    #[test]
    fn a_root_that_git_cannot_read_is_said_and_not_taken_for_a_missing_one() {
        let t = tempfile::tempdir().unwrap();
        let repo = Repo {
            primary: t.path().join("gone"),
            common_dir: t.path().join("gone/.git"),
            look: None,
        };
        assert!(repo.git().setting(&[], "paddock.worktreeRoot").is_err(), "the look fails here");
        let why = dev_targets_in(For::Reading("a test"), &repo, &|_| None).unwrap_err().to_string();
        assert!(why.contains("The worktree root is not known"), "{why}");
        let named = |k: &str| (k == DEV_TARGETS_ENV).then(|| t.path().display().to_string());
        assert_eq!(dev_targets_in(For::Reading("a test"), &repo, &named).unwrap(), t.path());
    }
    use crate::worktree::git::git_at;

    use super::test_abs as abs;

    fn no_default() -> Result<PathBuf, CliError> {
        Err(CliError::usage("no dev-targets"))
    }

    /// The trial folder: the flag, then git config, then the variable, then `<dev-targets>/trials`; refused only when none resolves.
    #[test]
    fn the_trial_folder_takes_the_flag_then_config_then_the_variable_then_the_default() {
        let (flag, cfg, env, dt) = (abs("/flag"), abs("/cfg"), abs("/env"), abs("/dt"));
        let def = || Ok(PathBuf::from(&dt).join("trials"));
        let some = |v: &str| Some(v.to_string());
        let want = |p: &str| PathBuf::from(p);
        assert_eq!(
            trial_dir_of(Some(Path::new(&flag)), some(&cfg), some(&env), def).unwrap(),
            want(&flag)
        );
        assert_eq!(trial_dir_of(None, some(&cfg), some(&env), def).unwrap(), want(&cfg));
        assert_eq!(trial_dir_of(None, None, some(&env), def).unwrap(), want(&env));
        assert_eq!(trial_dir_of(None, some(" "), some(""), def).unwrap(), want(&dt).join("trials"));
        let e = trial_dir_of(None, None, None, no_default).unwrap_err().message;
        assert!(e.contains("cannot be resolved"), "{e}");
    }

    #[test]
    fn the_default_trial_folder_is_below_the_dev_targets_folder() {
        let dt = abs("/dt");
        let env = |k: &str| (k == DEV_TARGETS_ENV).then(|| dt.clone());
        let tmp = tempfile::tempdir().unwrap();
        let nowhere = tmp.path();
        assert_eq!(
            trial_dir(For::Reading("a test"), nowhere, None, &env).unwrap(),
            PathBuf::from(&dt).join("trials")
        );
        let none = |_: &str| None;
        assert!(trial_dir(For::Reading("a test"), nowhere, None, &none).is_err());
    }

    #[test]
    fn the_named_folder_beats_the_worktree_root() {
        let got = dev_targets_of(Some(abs("/srv/dt")), Some(abs("/elsewhere/dev-targets/wt").into())).unwrap();
        assert_eq!(got, PathBuf::from(abs("/srv/dt")));
    }

    #[test]
    fn without_a_name_it_is_the_parent_of_the_worktree_root() {
        let got = dev_targets_of(None, Some(abs("/srv/dev-targets/wt").into())).unwrap();
        assert_eq!(got, PathBuf::from(abs("/srv/dev-targets")));
    }

    #[test]
    fn it_fails_closed_with_the_next_step() {
        for (set, root) in [
            (None, None),
            (Some("relative/dt".to_string()), None),
            (None, Some(PathBuf::from("/wt"))),
            (Some("/".to_string()), None),
            (Some(abs("/srv/../x")), None),
        ] {
            let e = dev_targets_of(set.clone(), root.clone()).unwrap_err().to_string();
            assert!(e.contains("dev-targets"), "{set:?} {root:?}: {e}");
        }
        let e = dev_targets_of(None, None).unwrap_err();
        assert!(format!("{e:?}").contains("paddock.worktreeRoot"), "{e:?}");
    }

    #[test]
    fn a_repository_derives_it_from_git_config_and_its_main_checkout_from_the_common_dir() {
        let d = tempfile::tempdir().unwrap();
        let git = git_at(d.path());
        git.text(&["init", "-q"]).unwrap();
        let none = |_: &str| None;
        assert!(
            dev_targets(For::Reading("a test"), d.path(), &none).is_err(),
            "no worktree root set: refused"
        );
        git.text(&["config", "paddock.worktreeRoot", &abs("/srv/disk-a/dev-targets/wt")])
            .unwrap();
        assert_eq!(
            dev_targets(For::Reading("a test"), d.path(), &none).unwrap(),
            PathBuf::from(abs("/srv/disk-a/dev-targets"))
        );
        let named = |k: &str| (k == DEV_TARGETS_ENV).then(|| abs("/srv/disk-b/dt"));
        assert_eq!(
            dev_targets(For::Reading("a test"), d.path(), &named).unwrap(),
            PathBuf::from(abs("/srv/disk-b/dt"))
        );
        let main = main_checkout(d.path()).unwrap();
        let real = |p: &Path| paddock_env::winpath::real(p).unwrap();
        assert_eq!(real(&main), real(d.path()));
    }

    #[test]
    fn outside_a_repository_the_worktree_root_variable_still_works() {
        let d = tempfile::tempdir().unwrap();
        let env = |k: &str| (k == "PADDOCK_WORKTREE_ROOT").then(|| abs("/srv/disk-c/dev-targets/wt"));
        assert_eq!(
            dev_targets(For::Reading("a test"), d.path(), &env).unwrap(),
            PathBuf::from(abs("/srv/disk-c/dev-targets"))
        );
        assert!(main_checkout(d.path()).is_err());
    }

    #[test]
    fn from_a_linked_worktree_the_main_checkout_is_the_primary_and_the_root_is_shared() {
        let d = tempfile::tempdir().unwrap();
        let main = d.path().join("main");
        std::fs::create_dir(&main).unwrap();
        let git = git_at(&main);
        git.text(&["init", "-q"]).unwrap();
        git.text(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ])
        .unwrap();
        git.text(&["config", "paddock.worktreeRoot", &abs("/srv/disk-d/dev-targets/wt")])
            .unwrap();
        let linked = d.path().join("linked");
        git.text(&["worktree", "add", "-q", "--detach", &linked.to_string_lossy()]).unwrap();
        let real = |p: &Path| paddock_env::winpath::real(p).unwrap();
        assert_eq!(real(&main_checkout(&linked).unwrap()), real(&main));
        let below = main.join("below");
        std::fs::create_dir(&below).unwrap();
        assert!(Repo::is_primary(&main).unwrap() && Repo::is_primary(&below).unwrap());
        assert!(!Repo::is_primary(&linked).unwrap());
        assert!(Repo::is_primary(d.path()).is_err(), "no repository: not known");
        let none = |_: &str| None;
        assert_eq!(
            dev_targets(For::Reading("a test"), &linked, &none).unwrap(),
            PathBuf::from(abs("/srv/disk-d/dev-targets"))
        );
        // `--pinned` is for the Mac host's VM guards; on Windows it is refused (its own test below).
        #[cfg(not(windows))]
        assert_eq!(dev_targets_pinned(&linked).unwrap(), PathBuf::from(abs("/srv/disk-d/dev-targets")));
    }

    #[test]
    fn the_layout_puts_the_vm_and_lock_folders_on_the_dev_disk_and_refuses_a_root_level_dev_targets_folder() {
        let d = tempfile::tempdir().unwrap();
        git_at(d.path()).text(&["init", "-q"]).unwrap();
        let env = |k: &str| (k == DEV_TARGETS_ENV).then(|| abs("/srv/disk-e/dev-targets"));
        let l = Layout::derive(d.path(), &env, false);
        assert_eq!(l.get("dev-disk").unwrap(), Path::new(&abs("/srv/disk-e")));
        assert_eq!(l.get("vm-data").unwrap(), Path::new(&abs("/srv/disk-e/vm-data")));
        assert_eq!(l.get("lock-root").unwrap(), Path::new(&abs("/srv/disk-e/ci/locks/test-machines")));
        let named = |k: &str| match k {
            DEV_TARGETS_ENV => Some(abs("/srv/disk-e/dev-targets")),
            "PADDOCK_VM_DATA" => Some(abs("/srv/vms")),
            "PADDOCK_VM_LOCK_ROOT" => Some("relative".to_string()),
            _ => None,
        };
        let l = Layout::derive(d.path(), &named, false);
        assert_eq!(l.get("vm-data").unwrap(), Path::new(&abs("/srv/vms")));
        assert!(l.get("lock-root").is_err(), "a relative lock root is refused");
        // Pinned: every variable is ignored, and this repository has no worktree root.
        assert!(Layout::derive(d.path(), &named, true).get("vm-data").is_err());
        let top = |k: &str| (k == DEV_TARGETS_ENV).then(|| abs("/dt"));
        let l = Layout::derive(d.path(), &top, false);
        assert_eq!(l.get("dev-targets").unwrap(), Path::new(&abs("/dt")));
        assert!(
            l.get("dev-disk").is_err() && l.get("vm-data").is_err(),
            "no dev disk above a root-level folder"
        );
        assert!(l.get("nope").is_err());
    }

    #[test]
    fn the_pinned_refusal_is_one_error_line_with_the_cause_and_the_next_step() {
        let why = "`./dev places --pinned` is not supported here. Next step: run it on the Mac host.";
        let mut err = Vec::new();
        let r = pinned_refused(why, &mut err);
        assert_eq!(r.exit, paddock_cli::Exit::Usage);
        assert!(r.text.is_empty(), "nothing on standard output");
        let err = String::from_utf8(err).unwrap();
        assert_eq!(err.lines().count(), 1, "{err}");
        assert!(err.starts_with("::error::") && err.contains("Next step"), "{err}");
    }

    #[cfg(windows)]
    #[test]
    fn on_windows_pinned_is_refused() {
        let d = tempfile::tempdir().unwrap();
        git_at(d.path()).text(&["init", "-q"]).unwrap();
        git_at(d.path())
            .text(&["config", "paddock.worktreeRoot", &abs("/srv/disk-f/dev-targets/wt")])
            .unwrap();
        let why = pinned_unsupported().unwrap();
        assert!(why.contains("not supported on Windows") && why.contains("Next step"), "{why}");
        let e = dev_targets_pinned(d.path()).unwrap_err();
        assert!(e.text().contains("not supported on Windows"), "{}", e.text());
        assert!(Layout::derive(d.path(), &|_| None, true).get("vm-data").is_err());
    }

    #[cfg(not(windows))]
    #[test]
    fn elsewhere_pinned_is_supported() {
        assert!(pinned_unsupported().is_none());
    }

    #[cfg(windows)]
    #[test]
    fn windows_roots_and_relative_forms_are_refused_and_drive_paths_are_absolute() {
        // A named folder: the filesystem roots, drive-relative, rooted without a drive, and a bare Unix path are refused.
        for bad in [
            abs("/"),
            "C:/".to_string(),
            "C:\\".to_string(),
            "C:srv".to_string(),
            "\\srv".to_string(),
            "/srv/dt".to_string(),
        ] {
            assert!(dev_targets_of(Some(bad.clone()), None).is_err(), "{bad:?} must be refused");
        }
        // A worktree root whose parent is a root (`C:\wt`) or is not absolute is refused too.
        for bad in ["C:/wt", "C:\\wt", "C:srv\\wt", "\\srv\\wt", "/srv/dt/wt"] {
            assert!(dev_targets_of(None, Some(PathBuf::from(bad))).is_err(), "{bad:?} must be refused");
        }
        // A UNC share root is a root: a folder directly under it has no dev disk above it.
        let unc = dev_targets_of(Some("\\\\h\\s\\dt".to_string()), None).unwrap();
        assert!(dev_disk_of(&unc).is_err(), "{unc:?}: no dev disk above a UNC share's root");
        // Drive paths work with either separator.
        assert_eq!(
            dev_targets_of(None, Some(PathBuf::from("C:\\srv\\dt\\wt"))).unwrap(),
            PathBuf::from("C:\\srv\\dt")
        );
        assert_eq!(dev_targets_of(Some(abs("/srv/dt")), None).unwrap(), PathBuf::from("C:/srv/dt"));
    }
}

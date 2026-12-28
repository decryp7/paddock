//! `dev hooks install`: put the guard binary and its shim where Claude Code's hook finds them (ADR 0083 §2, plan RT-4).
//!
//! The hook must not run through the `./dev` wrapper (150 ms or more per call, a cargo build on a cache miss). So the binary is
//! copied to `<git-common-dir>/paddock/hooks/paddock-dev`, one copy for every worktree of the repository, by an atomic rename
//! so a running hook never sees half a file. A stamp beside it says which sources it was built from.
//!
//! A binary is installed only when it was built from `origin/main` (its embedded input hash, `dev self hash`, equals the hash
//! of the inputs at that revision), so a branch's half-built rules never guard everyone; `--local` installs any binary and the
//! stamp says so. The shim `tools/githooks/claude-pre-tool-use` is POSIX `sh` (bootstrap exception: it must run before any
//! binary exists). It is a tracked file and `install` never writes it: this module holds the same text (a test compares them)
//! and install warns when the checkout's copy is missing or differs. Install does not touch git's configuration either:
//! `core.hooksPath` would silently switch off `.git/hooks/commit-msg` (the ER-5 trailer and subject-length guard), so setting it
//! is left to the tracked-hooks change of ADR 0038.

use crate::input_hash::{self, EMBEDDED, Exec, Real};
use clap::Args;
use paddock_cli::{CliError, Report};
use paddock_env::{There, there};
use serde_json::json;
use std::path::{Path, PathBuf};

/// The text of the shim `tools/githooks/claude-pre-tool-use`.
pub const SHIM: &str = include_str!("claude-pre-tool-use.sh");
/// The shim's place in the repository (a tracked file).
pub const SHIM_PATH: &str = "tools/githooks/claude-pre-tool-use";
/// The text of the tracked git hook `tools/githooks/pre-push`, which `install` puts in the shared hooks folder (user, 2026-11-29: lefthook
/// skips a pre-push hook whose own file list is empty, so the push gate is git's hook itself).
pub const PRE_PUSH: &str = r#"#!/bin/sh
# Paddock's git pre-push hook (user, 2026-11-29): installed by `./dev hooks install` into <git-common-dir>/hooks/pre-push, one copy for
# every worktree. It is not run through lefthook: lefthook 2.2.2 skips a whole pre-push hook ("no matching push files") whenever its own
# list of files, a diff of HEAD against the upstream, is empty, which is true for a push of a sha from a checkout that sits at its
# upstream; that skipped the main guard on a landing. git's lines (one `<local ref> <local sha> <remote ref> <remote sha>` per ref,
# githooks(5)) are read here once, whole, and given on to the gate, which checks the commit being pushed. No bypass variable (ER-39); a
# gate that cannot start refuses the push (ER-33).
#
# Which tool looks at the push is decided here, before any tool starts (roadmap 1800 and 1810):
# - a push that sends nothing starts none;
# - a red proof (a measure/* ref that is sent, or a push from a worktree on a measure/* branch) may have guards taken out of its own tool, so main's
#   tool looks at it. The tool that `./dev hooks install` put beside this hook, built from main, says where that is. A red proof in a
#   worktree without a branch, pushed under another name, cannot be recognised: give its branch a measure/ name;
# - every other push is checked by the checkout's own ./dev.
refuse() {
    echo "::error::pre-push: refused: $1 Next step: $2" >&2
    exit 1
}
unread="what git sends could not be read, so what this push does is not known."
# With a closed standard input $(...) would hand cat its own pipe, and it would wait for ever.
(exec 3<&0) 2>/dev/null || refuse "$unread" "push again; report it if it happens twice."
# The x keeps the newlines at the end, which $(...) drops: a last line without one was cut.
refs=$(cat && printf x) || refuse "$unread" "push again; report it if it happens twice."
refs=${refs%x}
if [ -z "$refs" ]; then
    echo "pre-push: the push sends nothing (git named no ref), so there is nothing to check." >&2
    exit 0
fi
nl='
'
case $refs in
    *"$nl") refs=${refs%"$nl"} ;;
    *) refuse "the last line that git sent was cut, so what this push does is not known." "push again; report it if it happens twice." ;;
esac
# git runs a hook from the top of the working tree; the explicit cd keeps that true for any caller.
top=$(git rev-parse --show-toplevel 2>/dev/null) || top=$(pwd)
if ! cd "$top" 2>/dev/null; then
    echo "::error::pre-push: the top folder $top of this checkout cannot be entered. Next step: run git push from inside a worktree of the Paddock repository." >&2
    exit 1
fi
# 1 is a checkout without a branch; anything else is no answer.
code=0
branch=$(git symbolic-ref --quiet HEAD) || code=$?
[ "$code" -le 1 ] || refuse "git cannot say which branch is checked out in $top (exit $code)." "run git status there, repair what it names, then push again."
# A line without a commit deletes a ref: it brings no code in, so what it names doesn't count here.
sent=$(printf '%s\n' "$refs" | sed '/^(delete) 0\{40,\} /d') || refuse "what the push sends could not be told apart from what it deletes." "push again; report it if it happens twice."
case "$branch $sent" in
    *refs/heads/measure/*)
        common=$(git rev-parse --path-format=absolute --git-common-dir) || refuse "git cannot say where its shared folder is." "run git status in $top, then push again."
        installed=$common/paddock/hooks/paddock-dev
        [ -x "$installed" ] || installed=$installed.exe
        again="in a checkout of origin/main, run ./dev hooks install, then push again."
        [ -x "$installed" ] || refuse "a red proof (measure/*) is checked by main's tool, and no tool is installed in $common/paddock/hooks." "$again"
        # With --local or --base it can be any branch's build.
        case $(cat "$common/paddock/hooks/paddock-dev.stamp.json") in
            *'"base": "origin/main"'*'"local": false'* | *'"local": false'*'"base": "origin/main"'*) ;;
            *) refuse "a red proof (measure/*) is checked by main's tool, and nothing says that the tool in $common/paddock/hooks was built from main." "$again" ;;
        esac
        # As ./dev does: git's variables name the pushing worktree, and the command rules judge what an agent types, not this.
        unset GIT_DIR GIT_WORK_TREE
        export DEVKIT_RULES_JUDGED=1
        tool=$("$installed" hooks main-tool) || refuse "main's tool, which checks a red proof (measure/*), could not be had; the reason stands above." "do what it says, then push again. When that changes nothing, or no reason stands there, the installed tool is too old: $again"
        [ -x "$tool" ] || refuse "main's tool, which checks a red proof (measure/*), is not at '$tool'." "$again"
        exec "$tool" check --pre-push --refs-from-stdin --remote "$1" <<REFS
$refs
REFS
        ;;
esac
if [ ! -x ./dev ]; then
    echo "::error::pre-push: $top/dev is missing or not executable, so the push gate cannot run. Next step: check out the full tree (not a sparse cone), then push again." >&2
    exit 1
fi
exec ./dev check --pre-push --refs-from-stdin --remote "$1" <<REFS
$refs
REFS
"#;
/// Its place in the repository (a tracked file; a test compares it with [`PRE_PUSH`]).
pub const PRE_PUSH_PATH: &str = "tools/githooks/pre-push";
/// The folder of tracked hook scripts.
pub const HOOKS_DIR: &str = "tools/githooks";
/// The installed binary's file name.
pub const BIN_NAME: &str = if cfg!(windows) { "paddock-dev.exe" } else { "paddock-dev" };
/// The stamp's file name.
pub const STAMP_NAME: &str = "paddock-dev.stamp.json";

/// Arguments of `hooks install`.
#[derive(Args)]
pub struct InstallArgs {
    /// Install this binary although it was not built from the base revision (a branch build, to try a rule). The stamp says so.
    #[arg(long)]
    local: bool,
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// The revision a binary must be built from.
    #[arg(long, default_value = "origin/main")]
    base: String,
}

impl InstallArgs {
    /// The arguments of an install in the checkout at `root`: the binary must be built from `origin/main`, as for a bare `./dev hooks install`
    /// (`./dev setup` installs this way).
    pub fn at(root: &Path) -> InstallArgs {
        InstallArgs {
            local: false,
            root: Some(root.to_path_buf()),
            base: "origin/main".to_string(),
        }
    }
}

/// Whether the hooks `install` puts in place are there and current for the checkout at `root`: git's `pre-push` is this tool's, and the
/// installed binary's stamp carries this binary's input hash. What a second `./dev setup` reads to say "already set" instead of
/// installing again (an install rewrites the stamp's time).
pub fn is_installed(exec: &dyn Exec, root: &Path) -> bool {
    let not_known = "whether the hooks are installed is not known, so it counts as no";
    let folders = exec
        .run("git", &["rev-parse", "--path-format=absolute", "--git-common-dir"], root, None)
        .and_then(|common| Ok((common, hooks_dir(exec, root)?)));
    let Some((common, hooks)) = crate::log_text::or_warn(folders, not_known) else {
        return false;
    };
    let dir = PathBuf::from(common.trim()).join("paddock").join("hooks");
    let stamp = crate::look::text(&dir.join(STAMP_NAME))
        .and_then(|t| crate::log_text::or_warn(serde_json::from_str::<serde_json::Value>(&t), not_known));
    // What cannot be looked at is not known to be installed: it is installed again, which says why it cannot.
    // conformance: dropped-error — as the line above says
    matches!(PrePush::of(&hooks.join("pre-push")), Ok(PrePush::Ours))
        && matches!(there(dir.join(BIN_NAME).metadata()), There::Yes(m) if m.is_file())
        && stamp.is_some_and(|s| EMBEDDED.is_some_and(|h| s["hash"].as_str() == Some(h)))
}

/// Where the binary being installed comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// `--local`: not checked.
    Local,
    /// Built from the base revision: its embedded input hash equals the hash at that revision.
    Base {
        /// The revision named (`origin/main`).
        base: String,
        /// The commit it named.
        commit: String,
        /// The input hash.
        hash: String,
    },
}

/// Whether the running tool is the one `base` has. `Err` says why not, or why it is not known.
pub fn is_from(root: &Path, base: &str) -> Result<(), String> {
    check_origin(&Real, root, base).map(|_| ()).map_err(|e| e.message)
}

/// `dev hooks install`.
pub fn command(a: &InstallArgs) -> Result<Report, CliError> {
    let cwd = crate::repo_root::here()?;
    let root = match &a.root {
        Some(r) => r.clone(),
        // A bare repository has no top level: its own folder is the root then (the shim and the binary live in it).
        None => match Real.run("git", &["rev-parse", "--show-toplevel"], &cwd, None) {
            Ok(top) => PathBuf::from(top.trim()),
            Err(e) => {
                let bare = Real.run("git", &["rev-parse", "--is-bare-repository"], &cwd, None);
                // conformance: dropped-error — the first question's error is given back, and it is the same one
                if !bare.is_ok_and(|b| b.trim() == "true") {
                    return Err(e.with_hint("Run ./dev hooks install inside the Paddock repository."));
                }
                cwd.clone()
            }
        },
    };
    let exe = std::env::current_exe()
        .map_err(|e| CliError::failure(format!("the path of this binary is unknown: {e}.")).with_hint("Run it as ./dev hooks install."))?;
    let origin = if a.local {
        Origin::Local
    } else {
        check_origin(&Real, &root, &a.base)?
    };
    install(&Real, &root, &exe, &origin)
}

/// Refuses a binary that does not say it was built from `base`'s sources, or says it was built from others.
pub fn verify(embedded: Option<&str>, expected: &str, base: &str) -> Result<(), CliError> {
    let hint = format!(
        "Build from {base} (switch to it, run ./dev hooks install) or pass --local to install this binary anyway. A --local install does not help for a push of a red proof (measure/*): that needs one built from origin/main."
    );
    match embedded {
        None => {
            Err(CliError::refused("this binary does not say which sources it was built from (no embedded input hash).").with_hint(hint))
        }
        Some(h) if h != expected => Err(CliError::refused(format!(
            "this binary was built from other sources than {base}: its input hash is {h}, {base}'s is {expected}."
        ))
        .with_hint(hint)),
        Some(_) => Ok(()),
    }
}

/// Runs the check for the real binary: [`EMBEDDED`] against the hash at `base`.
fn check_origin(exec: &dyn Exec, root: &Path, base: &str) -> Result<Origin, CliError> {
    let commit = crate::git::Git::new(root).known_commit(base).map_err(|why| {
        CliError::failure(format!("{base} is not a revision in this repository ({why})."))
            .with_hint("Run git fetch origin, or pass --local to install this binary without the check.")
    })?;
    let hash = expected_hash(exec, root, base)?;
    verify(EMBEDDED, &hash, base)?;
    Ok(Origin::Base {
        base: base.to_string(),
        commit,
        hash,
    })
}

/// The input hash of the tool at `rev`.
pub fn expected_hash(exec: &dyn Exec, root: &Path, rev: &str) -> Result<String, CliError> {
    let env = crate::process_env::env_text;
    let vars = crate::process_env::env_pairs();
    Ok(input_hash::compute_at(exec, &env, &vars, root, "tools/paddock-dev", rev)?.hash)
}

/// The installed git `pre-push` hook, told apart by what is in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrePush {
    /// This tool's [`PRE_PUSH`].
    Ours,
    /// No file: a push runs no gate.
    Missing,
    /// A stub lefthook generated (it skips when its own file list is empty, and the config no longer names pre-push).
    LefthookStub,
    /// Some other file.
    Foreign,
}

impl PrePush {
    /// What is at `hook` (the `pre-push` file of the hooks folder). `Err`: not known, so nothing is written over it.
    pub fn of(hook: &Path) -> std::io::Result<PrePush> {
        let text = match there(std::fs::read(hook)) {
            There::Yes(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            There::No => return Ok(PrePush::Missing),
            There::NotKnown(e) => return Err(e),
        };
        Ok(match text {
            t if t == PRE_PUSH => PrePush::Ours,
            t if t.contains("lefthook") => PrePush::LefthookStub,
            _ => PrePush::Foreign,
        })
    }
}

/// The hooks folder git runs hooks from for the repository at `root`: `core.hooksPath` when set, else `<git-common-dir>/hooks` (one for
/// every worktree).
fn hooks_dir(exec: &dyn Exec, root: &Path) -> Result<PathBuf, CliError> {
    let out = exec
        .run("git", &["rev-parse", "--path-format=absolute", "--git-path", "hooks"], root, None)
        .map_err(|e| e.with_hint("Run ./dev hooks install inside a git repository."))?;
    Ok(PathBuf::from(out.trim()))
}

/// A `::warning::` line when the installed pre-push hook is not this tool's, `None` when it is. It fails nothing: a person's
/// run of the gate goes on. The push gate (`./dev check --pre-push`) prints it for a person's run.
pub fn pre_push_warning(exec: &dyn Exec, root: &Path) -> Option<String> {
    let dir = match hooks_dir(exec, root) {
        Ok(dir) => dir,
        Err(e) => {
            return Some(format!(
                "::warning::pre-push: whether git's pre-push hook is Paddock's is not known: {e}"
            ));
        }
    };
    let why = match PrePush::of(&dir.join("pre-push")) {
        Ok(PrePush::Ours) => return None,
        Ok(PrePush::Missing) => "there is none, so a push runs no gate".to_string(),
        Ok(PrePush::LefthookStub) => "it is lefthook's, which skips the whole gate when its own list of pushed files is empty".to_string(),
        Ok(PrePush::Foreign) => "it is another program's file".to_string(),
        Err(e) => format!("it cannot be read ({e})"),
    };
    Some(format!(
        "::warning::pre-push: the installed git pre-push hook in {} is not Paddock's: {why}. Next step: ./dev hooks install",
        dir.display()
    ))
}

/// What the tracked shim looks like in the checkout `install` ran in.
fn shim_state(root: &Path) -> &'static str {
    match there(std::fs::read_to_string(root.join(SHIM_PATH))) {
        There::Yes(t) if t == SHIM => "current",
        There::Yes(_) => "differs",
        There::No => "missing",
        There::NotKnown(_) => "cannot be read",
    }
}

/// The merge driver of `docs/lessons.md` (`merge=lessons` in .gitattributes): its configuration key and value. The value is relative
/// to the folder git runs the merge in, which is a worktree's top folder, where the tracked `./dev` wrapper is.
pub const LESSONS_DRIVER: (&str, &str) = (crate::git::LESSONS_DRIVER_KEY, "./dev merge lessons-driver %O %A %B");

/// The strict append driver of `CHANGELOG.md` (`merge=append`; user decision 258): its configuration key and value, relative as
/// [`LESSONS_DRIVER`] is. `%P` is the path, which picks the file's rule. A linked worktree shares the clone's `--local` configuration,
/// so this one setting reaches every worktree and train worktree.
pub const APPEND_DRIVER: (&str, &str) = (crate::git::APPEND_DRIVER_KEY, "./dev merge append-driver %O %A %B %P");

/// The merge driver of the generated check lists (`merge=lists`; user decision 404): its configuration key and value, relative as
/// [`LESSONS_DRIVER`] is.
pub const LISTS_DRIVER: (&str, &str) = ("merge.lists.driver", "./dev merge lists-driver %O %A %B %P");

/// rerere (user decision 513): a recorded hand resolution is applied again, but `autoupdate=false` leaves it unstaged, so it still has to
/// be looked at and `git add`ed; `merge member` stops on a conflict whatever rerere did and names the files it replayed
/// ([`crate::merge_drivers::replayed_note`]). The cache is the clone's, shared by every worktree.
pub const RERERE: [(&str, &str); 2] = [("rerere.enabled", "true"), ("rerere.autoupdate", "false")];

/// Copies `exe` to the common git folder and writes the stamp beside it, and sets the one git configuration the repository needs,
/// the merge driver of the lessons file ([`LESSONS_DRIVER`]; a union merge dropped a blank line four times, so a clone without the
/// driver falls back to git's plain merge, which conflicts, never to a silent drop). Not written: a file of the checkout (the shim is
/// tracked; a missing or different one is a warning) and `core.hooksPath` (it would switch off `.git/hooks/commit-msg`, the ER-5
/// guard; setting it belongs to the tracked-hooks change of ADR 0038). It also writes git's `pre-push` hook ([`PRE_PUSH`]) into the
/// hooks folder, keeping a different file there as `pre-push.old`; commit-msg and every other hook are left alone.
pub fn install(exec: &dyn Exec, root: &Path, exe: &Path, origin: &Origin) -> Result<Report, CliError> {
    let fail = |what: &str, e: std::io::Error| {
        CliError::failure(format!("{what}: {e}.")).with_hint("Check that the folder is writable, then run ./dev hooks install again.")
    };
    let is_file = match there(exe.metadata()) {
        There::Yes(m) => m.is_file(),
        There::No => false,
        // Nothing is below a file.
        There::NotKnown(e) if e.kind() == std::io::ErrorKind::NotADirectory => false,
        There::NotKnown(e) => return Err(fail(&format!("{} could not be looked at", exe.display()), e)),
    };
    if !is_file {
        return Err(CliError::failure(format!("{} is not a file.", exe.display())).with_hint("Run it as ./dev hooks install."));
    }
    let common = exec
        .run("git", &["rev-parse", "--path-format=absolute", "--git-common-dir"], root, None)
        .map_err(|e| e.with_hint("Run ./dev hooks install inside a git repository."))?;
    let common = PathBuf::from(common.trim());
    if let Err(e) = common.metadata() {
        return Err(
            CliError::failure(format!("git's common folder {} cannot be used: {e}.", common.display()))
                .with_hint("Run ./dev hooks install inside a git repository."),
        );
    }

    let dir = common.join("paddock").join("hooks");
    std::fs::create_dir_all(&dir).map_err(|e| fail(&format!("{} could not be made", dir.display()), e))?;
    let dest = dir.join(BIN_NAME);
    let size = place(exe, &dest, true).map_err(|e| fail(&format!("{} could not be written", dest.display()), e))?;
    let (base, commit, hash) = match origin {
        Origin::Base { base, commit, hash } => (json!(base), json!(commit), json!(hash)),
        Origin::Local => (json!(null), json!(null), json!(EMBEDDED)),
    };
    let stamp = json!({
        "source": exe.display().to_string(),
        "bytes": size,
        "local": matches!(origin, Origin::Local),
        "base": base,
        "commit": commit,
        "hash": hash,
        "installed_unix": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
    });
    let stamp_path = dir.join(STAMP_NAME);
    let text = format!("{stamp:#}\n");
    place_bytes(text.as_bytes(), &stamp_path, false).map_err(|e| fail(&format!("{} could not be written", stamp_path.display()), e))?;

    for (key, value) in [LESSONS_DRIVER, APPEND_DRIVER, LISTS_DRIVER].into_iter().chain(RERERE) {
        exec.run("git", &["config", "--local", key, value], root, None)
            .map_err(|e| e.with_hint("Run ./dev hooks install inside a git repository whose configuration is writable."))?;
    }

    let hooks = hooks_dir(exec, root)?;
    std::fs::create_dir_all(&hooks).map_err(|e| fail(&format!("{} could not be made", hooks.display()), e))?;
    let hook = hooks.join("pre-push");
    let before = PrePush::of(&hook).map_err(|e| fail(&format!("{} could not be read, so it stays as it is", hook.display()), e))?;
    if matches!(before, PrePush::Foreign | PrePush::LefthookStub) {
        let old = hooks.join("pre-push.old");
        std::fs::copy(&hook, &old).map_err(|e| fail(&format!("{} could not be saved as {}", hook.display(), old.display()), e))?;
    }
    if before != PrePush::Ours {
        place_bytes(PRE_PUSH.as_bytes(), &hook, true).map_err(|e| fail(&format!("{} could not be written", hook.display()), e))?;
    }
    let pre_push_line = match before {
        PrePush::Ours => format!("pre-push  {} is current", hook.display()),
        PrePush::Missing => format!("pre-push  installed {}", hook.display()),
        PrePush::LefthookStub | PrePush::Foreign => {
            format!("pre-push  replaced {} (the old file is kept as pre-push.old)", hook.display())
        }
    };

    let state = shim_state(root);
    let shim_line = match state {
        "current" => format!("shim      {SHIM_PATH} is current"),
        "differs" => format!(
            "shim      warning: {SHIM_PATH} differs from this binary's shim. The tracked file wins: update it through a change (the text is in src/hook/claude-pre-tool-use.sh)."
        ),
        "cannot be read" => format!(
            "shim      warning: {SHIM_PATH} cannot be read here, so whether it is current is not known. Look at it with `git status`, and give this user the right to read it."
        ),
        _ => format!(
            "shim      warning: {SHIM_PATH} is missing in this checkout (a sparse checkout without tools? git sparse-checkout add tools). Claude Code's hook needs it."
        ),
    };
    let kind = match origin {
        Origin::Local => "local build".to_string(),
        Origin::Base { base, commit, .. } => format!("built from {base} ({})", commit.get(..9).unwrap_or(commit)),
    };
    let text = format!("binary    {} ({size} bytes, {kind})\n{shim_line}\n{pre_push_line}", dest.display());
    Ok(Report::new(
        json!({
            "binary": dest.display().to_string(),
            "bytes": size,
            "stamp": stamp_path.display().to_string(),
            "local": matches!(origin, Origin::Local),
            "shim_state": state,
            "pre_push": hook.display().to_string(),
            "pre_push_before": format!("{before:?}"),
        }),
        text,
    ))
}

/// Copies `from` to `to` through the shared atomic replace; returns the size.
fn place(from: &Path, to: &Path, executable: bool) -> std::io::Result<u64> {
    let bytes = std::fs::read(from)?;
    place_bytes(&bytes, to, executable)?;
    Ok(bytes.len() as u64)
}

pub(crate) fn place_bytes(bytes: &[u8], to: &Path, executable: bool) -> std::io::Result<()> {
    Ok(paddock_env::write_atomic_created(to, bytes, &mut |tmp| {
        let f = std::fs::OpenOptions::new().write(true).create_new(true).open(tmp)?;
        if executable {
            set_executable(tmp)?;
        }
        Ok(f)
    })?)
}

#[cfg(unix)]
fn set_executable(p: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn set_executable(_: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_cli::Exit;

    /// Runs programs with a home, git configuration and Claude variables of their own: a test never reads or changes the user's.
    struct Isolated {
        private: PathBuf,
    }

    impl Exec for Isolated {
        fn run(&self, program: &str, args: &[&str], cwd: &Path, stdin: Option<&[u8]>) -> Result<String, CliError> {
            use std::io::Write;
            use std::process::Stdio;
            let mut cmd = paddock_testkit::TestCommand::new_in(program, &self.private);
            cmd.args(args)
                .current_dir(cwd)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.com")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.com")
                .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = cmd.spawn().map_err(|e| CliError::failure(format!("{program}: {e}")))?;
            if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
                let _ = pipe.write_all(bytes);
            }
            let out = child.wait_with_output().map_err(|e| CliError::failure(format!("{program}: {e}")))?;
            if !out.status.success() {
                return Err(CliError::failure(format!(
                    "{program} {}: {}",
                    args.first().unwrap_or(&""),
                    String::from_utf8_lossy(&out.stderr).trim()
                )));
            }
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        }
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        exec: Isolated,
        root: PathBuf,
        exe: PathBuf,
    }

    /// A throwaway repository with one commit, a fake binary and a home of its own.
    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        // Without Windows' `\\?\` prefix: git cannot clone to or add a worktree at such a path (run 7904).
        let base = paddock_env::winpath::real_or_given(dir.path());
        let root = base.join("repo");
        std::fs::create_dir_all(root.join("tools/paddock-dev")).unwrap();
        std::fs::write(root.join("tools/paddock-dev/inputs.txt"), "tools/paddock-dev\n").unwrap();
        std::fs::create_dir_all(root.join(HOOKS_DIR)).unwrap();
        std::fs::write(root.join(HOOKS_DIR).join("README"), "x\n").unwrap();
        let exe = base.join("fake-paddock-dev");
        std::fs::write(&exe, "fake paddock-dev bytes\n").unwrap();
        let exec = Isolated {
            private: base.join("private"),
        };
        exec.run("git", &["init", "-q", "-b", "main"], &root, None).unwrap();
        exec.run("git", &["add", "-A"], &root, None).unwrap();
        exec.run("git", &["commit", "-q", "-m", "base"], &root, None).unwrap();
        Fixture {
            _dir: dir,
            exec,
            root,
            exe,
        }
    }

    fn git(f: &Fixture, args: &[&str]) -> String {
        f.exec.run("git", args, &f.root, None).unwrap()
    }

    fn common_hooks(f: &Fixture) -> PathBuf {
        let common = git(f, &["rev-parse", "--path-format=absolute", "--git-common-dir"]);
        PathBuf::from(common.trim()).join("paddock").join("hooks")
    }

    #[test]
    fn verify_refuses_an_unknown_or_other_build_and_names_the_next_step() {
        assert!(verify(Some("abc"), "abc", "origin/main").is_ok());
        let none = verify(None, "abc", "origin/main").unwrap_err();
        assert!(none.to_string().contains("no embedded input hash"));
        let other = verify(Some("abc"), "def", "origin/main").unwrap_err();
        let text = other.to_string();
        assert!(
            text.contains("abc") && text.contains("def") && text.contains("origin/main"),
            "{text}"
        );
        assert_eq!(other.exit, Exit::Refused);
        assert!(other.hint.contains("--local install does not help for a push of a red proof"));
    }

    #[test]
    fn the_expected_hash_is_the_hash_at_the_base_not_at_head() {
        let f = fixture();
        git(&f, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let at_base = expected_hash(&f.exec, &f.root, "origin/main").unwrap();
        assert_eq!(at_base, expected_hash(&f.exec, &f.root, "HEAD").unwrap());
        std::fs::write(f.root.join("tools/paddock-dev/new.rs"), "fn main() {}\n").unwrap();
        git(&f, &["add", "-A"]);
        git(&f, &["commit", "-q", "-m", "change an input"]);
        assert_eq!(
            expected_hash(&f.exec, &f.root, "origin/main").unwrap(),
            at_base,
            "the base did not move"
        );
        assert_ne!(expected_hash(&f.exec, &f.root, "HEAD").unwrap(), at_base, "head's inputs changed");
    }

    #[test]
    fn a_missing_base_is_refused_with_the_fetch_hint() {
        let f = fixture();
        let e = check_origin(&f.exec, &f.root, "origin/main").unwrap_err();
        assert!(e.to_string().contains("not a revision") && e.hint.contains("git fetch"), "{e}");
    }

    #[test]
    fn a_binary_without_an_embedded_hash_is_refused_unless_local() {
        // the test binary is not built through ./dev, so nothing is embedded
        if EMBEDDED.is_none() {
            let f = fixture();
            git(&f, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
            assert!(check_origin(&f.exec, &f.root, "origin/main").is_err());
        }
    }

    #[test]
    fn install_copies_the_binary_and_a_stamp_and_changes_nothing_else() {
        let f = fixture();
        let home_before = std::fs::read_dir(f.exec.private.join("home")).unwrap().count();
        let tracked_before = git(&f, &["status", "--porcelain", "--untracked-files=all"]);
        let report = install(&f.exec, &f.root, &f.exe, &Origin::Local).unwrap();
        let dir = common_hooks(&f);
        let bin = dir.join(BIN_NAME);
        assert_eq!(std::fs::read(&bin).unwrap(), std::fs::read(&f.exe).unwrap());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&bin).unwrap().permissions().mode() & 0o777, 0o755);
        }
        let stamp: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join(STAMP_NAME)).unwrap()).unwrap();
        assert_eq!(stamp["local"], true);
        assert_eq!(stamp["base"], serde_json::Value::Null);
        // P1: no core.hooksPath (it would switch off .git/hooks), and no file of the checkout is written
        assert!(
            f.exec
                .run("git", &["config", "--local", "--get", "core.hooksPath"], &f.root, None)
                .is_err()
        );
        assert_eq!(git(&f, &["status", "--porcelain", "--untracked-files=all"]), tracked_before);
        // The merge drivers (lessons and append) are the git settings written.
        for (key, value) in [LESSONS_DRIVER, APPEND_DRIVER, LISTS_DRIVER].into_iter().chain(RERERE) {
            assert_eq!(
                f.exec
                    .run("git", &["config", "--local", "--get", key], &f.root, None)
                    .unwrap()
                    .trim(),
                value
            );
        }
        assert!(!report.text.contains("hooksPath") && report.data.get("hooks_path_set").is_none());
        assert_eq!(
            std::fs::read_dir(f.exec.private.join("home")).unwrap().count(),
            home_before,
            "the home was not touched"
        );
        let leftovers: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(leftovers.len(), 2, "binary and stamp only: {leftovers:?}");
    }

    #[cfg(unix)]
    #[test]
    fn an_existing_commit_msg_hook_still_runs_after_install() {
        let f = fixture();
        paddock_testkit::StandIn::new(&f.root.join(".git/hooks"), "commit-msg")
            .answers(paddock_testkit::Actions::new().writes_with("{dir}/marker", "ran\n"))
            .install()
            .unwrap();
        install(&f.exec, &f.root, &f.exe, &Origin::Local).unwrap();
        std::fs::write(f.root.join("x.txt"), "x\n").unwrap();
        git(&f, &["add", "-A"]);
        git(&f, &["commit", "-q", "-m", "after install"]);
        assert_eq!(
            std::fs::read_to_string(f.root.join(".git/hooks/marker")).unwrap(),
            "ran\n",
            "commit-msg did not run"
        );
    }

    #[test]
    fn a_base_origin_is_stamped_with_its_commit_and_hash() {
        let f = fixture();
        let origin = Origin::Base {
            base: "origin/main".into(),
            commit: "0123456789abcdef".into(),
            hash: "h1".into(),
        };
        let report = install(&f.exec, &f.root, &f.exe, &origin).unwrap();
        assert!(report.text.contains("built from origin/main (012345678)"), "{}", report.text);
        let stamp_text = std::fs::read_to_string(report.data["stamp"].as_str().unwrap()).unwrap();
        let stamp: serde_json::Value = serde_json::from_str(&stamp_text).unwrap();
        assert_eq!(stamp["local"], false);
        assert_eq!(stamp["hash"], "h1");
        assert_eq!(stamp["commit"], "0123456789abcdef");
    }

    #[test]
    fn a_linked_worktree_installs_into_the_shared_common_folder() {
        let f = fixture();
        let wt = f.root.parent().unwrap().join("wt");
        git(&f, &["worktree", "add", "-q", "-b", "other", wt.to_str().unwrap()]);
        install(&f.exec, &wt, &f.exe, &Origin::Local).unwrap();
        assert!(paddock_testkit::path::is_file(f.root.join(".git/paddock/hooks").join(BIN_NAME)));
        assert!(
            !paddock_testkit::path::is_dir(wt.join(".git")),
            "a linked worktree's .git is a file"
        );
    }

    #[test]
    fn a_bare_repository_and_its_worktree_share_one_install() {
        let f = fixture();
        let bare = f.root.parent().unwrap().join("bare.git");
        f.exec
            .run(
                "git",
                &["clone", "-q", "--bare", f.root.to_str().unwrap(), bare.to_str().unwrap()],
                &f.root,
                None,
            )
            .unwrap();
        let wt = f.root.parent().unwrap().join("bare-wt");
        f.exec
            .run("git", &["worktree", "add", "-q", wt.to_str().unwrap(), "main"], &bare, None)
            .unwrap();
        install(&f.exec, &wt, &f.exe, &Origin::Local).unwrap();
        assert!(
            paddock_testkit::path::is_file(bare.join("paddock/hooks").join(BIN_NAME)),
            "the binary is in the bare repository's folder"
        );
        // installing from inside the bare repository itself works too (no worktree to find)
        let again = install(&f.exec, &bare, &f.exe, &Origin::Local).unwrap();
        assert!(again.data["binary"].as_str().unwrap().contains("bare.git"));
    }

    #[test]
    fn the_tracked_shim_is_checked_never_written() {
        let f = fixture();
        let shim = f.root.join(SHIM_PATH);
        // missing: a warning, no file
        let missing = install(&f.exec, &f.root, &f.exe, &Origin::Local).unwrap();
        assert_eq!(missing.data["shim_state"], "missing");
        assert!(missing.text.contains("warning") && !shim.try_exists().unwrap(), "{}", missing.text);
        // different: a warning, the file is untouched
        std::fs::write(&shim, "a different shim text\n").unwrap();
        let differs = install(&f.exec, &f.root, &f.exe, &Origin::Local).unwrap();
        assert_eq!(differs.data["shim_state"], "differs");
        assert!(differs.text.contains("warning"), "{}", differs.text);
        assert_eq!(std::fs::read_to_string(&shim).unwrap(), "a different shim text\n");
        // a folder in its place: not known, never "missing"
        std::fs::remove_file(&shim).unwrap();
        std::fs::create_dir(&shim).unwrap();
        let unread = install(&f.exec, &f.root, &f.exe, &Origin::Local).unwrap();
        assert_eq!(unread.data["shim_state"], "cannot be read");
        assert!(
            unread.text.contains("is not known") && !unread.text.contains("is missing"),
            "{}",
            unread.text
        );
        crate::safe_remove::delete_folder(&shim).unwrap();
        // same: quiet
        std::fs::write(&shim, SHIM).unwrap();
        let same = install(&f.exec, &f.root, &f.exe, &Origin::Local).unwrap();
        assert_eq!(same.data["shim_state"], "current");
        assert!(!same.text.contains("warning"));
    }

    #[test]
    fn a_second_run_replaces_the_binary_atomically_and_leaves_no_temporary_file() {
        let f = fixture();
        install(&f.exec, &f.root, &f.exe, &Origin::Local).unwrap();
        std::fs::write(&f.exe, "second binary bytes\n").unwrap();
        let second = install(&f.exec, &f.root, &f.exe, &Origin::Local).unwrap();
        let installed = std::fs::read_to_string(second.data["binary"].as_str().unwrap()).unwrap();
        assert_eq!(installed, "second binary bytes\n");
        assert_eq!(std::fs::read_dir(common_hooks(&f)).unwrap().count(), 2);
    }

    #[test]
    fn a_missing_binary_or_a_folder_that_is_no_repository_is_refused_with_a_next_step() {
        let f = fixture();
        for missing in [f.root.join("nope"), f.exe.join("below-a-file")] {
            let e = install(&f.exec, &f.root, &missing, &Origin::Local).unwrap_err();
            assert!(e.to_string().contains("not a file"), "{e}");
        }
        let outside = f.exe.parent().unwrap().join("not-a-repo");
        std::fs::create_dir_all(&outside).unwrap();
        // the temp folder's parents hold no repository
        let e = install(&f.exec, &outside, &f.exe, &Origin::Local).unwrap_err();
        assert!(e.hint.contains("git repository"), "{e}");
    }

    #[test]
    fn the_tracked_shim_is_the_text_install_compares_with_and_starts_no_program() {
        let tracked = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../githooks/claude-pre-tool-use")).unwrap();
        assert_eq!(tracked, SHIM);
        assert!(SHIM.lines().count() <= 10, "a shim is a few lines");
        // conformance: stand-in — the shim is a tracked shell script and its first line is what this assertion examines
        assert!(SHIM.starts_with("#!/bin/sh\n"));
        // shell builtins only: no git (about 10 ms a call), no sed, no cat
        for program in ["bash", "jq", "python", "git ", "sed ", "cat", "dirname"] {
            assert!(!SHIM.contains(program), "{program}");
        }
        assert!(SHIM.contains("--local"), "the bare-repository way out is in the deny text");
    }

    /// Runs the shim with an empty PATH, so any program it starts fails: only shell builtins and the final `exec` work.
    #[cfg(unix)]
    fn shim_without_path(f: &Fixture, shim: &Path, cwd: &Path, project_dir: Option<&str>, input: &str) -> String {
        let mut args = vec!["PATH=/nonexistent".to_string()];
        if let Some(d) = project_dir {
            args.push(format!("CLAUDE_PROJECT_DIR={d}"));
        }
        args.extend(["/bin/sh".to_string(), shim.to_string_lossy().into_owned()]);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        f.exec.run("env", &args, cwd, Some(input.as_bytes())).unwrap()
    }

    /// The installed guard binary of the shim tests: reads one stdin line and prints its arguments and that line.
    #[cfg(unix)]
    fn builtin_binary(dir: &Path) -> paddock_testkit::StandIn {
        paddock_testkit::StandIn::new(dir, "paddock-dev")
            .answers(paddock_testkit::Actions::new().stdout_with("args: {args} <{stdin_line}>"))
    }

    #[cfg(unix)]
    const BASH_LS: &str = "{\"tool_name\":\"Bash\",\"tool_input\":{\"command\":\"ls\"}}\n";

    #[cfg(unix)]
    #[test]
    fn the_shim_denies_everything_but_the_install_command_while_no_binary_is_installed() {
        let f = fixture();
        let shim = f.root.join(SHIM_PATH);
        std::fs::write(&shim, SHIM).unwrap();
        let call = |cmd: &str| format!("{{\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":\"{cmd}\"}}}}\n");
        for denied in [
            "ls",
            "./dev hooks install && rm x",
            "echo ./dev hooks install",
            "./dev hooks install --other",
        ] {
            let out = shim_without_path(&f, &shim, &f.root, None, &call(denied));
            let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("{denied}: {e}: {out}"));
            assert_eq!(v["hookSpecificOutput"]["permissionDecision"], "deny", "{denied}");
            assert!(
                v["hookSpecificOutput"]["permissionDecisionReason"]
                    .as_str()
                    .unwrap()
                    .contains("./dev hooks install")
            );
        }
        for allowed in ["./dev hooks install", "./dev hooks install --local"] {
            assert_eq!(shim_without_path(&f, &shim, &f.root, None, &call(allowed)), "", "{allowed}");
        }
        let edit = shim_without_path(
            &f,
            &shim,
            &f.root,
            None,
            "{\"tool_name\":\"Edit\",\"tool_input\":{\"file_path\":\"/x\"}}\n",
        );
        assert!(edit.contains("deny"), "an edit is denied too");
    }

    #[cfg(unix)]
    #[test]
    fn the_shim_finds_the_installed_binary_from_every_checkout_layout_without_starting_any_program() {
        let f = fixture();
        let shim = f.root.join(SHIM_PATH);
        std::fs::write(&shim, SHIM).unwrap();
        install(&f.exec, &f.root, &f.exe, &Origin::Local).unwrap();
        builtin_binary(&common_hooks(&f)).install().unwrap();
        let wt = f.root.parent().unwrap().join("wt");
        git(&f, &["worktree", "add", "-q", "-b", "other", wt.to_str().unwrap()]);
        let want = "args: hook pre-tool-use <INPUT>\n";
        // the primary, a subfolder of it, the linked worktree (its .git is a file), a subfolder of that
        for cwd in [f.root.clone(), f.root.join("tools/paddock-dev"), wt.clone(), wt.join("tools")] {
            assert_eq!(shim_without_path(&f, &shim, &cwd, None, "INPUT\n"), want, "{}", cwd.display());
        }
        // CLAUDE_PROJECT_DIR wins over the working folder
        let elsewhere = f.exe.parent().unwrap().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        assert_eq!(
            shim_without_path(&f, &shim, &elsewhere, Some(wt.to_str().unwrap()), "INPUT\n"),
            want
        );
        // a relative gitdir line is read relative to the worktree; the common folder comes from its `commondir` file
        let rel = f.root.parent().unwrap().join("rel");
        std::fs::create_dir_all(&rel).unwrap();
        std::fs::write(rel.join(".git"), "gitdir: ../repo/.git/worktrees/wt\n").unwrap();
        assert_eq!(shim_without_path(&f, &shim, &rel, Some(rel.to_str().unwrap()), "INPUT\n"), want);
        // a worktree folder that is not named like its gitdir still resolves (no name parsing)
        let renamed = f.root.parent().unwrap().join("renamed");
        std::fs::create_dir_all(&renamed).unwrap();
        std::fs::write(
            renamed.join(".git"),
            format!("gitdir: {}\n", f.root.join(".git/worktrees/wt").display()),
        )
        .unwrap();
        assert_eq!(shim_without_path(&f, &shim, &renamed, None, "INPUT\n"), want);
    }

    #[cfg(unix)]
    #[test]
    fn the_shim_works_in_a_bare_repository_and_its_worktrees() {
        let f = fixture();
        let shim = f.root.join(SHIM_PATH);
        std::fs::write(&shim, SHIM).unwrap();
        let bare = f.root.parent().unwrap().join("bare.git");
        f.exec
            .run(
                "git",
                &["clone", "-q", "--bare", f.root.to_str().unwrap(), bare.to_str().unwrap()],
                &f.root,
                None,
            )
            .unwrap();
        let wt = f.root.parent().unwrap().join("bare-wt");
        f.exec
            .run("git", &["worktree", "add", "-q", wt.to_str().unwrap(), "main"], &bare, None)
            .unwrap();
        // before the install: denied, with the way out in the text
        let out = shim_without_path(&f, &shim, &bare, None, BASH_LS);
        assert!(out.contains("deny") && out.contains("--local"), "{out}");
        install(&f.exec, &wt, &f.exe, &Origin::Local).unwrap();
        builtin_binary(&bare.join("paddock/hooks")).install().unwrap();
        for cwd in [&bare, &wt] {
            let out = shim_without_path(&f, &shim, cwd, None, "INPUT\n");
            assert_eq!(out, "args: hook pre-tool-use <INPUT>\n", "{}", cwd.display());
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_shim_also_finds_a_binary_with_the_windows_name() {
        let f = fixture();
        let shim = f.root.join(SHIM_PATH);
        std::fs::write(&shim, SHIM).unwrap();
        let dir = f.root.join(".git/paddock/hooks");
        std::fs::create_dir_all(&dir).unwrap();
        // The stand-in finds its script by its own file name, so both files take the Windows name together.
        builtin_binary(&dir).install().unwrap();
        for suffix in ["", ".stand-in.json"] {
            std::fs::rename(
                dir.join(format!("paddock-dev{suffix}")),
                dir.join(format!("paddock-dev.exe{suffix}")),
            )
            .unwrap();
        }
        assert_eq!(
            shim_without_path(&f, &shim, &f.root, None, "INPUT\n"),
            "args: hook pre-tool-use <INPUT>\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_shim_still_denies_without_a_binary_a_repository_or_a_readable_git_file() {
        let f = fixture();
        let shim = f.root.join(SHIM_PATH);
        std::fs::write(&shim, SHIM).unwrap();
        let denied = |cwd: &Path, project: Option<&str>| shim_without_path(&f, &shim, cwd, project, BASH_LS);
        assert!(denied(&f.root, None).contains("deny"), "no binary installed");
        let outside = f.exe.parent().unwrap().join("not-a-repo");
        std::fs::create_dir_all(&outside).unwrap();
        assert!(denied(&outside, None).contains("deny"), "no repository");
        // a relative project dir, an empty one and .git files that name nothing usable
        assert!(denied(&outside, Some("relative/dir")).contains("deny"));
        assert!(denied(&outside, Some("")).contains("deny"));
        std::fs::write(outside.join(".git"), "gitdir: ../modules/x\n").unwrap();
        assert!(denied(&outside, None).contains("deny"), "a submodule's git file");
        std::fs::write(outside.join(".git"), "").unwrap();
        assert!(denied(&outside, None).contains("deny"), "an empty git file");
        let ok = shim_without_path(
            &f,
            &shim,
            &f.root,
            None,
            "{\"tool_name\":\"Bash\",\"tool_input\":{\"command\":\"./dev hooks install\"}}\n",
        );
        assert_eq!(ok, "", "the install command still passes");
    }

    #[test]
    fn the_settings_proposal_wires_the_shim_for_the_guarded_tools() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../githooks/claude-settings.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let entries = v["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        let matcher = regex::Regex::new(&format!("^(?:{})$", entries[0]["matcher"].as_str().unwrap())).unwrap();
        for tool in [
            "Bash",
            "Edit",
            "Write",
            "NotebookEdit",
            "mcp__serena__initial_instructions",
            "mcp__serena__serena_repl",
        ] {
            assert!(matcher.is_match(tool), "{tool}");
        }
        for tool in ["Read", "Grep", "Glob", "Agent", "mcp__other__x", "BashOutput", "WebFetch"] {
            assert!(!matcher.is_match(tool), "{tool}");
        }
        let hook = &entries[0]["hooks"][0];
        assert_eq!(hook["type"], "command");
        assert!(hook["command"].as_str().unwrap().ends_with(SHIM_PATH));
        assert!(hook["command"].as_str().unwrap().contains("$CLAUDE_PROJECT_DIR"));
        assert_eq!(v["hooks"].as_object().unwrap().len(), 1, "only PreToolUse");
    }

    #[test]
    fn the_readme_says_which_settings_file_lands_and_when() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../githooks/README.md")).unwrap();
        for needle in [
            "claude-settings.json",
            ".claude/settings.json",
            "untracked",
            "--local",
            "bare",
            "core.hooksPath",
        ] {
            assert!(text.contains(needle), "the README does not mention {needle}");
        }
    }

    // ---- the git pre-push hook (user, 2026-11-29): real pushes to a local bare remote, no network ----

    #[test]
    fn the_tracked_pre_push_hook_is_the_text_install_writes() {
        let tracked = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../githooks/pre-push")).unwrap();
        assert_eq!(tracked, PRE_PUSH);
        assert!(PRE_PUSH.starts_with("#!/bin/sh\n"));
        assert!(PRE_PUSH.contains("exec ./dev check --pre-push --refs-from-stdin --remote \"$1\""));
        for bypass in ["LEFTHOOK", "--no-verify", "SKIP"] {
            assert!(!PRE_PUSH.contains(bypass), "no bypass variable in the hook: {bypass}");
        }
    }

    /// lefthook 2.2.2 skips a whole pre-push hook when its own file list is empty ("no matching push files"), which skipped the main
    /// guard on a landing; so the config must not name pre-push at all (read through the YAML parser, ER-42).
    #[test]
    fn lefthook_yml_no_longer_owns_pre_push_and_keeps_its_other_hooks() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lefthook.yml")).unwrap();
        let docs = yaml_rust2::YamlLoader::load_from_str(&text).unwrap();
        let top = docs[0].as_hash().unwrap();
        let has = |k: &str| top.contains_key(&yaml_rust2::Yaml::String(k.into()));
        assert!(
            !has("pre-push"),
            "pre-push belongs to tools/githooks/pre-push (./dev hooks install)"
        );
        assert!(has("pre-commit") && has("commit-msg"), "the other hooks stay with lefthook");
    }

    /// A repository that has `./dev` as a stand-in logging every call and its standard input, a bare remote and the hook installed
    /// through [`install`].
    #[cfg(unix)]
    struct Pushing {
        f: Fixture,
        bare: PathBuf,
        log: PathBuf,
    }

    #[cfg(unix)]
    fn pushing() -> Pushing {
        let f = fixture();
        let log = f.root.parent().unwrap().join("gate.log");
        let dev = f.root.join("dev");
        paddock_testkit::exe::write_program(
            &dev,
            format!(
                "#!/bin/sh\n{{ echo \"ARGS $*\"; cat; }} >> '{log}'\n[ -e '{log}.fail' ] && exit 1\nexit 0\n",
                log = log.display()
            ),
        )
        .unwrap();
        git(&f, &["add", "-A"]);
        git(&f, &["commit", "-q", "-m", "dev"]);
        let bare = f.root.parent().unwrap().join("remote.git");
        f.exec
            .run(
                "git",
                &["clone", "-q", "--bare", f.root.to_str().unwrap(), bare.to_str().unwrap()],
                &f.root,
                None,
            )
            .unwrap();
        git(&f, &["remote", "add", "origin", bare.to_str().unwrap()]);
        git(&f, &["fetch", "-q", "origin"]);
        git(&f, &["branch", "-q", "--set-upstream-to=origin/main", "main"]);
        install(&f.exec, &f.root, &f.exe, &Origin::Local).unwrap();
        Pushing { f, bare, log }
    }

    #[cfg(unix)]
    impl Pushing {
        fn gate_log(&self) -> String {
            std::fs::read_to_string(&self.log).unwrap_or_default()
        }
        fn commit(&self, file: &str) -> String {
            std::fs::write(self.f.root.join(file), "x\n").unwrap();
            git(&self.f, &["add", "-A"]);
            git(&self.f, &["commit", "-q", "-m", file]);
            git(&self.f, &["rev-parse", "HEAD"]).trim().to_string()
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_docs_only_commit_pushed_to_main_runs_the_gate_with_gits_lines_on_stdin() {
        let p = pushing();
        let sha = p.commit("docs.md");
        git(&p.f, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
        let log = p.gate_log();
        assert!(log.contains("ARGS check --pre-push --refs-from-stdin --remote origin"), "{log}");
        assert!(
            log.contains(&format!("{sha} refs/heads/main")),
            "git's pre-push line reached the gate: {log}"
        );
    }

    /// The landing that skipped the guard: a sha pushed from a checkout whose HEAD is its own upstream (lefthook's file list was empty).
    #[cfg(unix)]
    #[test]
    fn a_sha_pushed_from_a_checkout_at_its_upstream_runs_the_gate() {
        let p = pushing();
        git(&p.f, &["checkout", "-q", "-b", "feat"]);
        let sha = p.commit("f.txt");
        git(&p.f, &["checkout", "-q", "main"]);
        assert_eq!(
            git(&p.f, &["rev-parse", "HEAD"]),
            git(&p.f, &["rev-parse", "origin/main"]),
            "HEAD is the upstream"
        );
        git(&p.f, &["push", "-q", "origin", &format!("{sha}:refs/heads/main")]);
        let log = p.gate_log();
        assert!(
            log.contains(&format!("{sha} refs/heads/main")),
            "the gate ran for the pushed sha: {log:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_normal_branch_push_runs_the_gate_and_a_failing_gate_refuses_the_push() {
        let p = pushing();
        git(&p.f, &["checkout", "-q", "-b", "feat"]);
        let sha = p.commit("g.txt");
        git(&p.f, &["push", "-q", "origin", "feat"]);
        assert!(p.gate_log().contains(&format!("{sha} refs/heads/feat")), "{}", p.gate_log());
        std::fs::write(format!("{}.fail", p.log.display()), "").unwrap();
        p.commit("h.txt");
        let e = p.f.exec.run("git", &["push", "-q", "origin", "feat"], &p.f.root, None);
        assert!(e.is_err(), "a gate that exits 1 refuses the push");
        let remote = p.f.exec.run("git", &["rev-parse", "refs/heads/feat"], &p.bare, None).unwrap();
        assert_eq!(remote.trim(), sha, "the remote branch did not move");
    }

    /// `git args` in the fixture; a refused push is `Err`.
    #[cfg(unix)]
    fn push(p: &Pushing, args: &[&str]) -> Result<String, String> {
        let all: Vec<&str> = ["push", "-q", "origin"].iter().chain(args).copied().collect();
        p.f.exec.run("git", &all, &p.f.root, None).map_err(|e| e.message)
    }

    /// The installed hook with the shell words `stdin` for its standard input: what it says, and `code=<n>` in the last line.
    #[cfg(unix)]
    fn hook_reads(p: &Pushing, stdin: &str) -> String {
        let hook = p.f.root.join(".git/hooks/pre-push");
        let run = format!("'{}' origin {stdin} 2>&1; echo code=$?", hook.display());
        p.f.exec.run("sh", &["-c", &run], &p.f.root, None).unwrap()
    }

    /// Puts two tools in place: the one `./dev hooks install` left beside the hook, which answers
    /// `hooks main-tool`, and the tool of main that it names. Both log like `./dev` does, with a word of their own.
    #[cfg(unix)]
    fn mains_tool(p: &Pushing, answers: bool, stamp: serde_json::Value) {
        let folder = p.f.root.parent().unwrap();
        let write = |path: &Path, text: String| {
            paddock_testkit::exe::write_program(path, text).unwrap();
        };
        let (main, log) = (folder.join("mains-tool"), p.log.display().to_string());
        write(
            &main,
            format!("#!/bin/sh\n{{ echo \"MAINS $* judged=$DEVKIT_RULES_JUDGED dir=$GIT_DIR\"; cat; }} >> '{log}'\n"),
        );
        let dir = common_hooks(&p.f);
        let says = if answers {
            format!("echo '{}'", main.display())
        } else {
            "echo \"error: unrecognized subcommand 'main-tool'\" >&2; exit 2".to_string()
        };
        write(
            &dir.join(BIN_NAME),
            format!("#!/bin/sh\necho \"INSTALLED $*\" >> '{log}'\n{says}\n"),
        );
        std::fs::write(dir.join(STAMP_NAME), serde_json::to_string_pretty(&stamp).unwrap()).unwrap();
    }

    /// The stamp of a bare `./dev hooks install`.
    #[cfg(unix)]
    fn from_main() -> serde_json::Value {
        json!({"base": "origin/main", "local": false})
    }

    /// Roadmap 1800: a push with nothing to send starts no tool and is no refusal.
    #[cfg(unix)]
    #[test]
    fn a_push_that_sends_nothing_starts_no_tool() {
        let p = pushing();
        push(&p, &["main"]).unwrap();
        assert_eq!(p.gate_log(), "");
        let said = hook_reads(&p, "</dev/null");
        assert!(said.contains("sends nothing") && said.ends_with("\ncode=0\n"), "{said}");
        assert_eq!(said.lines().count(), 2, "one line: {said}");
        // The control: a commit starts it.
        p.commit("a.txt");
        push(&p, &["main:feat"]).unwrap();
        assert!(p.gate_log().starts_with("ARGS check --pre-push"), "{}", p.gate_log());
    }

    /// Standard input that is closed, cannot be read or ends in the middle of a line is no empty list.
    #[cfg(unix)]
    #[test]
    fn a_hook_that_cannot_read_what_git_sends_refuses() {
        let p = pushing();
        for (stdin, why) in [("<&-", "could not be read"), ("<.", "could not be read"), ("<cut", "was cut")] {
            std::fs::write(p.f.root.join("cut"), "refs/heads/x 1 refs/heads/x").unwrap();
            let said = hook_reads(&p, stdin);
            assert!(said.ends_with("\ncode=1\n"), "{stdin}: {said}");
            assert!(said.contains(why) && said.contains("Next step:"), "{stdin}: {said}");
        }
        assert_eq!(p.gate_log(), "", "no tool started");
    }

    /// Roadmap 1810: the worktree's own tool never starts for a red proof, however it is named; main's does, with git's lines unchanged.
    #[cfg(unix)]
    #[test]
    fn a_red_proof_is_checked_by_mains_tool_and_never_by_its_own() {
        let p = pushing();
        mains_tool(&p, true, from_main());
        git(&p.f, &["checkout", "-q", "-b", "measure/x"]);
        let sha = p.commit("g.txt");
        // By the branch's name, by the remote's name from another branch, and another ref from a worktree on a measure/ branch.
        push(&p, &["measure/x"]).unwrap();
        push(&p, &["HEAD:refs/heads/feat/y"]).unwrap();
        git(&p.f, &["checkout", "-q", "-b", "feat/z"]);
        push(&p, &["feat/z:refs/heads/measure/z"]).unwrap();
        git(&p.f, &["checkout", "-q", "--detach"]);
        push(&p, &["measure/x:refs/heads/feat/w"]).unwrap();
        push(&p, &["HEAD:refs/heads/measure/v"]).unwrap();
        let log = p.gate_log();
        assert!(!log.contains("ARGS"), "its own tool never starts: {log}");
        let mains = "MAINS check --pre-push --refs-from-stdin --remote origin judged=1 dir=\n";
        assert_eq!(log.matches(mains).count(), 5, "{log}");
        assert_eq!(log.matches("INSTALLED hooks main-tool\n").count(), 5, "{log}");
        let zero = "0".repeat(40);
        assert!(
            log.contains(&format!("refs/heads/measure/x {sha} refs/heads/measure/x {zero}\n")),
            "{log}"
        );
        // The control: a branch of another name keeps its own.
        git(&p.f, &["checkout", "-q", "feat/z"]);
        push(&p, &["feat/z", "measure/x:refs/heads/measure/u"]).unwrap();
        assert_eq!(p.gate_log().matches(mains).count(), 6, "a mix goes the strict way");
        push(&p, &["feat/z:feat/zz"]).unwrap();
        assert!(p.gate_log().contains("ARGS check"), "{}", p.gate_log());
    }

    /// A delete brings no code in: main's tool is asked only when the branch or something that is sent is a red proof.
    #[cfg(unix)]
    #[test]
    fn deleting_a_red_proof_needs_no_tool_of_main() {
        let p = pushing();
        let commit = p.commit("g.txt");
        push(&p, &["main"]).unwrap();
        for name in ["x", "y", "z"] {
            let there = ["update-ref", &format!("refs/heads/measure/{name}"), &commit];
            p.f.exec.run("git", &there, &p.bare, None).unwrap();
        }
        std::fs::remove_file(&p.log).unwrap();
        // The installed tool is not known to be main's: the checkout's own tool looks at a delete, alone and beside another branch.
        push(&p, &["--delete", "measure/x"]).unwrap();
        push(&p, &[":refs/heads/measure/y", "HEAD:refs/heads/feat/a"]).unwrap();
        assert_eq!(p.gate_log().matches("ARGS check --pre-push").count(), 2, "{}", p.gate_log());
        assert!(p.gate_log().contains("(delete) 0"), "{}", p.gate_log());
        // Beside a red proof that is sent, on a branch measure/*, and for a line that only looks like a delete, it does not.
        let both = [":refs/heads/measure/z", "HEAD:refs/heads/measure/w"];
        assert!(push(&p, &both).unwrap_err().contains("built from main"));
        std::fs::write(p.f.root.join("lines"), format!("(delete) {commit} refs/heads/measure/v {commit}\n")).unwrap();
        assert!(hook_reads(&p, "<lines").contains("built from main"));
        git(&p.f, &["checkout", "-q", "-b", "measure/own"]);
        assert!(push(&p, &["--delete", "measure/z"]).unwrap_err().contains("built from main"));
        assert_eq!(p.gate_log().matches("ARGS").count(), 2, "{}", p.gate_log());
        mains_tool(&p, true, from_main());
        git(&p.f, &["checkout", "-q", "main"]);
        push(&p, &both).unwrap();
        let log = p.gate_log();
        let mains = log.split_once("MAINS check --pre-push").unwrap().1;
        assert!(
            mains.contains("(delete) 0") && mains.contains("refs/heads/measure/w"),
            "both lines arrive: {log}"
        );
    }

    /// No tool of main: refused with the next step, never checked by the branch's own.
    #[cfg(unix)]
    #[test]
    fn a_red_proof_without_mains_tool_is_refused() {
        let p = pushing();
        let dir = common_hooks(&p.f);
        p.commit("g.txt");
        let refused = |what: &str| {
            let said = push(&p, &["HEAD:refs/heads/measure/x"]).unwrap_err();
            assert!(
                said.contains("::error::pre-push: refused:")
                    && said.contains("in a checkout of origin/main, run ./dev hooks install, then push again."),
                "{what}: {said}"
            );
            assert!(
                !p.gate_log().contains("ARGS") && !p.gate_log().contains("MAINS"),
                "{what}: {}",
                p.gate_log()
            );
            let there =
                p.f.exec
                    .run("git", &["rev-parse", "--verify", "-q", "refs/heads/measure/x"], &p.bare, None);
            assert!(there.is_err(), "{what}: nothing arrived");
            said
        };
        mains_tool(&p, true, json!({"base": null, "local": true}));
        assert!(refused("a --local install").contains("built from main"));
        mains_tool(&p, true, json!({"base": "my-branch", "local": false}));
        assert!(refused("an install with --base").contains("built from main"));
        mains_tool(&p, false, from_main());
        assert!(refused("an installed tool that is too old").contains("too old"));
        mains_tool(&p, true, from_main());
        std::fs::remove_file(p.f.root.parent().unwrap().join("mains-tool")).unwrap();
        assert!(refused("the named tool is gone").contains("is not at"));
        mains_tool(&p, true, from_main());
        std::fs::remove_file(dir.join(STAMP_NAME)).unwrap();
        refused("no stamp");
        mains_tool(&p, true, from_main());
        std::fs::remove_file(dir.join(BIN_NAME)).unwrap();
        assert!(refused("nothing installed").contains("no tool is installed"));
        // The control.
        mains_tool(&p, true, from_main());
        push(&p, &["HEAD:refs/heads/measure/x"]).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn install_places_the_hook_keeps_a_foreign_one_and_leaves_commit_msg_and_hooks_path_alone() {
        let f = fixture();
        let hooks = f.root.join(".git/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::write(hooks.join("commit-msg"), "#!/bin/sh\necho theirs\n").unwrap();
        std::fs::write(hooks.join("pre-push"), "#!/bin/sh\n# generated by lefthook\nexit 0\n").unwrap();
        let report = install(&f.exec, &f.root, &f.exe, &Origin::Local).unwrap();
        assert_eq!(std::fs::read_to_string(hooks.join("pre-push")).unwrap(), PRE_PUSH);
        assert_eq!(
            std::fs::read_to_string(hooks.join("pre-push.old")).unwrap(),
            "#!/bin/sh\n# generated by lefthook\nexit 0\n"
        );
        assert_eq!(
            std::fs::read_to_string(hooks.join("commit-msg")).unwrap(),
            "#!/bin/sh\necho theirs\n"
        );
        assert!(
            f.exec
                .run("git", &["config", "--local", "--get", "core.hooksPath"], &f.root, None)
                .is_err()
        );
        assert!(
            report.text.contains("replaced") && report.data["pre_push_before"] == "LefthookStub",
            "{}",
            report.text
        );
        let again = install(&f.exec, &f.root, &f.exe, &Origin::Local).unwrap();
        assert!(
            again.text.contains("is current") && again.data["pre_push_before"] == "Ours",
            "{}",
            again.text
        );
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(hooks.join("pre-push")).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }

    /// A hook that is no text is another program's all the same: it is saved before ours takes its place. One that cannot be read (a link to
    /// itself, for root too) stays, and the command says so.
    #[cfg(unix)]
    #[test]
    fn a_hook_that_cannot_be_read_as_text_is_never_overwritten_unsaved() {
        let f = fixture();
        let hooks = f.root.join(".git/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let hook = hooks.join("pre-push");
        let theirs = b"#!/bin/sh\necho \xff\n";
        std::fs::write(&hook, theirs).unwrap();
        install(&f.exec, &f.root, &f.exe, &Origin::Local).unwrap();
        assert_eq!(std::fs::read(hooks.join("pre-push.old")).unwrap(), theirs);
        assert_eq!(std::fs::read_to_string(&hook).unwrap(), PRE_PUSH);

        std::fs::remove_file(&hook).unwrap();
        std::os::unix::fs::symlink(&hook, &hook).unwrap();
        let refused = install(&f.exec, &f.root, &f.exe, &Origin::Local).unwrap_err();
        assert!(
            refused.message.contains("could not be read, so it stays as it is"),
            "{}",
            refused.message
        );
        assert_eq!(std::fs::read_link(&hook).unwrap(), hook);
        let warning = pre_push_warning(&f.exec, &f.root).unwrap();
        assert!(warning.contains("it cannot be read"), "{warning}");
    }

    #[cfg(unix)]
    #[test]
    fn the_check_warns_when_the_installed_pre_push_is_not_ours_and_is_silent_when_it_is() {
        let f = fixture();
        let hooks = f.root.join(".git/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let w = pre_push_warning(&f.exec, &f.root).unwrap();
        assert!(
            w.starts_with("::warning::pre-push:") && w.contains("there is none") && w.contains("./dev hooks install"),
            "{w}"
        );
        std::fs::write(hooks.join("pre-push"), "#!/bin/sh\n# lefthook\n").unwrap();
        assert!(pre_push_warning(&f.exec, &f.root).unwrap().contains("lefthook's"));
        std::fs::write(hooks.join("pre-push"), "#!/bin/sh\nexit 0\n").unwrap();
        assert!(pre_push_warning(&f.exec, &f.root).unwrap().contains("another program's"));
        std::fs::write(hooks.join("pre-push"), PRE_PUSH).unwrap();
        assert_eq!(pre_push_warning(&f.exec, &f.root), None);
    }

    /// Where git keeps its hooks is not known: that is said, never taken for "ours".
    #[test]
    fn hooks_that_cannot_be_looked_for_are_said_and_not_taken_for_ours() {
        struct NoGit;
        impl Exec for NoGit {
            fn run(&self, _: &str, _: &[&str], _: &Path, _: Option<&[u8]>) -> Result<String, CliError> {
                Err(CliError::failure("git said no"))
            }
        }
        let said = pre_push_warning(&NoGit, Path::new(".")).unwrap();
        assert!(said.contains("is not known") && said.contains("git said no"), "{said}");
        assert!(!is_installed(&NoGit, Path::new(".")));
    }
}

//! `worktree drop --kept-in <bundle>`: commits that no remote has still count as safe when a git bundle holds them (user decision 771,
//! 2026-12-18; the old worktrees of 2026-12-18 were kept in one bundle before they were dropped).
//!
//! How the bundle is judged, with git itself and nothing written to the repository: a scratch repository (made here, removed on every
//! exit) borrows the real repository's objects through `objects/info/alternates`, runs `git bundle verify` and fetches the bundle's refs
//! into a namespace of its own, so the real repository gets no object and no ref. The worktree's HEAD must then be reachable from those
//! refs. A bundle may be thin (its header lists prerequisites: commits it leaves out because the receiver has them), as `git bundle create
//! <refs> --not <base>` makes; every prerequisite must be a commit that a remote-tracking branch holds, or the bundle would lean on a
//! commit that exists only in this folder. With that, every commit no remote has and that is reachable from a bundle ref is in the bundle's
//! own pack. Every commit no remote has is an ancestor of HEAD, so a HEAD that is reachable means all of them are held.

use super::git::git_at;
use crate::git::Git;
use paddock_cli::CliError;
use std::io::BufRead;
use std::path::{Path, PathBuf};

/// The longest bundle header read (lines): a header is a few dozen lines; more is not a bundle this command takes.
const MAX_HEADER_LINES: usize = 10_000;

/// The most covered commits a report lists; the count is always the whole number.
const LISTED: usize = 20;

/// What a bundle covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Covered {
    /// The bundle, as an absolute path.
    pub bundle: PathBuf,
    /// The worktree's HEAD that was checked: a drop with another HEAD is not covered.
    pub head: String,
    /// How many refs the bundle holds.
    pub heads: usize,
    /// How many commits no remote has were covered.
    pub commits: usize,
    /// The first of them (full ids), at most [`LISTED`].
    pub listed: Vec<String>,
}

impl Covered {
    /// The decision as one line for the log.
    pub fn line(&self) -> String {
        let shown: Vec<&str> = self.listed.iter().map(|c| &c[..c.len().min(12)]).collect();
        let more = if self.commits > shown.len() { ", ..." } else { "" };
        format!(
            "bundle {} ({} refs) holds HEAD {} and the {} commit(s) no remote has: {}{more}",
            self.bundle.display(),
            self.heads,
            &self.head[..self.head.len().min(12)],
            self.commits,
            shown.join(" ")
        )
    }
}

/// The bundle path as the user gave it, made safe to use: it must exist and be a file. Returns the real path.
pub fn bundle_file(given: &Path) -> Result<PathBuf, CliError> {
    let real = paddock_env::winpath::real(given).map_err(|e| {
        CliError::refused(format!("--kept-in {}: {e}; nothing was removed.", given.display()))
            .with_hint("Give the path of an existing git bundle file (`git bundle create <file> <refs>`).")
    })?;
    let file = real.metadata().map_err(|e| {
        CliError::refused(format!(
            "--kept-in {} cannot be looked at ({e}); nothing was removed.",
            real.display()
        ))
        .with_hint("Give this user the right to read it, then run the command again.")
    })?;
    if !file.is_file() {
        return Err(
            CliError::refused(format!("--kept-in {} is not a file; nothing was removed.", real.display()))
                .with_hint("Give the path of a git bundle file, not a folder."),
        );
    }
    Ok(real)
}

/// The prerequisite commits of the bundle at `file`: the `-<oid> <comment>` lines of its text header (gitformat-bundle). Bounded; a
/// file that is not a bundle gives an error (`git bundle verify` has named that already).
fn prerequisites(file: &Path) -> Result<Vec<String>, String> {
    let f = std::fs::File::open(file).map_err(|e| format!("it cannot be opened: {e}"))?;
    let mut lines = std::io::BufReader::new(f).split(b'\n');
    let first = lines.next().ok_or("it is empty")?.map_err(|e| e.to_string())?;
    if !first.starts_with(b"# v2 git bundle") && !first.starts_with(b"# v3 git bundle") {
        return Err("its first line is not a git bundle signature".into());
    }
    let mut out = Vec::new();
    for line in lines.take(MAX_HEADER_LINES) {
        let line = line.map_err(|e| e.to_string())?;
        if line.is_empty() {
            return Ok(out);
        }
        if let Some(rest) = line.strip_prefix(b"-") {
            let oid: Vec<u8> = rest.iter().copied().take_while(|b| b.is_ascii_hexdigit()).collect();
            out.push(String::from_utf8_lossy(&oid).into_owned());
        }
    }
    Err(format!("its header is longer than {MAX_HEADER_LINES} lines"))
}

/// Whether `bundle` holds the HEAD of the worktree `dir` (and so every commit no remote has). Err is a refusal that says why.
pub fn check(dir: &Path, bundle: &Path) -> Result<Covered, CliError> {
    let bundle = bundle_file(bundle)?;
    let shown = bundle.display().to_string();
    // The form a program (git) is given on every OS.
    let b = paddock_env::winpath::real_for_tools(&bundle)
        .map_err(|e| CliError::refused(format!("--kept-in {shown} cannot be given to git: {e}; nothing was removed.")))?;
    let not_covered = |why: String| {
        CliError::refused(format!(
            "the bundle {shown} does not hold the commits of {}: {why}; nothing was removed.",
            dir.display()
        ))
        .with_hint("Make a bundle of the branch (`git bundle create <file> <branch>`), or push the commits, then drop again.")
    };
    let git = git_at(dir);
    let git_err = |e: crate::git::GitError| CliError::refused(format!("git could not be read for --kept-in: {e}; nothing was removed."));
    let head = git.text(&["rev-parse", "HEAD"]).map_err(git_err)?.trim().to_string();
    let local_only = git.text(&["rev-list", "HEAD", "--not", "--remotes"]).map_err(git_err)?;
    let local_only: Vec<String> = local_only.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    let format = git
        .text(&["rev-parse", "--show-object-format"])
        .map_err(git_err)?
        .trim()
        .to_string();

    // The scratch repository is the tool's own folder: removed when `scratch` goes out of scope, on success, refusal and panic.
    let scratch = tempfile::Builder::new().prefix("paddock-kept-in-").tempdir().map_err(|e| {
        CliError::refused(format!(
            "a scratch folder for --kept-in could not be made: {e}; nothing was removed."
        ))
    })?;
    let sg = Git::owned(scratch.path());
    sg.text(&["init", "-q", "--bare", &format!("--object-format={format}"), "."])
        .map_err(git_err)?;
    // The scratch repository sees the real objects (read-only) so that a thin bundle's prerequisites and its connectivity check resolve.
    let objects = git
        .text(&["rev-parse", "--path-format=absolute", "--git-path", "objects"])
        .map_err(git_err)?;
    let alternates = scratch.path().join("objects").join("info");
    std::fs::create_dir_all(&alternates)
        .and_then(|()| std::fs::write(alternates.join("alternates"), format!("{}\n", objects.trim())))
        .map_err(|e| {
            CliError::refused(format!(
                "a scratch repository for --kept-in could not be set up: {e}; nothing was removed."
            ))
        })?;
    let verify = sg.output(&["bundle", "verify", &b]).map_err(git_err)?;
    if !verify.ok {
        return Err(not_covered(format!("`git bundle verify` says: {}", verify.stderr.trim())));
    }
    // Every prerequisite must be held by a remote: a commit only this folder has is not kept by a bundle that leans on it.
    let prereqs = prerequisites(&bundle).map_err(|why| not_covered(format!("its header could not be read: {why}")))?;
    if !prereqs.is_empty() {
        let mut args = vec!["rev-list", "--count"];
        args.extend(prereqs.iter().map(String::as_str));
        args.extend(["--not", "--remotes"]);
        let leaning = git.output(&args).map_err(git_err)?;
        if !leaning.ok || leaning.stdout.trim() != "0" {
            return Err(not_covered(format!(
                "it needs {} prerequisite commit(s) that no remote branch holds ({} commit(s) would be missing)",
                prereqs.len(),
                if leaning.ok {
                    leaning.stdout.trim()
                } else {
                    "an unknown number of"
                }
            )));
        }
    }
    let fetched = sg.output(&["fetch", "-q", &b, "+refs/*:refs/kept/*"]).map_err(git_err)?;
    if !fetched.ok {
        return Err(not_covered(format!("its refs could not be read: {}", fetched.stderr.trim())));
    }
    let heads = sg.text(&["for-each-ref", "refs/kept"]).map_err(git_err)?.lines().count();
    // A HEAD the bundle lacks is an unknown object there: git fails, which is an answer, not a pass.
    let left = sg
        .output(&["rev-list", "--count", &head, "--not", "--glob=refs/kept/*"])
        .map_err(git_err)?;
    if !left.ok || left.stdout.trim() != "0" {
        return Err(not_covered(format!(
            "HEAD {} is not reachable from its {heads} ref(s)",
            &head[..head.len().min(12)]
        )));
    }
    Ok(Covered {
        bundle,
        head,
        heads,
        commits: local_only.len(),
        listed: local_only.into_iter().take(LISTED).collect(),
    })
}

//! `./dev check new-id`: the next free conformance check id across the whole repository, not one tree (ER-21: the ids C110
//! (twice), C113 and C119 were each taken by two parallel branches; `check-ids-unique` sees one tree only).
//!
//! An id is taken when any of these names it: a file `conformance/src/checks/C<n>-*.mjs`, an `import C<n>` in that folder's
//! `index.mjs`, a `| C<n> |` row of `conformance/README.md`, a Rust check file `tools/paddock-dev/src/check/c<n>*.rs`, an
//! `id = "C<n>"` line of `docs/gates.toml`, or a reservation file `conformance/reserved/C<n>-<branch-slug>` (`--reserve <branch>`
//! creates one file per reservation as the record). `--reserve` first takes the id on the origin remote by pushing a blob to
//! `refs/paddock/check-ids/C<n>` (a push that creates a ref fails when it exists, so the server decides atomically and every machine
//! sees the reservation at once, before any branch is pushed); a refused push moves on to the next number, and the file is written
//! only after a push was accepted.
//! Two reservation files with the same id (two branches that reserved it) are an error: the scan lists both branches. The scan reads
//! the working tree, every local branch and every branch of the origin remote as the remote has it now (`git ls-remote`, not this
//! clone's possibly stale `origin/*` copies; tips this clone lacks are fetched first): one `git for-each-ref`, one `git ls-remote`,
//! one `git cat-file --batch-check`, at most one `git fetch`, one `git ls-tree` per distinct tip and one `git cat-file --batch` for
//! the distinct blobs; no checkout. A remote that cannot be read is an error, never a scan of the cache. It is bounded
//! ([`MAX_REFS`]) and logs what it read and how long it took on standard error (ER-27). The id printed is the highest taken plus one.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::input_hash::{Exec, Real};
use crate::look::listing;
use paddock_cli::{CliError, Report};
use paddock_env::{There, there};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// The folder of the check modules and their `index.mjs`.
const CHECKS_DIR: &str = "conformance/src/checks";
/// The folder of the reservation files, one per reservation.
pub const RESERVED_DIR: &str = "conformance/reserved";
/// The Rust-hosted checks (`c120.rs`).
const RUST_DIR: &str = "tools/paddock-dev/src/check";
/// The gate register, whose `id = "C<n>"` lines name checks too.
const GATES: &str = "docs/gates.toml";
/// The README whose table lists every check (Rust-hosted ones too).
const README: &str = "conformance/README.md";
/// The most distinct branch tips scanned; more is an error, not a silent cut (a stale-branch cleanup is the next step).
pub const MAX_REFS: usize = 3000;

/// The names of the reservation files in `root`'s [`RESERVED_DIR`], sorted: the one accessor of the folder `check new-id --reserve`
/// writes (a test reads it through this, never by its path: it changes whenever a check is reserved). An error when it cannot be read.
pub fn reserved_file_names(root: &Path) -> Result<Vec<String>, String> {
    let dir = root.join(RESERVED_DIR);
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map_err(|e| format!("{} cannot be read: {e}", dir.display()))?
        .map(|e| {
            e.map(|e| e.file_name().to_string_lossy().into_owned())
                .map_err(|e| format!("{}: {e}", dir.display()))
        })
        .collect::<Result<_, _>>()?;
    names.sort();
    Ok(names)
}

/// The number of a check id word (`C121` gives 121).
fn id_number(word: &str) -> Option<u32> {
    let digits = word.strip_prefix('C')?;
    if digits.is_empty() || digits.len() > 6 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// The id of a path that names one: a check module (`conformance/src/checks/C121-name.mjs`), a Rust check
/// (`tools/paddock-dev/src/check/c121.rs`) or a reservation file (`conformance/reserved/C121-slug`).
pub fn id_of_path(path: &str) -> Option<u32> {
    if let Some(name) = path.strip_prefix(RUST_DIR).and_then(|n| n.strip_prefix('/')) {
        let word = name.strip_prefix('c')?.split(['-', '.', '_']).next()?;
        return id_number(&format!("C{word}"));
    }
    let name = path
        .strip_prefix(CHECKS_DIR)
        .or_else(|| path.strip_prefix(RESERVED_DIR))?
        .strip_prefix('/')?;
    id_number(name.split(['-', '.']).next()?)
}

/// The branch slug of a reservation file name (`C121-feat-x` gives `feat-x`).
fn reservation_slug(path: &str) -> Option<&str> {
    path.strip_prefix(RESERVED_DIR)?.strip_prefix('/')?.split_once('-').map(|s| s.1)
}

/// A branch name as a file name part: lower-case letters, digits and dots, anything else a single `-`.
pub fn slug(branch: &str) -> String {
    let mut s = String::new();
    for c in branch.chars() {
        if c.is_ascii_alphanumeric() || c == '.' {
            s.push(c.to_ascii_lowercase());
        } else if !s.ends_with('-') {
            s.push('-');
        }
    }
    s.trim_matches('-').to_string()
}

/// The ids of `id = "C<n>"` lines (the gate register).
pub fn ids_of_gates(text: &str) -> Vec<u32> {
    text.lines()
        .filter_map(|l| {
            let v = l.trim().strip_prefix("id")?.trim_start().strip_prefix('=')?.trim();
            id_number(v.trim_matches('"'))
        })
        .collect()
}

/// The ids imported by an `index.mjs` (`import C121 from ...`).
pub fn ids_of_index(text: &str) -> Vec<u32> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("import ")?.split_whitespace().next().and_then(id_number))
        .collect()
}

/// The ids of the README's table rows (`| C121 | ...`).
pub fn ids_of_readme(text: &str) -> Vec<u32> {
    text.lines()
        .filter_map(|l| {
            l.trim()
                .strip_prefix('|')?
                .trim_start()
                .split([' ', '|'])
                .next()
                .and_then(id_number)
        })
        .collect()
}

/// Where each taken id was seen (a few source names, for the report).
#[derive(Default)]
pub struct Taken {
    by_id: BTreeMap<u32, BTreeSet<String>>,
    /// Reservation file names per id (two different names for one id are a double reservation).
    reserved: BTreeMap<u32, BTreeSet<String>>,
}

impl Taken {
    fn add(&mut self, id: u32, source: &str) {
        self.by_id.entry(id).or_default().insert(source.to_string());
    }

    /// The highest id taken, or 0.
    pub fn max(&self) -> u32 {
        self.by_id.keys().next_back().copied().unwrap_or(0)
    }

    /// The first source that holds `id`.
    pub fn first_source(&self, id: u32) -> Option<&str> {
        self.by_id.get(&id)?.iter().next().map(String::as_str)
    }

    /// The ids reserved by more than one file: `(id, file names)`.
    pub fn double_reservations(&self) -> Vec<(u32, Vec<String>)> {
        self.reserved
            .iter()
            .filter(|(_, f)| f.len() > 1)
            .map(|(i, f)| (*i, f.iter().cloned().collect()))
            .collect()
    }

    fn add_file(&mut self, path: &str, text: &str, source: &str) {
        let ids: Vec<u32> = if path.ends_with("/index.mjs") {
            ids_of_index(text)
        } else if path == README {
            ids_of_readme(text)
        } else if path == GATES {
            ids_of_gates(text)
        } else {
            vec![]
        };
        for id in ids {
            self.add(id, source);
        }
    }
}

fn git(exec: &dyn Exec, root: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<String, CliError> {
    exec.run("git", args, root, stdin)
}

/// A look at this checkout, which may lack what is looked at. An id in what could not be read would be given out a second time.
fn look<T>(at: &Path, said: std::io::Result<T>) -> Result<Option<T>, CliError> {
    match there(said) {
        There::Yes(found) => Ok(Some(found)),
        There::No => Ok(None),
        There::NotKnown(e) => Err(CliError::failure(format!(
            "::error::check new-id: {} cannot be read: {e}. An id that stands there may be taken, so none is given out.",
            at.display()
        ))
        .with_hint("Make it readable for this user and run it again.")),
    }
}

/// What one scan read, for the log line.
pub struct Scan {
    /// The ids found and where.
    pub taken: Taken,
    /// Branches listed.
    pub refs: usize,
    /// Distinct branch tips read.
    pub tips: usize,
    /// Distinct files read.
    pub blobs: usize,
}

/// Scans the working tree of `root` and every distinct branch tip (local and `origin/*`).
pub fn scan(exec: &dyn Exec, root: &Path) -> Result<Scan, CliError> {
    let mut taken = Taken::default();
    // The working tree: what this checkout has, committed or not.
    for dir in [CHECKS_DIR, RUST_DIR, RESERVED_DIR] {
        let at = root.join(dir);
        for e in look(&at, listing(&at))?.unwrap_or_default() {
            let path = format!("{dir}/{}", e.file_name().to_string_lossy());
            if let Some(id) = id_of_path(&path) {
                taken.add(id, "working tree");
                if dir == RESERVED_DIR {
                    taken.reserved.entry(id).or_default().insert(path);
                }
            }
        }
    }
    for rel in [format!("{CHECKS_DIR}/index.mjs"), README.to_string(), GATES.to_string()] {
        let at = root.join(&rel);
        if let Some(text) = look(&at, std::fs::read_to_string(&at))? {
            taken.add_file(&rel, &text, "working tree");
        }
    }
    let listing = git(
        exec,
        root,
        &["for-each-ref", "--format=%(objectname) %(refname:short)", "refs/heads"],
        None,
    )?;
    // One name per distinct tip: branches that point at the same commit read the same tree.
    let mut tips: BTreeMap<String, String> = BTreeMap::new();
    let mut refs = 0usize;
    for line in listing.lines() {
        let Some((sha, name)) = line.split_once(' ') else { continue };
        refs += 1;
        tips.entry(sha.to_string()).or_insert_with(|| name.to_string());
    }
    for (sha, name) in remote_branches(exec, root)? {
        refs += 1;
        tips.entry(sha).or_insert_with(|| format!("{REMOTE}/{name}"));
    }
    if tips.len() > MAX_REFS {
        return Err(CliError::failure(format!(
            "::error::check new-id: {} distinct branch tips, more than the limit {MAX_REFS}.",
            tips.len()
        ))
        .with_hint("Delete merged branches (`./dev worktree clean`, `git branch -d`) and run it again."));
    }
    for id in remote_reservations(exec, root)? {
        taken.add(id, "reservation ref");
    }
    fetch_missing(exec, root, &tips)?;
    // Per tip: the files of the checks folder and the three listed files, as blob ids.
    let mut blobs: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (sha, name) in &tips {
        let out = git(
            exec,
            root,
            &["ls-tree", "-r", sha, "--", CHECKS_DIR, RUST_DIR, RESERVED_DIR, README, GATES],
            None,
        )?;
        for l in out.lines() {
            let Some((meta, path)) = l.split_once('\t') else { continue };
            if let Some(id) = id_of_path(path) {
                taken.add(id, name);
                if path.starts_with(RESERVED_DIR) {
                    taken.reserved.entry(id).or_default().insert(path.to_string());
                }
            }
            let blob = meta.split_whitespace().nth(2).unwrap_or("");
            if path.ends_with("/index.mjs") || path == README || path == GATES {
                blobs.entry(blob.to_string()).or_default().push((path.to_string(), name.clone()));
            }
        }
    }
    let wanted: Vec<&String> = blobs.keys().collect();
    let texts = read_blobs(exec, root, &wanted)?;
    for (blob, users) in &blobs {
        let Some(text) = texts.get(blob) else {
            let at = users.first().map_or("?", |u| u.0.as_str());
            return Err(CliError::failure(format!(
                "::error::check new-id: git cat-file returned nothing for {at} (blob {blob}), so its ids were not read."
            ))
            .with_hint(
                "Fetch the repository (`git fetch origin`) or run `git fsck`, then run it again; a partial scan would hand out a taken id.",
            ));
        };
        for (path, name) in users {
            taken.add_file(path, text, name);
        }
    }
    Ok(Scan {
        taken,
        refs,
        tips: tips.len(),
        blobs: blobs.len(),
    })
}

/// The remote whose branches every parallel branch is pushed to.
pub(crate) const REMOTE: &str = "origin";
/// Where a reservation lives on [`REMOTE`]: one ref `refs/paddock/check-ids/C<n>` per id, pointing at a blob that says who took it.
/// A push that creates a ref fails when the ref exists, so the server decides atomically who gets an id, at once, before any branch
/// is pushed.
pub const RESERVATION_REFS: &str = "refs/paddock/check-ids";
/// The most reservation pushes tried for one `--reserve` call, so a broken remote cannot loop.
const MAX_ATTEMPTS: usize = 200;

/// The ids reserved on [`REMOTE`] as the remote has them now (one `git ls-remote`).
fn remote_reservations(exec: &dyn Exec, root: &Path) -> Result<Vec<u32>, CliError> {
    let pattern = format!("{RESERVATION_REFS}/*");
    let out = git(exec, root, &["ls-remote", REMOTE, &pattern], None).map_err(|e| {
        CliError::failure(format!(
            "::error::check new-id: the reservation refs of {REMOTE} could not be read live (git ls-remote {REMOTE} {pattern}): {e}"
        ))
        .with_hint("Check the network and `git remote -v`, then run it again.")
    })?;
    Ok(out
        .lines()
        .filter_map(|l| id_number(l.split_once('\t')?.1.trim().strip_prefix(RESERVATION_REFS)?.strip_prefix('/')?))
        .collect())
}

/// How a push that creates one reservation ref ended.
#[derive(Debug, PartialEq, Eq)]
pub enum RefTaken {
    /// The ref is ours: created by this push, or already holding this very blob (an earlier push of this call whose reply was lost).
    Ours,
    /// The ref exists with another blob: someone else took it first.
    Held,
}

/// Creates the ref `refname` on [`REMOTE`] pointing at a blob of `text`. A push that creates a ref fails when it exists, so the
/// server decides atomically which of several callers gets it. The one mechanism of `check new-id --reserve` and `port claim`
/// (ER-22). A refusal with no ref behind it (network, rights) is an error and takes nothing.
pub fn take_ref(exec: &dyn Exec, root: &Path, refname: &str, text: &str) -> Result<RefTaken, CliError> {
    let blob = git(exec, root, &["hash-object", "-w", "--stdin"], Some(text.as_bytes()))?;
    let spec = format!("{}:{refname}", blob.trim());
    match git(exec, root, &["push", "--quiet", REMOTE, &spec], None) {
        Ok(_) => Ok(RefTaken::Ours),
        Err(e) => {
            let existing = git(exec, root, &["ls-remote", REMOTE, refname], None)?;
            if existing.split_whitespace().next() == Some(blob.trim()) {
                return Ok(RefTaken::Ours);
            }
            if existing.trim().is_empty() {
                return Err(
                    CliError::failure(format!("::error::the reservation {refname} could not be pushed to {REMOTE}: {e}"))
                        .with_hint("Git's own reason stands above: repair that, then run it again; no id was taken and no claim made. If the push was cut, the server can still take it; a later run then finds it taken."),
                );
            }
            Ok(RefTaken::Held)
        }
    }
}

/// Takes the lowest free id above `max` on the remote: [`take_ref`] on `refs/paddock/check-ids/C<n>`, moving on to the next
/// number while the ref is held. Returns the id taken.
fn claim_on_remote(exec: &dyn Exec, root: &Path, mut max: u32, text_for: &dyn Fn(u32) -> String) -> Result<u32, CliError> {
    for _ in 0..MAX_ATTEMPTS {
        let id = max + 1;
        match take_ref(exec, root, &format!("{RESERVATION_REFS}/C{id}"), &text_for(id))? {
            RefTaken::Ours => return Ok(id),
            RefTaken::Held => max = id,
        }
    }
    Err(CliError::failure(format!(
        "::error::check new-id: {MAX_ATTEMPTS} reservation pushes in a row were refused."
    ))
    .with_hint("Run `git ls-remote origin 'refs/paddock/check-ids/*'` and ask who is reserving ids."))
}

/// The branches of [`REMOTE`] as the remote has them now: `(sha, branch name)` from one `git ls-remote --heads`. A failure is an
/// error: the cached `origin/*` refs may miss a branch pushed since the last fetch, and a scan without it could hand out its id.
pub(crate) fn remote_branches(exec: &dyn Exec, root: &Path) -> Result<Vec<(String, String)>, CliError> {
    let out = git(exec, root, &["ls-remote", "--heads", REMOTE], None).map_err(|e| {
        CliError::failure(format!(
            "::error::check new-id: the branches of {REMOTE} could not be read live (git ls-remote --heads {REMOTE}): {e}"
        ))
        .with_hint("Check the network and `git remote -v`, then run it again; this clone's origin/* copies may miss a branch pushed since the last fetch.")
    })?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let (sha, name) = l.split_once('\t')?;
            Some((sha.trim().to_string(), name.trim().strip_prefix("refs/heads/")?.to_string()))
        })
        .collect())
}

/// Fetches the remote tips this clone does not have yet (one `git cat-file --batch-check`, then at most one `git fetch` into
/// their `origin/*` refs), so `ls-tree` can read them. A tip that is still missing afterwards fails the `ls-tree` that follows.
pub(crate) fn fetch_missing(exec: &dyn Exec, root: &Path, tips: &BTreeMap<String, String>) -> Result<(), CliError> {
    let prefix = format!("{REMOTE}/");
    let remote: Vec<(&String, &str)> = tips.iter().filter_map(|(sha, n)| Some((sha, n.strip_prefix(&prefix)?))).collect();
    if remote.is_empty() {
        return Ok(());
    }
    let input: String = remote.iter().map(|(sha, _)| format!("{sha}^{{commit}}\n")).collect();
    let out = git(exec, root, &["cat-file", "--batch-check"], Some(input.as_bytes()))?;
    // Present only when cat-file says so (`<sha> commit <size>`); anything else is fetched.
    let present: BTreeSet<&str> = out
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let sha = w.next()?;
            (w.next() == Some("commit")).then_some(sha)
        })
        .collect();
    let specs: Vec<String> = remote
        .iter()
        .filter(|(sha, _)| !present.contains(sha.as_str()))
        .map(|(_, name)| format!("+refs/heads/{name}:refs/remotes/{REMOTE}/{name}"))
        .collect();
    if specs.is_empty() {
        return Ok(());
    }
    let mut args = vec!["fetch", "--quiet", "--no-tags", REMOTE];
    args.extend(specs.iter().map(String::as_str));
    git(exec, root, &args, None).map(|_| ()).map_err(|e| {
        CliError::failure(format!(
            "::error::check new-id: {} branch tip(s) of {REMOTE} are not in this clone and could not be fetched: {e}",
            specs.len()
        ))
        .with_hint("Run `git fetch origin` and run it again.")
    })
}

/// The id of `path` in each of `commits`, by one `git cat-file --batch-check`: many commits hold few versions of a file, so whoever reads the
/// texts asks for the ids first and gives each to [`read_blobs`] once. A commit without that file is left out. One that can't be read, or whose
/// file can't, is an error: nobody knows what stands in it.
pub(crate) fn blobs_at(exec: &dyn Exec, root: &Path, commits: &[&String], path: &str) -> Result<BTreeSet<String>, CliError> {
    let mut ids = BTreeSet::new();
    if commits.is_empty() {
        return Ok(ids);
    }
    let unknown =
        |commit: &str, why: String| CliError::failure(format!("what {path} holds in the commit {commit:.10} is not known: {why}"));
    let input: String = commits.iter().map(|c| format!("{c}:{path}\n")).collect();
    let out = git(exec, root, &["cat-file", "--batch-check"], Some(input.as_bytes()))?;
    let mut lines = out.lines();
    for commit in commits {
        let line = lines.next().ok_or_else(|| unknown(commit, "git gave no answer for it".into()))?;
        match line.split(' ').collect::<Vec<_>>()[..] {
            [id, "blob", _] => {
                ids.insert(id.to_string());
            }
            // The same word for a file that the commit doesn't have and for one that this clone has lost: the commit's own list tells.
            [.., "missing"] => {
                // per-item: only for commits without the file, which are few and old.
                let listed = git(exec, root, &["ls-tree", commit, "--", path], None).map_err(|e| unknown(commit, e.text()))?;
                if !listed.trim().is_empty() {
                    return Err(unknown(commit, "the commit has the file, and this clone lacks its text".into()));
                }
            }
            _ => return Err(unknown(commit, format!("git says {line:?}"))),
        }
    }
    Ok(ids)
}

/// The text of each blob, by one `git cat-file --batch`. One that this clone lacks is not in the answer.
pub(crate) fn read_blobs(exec: &dyn Exec, root: &Path, blobs: &[&String]) -> Result<BTreeMap<String, String>, CliError> {
    let mut texts = BTreeMap::new();
    if blobs.is_empty() {
        return Ok(texts);
    }
    let input: String = blobs.iter().map(|b| format!("{b}\n")).collect();
    let out = git(exec, root, &["cat-file", "--batch"], Some(input.as_bytes()))?;
    // `<sha> blob <size>\n<content>\n` per blob; the content is text (a size counts bytes).
    let bytes = out.as_bytes();
    let mut at = 0usize;
    while at < bytes.len() {
        let Some(nl) = bytes[at..].iter().position(|b| *b == b'\n') else {
            break;
        };
        let head = String::from_utf8_lossy(&bytes[at..at + nl]).into_owned();
        let mut w = head.split_whitespace();
        let (Some(sha), Some(kind), Some(size)) = (w.next(), w.next(), w.next().and_then(|s| s.parse::<usize>().ok())) else {
            at += nl + 1;
            continue;
        };
        let start = at + nl + 1;
        if kind == "blob" && start + size <= bytes.len() {
            texts.insert(sha.to_string(), String::from_utf8_lossy(&bytes[start..start + size]).into_owned());
        }
        at = start + size + 1;
    }
    Ok(texts)
}

/// `./dev check new-id [--reserve <branch>]`.
pub fn command(root: Option<PathBuf>, reserve: Option<String>) -> Result<Report, CliError> {
    command_with(&Real, root, reserve, &crate::check::today_utc())
}

/// [`command`] with its ports (the git runner and today's date).
pub fn command_with(exec: &dyn Exec, root: Option<PathBuf>, reserve: Option<String>, today: &str) -> Result<Report, CliError> {
    let root = match root {
        Some(r) => r,
        None => {
            let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("The current folder cannot be read: {e}.")))?;
            PathBuf::from(git(exec, &cwd, &["rev-parse", "--show-toplevel"], None)?.trim())
        }
    };
    let started = Instant::now();
    let s = scan(exec, &root).map_err(|e| e.with_hint("Run it inside a clone of the repository that has its origin remote fetched."))?;
    let note = format!(
        "check new-id: read {} branches ({} distinct tips, {} files) and the working tree in {} ms",
        s.refs,
        s.tips,
        s.blobs,
        started.elapsed().as_millis()
    );
    eprintln!("{note}");
    let max = s.taken.max();
    let doubles = s.taken.double_reservations();
    if !doubles.is_empty() {
        let lines: Vec<String> = doubles
            .iter()
            .map(|(id, files)| {
                let who: Vec<&str> = files.iter().map(|f| reservation_slug(f).unwrap_or(f)).collect();
                format!(
                    "::error::check new-id: C{id} is reserved by more than one branch ({}).",
                    who.join(", ")
                )
            })
            .collect();
        return Err(CliError::refused(lines.join("\n"))
            .with_hint("The later branch renumbers: delete its file under conformance/reserved/ and run `./dev check new-id --reserve <branch>` again."));
    }
    let (id, existing) = match reserve.as_deref() {
        Some(branch) => {
            let slug = slug(branch);
            if slug.is_empty() {
                return Err(CliError::usage("--reserve needs a branch name with letters or digits.")
                    .with_hint("Pass the branch that will add the check."));
            }
            let dir = root.join(RESERVED_DIR);
            let mine = look(&dir, listing(&dir))?.unwrap_or_default().iter().find_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let path = format!("{RESERVED_DIR}/{name}");
                (reservation_slug(&path) == Some(slug.as_str()))
                    .then(|| id_of_path(&path))
                    .flatten()
            });
            if let Some(id) = mine {
                (id, true)
            } else {
                let line = |id: u32| format!("C{id} {branch} {today}\n");
                let next = claim_on_remote(exec, &root, max, &line)?;
                std::fs::create_dir_all(&dir)
                    .and_then(|()| std::fs::write(dir.join(format!("C{next}-{slug}")), line(next)))
                    .map_err(|e| {
                        CliError::failure(format!("::error::check new-id: {RESERVED_DIR} cannot be written: {e}."))
                            .with_hint("Fix the folder's rights and run it again.")
                    })?;
                (next, false)
            }
        }
        None => (max + 1, false),
    };
    let text = match (&reserve, existing) {
        (Some(b), true) => format!("C{id}\nalready reserved for {b} in {RESERVED_DIR}"),
        (Some(b), false) => format!(
            "C{id}\nreserved for {b} on {REMOTE} ({RESERVATION_REFS}/C{id}); commit {RESERVED_DIR}/C{id}-{} as the record",
            slug(b)
        ),
        (None, _) => format!("C{id}"),
    };
    Ok(Report::new(
        json!({ "id": format!("C{id}"), "highest_taken": max, "branches": s.refs, "tips": s.tips, "reserved": reserve.is_some() }),
        text,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A scripted `git`: an empty repository whose origin has no branches, and the replies to the reservation pushes in order.
    struct Scripted {
        /// For each push in order: `Ok` or refused.
        pushes: RefCell<Vec<bool>>,
        /// What `ls-remote origin refs/paddock/check-ids/C<n>` answers (the same for every id).
        existing: String,
        log: RefCell<Vec<String>>,
    }

    impl Exec for Scripted {
        fn run(&self, _program: &str, args: &[&str], _cwd: &Path, _stdin: Option<&[u8]>) -> Result<String, CliError> {
            self.log.borrow_mut().push(args.join(" "));
            match args {
                ["for-each-ref", ..] => Ok(String::new()),
                ["ls-remote", "--heads", _] => Ok(String::new()),
                ["ls-remote", _, p] if p.ends_with("/*") => Ok(String::new()),
                ["ls-remote", _, _] => Ok(self.existing.clone()),
                ["hash-object", ..] => Ok("blobsha\n".into()),
                ["push", ..] => {
                    if self.pushes.borrow_mut().remove(0) {
                        Ok(String::new())
                    } else {
                        Err(CliError::failure("rejected"))
                    }
                }
                other => Err(CliError::failure(format!("unexpected git {other:?}"))),
            }
        }
    }

    fn reserve(s: &Scripted) -> Result<Report, CliError> {
        let d = tempfile::tempdir().unwrap();
        command_with(s, Some(d.path().to_path_buf()), Some("feat/x".into()), "2026-11-16")
    }

    /// The race itself: the scan saw nothing, but C1's push is refused because someone took it a moment before: the next number is
    /// pushed. (Delete the `max = id` step and this loops on C1 until the attempt limit.)
    #[test]
    fn a_push_refused_because_the_ref_exists_moves_to_the_next_id() {
        let s = Scripted {
            pushes: RefCell::new(vec![false, true]),
            existing: "othersha\trefs/paddock/check-ids/C1\n".into(),
            log: RefCell::default(),
        };
        let r = reserve(&s).unwrap();
        assert_eq!(r.json()["id"], "C2", "{:?}", s.log.borrow());
        assert_eq!(s.log.borrow().iter().filter(|l| l.starts_with("push")).count(), 2);
    }

    /// A lost reply: the push got through but the call saw an error, and the ref holds our own blob: the id is ours, not burnt.
    #[test]
    fn a_ref_holding_our_own_blob_is_ours() {
        let s = Scripted {
            pushes: RefCell::new(vec![false]),
            existing: "blobsha\trefs/paddock/check-ids/C1\n".into(),
            log: RefCell::default(),
        };
        assert_eq!(reserve(&s).unwrap().json()["id"], "C1");
    }

    /// What stands in this checkout and can't be read may hold an id: none is given out, and nothing is pushed.
    #[test]
    fn a_file_that_cannot_be_read_gives_out_no_id() {
        let files = [format!("{CHECKS_DIR}/index.mjs"), README.to_string(), GATES.to_string()];
        let folders = [CHECKS_DIR, RUST_DIR, RESERVED_DIR].map(str::to_string);
        for rel in files.iter().chain(&folders) {
            let s = Scripted {
                pushes: RefCell::new(vec![true]),
                existing: String::new(),
                log: RefCell::default(),
            };
            let d = tempfile::tempdir().unwrap();
            let at = d.path().join(rel);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            // Each is the other kind: a folder where the file should be, a file where the folder should be.
            if folders.contains(rel) {
                std::fs::write(&at, "a file").unwrap();
            } else {
                std::fs::create_dir(&at).unwrap();
            }
            let e = command_with(&s, Some(d.path().to_path_buf()), Some("feat/x".into()), "2026-11-16");
            let e = e.err().unwrap_or_else(|| panic!("{rel}: an id was given out"));
            assert!(
                e.message.contains("cannot be read") && e.message.contains("none is given out"),
                "{rel}: {e}"
            );
            // The next step is the one of what failed, not "run it inside a clone": this is one.
            assert!(e.text().ends_with("Make it readable for this user and run it again."), "{rel}: {e}");
            assert!(!s.log.borrow().iter().any(|l| l.starts_with("push")), "{rel}");
        }
    }

    /// A refusal with no ref behind it (network, rights) is an error, and takes no id.
    #[test]
    fn a_refusal_without_a_ref_takes_no_id() {
        let s = Scripted {
            pushes: RefCell::new(vec![false]),
            existing: String::new(),
            log: RefCell::default(),
        };
        let e = reserve(&s).err().unwrap();
        assert!(format!("{e:?}{e}").contains("could not be pushed"));
    }
}

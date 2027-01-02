//! Running git for the rest of paddock-dev (core layer). [`Git`] is the bounded reader of the merge check: a failure names the
//! command and git's own words (ER-27), so a caller can turn it into "not measured" (ADR 0089) instead of an empty answer;
//! [`git_text`] is the planner's lighter one (no answer on any failure) and [`state_dir`] finds the folder of a checkout's gate logs.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::git_ask;
use paddock_ci_config::settings::PADDOCK_PREPUSH_STATE;
use paddock_env::{There, there};
use paddock_proc::Limits;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// The most any read may print (256 MiB): the larger of the two caps the readers had (the merge check's 256 MiB and the worktree
/// reader's 64 MiB), so a read that fitted one of them still fits. A longer read is an error, never a cut answer.
const MAX_OUTPUT: usize = 1 << 28;

/// What a push that did not end well did after all. A push can be cut after the server took it, so the server is asked first (`has`: what
/// `git ls-remote origin <reference>` prints) and nobody just pushes again. `failed` says how the push ended, `want` is the commit.
///
/// Only the line of `reference` itself counts, because a warning of git can stand before it. Another commit there, or none, is how it is at
/// this moment: the server can still finish a push whose git was ended or gave up.
pub fn push_settled(failed: &str, reference: &str, want: &str, has: Result<String, String>) -> Result<(), String> {
    let of_ref = |line: &str| {
        line.split_once('\t')
            .filter(|(_, r)| r.trim() == reference)
            .map(|(id, _)| id.trim().to_string())
    };
    match has.map(|text| text.lines().find_map(of_ref)) {
        Ok(Some(there)) if there == want => Ok(()),
        Ok(there) => Err(format!(
            "{failed} (the server has {} at {reference} now; a push that was cut can still arrive, so look with `git ls-remote origin {reference}` before you push again)",
            there.as_deref().unwrap_or("nothing")
        )),
        Err(why) => Err(format!(
            "{failed}; whether the server took it is not known ({why}). Look with `git ls-remote origin {reference}` before you push again"
        )),
    }
}

/// A git command that failed, with the words that explain it.
#[derive(Debug)]
pub struct GitError {
    /// The git arguments (never secrets: only paths, refs and flags).
    pub args: String,
    /// What git printed on standard error (or why it could not run).
    pub stderr: String,
}

impl std::fmt::Display for GitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "`git {}` failed: {}", self.args, self.stderr.trim())
    }
}

impl GitError {
    /// Git's own words, when it printed any: `--quiet` questions answer "no" with exit status 1 and nothing on standard error, while
    /// a git that could not run or open the repository says why (ER-27), and a caller that turns the error into its own message keeps it.
    pub fn cause(&self) -> Option<&str> {
        Some(self.stderr.trim()).filter(|s| !s.is_empty())
    }

    /// `message`, with git's words after it in parentheses when it printed any.
    pub fn explain(&self, message: &str) -> String {
        match self.cause() {
            Some(c) => format!("{message} ({c})"),
            None => message.to_string(),
        }
    }
}

impl From<GitError> for String {
    fn from(e: GitError) -> String {
        e.to_string()
    }
}

/// What a git run produced, whatever its status.
#[derive(Debug)]
pub struct Out {
    /// Exit status 0.
    pub ok: bool,
    /// Standard output.
    pub stdout: String,
    /// Standard error.
    pub stderr: String,
}

/// The git configuration key of the lessons merge driver (`merge=lessons`); `./dev hooks install` sets it in a worktree.
pub const LESSONS_DRIVER_KEY: &str = "merge.lessons.driver";
/// The git configuration key of the append merge driver (`merge=append`); `./dev hooks install` sets it in a worktree.
pub const APPEND_DRIVER_KEY: &str = "merge.append.driver";
/// The git configuration key of the lists merge driver (`merge=lists`); `./dev hooks install` sets it in a worktree.
pub const LISTS_DRIVER_KEY: &str = "merge.lists.driver";

/// The arguments of git's own merge of `a` and `b` (`git merge-tree`, `flags` after `merge-tree`): the one definition every merge
/// reading of the tools uses (decisions 337 and 408: two checks of one merge give one answer): the trial's tree
/// ([`crate::ci_runs::trial`]), the merge check's preview of a branch and its reading of git's merge of a commit's parents
/// ([`Git::auto_merge`]).
///
/// A clone with no checkout and no configuration reads no `.gitattributes` and knows no merge driver, so a file whose two sides each
/// appended a section (`docs/benchmarks.md`, `docs/lessons.md`: `merge=lessons`; `CHANGELOG.md`: `merge=append`) would merge another
/// way than it does in a worktree. `--attr-source` reads the attributes from `a`, the tree the branch is merged onto (the branch
/// cannot choose its own drivers), and `-c merge.<name>.driver` names the tool's own driver (`exe merge lessons-driver`, and
/// `exe merge append-driver` and `exe merge lists-driver`, the ones `./dev hooks install` sets in a worktree) for the names the attributes use. Without a known
/// `exe` the driver is left out: the file conflicts, loud, never a silent drop.
fn merge_tree_args(exe: Option<&str>, a: &str, b: &str, flags: &[&str]) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    if let Some(exe) = exe {
        args.extend(crate::merge_drivers::config_args(exe));
    }
    args.extend(["--attr-source", a, "merge-tree"].map(String::from));
    args.extend(flags.iter().map(|f| f.to_string()));
    args.extend([a.to_string(), b.to_string()]);
    args
}

/// The tool's own program for a merge driver: this process's executable, `None` in a test program (see `tool_cache::self_exe`).
pub fn driver_exe() -> Option<String> {
    // conformance: dropped-error — without the drivers the files they are for conflict, and a conflict is said
    crate::tool_cache::self_exe().ok().and_then(|p| p.to_str().map(String::from))
}

/// What `git merge-tree --write-tree` printed for two commits: whether it is clean, the tree and the conflicted paths.
#[derive(Debug, Default)]
pub struct MergeProbe {
    /// Git made it without a conflict. Ask this, never whether [`MergeProbe::conflicted`] is empty: git names no file for some conflicts, such as
    /// a folder whose files went to two others.
    pub clean: bool,
    /// The tree it wrote (with conflict markers in a conflicted file).
    pub tree: String,
    /// The paths it lists as conflicted, as git printed them (a path repeats for each stage).
    pub conflicted: std::collections::HashSet<String>,
}

/// What git's own merge of two parents gives.
#[derive(Debug, Default)]
pub struct AutoMerge {
    /// Every file of the tree it wrote, with its blob id.
    pub blobs: HashMap<String, String>,
    /// The paths it lists as conflicted: never evidence of a clean merge, whatever their blob is.
    pub conflicted: std::collections::HashSet<String>,
}

/// A path git's rename detection says is gone from where it was: renamed (with the path it has now) or deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Moved {
    /// The file now lives at `to` (`git diff -M`: at least half of it is unchanged).
    Renamed {
        /// The path before.
        from: String,
        /// The path after.
        to: String,
    },
    /// The file is gone (or was rewritten so much that git sees a deletion and an addition).
    Deleted(String),
}

impl Moved {
    /// The path the change took away.
    pub fn old(&self) -> &str {
        match self {
            Moved::Renamed { from, .. } => from,
            Moved::Deleted(p) => p,
        }
    }
}

/// Parses `git diff --name-status -z --diff-filter=DR` (the one parser of that output, ER-42): `D NUL path NUL` and
/// `R<score> NUL from NUL to NUL`. Any other status, a status with no path or text that is not UTF-8 is an error, never skipped:
/// a half-read list would pass what it did not see.
pub fn parse_moves(bytes: &[u8]) -> Result<Vec<Moved>, String> {
    let mut parts = bytes.split(|b| *b == 0).filter(|p| !p.is_empty());
    let mut out = Vec::new();
    let text = |p: &[u8]| String::from_utf8(p.to_vec()).map_err(|_| format!("a path that is not UTF-8: {:?}", String::from_utf8_lossy(p)));
    while let Some(status) = parts.next() {
        let status = text(status)?;
        let mut path = || {
            parts
                .next()
                .ok_or_else(|| format!("the status {status} has no path"))
                .and_then(text)
        };
        match status.chars().next() {
            Some('D') => out.push(Moved::Deleted(path()?)),
            Some('R') => {
                let from = path()?;
                let to = path()?;
                out.push(Moved::Renamed { from, to });
            }
            _ => return Err(format!("the status {status} is neither D nor R")),
        }
    }
    Ok(out)
}

/// What git answered during one look, by the folder and the words of the question.
pub type Answers = std::sync::Arc<std::sync::Mutex<HashMap<(PathBuf, Vec<String>), git_ask::Said>>>;

/// A repository folder to run git in.
pub struct Git<'a> {
    root: Cow<'a, Path>,
    max_output: usize,
    /// Whether git may take its optional locks (`status` refreshing the index); a reader of a checkout other work uses turns it off.
    optional_locks: bool,
    /// Whether the child keeps the caller's environment and git configuration (a lookup that leaves the machine needs the user's
    /// own credentials); the default removes both ([`crate::child_env::scrub`]).
    own_environment: bool,
    /// An index of our own in place of the checkout's ([`Git::work_a_delete_takes`]). This git keeps the person's settings, not the secrets.
    index: Option<PathBuf>,
    /// Texts already read, by full object id and path: the detectors read the same file at the same revision more than once.
    texts: RefCell<HashMap<(String, String), Option<String>>>,
    /// Answers of the reads [`cacheable`] allows, by arguments: they depend only on immutable objects.
    memo: RefCell<HashMap<MemoKey, Vec<u8>>>,
    /// Every answer of one look, shared by its readers ([`Git::in_a_look`]).
    look: Option<Answers>,
    /// How many git processes this reader started (tests read it).
    starts: Cell<usize>,
    /// Blobs and trees through one shared reader (ADR 0108 G2: in process with gix, else one `cat-file` process), made on first use.
    objects: RefCell<Option<paddock_git::Reader>>,
    /// Tree listings already walked, by full object id.
    walks: RefCell<HashMap<String, Listing>>,
}

/// A tree's files by path, each with its mode and object id (shared between the reads of one check).
type Listing = std::rc::Rc<HashMap<String, (paddock_git::Mode, String)>>;

/// A remembered read: its arguments, and whether exit status 1 was an answer.
type MemoKey = (Vec<String>, bool);

/// The read commands whose answer depends only on the objects their full ids name, when every revision they name is one.
const IMMUTABLE_READS: &[&str] = &["ls-tree", "diff", "merge-base", "merge-tree", "log", "cat-file"];

/// The options that make a read select refs (where branches, tags or the reflog point now), whatever ids it also names.
const REF_SELECTING: &[&str] = &[
    "--all",
    "--branches",
    "--tags",
    "--remotes",
    "--glob",
    "--exclude",
    "--reflog",
    "--stdin",
    "--alternate-refs",
    "--bisect",
];

/// A full object id (lower-case hex, SHA-1 or SHA-256 length): it names one immutable object.
fn is_full_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// Whether `git <args>` may be answered from memory within one check: a command of [`IMMUTABLE_READS`] whose revisions are all
/// full object ids (`<id>`, `^<id>`, `<id>..<id>`, `<id>^{commit}`, `<id>:<path>`) and that selects no refs ([`REF_SELECTING`]),
/// or `rev-parse --is-shallow-repository` (a property of the clone, not of a ref). A ref, `HEAD` or a short id can move or become
/// ambiguous, so a read that names one runs git again.
pub(crate) fn cacheable(args: &[&str]) -> bool {
    if args == git_ask::IS_CUT {
        return true;
    }
    let Some((cmd, rest)) = args.split_first() else {
        return false;
    };
    if !IMMUTABLE_READS.contains(cmd) {
        return false;
    }
    let is_id = is_full_id;
    let is_rev = |r: &str| {
        let r = r.strip_prefix('^').unwrap_or(r);
        let r = r.split_once(':').map_or(r, |(rev, _path)| rev);
        let r = r.split_once("^{").map_or(r, |(rev, _peel)| rev);
        is_id(r)
    };
    let mut saw_rev = false;
    for a in rest.iter().take_while(|a| **a != "--") {
        let option = a.split_once('=').map_or(*a, |(name, _)| name);
        if REF_SELECTING.contains(&option) {
            return false;
        }
        if a.starts_with('-') || a.bytes().all(|b| b.is_ascii_digit()) || (*cmd == "cat-file" && matches!(*a, "blob" | "tree" | "commit")) {
            continue;
        }
        let parts: Vec<&str> = if let Some((x, y)) = a.split_once("...").or_else(|| a.split_once("..")) {
            vec![x, y]
        } else {
            vec![a]
        };
        if !parts.iter().all(|p| is_rev(p)) {
            return false;
        }
        saw_rev = true;
    }
    saw_rev
}

/// What git printed to its two streams. After exit 0 the standard output has to be whole, after exit 1 ("no", a conflict) both, because a
/// line of the error output may say why nothing was found. After any other end they only show why git failed.
pub(crate) fn answer(out: &paddock_proc::Output) -> Result<(String, String), paddock_proc::Cut> {
    whole_no(out)?;
    Ok((out.printed()?, out.stderr().shown()))
}

/// Refuses a "no" (exit 1) of which a part is missing.
fn whole_no(out: &paddock_proc::Output) -> Result<(), paddock_proc::Cut> {
    if matches!(out.outcome, paddock_proc::Outcome::Exited(st) if st.code() == Some(1)) {
        out.stdout().bytes()?;
        out.stderr().bytes()?;
    }
    Ok(())
}

impl<'a> Git<'a> {
    /// Reads the repository at `root`.
    pub fn new(root: &'a Path) -> Git<'a> {
        Git::at(Cow::Borrowed(root))
    }

    /// Reads the repository at `root`, which the reader owns (one that outlives the caller's path).
    pub fn owned(root: &Path) -> Git<'static> {
        Git::at(Cow::Owned(root.to_path_buf()))
    }

    fn at(root: Cow<'a, Path>) -> Git<'a> {
        Git {
            root,
            max_output: MAX_OUTPUT,
            optional_locks: true,
            own_environment: false,
            index: None,
            texts: RefCell::new(HashMap::new()),
            memo: RefCell::new(HashMap::new()),
            look: None,
            starts: Cell::new(0),
            objects: RefCell::new(None),
            walks: RefCell::new(HashMap::new()),
        }
    }

    /// The same reader, but git never takes its optional locks: a reader must not collide with the work it reads.
    pub fn without_optional_locks(mut self) -> Git<'a> {
        self.optional_locks = false;
        self
    }

    /// The same reader, but the child keeps the caller's environment and git configuration: only for a command that leaves the
    /// machine (`ls-remote`) with the user's own credentials.
    pub fn with_own_environment(mut self) -> Git<'a> {
        self.own_environment = true;
        self
    }

    /// The same reader, as one of those that share `answers`: a question of [`git_ask`] that one of them has asked is not asked again, also
    /// about a ref. So it is only for a look that changes nothing and is over soon. A question that failed is asked again.
    pub fn in_a_look(mut self, answers: Answers) -> Git<'a> {
        self.look = Some(answers);
        self
    }

    /// How many git processes this reader has started (its object reader's included).
    pub fn starts(&self) -> usize {
        self.starts.get() + self.objects.borrow().as_ref().map_or(0, paddock_git::Reader::starts)
    }

    /// Runs `f` on the object reader, made on first use with this reader's git policy (the same `-c` settings and scrubbed
    /// environment as every other call).
    fn with_objects<T>(&self, f: impl FnOnce(&mut paddock_git::Reader) -> T) -> T {
        let mut slot = self.objects.borrow_mut();
        let reader = slot.get_or_insert_with(|| {
            let root = self.root.to_path_buf();
            let (locks, own) = (self.optional_locks, self.own_environment);
            let parent: Vec<String> = std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()).collect();
            paddock_git::Reader::open(&self.root, move || git_command(&root, &[], &parent, locks, own))
        });
        f(reader)
    }

    fn walk(&self, spec: &str) -> Result<Option<Vec<paddock_git::Entry>>, paddock_git::GitError> {
        let read = || self.with_objects(|r| r.walk(spec));
        #[cfg(test)]
        return crate::git_played::objects::object(&self.root, &["walk", spec], read);
        #[cfg(not(test))]
        read()
    }

    fn info(&self, spec: &str) -> Result<Option<paddock_git::Info>, paddock_git::GitError> {
        let read = || self.with_objects(|r| r.info(spec));
        #[cfg(test)]
        return crate::git_played::objects::object(&self.root, &["info", spec], read);
        #[cfg(not(test))]
        read()
    }

    /// The same reader with another output cap (a read longer than it is an error, never a cut answer).
    pub fn with_max_output(mut self, bytes: usize) -> Git<'a> {
        self.max_output = bytes;
        self
    }

    /// Standard output of `git -C root <args>` as bytes; an error names the command and git's last words.
    pub fn bytes(&self, args: &[&str]) -> Result<Vec<u8>, GitError> {
        self.run(args, false)
    }

    /// [`Git::bytes`] with `input` as git's standard input.
    pub fn bytes_told(&self, args: &[&str], input: String) -> Result<Vec<u8>, GitError> {
        let out = self.exec_fed(args, Some(input.into_bytes()))?;
        self.printed(args, &out)
    }

    /// What a `git grep` printed, and nothing when nothing matches (it ends with 1 then). A search that could not read a file is an error
    /// ([`git_ask::searched`]).
    pub fn bytes_or_none(&self, args: &[&str]) -> Result<Vec<u8>, GitError> {
        self.run(args, true)
    }

    /// Git's own merge of two commits (`git merge-tree --write-tree`): the tree it wrote and the paths it lists as conflicted (exit
    /// status 1 is an answer here). The one test merge that needs no checkout: `./dev land`'s preflight and [`Git::auto_merge`] read it.
    pub fn merge_probe(&self, a: &str, b: &str) -> Result<MergeProbe, String> {
        self.merge_probe_by(driver_exe().as_deref(), a, b)
    }

    /// [`Git::merge_probe`] with the program `exe` as the repository's merge drivers.
    pub fn merge_probe_by(&self, exe: Option<&str>, a: &str, b: &str) -> Result<MergeProbe, String> {
        self.probe(&merge_tree_args(exe, a, b, &["--write-tree", "-z", "--no-messages"]))
    }

    /// Whether `tree` is what git gives for undoing `undone` on top of `on`: `git revert`'s merge, with `undone` as the base, of `on` and
    /// `parent` (the undone commit's parent), without a conflict and with the repository's merge drivers. First without
    /// looking for renames, which needs no other file contents in a clone that lacks them; then as `git revert` does it.
    pub fn undoes(&self, undone: &str, on: &str, parent: &str, tree: &str) -> Result<bool, String> {
        let base = format!("--merge-base={undone}");
        let flags = ["--write-tree", "-z", "--no-messages", &base];
        let args = merge_tree_args(driver_exe().as_deref(), on, parent, &flags);
        let is_it = |p: MergeProbe| p.clean && p.tree == tree;
        let plain: Vec<String> = ["-c", "merge.renames=false"]
            .map(String::from)
            .into_iter()
            .chain(args.clone())
            .collect();
        // conformance: dropped-error — the second look decides, and its error is given back
        if self.probe(&plain).is_ok_and(is_it) {
            return Ok(true);
        }
        self.probe(&args).map(is_it)
    }

    /// The tree that undoing `undone` on top of `on` gives, as `git revert` does it, with the paths that conflict; `parent` is the undone
    /// commit's parent. `on` may be a tree.
    pub fn undo_on(&self, undone: &str, on: &str, parent: &str) -> Result<MergeProbe, String> {
        let base = format!("--merge-base={undone}");
        let flags = ["--write-tree", "-z", "--no-messages", &base];
        self.probe(&merge_tree_args(driver_exe().as_deref(), on, parent, &flags))
    }

    fn probe(&self, args: &[String]) -> Result<MergeProbe, String> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let (clean, text) = self.asked(|run| git_ask::yes_no(run, &args))?;
        let mut tokens = text.split('\0');
        let tree = tokens
            .next()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .ok_or("git merge-tree printed no tree")?
            .to_string();
        // "<mode> <oid> <stage>\t<path>" for every stage of every conflicted path, up to the first empty token.
        let conflicted = tokens
            .take_while(|t| !t.is_empty())
            .filter_map(|t| t.split_once('\t').map(|(_, path)| path.to_string()))
            .collect();
        Ok(MergeProbe { clean, tree, conflicted })
    }

    /// Git's own merge of two commits: the files of the tree it writes, and the paths it lists as conflicted. A conflicted path's blob
    /// in the tree is not a merge result: for a text file it holds conflict markers, for a binary file it is parent 1's version.
    pub fn auto_merge(&self, a: &str, b: &str) -> Result<AutoMerge, String> {
        let MergeProbe { tree, conflicted, .. } = self.merge_probe(a, b)?;
        Ok(AutoMerge {
            blobs: self.blob_ids(&tree)?,
            conflicted,
        })
    }

    /// The git child of one call: stable output, hooks off, and none of the queue's credentials (`parent`: the names of this
    /// process's environment) - the merge check reads a merged tree that holds pull request code.
    pub(crate) fn command_for(&self, args: &[&str], parent: &[String]) -> std::process::Command {
        let Some(index) = &self.index else {
            return git_command(&self.root, args, parent, self.optional_locks, self.own_environment);
        };
        let mut cmd = git_command(&self.root, args, parent, self.optional_locks, true);
        crate::child_env::scrub_secrets(&mut cmd, parent);
        cmd.env("GIT_INDEX_FILE", index);
        cmd
    }

    fn run(&self, args: &[&str], a_search: bool) -> Result<Vec<u8>, GitError> {
        let key = cacheable(args).then(|| (args.iter().map(|a| a.to_string()).collect::<Vec<_>>(), a_search));
        if let Some(hit) = key.as_ref().and_then(|k| self.memo.borrow().get(k).cloned()) {
            return Ok(hit);
        }
        let out = self.run_git(args, a_search)?;
        if let Some(k) = key {
            self.memo.borrow_mut().insert(k, out.clone());
        }
        Ok(out)
    }

    /// Runs git once: what it printed whatever its exit status, or why it could not run, did not finish, wrote too much or ended well and may
    /// have left something out ([`left_out`]).
    fn exec(&self, args: &[&str]) -> Result<paddock_proc::Output, GitError> {
        self.exec_fed(args, None)
    }

    /// For git's merge of two commits: an empty folder that goes with the returned value, and the words that let git work in it. Git writes the
    /// files that it hands to a merge driver (`.merge_file_*`) into its current folder. In a checkout every program that looked at that
    /// moment saw a changed tree: a push said that `ci.yml` can't be planned (roadmap 1975). `None`: another command, or no checkout.
    fn beside_the_checkout(&self, args: &[&str]) -> Result<Option<(tempfile::TempDir, [String; 3])>, String> {
        let git_dir = self.root.join(".git");
        if !args.contains(&"merge-tree") || matches!(there(git_dir.symlink_metadata()), There::No) {
            return Ok(None);
        }
        let git_dir = std::path::absolute(&git_dir).map_err(|e| format!("where {} is, is not known: {e}", git_dir.display()))?;
        let folder = tempfile::tempdir().map_err(|e| format!("no folder for the files of a merge driver could be made: {e}"))?;
        let place = [
            "-C".to_string(),
            folder.path().display().to_string(),
            format!("--git-dir={}", git_dir.display()),
        ];
        Ok(Some((folder, place)))
    }

    /// [`Git::exec`] with `input` as git's standard input.
    fn exec_fed(&self, args: &[&str], input: Option<Vec<u8>>) -> Result<paddock_proc::Output, GitError> {
        self.starts.set(self.starts.get() + 1);
        let parent: Vec<String> = std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()).collect();
        let fail = |why: String| GitError {
            args: args.join(" "),
            stderr: why,
        };
        let beside = self.beside_the_checkout(args).map_err(fail)?;
        let from = beside.as_ref().map_or(args.to_vec(), |(_, place)| {
            place.iter().map(String::as_str).chain(args.iter().copied()).collect()
        });
        let limits = Limits::hang_guarded().max_output(self.max_output);
        let ran = crate::git_env::run(|| self.command_for(&from, &parent), input, limits, &|_| {});
        let out = ran.map_err(|e| fail(format!("could not run: {e}")))?;
        if let Some(why) = out.unfinished() {
            return Err(fail(why.to_string()));
        }
        if out.success()
            && let Some(words) = left_out(args, &out.stderr().shown())
        {
            return Err(fail(words));
        }
        Ok(out)
    }

    fn run_git(&self, args: &[&str], a_search: bool) -> Result<Vec<u8>, GitError> {
        let out = self.exec(args)?;
        let code = match out.outcome {
            paddock_proc::Outcome::Exited(end) => end.code(),
            _ => None,
        };
        if !a_search || !matches!(code, Some(0 | 1)) {
            return self.printed(args, &out);
        }
        whole_no(&out).map_err(|cut| self.cut(args, &cut))?;
        let printed = out.stdout().bytes().map_err(|cut| self.cut(args, &cut))?;
        git_ask::searched(code, printed.is_empty(), &out.stderr().shown()).map_err(|stderr| GitError {
            args: args.join(" "),
            stderr,
        })?;
        Ok(printed.to_vec())
    }

    /// What a git that ended well printed.
    fn printed(&self, args: &[&str], out: &paddock_proc::Output) -> Result<Vec<u8>, GitError> {
        if !out.success() {
            let err = out.stderr().shown();
            let tail: String = err.trim().chars().rev().take(300).collect::<Vec<_>>().into_iter().rev().collect();
            return Err(GitError {
                args: args.join(" "),
                stderr: tail,
            });
        }
        out.stdout().bytes().map(<[u8]>::to_vec).map_err(|cut| self.cut(args, &cut))
    }

    fn cut(&self, args: &[&str], cut: &paddock_proc::Cut) -> GitError {
        GitError {
            args: args.join(" "),
            stderr: cut.to_string(),
        }
    }

    /// Runs git and returns what it printed whatever its exit status (an error only when it did not run or finish).
    pub fn output(&self, args: &[&str]) -> Result<Out, GitError> {
        let out = self.exec(args)?;
        let (stdout, stderr) = answer(&out).map_err(|cut| self.cut(args, &cut))?;
        Ok(Out {
            ok: out.success(),
            stdout,
            stderr,
        })
    }

    /// Standard output as text (lossy UTF-8).
    pub fn text(&self, args: &[&str]) -> Result<String, GitError> {
        self.bytes(args).map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    /// What `git status` names in this checkout that is in no commit, one line for each. `within` narrows it. New files are named whatever the
    /// repository's settings say, because [`crate::git_env::PLAIN`] says so to every git of ours.
    ///
    /// With `--branch` git always says at least where the checkout stands, so an answer without that line is no answer, and never "clean". Nor
    /// is one with words on the error output: that is where git names a folder it could not look into, and then ends well.
    ///
    /// This is for a list and a first look: git leaves out a changed file that it was told not to look at. Before a delete ask
    /// [`Git::work_a_delete_takes`].
    pub fn uncommitted(&self, within: &[&str]) -> Result<Vec<String>, GitError> {
        self.uncommitted_told(&[], within)
    }

    /// [`Git::uncommitted`] with `settings` (`-c`, `key=value`) for this one question.
    pub fn uncommitted_told(&self, settings: &[&str], within: &[&str]) -> Result<Vec<String>, GitError> {
        let ask = ["status", "--porcelain", "-z", "--branch", "--ignore-submodules=none"];
        let args = [settings, &ask, within].concat();
        uncommitted_in(&self.text(&args)?).map_err(|stderr| GitError {
            args: args.join(" "),
            stderr,
        })
    }

    /// Every file of this checkout that a delete would take the only copy of: [`Git::uncommitted`], and what git was told not to look at.
    ///
    /// Such marks (`--assume-unchanged`, `--skip-worktree`, `core.ignoreStat`) and the times of the files stand in git's index. So git is asked
    /// a second time with an index that is made new from HEAD: it has no marks, and git compares the content of each file. That takes 2 to 3
    /// seconds for a checkout of 16,000 files (docs/benchmarks.md), so only a delete asks this way. A file that is not there is no work: a sparse
    /// checkout leaves files out. Not seen: a change of a file's rights alone, where `core.fileMode` is off.
    pub fn work_a_delete_takes(&self, within: &[&str]) -> Result<Vec<String>, GitError> {
        let mut found = self.uncommitted(within)?;
        found.extend(self.told_not_to_look(&[], within)?);
        found.sort();
        found.dedup();
        Ok(found)
    }

    /// The second question of [`Git::work_a_delete_takes`]: the files whose content is not HEAD's, whatever git's index says of them.
    /// New files are among them, because the index can also hold a list of the folders in which nothing is new. Every entry counts, except one
    /// that is proven harmless: a file that git misses, and nothing at all lies in its place. Behind them, each with [`OTHER_BYTES`] in front:
    /// the files that git calls unchanged and would not write again as they are ([`Git::not_written_again`]).
    /// `settings` as for [`Git::uncommitted_told`].
    pub fn told_not_to_look(&self, settings: &[&str], within: &[&str]) -> Result<Vec<String>, GitError> {
        let folder = tempfile::tempdir().map_err(|e| GitError {
            args: "read-tree HEAD".into(),
            stderr: format!("there is no temporary folder for an index: {e}"),
        })?;
        let mut fresh = Git::owned(&self.root).without_optional_locks();
        fresh.index = Some(folder.path().join("index"));
        fresh.text(&["read-tree", "HEAD"])?;
        let lines = fresh.uncommitted_told(settings, within)?;
        // The names are told from the top of the checkout.
        let up = fresh.text(&["rev-parse", "--show-cdup"])?;
        let top = self.root.join(up.trim_end_matches(['\r', '\n']));
        let mut found = Vec::new();
        for line in lines {
            let harmless = nothing_is_there(&top, &line).map_err(|stderr| GitError {
                args: "status".into(),
                stderr,
            })?;
            if !harmless {
                found.push(line);
            }
        }
        let mut at_top = Git::owned(&top).without_optional_locks();
        at_top.index = fresh.index.clone();
        let named: BTreeSet<&str> = found.iter().filter_map(|line| line.get(3..)).collect();
        let lost = fresh.not_written_again(&at_top, &named, &folder.path().join("again"), settings, within)?;
        found.extend(lost.iter().map(|name| format!("{OTHER_BYTES}{name}")));
        Ok(found)
    }

    /// The files of HEAD whose bytes on the disk git would not write there again, told from the top of the checkout.
    ///
    /// Git's own comparison is about what it would store: a clean filter and the setting for line ends come first, and what they drop is no
    /// change to it. Since 2.98 not even another size is one, and with every git it is none after `git add`. So a line that a filter drops
    /// stands only in the file. Here the bytes themselves are compared with the stored ones. Where they differ, git writes the file anew into
    /// the empty folder `again`, for it may have changed the line ends itself. A file with a filter of its own counts without that: the smudge
    /// filter, which writes a file, is not started, because it may be missing, hang or fetch something. (The clean filter is: git's status
    /// starts it.)
    ///
    /// `named` are the files that the status told of. `self` has the index that is made new from HEAD; `at_top` too, and it stands at the top of the checkout.
    fn not_written_again(
        &self,
        at_top: &Git,
        named: &BTreeSet<&str>,
        again: &Path,
        settings: &[&str],
        within: &[&str],
    ) -> Result<Vec<String>, GitError> {
        let ask = ["ls-files", "-s", "-z", "--full-name"];
        let fail = |stderr: String| GitError {
            args: ask.join(" "),
            stderr,
        };
        let listed = self.text(&[settings, &ask, within].concat())?;
        let mut stored = Vec::new();
        for entry in listed.split_terminator('\0') {
            let read = entry.split_once('\t').and_then(|(about, name)| {
                let mut about = about.split(' ');
                Some((about.next()?, about.next()?, name))
            });
            let Some((mode, id, name)) = read else {
                return Err(fail(format!("printed {entry:?}, which can't be read as a file")));
            };
            if name.contains(char::REPLACEMENT_CHARACTER) {
                return Err(fail(format!(
                    "the name {name:?} is not UTF-8, so whether that file is safe is not known. Give it another name with `git mv`, commit and \
                     push that, and run this again"
                )));
            }
            // A submodule is a repository of its own.
            if mode == "160000" || named.contains(name) {
                continue;
            }
            let path = at_top.root.join(name);
            match there(path.symlink_metadata()) {
                // A link too, where git writes links as plain files (`core.symlinks`).
                There::Yes(meta) if meta.is_file() => stored.push((id, name)),
                // Nothing is there, or a link or a folder is, and no filter goes through those: the status told of what is new.
                There::Yes(_) | There::No => {}
                There::NotKnown(e) => return Err(fail(format!("{} cannot be looked at: {e}", path.display()))),
            }
        }
        let on_disk = at_top.ids_of_bytes(stored.iter().map(|(_, name)| (*name).to_string()))?;
        let differ: Vec<(&str, String)> = stored
            .iter()
            .zip(on_disk)
            .filter(|((id, _), now)| id != now)
            .map(|((_, name), now)| (*name, now))
            .collect();
        if differ.is_empty() {
            return Ok(Vec::new());
        }
        let ends = |names: &mut dyn Iterator<Item = &str>| names.map(|name| format!("{name}\0")).collect::<String>();
        // The name, the word "filter" and its value, for each file.
        let ask = [settings, &["check-attr", "-z", "--stdin", "filter"]].concat();
        let told = at_top.fed(&ask, ends(&mut differ.iter().map(|(name, _)| *name)))?;
        let told: Vec<&str> = told.split_terminator('\0').collect();
        if told.len() != differ.len() * 3 {
            return Err(fail(format!("{} words about the filters of {} files", told.len(), differ.len())));
        }
        let (plain, mut lost): (Vec<_>, Vec<_>) = differ
            .into_iter()
            .zip(told.chunks(3))
            .partition(|(_, about)| matches!(about[2], "unspecified" | "unset"));
        let folder = again.display().to_string().replace('\\', "/");
        let prefix = format!("--prefix={folder}/");
        let write = [settings, &["checkout-index", "-z", "--stdin", &prefix]].concat();
        at_top.fed(&write, ends(&mut plain.iter().map(|((name, _), _)| *name)))?;
        let anew = at_top.ids_of_bytes(plain.iter().map(|((name, _), _)| format!("{folder}/{name}")))?;
        lost.extend(
            plain
                .into_iter()
                .zip(anew)
                .filter(|(((_, now), _), anew)| now != anew)
                .map(|(file, _)| file),
        );
        Ok(lost.into_iter().map(|((name, _), _)| name.to_string()).collect())
    }

    /// The id that git gives to the bytes of each file, as they are on the disk, in the order of `names`.
    fn ids_of_bytes(&self, names: impl Iterator<Item = String>) -> Result<Vec<String>, GitError> {
        // One name a line. In quotation marks a name may hold a line end too.
        let quoted: Vec<String> = names
            .map(|name| format!("\"{}\"\n", name.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")))
            .collect();
        let args = ["hash-object", "--no-filters", "--stdin-paths"];
        let ids: Vec<String> = self.fed(&args, quoted.concat())?.lines().map(str::to_string).collect();
        if ids.len() != quoted.len() {
            return Err(GitError {
                args: args.join(" "),
                stderr: format!("told of {} files and not of {}", ids.len(), quoted.len()),
            });
        }
        Ok(ids)
    }

    /// [`Git::text`] with `input` as git's standard input.
    fn fed(&self, args: &[&str], input: String) -> Result<String, GitError> {
        let out = self.exec_fed(args, Some(input.into_bytes()))?;
        self.printed(args, &out).map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    /// The files that `git ls-files` names with the options `which`.
    pub fn listed(&self, which: &[&str]) -> Result<Vec<String>, GitError> {
        self.paths(&[&["ls-files", "-z"], which].concat())
    }

    /// The NUL-separated paths `args` print. A path that is not UTF-8 is an error: decoded lossily, two such paths would become one.
    pub fn paths(&self, args: &[&str]) -> Result<Vec<String>, GitError> {
        paths_in(args, &self.bytes(args)?)
    }

    /// The files git's rename detection (`-M`) says were renamed or deleted between `revs` (a merge base, or a base and a tip; with
    /// one revision the working tree is the other side), one `--name-status` read parsed by [`parse_moves`].
    pub fn moves(&self, revs: &[&str]) -> Result<Vec<Moved>, GitError> {
        let mut args = vec!["diff", "--name-status", "-M", "-z", "--diff-filter=DR", "--no-ext-diff"];
        args.extend(revs);
        let bytes = self.bytes(&args)?;
        parse_moves(&bytes).map_err(|stderr| GitError {
            args: args.join(" "),
            stderr,
        })
    }

    /// The paths that differ between two tree-ish revisions (no rename detection: both names of a rename are listed).
    pub fn changed_paths(&self, from: &str, to: &str) -> Result<Vec<String>, String> {
        // In process from the two trees' listings (a path whose mode or object differs, or that only one side has), as `git diff
        // --name-only --no-renames` lists them, in git's byte order; through git when a revision is not readable that way.
        if let (Some(a), Some(b)) = (self.entries(from), self.entries(to)) {
            let mut out: Vec<String> = a
                .iter()
                .filter(|(p, e)| b.get(*p) != Some(*e))
                .map(|(p, _)| p.clone())
                .chain(b.keys().filter(|p| !a.contains_key(*p)).cloned())
                .collect();
            out.sort_unstable();
            return Ok(out);
        }
        self.paths(&["diff", "--name-only", "-z", "--no-renames", from, to])
            .map_err(String::from)
    }

    /// Every file of the tree `rev` names, by path, with its canonical mode and object id; `None` when the reader cannot list it
    /// (a name that is not UTF-8 among them). Remembered for a full object id only: a ref can move between two reads.
    fn entries(&self, rev: &str) -> Option<Listing> {
        if let Some(hit) = self.walks.borrow().get(rev) {
            return Some(hit.clone());
        }
        let spec = format!("{rev}^{{tree}}");
        // conformance: dropped-error — the caller then asks git itself, which says why when it can't either
        let entries = self.walk(&spec).ok()??;
        let map: Listing = std::rc::Rc::new(entries.into_iter().map(|e| (e.path, (e.mode, e.oid))).collect());
        if is_full_id(rev) {
            self.walks.borrow_mut().insert(rev.to_string(), map.clone());
        }
        Some(map)
    }

    /// Asks one of the questions of [`git_ask`] with this reader. A yes that can't change ([`cacheable`]) is remembered as in [`Git::run`].
    pub(crate) fn asked<T>(&self, question: impl FnOnce(&mut git_ask::Run<'_>) -> Result<T, String>) -> Result<T, String> {
        question(&mut |args: &[&str]| {
            let words = || (self.root.to_path_buf(), args.iter().map(ToString::to_string).collect::<Vec<_>>());
            let known = |look: &Answers| {
                look.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(&words())
                    .cloned()
            };
            if let Some(said) = self.look.as_ref().and_then(known) {
                return Ok(said);
            }
            let key = cacheable(args).then(|| (args.iter().map(|a| a.to_string()).collect::<Vec<_>>(), false));
            if let Some(hit) = key.as_ref().and_then(|k| self.memo.borrow().get(k).cloned()) {
                return Ok(git_ask::Said {
                    code: Some(0),
                    out: String::from_utf8_lossy(&hit).into_owned(),
                    err: String::new(),
                });
            }
            let out = self.exec(args)?;
            let said = git_ask::Said::of(&out).map_err(|cut| self.cut(args, &cut).to_string())?;
            if let Some(look) = self.look.as_ref().filter(|_| matches!(said.code, Some(0 | 1))) {
                let mut answers = look.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                answers.insert(words(), said.clone());
            }
            if let Some(k) = key.filter(|_| said.code == Some(0)) {
                self.memo.borrow_mut().insert(k, said.out.clone().into_bytes());
            }
            Ok(said)
        })
    }

    /// Whether `ancestor` is in the history of `of`.
    pub fn is_ancestor(&self, ancestor: &str, of: &str) -> Result<git_ask::Ancestry, String> {
        self.asked(|run| git_ask::ancestry(run, ancestor, of))
    }

    /// The id of the commit that `name` names, or `None` when this clone has none of that name.
    pub fn commit_id(&self, name: &str) -> Result<Option<String>, String> {
        self.asked(|run| git_ask::commit(run, name))
    }

    /// The id of the commit that `name` names, for a caller that cannot go on without it.
    pub fn known_commit(&self, name: &str) -> Result<String, String> {
        self.asked(|run| git_ask::known_commit(run, name))
    }

    /// The id of the object that `name` names (`<revision>:<path>`, a ref), or `None`.
    pub fn object_id(&self, name: &str) -> Result<Option<String>, String> {
        self.asked(|run| git_ask::id(run, name))
    }

    /// The best common commit of `a` and `b`, or `None` when they have none.
    pub fn merge_base(&self, a: &str, b: &str) -> Result<Option<String>, String> {
        self.asked(|run| git_ask::merge_base(run, a, b))
    }

    /// Those of `commits` that are in the history of no other of them.
    pub fn independent(&self, commits: &[&str]) -> Result<Vec<String>, String> {
        self.asked(|run| git_ask::independent(run, commits))
    }

    /// The branch that is checked out, or `None` for a detached HEAD.
    pub fn branch(&self) -> Result<Option<String>, String> {
        self.asked(git_ask::branch)
    }

    /// The value of the setting `key`, or `None` when nobody set it.
    pub fn setting(&self, from: &[&str], key: &str) -> Result<Option<String>, String> {
        if let Some(own) = self.own(from, key)? {
            return Ok(own.last().map(|value| value.trim().to_string()));
        }
        self.asked(|run| git_ask::setting(run, from, key))
    }

    /// Every value of the setting `key`, one a line.
    pub fn settings(&self, from: &[&str], key: &str) -> Result<String, String> {
        if let Some(own) = self.own(from, key)? {
            return Ok(own.iter().map(|value| format!("{value}\n")).collect());
        }
        self.asked(|run| git_ask::settings(run, from, key))
    }

    /// Every value of `key`, from the one question of a look about all settings of our tools; `None`: only a question of its own can say it.
    ///
    /// `--local` is such a one: git then leaves out what a file named by `include.path` says, and the question about all has it.
    fn own(&self, from: &[&str], key: &str) -> Result<Option<Vec<String>>, String> {
        if self.look.is_none() || !git_ask::is_own(key) || !matches!(from, [] | ["--type=path"]) {
            return Ok(None);
        }
        let all = self.asked(git_ask::own_settings)?;
        let of = |v: &git_ask::Value| v.key.eq_ignore_ascii_case(key);
        let values: Vec<String> = all.into_iter().filter(of).map(|v| v.value).collect();
        // Git itself puts the home folder and its own into such a path.
        let odd = from == ["--type=path"] && values.iter().any(|v| v.starts_with(['~', ':', '%']));
        Ok((!odd).then_some(values))
    }

    /// Whether git ignores `path`.
    pub fn ignores(&self, path: &str) -> Result<bool, String> {
        self.asked(|run| git_ask::ignores(run, path))
    }

    /// Whether this clone is shallow (its history is cut, so parents may be missing).
    pub fn is_shallow(&self) -> Result<bool, String> {
        self.asked(git_ask::is_cut)
    }

    /// Every file of `rev` with its blob id.
    pub fn blob_ids(&self, rev: &str) -> Result<HashMap<String, String>, String> {
        match self.entries(rev) {
            Some(m) => Ok(m.iter().map(|(p, (_, oid))| (p.clone(), oid.clone())).collect()),
            None => {
                let spec = format!("{rev}^{{tree}}");
                match self.walk(&spec) {
                    Ok(_) => Err(format!("git ls-tree -r {rev}: no such revision")),
                    Err(e) => Err(format!("git ls-tree -r {rev}: {e}")),
                }
            }
        }
    }

    /// Whether `rev` names a commit this clone has.
    pub fn has_commit(&self, rev: &str) -> Result<bool, String> {
        let spec = format!("{rev}^{{commit}}");
        self.info(&spec)
            .map(|i| i.is_some_and(|i| i.kind == paddock_git::Kind::Commit))
            .map_err(|e| format!("git cat-file -e {spec}: {e}"))
    }

    /// The bytes of `path` at `rev` (a commit or tree), `None` when the revision has no such file.
    pub fn file_at(&self, rev: &str, path: &str) -> Result<Option<Vec<u8>>, String> {
        let read = || self.with_objects(|r| r.file_at(rev, path));
        #[cfg(test)]
        let said = crate::git_played::objects::object(&self.root, &["file_at", rev, path], read);
        #[cfg(not(test))]
        let said = read();
        said.map_err(|e| format!("git cat-file blob {rev}:{path}: {e}"))
    }

    /// The file as UTF-8 text (read once per path for a full object id; a ref can move, so a ref name reads again); a file that is
    /// not UTF-8 is an error (it cannot be measured).
    pub fn text_at(&self, rev: &str, path: &str) -> Result<Option<String>, String> {
        let key = (rev.to_string(), path.to_string());
        if let Some(hit) = self.texts.borrow().get(&key) {
            return Ok(hit.clone());
        }
        let text = match self.file_at(rev, path)? {
            None => None,
            Some(b) => Some(String::from_utf8(b).map_err(|_| format!("{path} at {} is not UTF-8", short(rev)))?),
        };
        if is_full_id(rev) {
            self.texts.borrow_mut().insert(key, text.clone());
        }
        Ok(text)
    }
}

/// The folder `safe.directory` names for a read of `root`: its resolved path in the spelling a program takes (git compares resolved
/// paths, and the verbatim `\\?\` spelling of Windows is not one it matches); `root` as given when it cannot be resolved. The scrubbed child reads no global or system configuration,
/// where a CI image names `safe.directory` for a checkout another user owns; the folder it was asked to read is trusted here instead,
/// on the command line (the command scope is protected configuration, git-config(1) "safe.directory"), and no other folder is.
fn trusted(root: &Path) -> String {
    paddock_env::winpath::real_for_tools(root).unwrap_or_else(|_| root.display().to_string())
}

/// The NUL-separated paths that the command `args` printed.
fn paths_in(args: &[&str], printed: &[u8]) -> Result<Vec<String>, GitError> {
    let named = printed.split(|b| *b == 0).filter(|p| !p.is_empty());
    named
        .map(|p| {
            String::from_utf8(p.to_vec()).map_err(|_| GitError {
                args: args.join(" "),
                stderr: format!("printed the path {:?}, which is not UTF-8", String::from_utf8_lossy(p)),
            })
        })
        .collect()
}

/// The entries of a `git status --porcelain -z --branch` behind its first one. An old name of a moved file is an entry of its own.
fn uncommitted_in(answer: &str) -> Result<Vec<String>, String> {
    let mut lines = answer.split_terminator('\0');
    match lines.next() {
        Some(first) if first.starts_with("## ") => Ok(lines.map(str::to_string).collect()),
        first => Err(format!(
            "answered {:?} and not where the checkout stands",
            first.unwrap_or_default()
        )),
    }
}

/// In front of a file that git calls unchanged and would not write again as it is on the disk ([`Git::told_not_to_look`]), as the two letters
/// of git's own status stand in front of the others.
pub const OTHER_BYTES: &str = "~~ ";

/// Whether this entry of a status is a file that is missing, with nothing in its place: a sparse checkout leaves files out. Git calls a file
/// missing too where a folder has its name now, and names nothing of what is in that folder.
fn nothing_is_there(top: &Path, entry: &str) -> Result<bool, String> {
    let Some(name) = entry.strip_prefix(" D ") else { return Ok(false) };
    // Letters that were not text became this sign, so it is not the name on the disk.
    if name.contains(char::REPLACEMENT_CHARACTER) {
        return Ok(false);
    }
    let path = top.join(name);
    match there(path.symlink_metadata()) {
        There::No => Ok(true),
        There::Yes(_) => Ok(false),
        There::NotKnown(e) => Err(format!("{} cannot be looked at: {e}", path.display())),
    }
}

/// What git said on its error output beside an answer, though it ended well: the answer may lack something then. It leaves out a folder that it
/// can't look into (`ls-files --others`, `status`), a damaged branch (`for-each-ref`) and a file whose object is gone (`grep`), and only these
/// words say so. So no answer of git with words beside it is one, whoever asks.
///
/// `None` for a command that does something ([`does_something`]): what it did, its end says, and it also tells there how it goes on.
pub fn left_out(args: &[&str], stderr: &str) -> Option<String> {
    let words = stderr.trim();
    (!words.is_empty() && !does_something(args)).then(|| words.to_string())
}

/// Whether git is asked to do something here. A command that isn't named counts as a question.
fn does_something(args: &[&str]) -> bool {
    let mut words = args.iter().copied();
    let mut command = words.next();
    // The options before the command; these two have a value.
    while let Some(option) = command.filter(|w| w.starts_with('-')) {
        if matches!(option, "-c" | "-C") {
            words.next();
        }
        command = words.next();
    }
    let next = words.next();
    match command.unwrap_or_default() {
        "add" | "checkout" | "checkout-index" | "cherry-pick" | "clean" | "clone" | "commit" | "fetch" | "gc" | "init" | "merge" | "mv"
        | "notes" | "pull" | "push" | "read-tree" | "rebase" | "repack" | "reset" | "restore" | "revert" | "rm" | "sparse-checkout"
        | "submodule" | "switch" | "update-index" | "update-ref" => true,
        // A question, but the server and the way to it may say something beside a whole answer. A cut one ends badly.
        "ls-remote" => true,
        // Here git says "... is okay"; a file that isn't ends badly.
        "bundle" => next == Some("verify"),
        "worktree" | "stash" => next != Some("list"),
        "branch" => next.is_some_and(|n| matches!(n, "-d" | "-D" | "-f" | "-m" | "-M" | "--set-upstream-to")),
        _ => false,
    }
}

/// The git child of one merge-check call (see [`Git::command_for`]).
fn git_command(root: &Path, args: &[&str], parent: &[String], optional_locks: bool, own_environment: bool) -> std::process::Command {
    let mut cmd = crate::git_env::git();
    // Stable, parseable output whatever the user's git config says.
    cmd.arg("-C")
        .arg(root)
        .args([
            "-c",
            "core.quotePath=false",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "log.showSignature=false",
        ])
        .args(["-c", "core.hooksPath=/dev/null"])
        // `diff` and `hash-object` warn of the kind of line ends that a file will have. That says nothing about the answer.
        .args(["-c", "core.safecrlf=false"])
        .args(["-c", &format!("safe.directory={}", trusted(root))])
        .args(args);
    if !own_environment {
        crate::child_env::scrub(&mut cmd, parent);
    }
    if !optional_locks {
        cmd.env("GIT_OPTIONAL_LOCKS", "0");
    }
    cmd
}

/// The nearest folder from `start` upwards with a `.git` (a folder, or the file of a worktree). `None`: there is no repository, which is an
/// ordinary place to be, so nobody warns there that git failed.
pub fn repository_above(start: &Path) -> Option<PathBuf> {
    // One that cannot be looked at is taken too: git says why there, where a repository further up would be another one.
    let has_git = |d: &&Path| !matches!(there(d.join(".git").metadata()), There::No);
    start.ancestors().find(has_git).map(Path::to_path_buf)
}

/// What git printed, or `None` when it failed. Only for tests: a program tells "no" from "git could not say" ([`git_ask`]).
#[cfg(test)]
pub fn git_text(root: &Path, args: &[&str]) -> Option<String> {
    Git::new(root).text(args).ok()
}

/// The folder for this checkout's gate logs and override log, for the `purpose` named: `<git common dir>/paddock-pre-push`.
///
/// `PADDOCK_PREPUSH_STATE` replaces it (a test's own folder, so it never waits for a build-folder lock a real gate of this checkout holds,
/// ER-14, ER-51); the run and the test cache both read it through here.
pub fn state_dir(purpose: crate::kept_names::For, root: &Path) -> PathBuf {
    known_state_dir(purpose, root).unwrap_or_else(|why| {
        let git = root.join(".git");
        if repository_above(root).is_some() {
            crate::log_text::eline(&format!(
                "::warning::the git folder of {} is taken to be {}: {why}",
                root.display(),
                git.display()
            ));
        }
        git.join(STATE_DIR)
    })
}

/// [`state_dir`] for whoever must not guess: in a worktree `.git` is a file, and a look below it would find "nothing there".
///
/// # Errors
/// What git said when it could not name its folder.
pub fn known_state_dir(_purpose: crate::kept_names::For, root: &Path) -> Result<PathBuf, String> {
    if let Some(own) = state_override(PADDOCK_PREPUSH_STATE.name) {
        return Ok(own);
    }
    Ok(common_dir(root)?.join(STATE_DIR))
}

/// The git folder that all worktrees of the repository around `root` share.
///
/// # Errors
/// What git said when it could not name it.
pub(crate) fn common_dir(root: &Path) -> Result<PathBuf, String> {
    let common = Git::new(root).text(&["rev-parse", "--path-format=absolute", "--git-common-dir"]);
    common.map(|t| PathBuf::from(t.trim())).map_err(|why| why.to_string())
}

const STATE_DIR: &str = "paddock-pre-push";

/// The folder a state-folder setting names (`PADDOCK_PREPUSH_STATE`, `PADDOCK_WAIT_STATE`: test-only rows of the settings register), when
/// it is set and not empty. A tool's state otherwise lives under the git common dir, which every worktree shares; the test harness
/// sets every one of these to the test's own folder (`paddock_testkit::process::STATE_FOLDERS`, ER-14, ER-51). In the core layer so
/// [`state_dir`] and the wait lock read it.
pub fn state_override(name: &str) -> Option<PathBuf> {
    paddock_env::vars()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// The first nine characters of a revision name or hash, for messages.
pub fn short(rev: &str) -> &str {
    rev.get(..9).unwrap_or(rev)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Git warns of a folder that it can't look into, leaves its files out and ends well.
    #[cfg(unix)]
    #[test]
    fn a_list_of_new_files_that_lacks_a_folder_is_none() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let d = tempfile::tempdir().unwrap();
        let git = Git::new(d.path());
        git.text(&["init", "-q"]).unwrap();
        std::fs::create_dir(d.path().join("shut")).unwrap();
        for f in ["a", "shut/b"] {
            std::fs::write(d.path().join(f), "").unwrap();
        }
        let which = ["--others", "--exclude-standard"];
        assert_eq!(git.listed(&which).unwrap(), ["a", "shut/b"]);
        for args in [
            &["add", "a"][..],
            &["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "-m", "a"],
        ] {
            git.text(args).unwrap();
        }
        let state = || format!("{:?}", crate::subject::working_tree(d.path()));
        assert!(!state().contains("unknown"));
        let rights = paddock_testkit::shut_folder(&d.path().join("shut"), 0o000);
        let (listed, state) = (git.listed(&which), state());
        drop(rights);
        assert!(listed.unwrap_err().to_string().contains("shut"));
        assert!(state.contains("unknown"), "{state}");
    }

    /// Every question hears git's words, whoever asks and however the words of the call stand; a command that does something may talk.
    #[test]
    fn words_beside_an_answer_make_it_none() {
        for question in [
            &["ls-files", "-o"][..],
            &["-c", "a=b", "-C", "add", "--no-pager", "ls-files", "--others"],
            &["status", "--porcelain"],
            &["for-each-ref", "--contains=x"],
            &["worktree", "list"],
            &["stash", "list"],
            &["branch", "--list"],
            &["branch"],
            &["a-command-of-next-year"],
            &["--version"],
            &[],
        ] {
            assert_eq!(left_out(question, "warning: x\n").as_deref(), Some("warning: x"), "{question:?}");
            assert_eq!(left_out(question, "\n"), None, "{question:?}");
        }
        for work in [
            &["fetch", "origin"][..],
            &["-c", "a=b", "commit"],
            &["worktree", "add", "x"],
            &["branch", "-m", "x", "y"],
            &["bundle", "verify", "x"],
            &["ls-remote", "origin"],
        ] {
            assert_eq!(left_out(work, "warning: x\n"), None, "{work:?}");
        }
    }

    /// Only an answer that says where the checkout stands can say that nothing is uncommitted. Anything else is not known, and nothing is deleted.
    #[test]
    fn an_answer_that_is_none_is_not_a_clean_checkout() {
        assert_eq!(uncommitted_in("## main...origin/main\0"), Ok(vec![]));
        assert_eq!(
            uncommitted_in("## HEAD (no branch)\0?? a\0 M b\0"),
            Ok(vec!["?? a".into(), " M b".into()])
        );
        for answer in ["", "\0", "?? a\0"] {
            assert!(
                uncommitted_in(answer).unwrap_err().contains("not where the checkout stands"),
                "{answer:?}"
            );
        }
    }

    /// Every end of git with every text: a "no" of which a part is missing is not known, and neither is a list.
    #[test]
    fn a_push_that_was_cut_is_judged_by_what_the_server_has() {
        let settled = |has| push_settled("git push timed out", "refs/heads/x", "abc", has);
        assert_eq!(settled(Ok("abc\trefs/heads/x\n".into())), Ok(()));
        // A warning before the answer, and a longer name that ends the same.
        let warned = "warning: redirecting to https://x/\n123\trefs/a/refs/heads/x\nabc\trefs/heads/x\n";
        assert_eq!(settled(Ok(warned.into())), Ok(()));
        for (has, says) in [
            (
                Ok("def\trefs/heads/x\n".to_string()),
                "git push timed out (the server has def at refs/heads/x now; a push that was cut can still arrive",
            ),
            (Ok(String::new()), "the server has nothing at refs/heads/x"),
            (
                Err("no network".to_string()),
                "whether the server took it is not known (no network)",
            ),
        ] {
            let why = settled(has).unwrap_err();
            assert!(why.contains(says), "{why}");
        }
    }

    #[test]
    fn an_answer_of_git_that_may_lack_a_line_is_not_known() {
        use paddock_proc::{Outcome, Output};
        type Text = fn(Output) -> Output;
        // For each text whether it is an answer at exit 0, 1 and 128, and whether a "no" is.
        let table: [(&str, Text, [bool; 3]); 4] = [
            ("whole", |o| o, [true, true, true]),
            ("cut", Output::cut_stdout, [false, false, true]),
            ("the error output cut", Output::cut_stderr, [true, false, true]),
            ("held", Output::held, [false, false, true]),
        ];
        for (what, how, known) in table {
            for (code, known) in [0, 1, 128].into_iter().zip(known) {
                let out = how(Output::fake(Outcome::fake_exit(code), "a\n", "b\n"));
                assert_eq!(answer(&out).is_ok(), known, "{what} at exit {code}");
                assert_eq!(whole_no(&out).is_ok(), known || code == 0, "{what} at exit {code}");
            }
        }
    }

    /// A folder that is a git repository (no commit needed).
    fn empty_repo() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let out = crate::git_env::git()
            .arg("-C")
            .arg(d.path())
            .arg("init")
            .arg("-q")
            .output()
            .unwrap();
        assert!(out.status.success());
        d
    }

    /// The hardened child reads no global or system configuration, which is where a CI image names `safe.directory` for a checkout
    /// another user owns ("dubious ownership"); the folder it reads is trusted on its own command line instead (git honours
    /// `safe.directory` from the command scope: git-config(1), "protected configuration").
    #[test]
    fn the_child_trusts_the_folder_it_reads_on_its_own_command_line() {
        let d = empty_repo();
        let git = Git::new(d.path());
        let cmd = git.command_for(&["status"], &[]);
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        let want = format!("safe.directory={}", paddock_env::winpath::real_for_tools(d.path()).unwrap());
        assert!(args.windows(2).any(|w| w[0] == "-c" && w[1] == want), "{args:?}");
        assert!(git.text(&["rev-parse", "--is-inside-work-tree"]).unwrap().starts_with("true"));
    }

    #[test]
    fn the_git_children_of_the_readers_have_hooks_off_and_no_token() {
        let root = tempfile::tempdir().unwrap();
        let g = Git::new(root.path());
        let parent: Vec<String> = ["GITEA_TOKEN", "QUEUE_BOT_TOKEN", "SOME_SECRET"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let c = g.command_for(&["log"], &parent);
        let args: Vec<String> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(args.iter().any(|a| a == "core.hooksPath=/dev/null"), "{args:?}");
        let envs: std::collections::BTreeMap<String, Option<String>> = c
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
            .collect();
        for gone in ["GITEA_TOKEN", "QUEUE_BOT_TOKEN", "SOME_SECRET"] {
            assert_eq!(envs.get(gone), Some(&None), "{gone}");
        }
    }

    #[test]
    fn git_text_runs_with_hooks_off_and_unquoted_paths_like_every_other_reader() {
        let d = empty_repo();
        assert_eq!(
            git_text(d.path(), &["config", "--get", "core.hooksPath"]).as_deref(),
            Some("/dev/null\n")
        );
        assert_eq!(
            git_text(d.path(), &["config", "--get", "core.quotePath"]).as_deref(),
            Some("false\n")
        );
    }

    /// A repository with one commit; its full id.
    fn one_commit() -> (tempfile::TempDir, String) {
        let d = tempfile::tempdir().unwrap();
        let git = |a: &[&str]| {
            let out = crate::git_env::git().arg("-C").arg(d.path()).args(a).output().unwrap();
            assert!(out.status.success(), "git {a:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(d.path().join("a.txt"), "1\n").unwrap();
        git(&["add", "a.txt"]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "one",
        ]);
        let sha = git(&["rev-parse", "HEAD"]);
        (d, sha)
    }

    /// The one question of a look about our settings has the answers that git gives to a question for each.
    #[test]
    fn a_look_asks_once_and_hears_what_git_says_each_time() {
        let (d, sha) = one_commit();
        let config = d.path().join(".git/config");
        let mut text = std::fs::read_to_string(&config).unwrap();
        let more = d.path().join("more");
        std::fs::write(&more, "[devkit]\n\thasno = moon\n").unwrap();
        text.push_str("[devkit]\n\tsilence = 30m\n\tsilence = ' 45m '\n\thasno = server\n\thasno = landing\n\tquiet\n\tnotes = ~/notes\n");
        text.push_str("[Devkit]\n\tCheckIn = \"a\\nb\"\n[paddock]\n\tworktreeRoot = /srv/wt\n[paddock \"Side\"]\n\tsilence = 1h\n");
        text.push_str("[include]\n\tpath = ../more\n");
        text.push_str("[extensions]\n\tworktreeConfig = true\n[core]\n\trepositoryformatversion = 1\n");
        std::fs::write(&config, text).unwrap();
        std::fs::write(d.path().join(".git/config.worktree"), "[devkit]\n\thasno = nightly\n").unwrap();
        let (plain, look) = (Git::new(d.path()), Git::new(d.path()).in_a_look(Answers::default()));
        let keys = ["silence", "hasno", "checkin", "quiet", "roadmap", "notes"].map(|k| format!("devkit.{k}"));
        for key in keys.iter().map(String::as_str).chain(["paddock.worktreeRoot"]) {
            assert_eq!(look.setting(&[], key), plain.setting(&[], key), "{key}");
            assert_eq!(look.settings(&[], key), plain.settings(&[], key), "{key}");
            if key != "devkit.notes" && key != "devkit.quiet" {
                assert_eq!(look.settings(&["--type=path"], key), plain.settings(&["--type=path"], key), "{key}");
            }
        }
        assert_eq!(look.settings(&[], "devkit.hasno").unwrap(), "server\nlanding\nmoon\nnightly\n");
        assert_eq!(look.starts(), 1);
        // Only this repository's own, without the file it includes: git's own answer, asked once.
        for _ in 0..2 {
            assert_eq!(look.settings(&["--local"], "devkit.hasno").unwrap(), "server\nlanding\n");
        }
        assert_eq!(look.starts(), 2);
        // Only git knows the home folder.
        let own = |git: Git<'_>| git.with_own_environment().settings(&["--type=path"], "devkit.notes").unwrap();
        let shared = look.look.clone().unwrap();
        assert_eq!(own(Git::new(d.path()).in_a_look(shared.clone())), own(Git::new(d.path())));
        assert_eq!(look.setting(&[], "core.bare"), plain.setting(&[], "core.bare"));
        // A ref too, by any reader of this look; one of the next look asks again.
        let (one, two, next) = (
            Git::new(d.path()).in_a_look(shared.clone()),
            Git::new(d.path()).in_a_look(shared),
            Git::new(d.path()),
        );
        assert_eq!(
            (one.commit_id("HEAD"), two.commit_id("HEAD")),
            (Ok(Some(sha.clone())), Ok(Some(sha.clone())))
        );
        assert_eq!((two.starts(), next.commit_id("HEAD"), next.starts()), (0, Ok(Some(sha)), 1));
        // A question that failed is asked again: the next answer may be a good one.
        for more in [1, 2] {
            let before = one.starts();
            assert!(one.asked(|run| git_ask::settings_like(run, &[], "(")).is_err());
            assert_eq!(one.starts(), before + 1, "time {more}");
        }
    }

    /// A tree that git wrote with a conflict in it is no undo, and one that follows a file to its new name is, as with `git revert`.
    #[test]
    fn an_undo_has_no_conflict_and_follows_a_renamed_file() {
        let (d, _) = one_commit();
        let who = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ];
        let git = |args: &[&str]| Git::new(d.path()).text(args).unwrap().trim().to_string();
        let commit = |name: &str, text: &str| {
            std::fs::write(d.path().join(name), text).unwrap();
            git(&["add", "-A"]);
            git(&[&who[..], &["commit", "-q", "-m", "x"]].concat());
            git(&["rev-parse", "HEAD"])
        };
        let lines = |changed: &str| {
            (0..20)
                .map(|n| if n == 9 { format!("{changed}\n") } else { format!("line {n}\n") })
                .collect::<String>()
        };
        let parent = commit("list.txt", &lines("old"));
        let undone = commit("list.txt", &lines("new"));
        let edited = commit("list.txt", &lines("newer"));
        let base = format!("--merge-base={undone}");
        let conflict = Git::new(d.path())
            .probe(&["merge-tree", "--write-tree", "-z", "--no-messages", &base, &edited, &parent].map(String::from))
            .unwrap();
        assert!(!conflict.clean && !conflict.conflicted.is_empty(), "the control");
        assert_eq!(Git::new(d.path()).undoes(&undone, &edited, &parent, &conflict.tree), Ok(false));

        git(&["reset", "-q", "--hard", &undone]);
        git(&["mv", "list.txt", "other.txt"]);
        let moved = commit("beside.txt", "x\n");
        git(&[&who[..], &["revert", "--no-edit", &undone]].concat());
        assert_eq!(
            std::fs::read_to_string(d.path().join("other.txt")).unwrap(),
            lines("old"),
            "the control"
        );
        let tree = git(&["rev-parse", "HEAD^{tree}"]);
        assert_eq!(Git::new(d.path()).undoes(&undone, &moved, &parent, &tree), Ok(true));
        assert_eq!(
            Git::new(d.path()).undoes(&undone, &undone, &parent, &tree),
            Ok(false),
            "the undo of something else"
        );
    }

    /// A folder whose files went to two others, and a new file in it: git can't say where that one belongs. It names no file.
    #[test]
    fn a_conflict_for_which_git_names_no_file_is_no_clean_merge() {
        let (d, _) = one_commit();
        let who = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ];
        let git = |args: &[&str]| Git::new(d.path()).text(args).unwrap().trim().to_string();
        let commit = || {
            git(&["add", "-A"]);
            git(&[&who[..], &["commit", "-q", "-m", "x"]].concat());
            git(&["rev-parse", "HEAD"])
        };
        for dir in ["old", "x", "y"] {
            std::fs::create_dir(d.path().join(dir)).unwrap();
        }
        for name in ["a", "b"] {
            std::fs::write(d.path().join("old").join(name), format!("{name}\n").repeat(20)).unwrap();
        }
        let base = commit();
        git(&["mv", "old/a", "x/a"]);
        git(&["mv", "old/b", "y/b"]);
        let split = commit();
        git(&["reset", "-q", "--hard", &base]);
        std::fs::write(d.path().join("old/c"), "new\n").unwrap();
        let added = commit();
        let merged = Git::new(d.path()).merge_probe(&split, &added).unwrap();
        assert!(merged.conflicted.is_empty(), "the control: {merged:?}");
        assert!(!merged.clean, "{merged:?}");
        // The landing's look ahead, which once took the empty list for a clean merge.
        let ahead = crate::land::preflight::git_merge(&Git::new(d.path()), &split, &added);
        assert!(matches!(ahead, Ok(crate::land::preflight::Probe::Conflict(_))), "{ahead:?}");
    }

    /// The trial's clone has no configuration: the tool names its driver for the attribute itself.
    #[test]
    fn the_merge_names_the_append_driver() {
        let args = merge_tree_args(Some("/x/dev"), "t", "b", &[]);
        assert!(
            args.iter()
                .any(|a| a.starts_with("merge.append.driver='/x/dev' merge append-driver %O %A %B %P")),
            "{args:?}"
        );
    }

    /// Roadmap 1975: git writes three files for a merge driver into its current folder. The driver here looks into the checkout while they are
    /// there: in a checkout of its own and in a linked one it finds nothing new.
    #[test]
    fn a_merge_writes_no_file_into_the_checkout_while_its_driver_runs() {
        let (d, _) = one_commit();
        let who = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ];
        let git = |args: &[&str]| Git::new(d.path()).text(args).unwrap().trim().to_string();
        let commit = |text: &str| {
            std::fs::write(d.path().join("log.txt"), text).unwrap();
            git(&["add", "-A"]);
            git(&[&who[..], &["commit", "-q", "-m", "x"]].concat());
            git(&["rev-parse", "HEAD"])
        };
        std::fs::write(d.path().join(".gitattributes"), "log.txt merge=looks\n").unwrap();
        let base = commit("a\n");
        let ours = commit("a\nours\n");
        git(&["reset", "-q", "--hard", &base]);
        let theirs = commit("a\ntheirs\n");
        let out = tempfile::tempdir().unwrap();
        let linked = out.path().join("linked");
        git(&["worktree", "add", "-q", "--detach", linked.to_str().unwrap()]);
        for root in [d.path(), &linked] {
            let said = out.path().join("said");
            let plain = |p: &Path| p.display().to_string().replace('\\', "/");
            let driver = format!(
                "merge.looks.driver=ls -A '{}' > '{}' && test -f %O && test -f %A && test -f %B",
                plain(root),
                plain(&said)
            );
            let args = [
                "-c",
                &driver,
                "--attr-source",
                &ours,
                "merge-tree",
                "--write-tree",
                "-z",
                &ours,
                &theirs,
            ];
            let merged = Git::new(root).probe(&args.map(String::from)).unwrap();
            assert!(merged.conflicted.is_empty(), "the driver had its three files");
            let seen = std::fs::read_to_string(&said).unwrap();
            let new: Vec<&str> = seen
                .lines()
                .filter(|n| ![".git", ".gitattributes", "a.txt", "log.txt"].contains(n))
                .collect();
            assert!(seen.lines().any(|n| n == "log.txt"), "it looked into the checkout: {seen}");
            assert!(new.is_empty(), "{new:?}");
            std::fs::remove_file(&said).unwrap();
        }
    }

    /// A read whose answer depends only on object ids (a full hash, no ref or `HEAD`) runs git once per check: the detectors asked
    /// the same `ls-tree`, `diff`, `merge-base` and `log` twice each, 33 git starts for a two-commit merge (about 60 ms each on the
    /// Windows runner). A read that names a ref, and a failed read, run again.
    #[test]
    fn a_read_of_immutable_objects_runs_git_once_and_a_ref_or_a_failure_runs_it_again() {
        let (d, sha) = one_commit();
        let g = Git::new(d.path());
        let first = g.text(&["ls-tree", "-r", "-z", &sha]).unwrap();
        assert_eq!(g.text(&["ls-tree", "-r", "-z", &sha]).unwrap(), first);
        assert_eq!(g.starts(), 1, "the same read of a full id is answered from memory");
        assert!(g.is_shallow().is_ok() && g.is_shallow().is_ok());
        assert_eq!(g.starts(), 2, "whether the clone is shallow is asked once");
        assert_eq!(g.merge_base(&sha, &sha), Ok(Some(sha.clone())));
        assert_eq!(g.merge_base(&sha, &sha), Ok(Some(sha.clone())));
        assert_eq!(g.starts(), 3, "so is the common commit of two ids");
        g.text(&["ls-tree", "-r", "-z", "HEAD"]).unwrap();
        g.text(&["ls-tree", "-r", "-z", "HEAD"]).unwrap();
        assert_eq!(g.starts(), 5, "a ref can move: asked each time");
        let missing = "0".repeat(40);
        assert!(g.text(&["ls-tree", "-r", "-z", &missing]).is_err());
        assert!(g.text(&["ls-tree", "-r", "-z", &missing]).is_err());
        assert_eq!(g.starts(), 7, "a failure is never remembered");
        // Positive control of the rule itself.
        assert!(cacheable(&["diff", "--name-only", "-z", &sha, &sha]));
        assert!(cacheable(&["log", "--format=%H", &format!("{sha}..{sha}")]));
        assert!(cacheable(&["cat-file", "blob", &format!("{sha}:a.txt")]));
        assert!(!cacheable(&["diff", "--name-only", "main", &sha]));
        assert!(!cacheable(&["rev-parse", "--verify", "HEAD"]));
        assert!(!cacheable(&["show", "-s", &sha]), "a command off the list");
    }

    /// `git grep` ends with 1 and prints nothing when nothing matches, and also when the only file that matches can't be read. When another
    /// one matches it ends with 0 and leaves that file out. Only the error output tells.
    #[test]
    fn a_search_that_could_not_read_a_file_has_no_answer() {
        let (d, _) = one_commit();
        let g = Git::new(d.path());
        let absent = "a".repeat(40);
        g.text(&["update-index", "--add", "--cacheinfo", &format!("100644,{absent},lost.txt")])
            .unwrap();
        let tree = g.text(&["write-tree", "--missing-ok"]).unwrap();
        let tree = tree.trim();
        let search = |rev, word| g.bytes_or_none(&["grep", "-l", "-e", word, rev]);
        assert_eq!(search("HEAD", "1").unwrap(), b"HEAD:a.txt\n");
        assert_eq!(search("HEAD", "no such word").unwrap(), b"");
        for word in ["no such word", "1"] {
            let why = search(tree, word).unwrap_err().to_string();
            assert!(why.contains("lost.txt"), "{word}: {why}");
        }
    }

    /// A read that selects refs (`--all`, `--branches`, `--glob=...`) answers from where the refs point now, so it is never
    /// remembered, even when it also names a full id.
    #[test]
    fn a_read_that_selects_refs_is_never_remembered() {
        let sha = "a".repeat(40);
        for opt in [
            "--all",
            "--branches",
            "--tags",
            "--remotes",
            "--glob=refs/heads/*",
            "--exclude=x",
            "--reflog",
            "--stdin",
        ] {
            assert!(!cacheable(&["log", "--format=%H", opt, &sha]), "{opt}");
        }
        assert!(
            cacheable(&["log", "--format=%H", "--first-parent", &sha]),
            "an option that selects no refs keeps it cacheable"
        );
    }

    /// A ref can move between two reads of one check: a file or a listing read by a ref name is read again; one read by a full
    /// id is remembered.
    #[test]
    fn a_file_or_listing_read_by_a_ref_name_is_read_again_after_the_ref_moves() {
        let t = Trees::new();
        let sha = t.commit(&t.tree(&[("100644", "a.txt", &t.blob("1\n"))]), "");
        t.git(&["update-ref", "refs/heads/main", &sha]);
        let g = Git::new(t.dir.path());
        assert_eq!(g.text_at("main", "a.txt").unwrap().as_deref(), Some("1\n"));
        assert!(g.changed_paths(&sha, "main").unwrap().is_empty());
        let second = t.commit(&t.tree(&[("100644", "a.txt", &t.blob("2\n"))]), &sha);
        t.git(&["update-ref", "refs/heads/main", &second]);
        assert_eq!(g.text_at("main", "a.txt").unwrap().as_deref(), Some("2\n"), "main moved");
        assert_eq!(g.changed_paths(&sha, "main").unwrap(), ["a.txt"], "main moved");
        assert_eq!(g.text_at(&sha, "a.txt").unwrap().as_deref(), Some("1\n"));
    }

    /// A repository whose trees are made with the index plumbing, never the file system: a symlink, a submodule and two names
    /// that differ only in case are the same on every OS.
    struct Trees {
        dir: tempfile::TempDir,
    }

    impl Trees {
        fn new() -> Trees {
            let t = Trees {
                dir: tempfile::tempdir().unwrap(),
            };
            t.git(&["init", "-q", "-b", "main"]);
            t.git(&["config", "core.symlinks", "false"]);
            t
        }

        fn run(&self, dir: &Path, args: &[&str], input: &[u8]) -> Vec<u8> {
            use std::io::Write;
            let mut c = crate::git_env::git();
            c.arg("-C").arg(dir).args(args);
            c.stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            let mut child = c.spawn().unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(input).unwrap();
            drop(stdin);
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            out.stdout
        }

        fn git(&self, args: &[&str]) -> String {
            String::from_utf8(self.run(self.dir.path(), args, b"")).unwrap().trim().to_string()
        }

        fn blob(&self, text: &str) -> String {
            String::from_utf8(self.run(self.dir.path(), &["hash-object", "-w", "--stdin"], text.as_bytes()))
                .unwrap()
                .trim()
                .to_string()
        }

        /// A tree of `(mode, path, object id)` entries, folders made from the paths.
        fn tree(&self, entries: &[(&str, &str, &str)]) -> String {
            self.git(&["read-tree", "--empty"]);
            for (mode, path, oid) in entries {
                self.git(&["update-index", "--add", "--cacheinfo", &format!("{mode},{oid},{path}")]);
            }
            self.git(&["write-tree"])
        }

        /// A tree written byte for byte (`hash-object --literally`), for what the index would correct: a mode spelled `100664`,
        /// a name that is not UTF-8.
        fn raw_tree(&self, entries: &[(&[u8], &[u8], &str)]) -> String {
            let mut data = Vec::new();
            for (mode, name, oid) in entries {
                data.extend_from_slice(mode);
                data.push(b' ');
                data.extend_from_slice(name);
                data.push(0);
                data.extend((0..oid.len()).step_by(2).map(|i| u8::from_str_radix(&oid[i..i + 2], 16).unwrap()));
            }
            String::from_utf8(self.run(
                self.dir.path(),
                &["hash-object", "-t", "tree", "-w", "--literally", "--stdin"],
                &data,
            ))
            .unwrap()
            .trim()
            .to_string()
        }

        fn commit(&self, tree: &str, parent: &str) -> String {
            let mut args = vec!["-c", "user.name=t", "-c", "user.email=t@t.invalid", "commit-tree", tree, "-m", "c"];
            if !parent.is_empty() {
                args.extend(["-p", parent]);
            }
            self.git(&args)
        }

        /// `git diff --name-only --no-renames -z a b` in `dir`.
        fn git_diff(&self, dir: &Path, a: &str, b: &str) -> Vec<String> {
            let out = self.run(dir, &["diff", "--name-only", "--no-renames", "-z", a, b], b"");
            String::from_utf8(out)
                .unwrap()
                .split('\0')
                .filter(|p| !p.is_empty())
                .map(str::to_string)
                .collect()
        }
    }

    /// `changed_paths(a, b)` lists what `git diff --name-only --no-renames -z a b` lists, in its order, read in process (no git
    /// start: the case tests the in-process diff, not the fallback).
    fn same_as_git_diff(t: &Trees, a: &str, b: &str) {
        let g = Git::new(t.dir.path());
        let ours = g.changed_paths(a, b).unwrap();
        assert_eq!(g.starts(), 0, "read in process");
        let theirs = t.git_diff(t.dir.path(), a, b);
        assert_eq!(ours, theirs, "changed_paths against git diff");
        assert!(!theirs.is_empty() || a == b || ours.is_empty());
    }

    #[test]
    fn changed_paths_is_git_diff_for_a_mode_change() {
        let t = Trees::new();
        let b = t.blob("x\n");
        same_as_git_diff(
            &t,
            &t.tree(&[("100644", "f", &b), ("100644", "g", &b)]),
            &t.tree(&[("100755", "f", &b), ("100644", "g", &b)]),
        );
    }

    #[test]
    fn changed_paths_is_git_diff_for_a_mode_spelled_another_way() {
        let t = Trees::new();
        let b = t.blob("x\n");
        let a = t.raw_tree(&[(b"100644", b"f", &b)]);
        let odd = t.raw_tree(&[(b"100664", b"f", &b)]);
        assert_ne!(a, odd, "two different trees");
        same_as_git_diff(&t, &a, &odd);
    }

    #[test]
    fn changed_paths_is_git_diff_for_a_symlink() {
        let t = Trees::new();
        let (x, y) = (t.blob("x"), t.blob("y"));
        let link = t.tree(&[("120000", "l", &x)]);
        same_as_git_diff(&t, &link, &t.tree(&[("120000", "l", &y)]));
        same_as_git_diff(&t, &link, &t.tree(&[("100644", "l", &x)]));
    }

    #[test]
    fn changed_paths_is_git_diff_for_a_submodule() {
        let t = Trees::new();
        let (c1, c2) = ("1".repeat(40), "2".repeat(40));
        let file = t.blob("x\n");
        let none = t.tree(&[("100644", "f", &file)]);
        let one = t.tree(&[("100644", "f", &file), ("160000", "sub", &c1)]);
        same_as_git_diff(&t, &none, &one);
        same_as_git_diff(&t, &one, &t.tree(&[("100644", "f", &file), ("160000", "sub", &c2)]));
    }

    #[test]
    fn changed_paths_is_git_diff_for_a_file_that_becomes_a_folder_and_back() {
        let t = Trees::new();
        let b = t.blob("x\n");
        let around = [
            ("100644", "a-b", b.as_str()),
            ("100644", "a.txt", b.as_str()),
            ("100644", "a0", b.as_str()),
        ];
        let mut file = around.to_vec();
        file.push(("100644", "a", &b));
        let mut folder = around.to_vec();
        folder.push(("100644", "a/x", &b));
        let (file, folder) = (t.tree(&file), t.tree(&folder));
        same_as_git_diff(&t, &file, &folder);
        same_as_git_diff(&t, &folder, &file);
    }

    #[test]
    fn changed_paths_is_git_diff_for_a_case_only_rename() {
        let t = Trees::new();
        let b = t.blob("x\n");
        same_as_git_diff(&t, &t.tree(&[("100644", "Readme.md", &b)]), &t.tree(&[("100644", "README.md", &b)]));
    }

    #[test]
    fn changed_paths_is_git_diff_in_a_linked_worktree() {
        let t = Trees::new();
        let first = t.commit(&t.tree(&[("100644", "a", &t.blob("1\n"))]), "");
        let second = t.commit(
            &t.tree(&[("100644", "a", &t.blob("2\n")), ("100644", "d/b", &t.blob("b\n"))]),
            &first,
        );
        let linked = tempfile::tempdir().unwrap();
        let wt = linked.path().join("wt");
        t.git(&["worktree", "add", "-q", "--detach", &wt.to_string_lossy(), &first]);
        let g = Git::new(&wt);
        let ours = g.changed_paths(&first, &second).unwrap();
        assert_eq!(g.starts(), 0, "read in process in a linked worktree too");
        assert_eq!(ours, t.git_diff(&wt, &first, &second));
        assert_eq!(ours, ["a", "d/b"]);
    }

    /// Two names that are not UTF-8 would both decode to U+FFFD: the in-process diff and git's both refuse them, never merge them.
    #[test]
    fn changed_paths_refuses_names_that_are_not_utf8() {
        let t = Trees::new();
        let b = t.blob("x\n");
        let a = t.raw_tree(&[(b"100644", b"\xfe", &b)]);
        let both = t.raw_tree(&[(b"100644", b"\xfe", &b), (b"100644", b"\xff", &b)]);
        let err = Git::new(t.dir.path()).changed_paths(&a, &both).unwrap_err();
        assert!(err.contains("UTF-8"), "{err}");
    }

    #[test]
    fn name_status_moves_are_parsed_once_and_anything_else_is_an_error() {
        let got = parse_moves(b"R100\0a/x.rs\0b/x.rs\0D\0gone.txt\0R071\0m\0n\0").unwrap();
        assert_eq!(
            got,
            vec![
                Moved::Renamed {
                    from: "a/x.rs".into(),
                    to: "b/x.rs".into()
                },
                Moved::Deleted("gone.txt".into()),
                Moved::Renamed {
                    from: "m".into(),
                    to: "n".into()
                },
            ]
        );
        assert_eq!(got[0].old(), "a/x.rs");
        assert_eq!(got[1].old(), "gone.txt");
        assert!(parse_moves(b"").unwrap().is_empty());
        assert!(parse_moves(b"M\0x\0").unwrap_err().contains("neither D nor R"));
        assert!(parse_moves(b"R100\0only-one\0").unwrap_err().contains("no path"));
        assert!(parse_moves(b"D\0\xff\0").unwrap_err().contains("UTF-8"));
    }

    #[test]
    fn a_read_longer_than_the_cap_is_an_error_never_a_cut_answer() {
        let here = Path::new(".");
        let err = Git::new(here).with_max_output(4).text(&["--version"]).unwrap_err();
        assert!(err.stderr.contains("printed more than 4 bytes"), "{err}");
        assert!(Git::new(here).text(&["--version"]).unwrap().starts_with("git version"));
    }
}

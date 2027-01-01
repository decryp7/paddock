//! Which added entries of a shrink-only list come back by undoing what a landing did (ER-41: a revert that puts back exactly what stood
//! on main before is not growth). It is worked out from git alone; the words of a commit message play no part.
//!
//! An added entry comes back when all of this holds:
//! 1. **It stood on main** in the same words, with the same reason and count: in the list of a commit that was main's newest at some
//!    time. The Mac's git keeps that list (the reflog of the target ref). A CI machine has none: there the point is left to the landing,
//!    where main's tool judges it on the Mac, and the output says so.
//! 2. **Every commit of the branch that changes the entry, or the file it names, undoes one commit of main exactly:** its tree is the one
//!    git gives for that undo (a merge with the undone commit as the base, of the commit before and the undone commit's parent), with
//!    the repository's merge drivers ([`crate::git::merge_tree_args`]).
//! 3. **One of them brings the entry**, and the commit it undoes is the one that took it out. One of them gives it the words it has now.
//! 4. The file it names is there: an entry without its file would wait for a new file of that name.
//!
//! For a merge "the parent" is main as it was before: the second one when the merge took main in (`./dev land` merges main into the
//! branch), the first for the merge of a side branch ([`parents_before`]).
//!
//! What can't be read is said and brings nothing back: the entry then needs the user's approval, as any other.

use super::Ctx;
use crate::git::{Git, short};
use paddock_cli::note;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::path::Path;
use std::rc::Rc;
use std::time::Instant;

/// At most this many paths of a commit narrow the search for what it undoes; git's own merge then decides over all of them.
const PATHS: usize = 200;
/// At most this many commits of main are tried for one commit of the branch.
const TRIES: usize = 300;
/// At most this many commits of a branch are looked at for the older file versions a CI job needs ([`older_versions`]).
const COMMITS: usize = 60;
/// So many commits of main are read in full with one call, for which git prints about 60 MB here ([`in_full`]).
const AT_ONCE: usize = 2000;

/// What a finding says about the way to undo a landing.
pub const HOW_TO_UNDO: &str = "If this brings back what a landing took out, it needs no approval when each commit undoes one commit of main exactly. \
Undo the landing commit by commit, the newest first: `git log --first-parent --format='%h %p %s' <main before>..<landing>`. An ordinary commit: \
`git revert <commit>`. The merge of a side branch: `git revert -m 1 <commit>`. The merge of main: `git revert -m 2 <commit>`, and stop there; it undoes \
all older ones too. Leave out \"remove the used-up growth approvals\": it would bring back a record that is used up. Put other edits in a commit of \
their own; on a conflict undo the later changes first. A commit that changed a file which has another name since isn't recognised: that undo needs the user's record.";

/// One entry of a list, as far as an undo is judged.
#[derive(Debug, Clone)]
pub struct Row {
    /// The key the growth check compares (what `growth_approval::standing` is given as added).
    pub key: String,
    /// The file it names.
    pub file: String,
    /// What else it says: its reason.
    pub words: String,
    /// How many sites it covers.
    pub count: usize,
}

/// A shrink-only list: its file, and its entries in a text of that file (`None`: not such a list).
pub struct List<'a> {
    /// The list's file.
    pub file: &'a str,
    /// Reads its entries, or says why it can't.
    pub rows: &'a dyn Fn(&str) -> Result<Vec<Row>, String>,
}

/// The commits that were main's newest at some time.
#[derive(Debug)]
enum Main {
    Known(Vec<String>),
    /// This machine has no such list (CI): the landing judges it.
    LeftToTheLanding,
}

/// What came back.
#[derive(Debug, Default)]
pub struct Back {
    /// The added keys that need no approval.
    pub keys: BTreeSet<String>,
    /// The commits of main that the branch undoes for them.
    pub undone: BTreeSet<String>,
    /// Whether "it stood on main" is still to be judged by the landing.
    pub left_to_the_landing: bool,
    /// Why another key doesn't come back, one line for each reason.
    pub why_not: BTreeSet<String>,
}

/// What a list says about one key: its words, and the count under each.
type State = BTreeMap<String, usize>;

fn count(s: &State) -> usize {
    s.values().sum()
}

/// One commit of the branch that changes an entry or the file it names.
#[derive(Debug)]
struct Step {
    commit: String,
    before: State,
    after: State,
    /// The commit of main it undoes exactly.
    undoes: Option<String>,
}

/// Whether an entry that now says `now` came back by `steps` alone, and the commits of main undone for it.
fn judged(now: &State, steps: &[Step]) -> Result<BTreeSet<String>, String> {
    let mut undone = BTreeSet::new();
    for s in steps {
        let Some(u) = &s.undoes else {
            return Err(format!(
                "commit {} changes the entry or its file, and it isn't the exact undo of one commit of main",
                short(&s.commit)
            ));
        };
        undone.insert(u.clone());
    }
    // Not always the same one: a landing may have reworded an entry before it took it out, and then the last undo gives the words back.
    if steps.iter().any(|s| count(&s.before) < count(&s.after)) && steps.iter().any(|s| s.after == *now) {
        Ok(undone)
    } else {
        Err("no commit of this branch brings the entry back by undoing one of main".into())
    }
}

/// The parents of a commit of main that may be main as it was before it. With main's list there is one: the second parent of a merge that took
/// main in, else the first. Without it both are tried, and the landing decides.
fn parents_before<'a>(parents: &'a [String], main: &Main) -> Vec<&'a str> {
    match (parents, main) {
        ([one], _) => vec![one],
        ([_, second], Main::Known(tips)) if tips.contains(second) => vec![second],
        ([first, _], Main::Known(_)) => vec![first],
        ([first, second], Main::LeftToTheLanding) => vec![second, first],
        _ => Vec::new(),
    }
}

/// The two object ids of a changed file: before and after.
type Ids = (String, String);

/// A commit with what it changed, a map for each parent it differs from.
#[derive(Debug, Default)]
struct Commit {
    id: String,
    parents: Vec<String>,
    changes: Vec<BTreeMap<String, Ids>>,
}

impl Commit {
    /// Whether `path` differs from every parent's: this commit's own doing, and not taken from one of them.
    fn changes_itself(&self, path: &str) -> bool {
        self.changes.len() >= self.parents.len().max(1) && self.changes.iter().all(|c| c.contains_key(path))
    }

    /// Whether it changed all of `paths` against one parent.
    fn covers(&self, paths: &[String]) -> bool {
        self.changes.iter().any(|c| paths.iter().all(|p| c.contains_key(p)))
    }

    /// What it changed of `paths` alone, as [`history`] of those paths has it.
    fn only(&self, paths: &[String]) -> Commit {
        let of = |c: &BTreeMap<String, Ids>| -> BTreeMap<String, Ids> {
            paths.iter().filter_map(|p| Some((p.clone(), c.get(p)?.clone()))).collect()
        };
        Commit {
            id: self.id.clone(),
            parents: self.parents.clone(),
            changes: self.changes.iter().map(of).filter(|c| !c.is_empty()).collect(),
        }
    }

    /// Whether it took one file from the state `ids` ends in to the one it starts from: most undos show themselves this way.
    fn reversed(&self, ids: &BTreeMap<String, Ids>) -> bool {
        self.changes
            .iter()
            .flatten()
            .any(|(p, (old, new))| ids.get(p).is_some_and(|(before, after)| before == new && after == old))
    }
}

/// The commits of `range`, the newest first, each with what it changed of `paths` (of everything when there are none). Commits that
/// changed nothing of it are left out.
fn history(git: &Git<'_>, range: &str, paths: &[String]) -> Result<Vec<Commit>, String> {
    // On standard input, one a line: the paths of many commits are longer than a command line may be.
    let mut asked = format!("{range}\n--\n");
    for p in paths {
        if p.contains(['\n', '\r']) {
            return Err(format!(
                "the name of the file {p:?} holds a line end, so git can't be asked about it"
            ));
        }
        asked += &format!(":(literal){p}\n");
    }
    raw_log(git, "--topo-order", asked)
}

/// Each of `commits` with everything it changed, in their order. Without paths git only prints; with many it compares every file of every
/// commit with each of them (docs/benchmarks.md, roadmap 1960).
fn in_full(git: &Git<'_>, commits: &[&str]) -> Result<Vec<Commit>, String> {
    raw_log(git, "--no-walk=unsorted", commits.join("\n") + "\n")
}

fn raw_log(git: &Git<'_>, walk: &str, asked: String) -> Result<Vec<Commit>, String> {
    // `-m` shows a merge against each parent. It also makes git keep a side branch that left these paths as they were, which it leaves out
    // otherwise (tried with git 2.98; `a_commit_of_a_side_branch_that_left_the_list_as_it_was_can_be_undone` holds it).
    let args = [
        "log",
        walk,
        "-m",
        "--raw",
        "-z",
        "--no-renames",
        "--no-abbrev",
        "--format=%x01%H %P",
        "--stdin",
    ];
    let text = git.bytes_told(&args, asked)?;
    parse_history(&String::from_utf8_lossy(&text))
}

/// Reads what [`history`] asks git for. A merge's header stands before the difference from each parent.
fn parse_history(text: &str) -> Result<Vec<Commit>, String> {
    let mut out: Vec<Commit> = Vec::new();
    let mut tokens = text.split('\0').map(|t| t.trim_start_matches('\n')).filter(|t| !t.is_empty());
    let mut fresh = false;
    while let Some(t) = tokens.next() {
        if let Some(head) = t.strip_prefix('\u{1}') {
            let mut ids = head.split_whitespace().map(String::from);
            let id = ids.next().ok_or("git log named a commit without its id")?;
            if out.last().is_none_or(|c| c.id != id) {
                out.push(Commit {
                    id,
                    parents: ids.collect(),
                    changes: Vec::new(),
                });
            }
            fresh = true;
            continue;
        }
        let unread = || format!("git log printed {t:?}, which is no changed file");
        let mut fields = t.strip_prefix(':').ok_or_else(unread)?.split_whitespace().skip(2);
        let (Some(old), Some(new), Some(path), Some(commit)) = (fields.next(), fields.next(), tokens.next(), out.last_mut()) else {
            return Err(unread());
        };
        if std::mem::take(&mut fresh) {
            commit.changes.push(BTreeMap::new());
        }
        if let Some(of_parent) = commit.changes.last_mut() {
            of_parent.insert(path.to_string(), (old.to_string(), new.to_string()));
        }
    }
    out.retain(|c| !c.changes.is_empty());
    Ok(out)
}

/// The commits that were main's newest, as this clone's reflog of `target` has them.
fn main_steps(git: &Git<'_>, target: &str, left_to_the_landing: bool) -> Result<Main, String> {
    if left_to_the_landing {
        return Ok(Main::LeftToTheLanding);
    }
    let unread =
        |why: String| format!("what stood on {target} before is not known here, because git's list of its steps can't be read ({why})");
    let text = git
        .text(&["log", "-g", "--format=%H", target, "--"])
        .map_err(|e| unread(e.to_string()))?;
    let steps: Vec<String> = text.lines().map(String::from).collect();
    if steps.is_empty() {
        return Err(unread("it is empty".into()));
    }
    Ok(Main::Known(steps))
}

/// The entries of a list's text by key: the file each names, and its state.
type Rows = Rc<HashMap<String, (String, State)>>;

struct Look<'a> {
    git: Git<'a>,
    list: &'a List<'a>,
    main: Main,
    base: String,
    /// The list by commit. The text it was read from last is kept: most commits of main leave the list alone.
    read: RefCell<HashMap<String, Rows>>,
    last: RefCell<Option<(String, Rows)>>,
}

impl Look<'_> {
    fn rows_at(&self, commit: &str) -> Result<Rows, String> {
        if let Some(r) = self.read.borrow().get(commit) {
            return Ok(r.clone());
        }
        let text = self.git.text_at(commit, self.list.file)?.unwrap_or_default();
        let known = self.last.borrow().as_ref().filter(|(t, _)| *t == text).map(|(_, r)| r.clone());
        let rows = match known {
            Some(r) => r,
            None if text.is_empty() => Rows::default(),
            None => {
                let listed = (self.list.rows)(&text)
                    .map_err(|why| format!("{} at {} is not a list this tool reads: {why}", self.list.file, short(commit)))?;
                let mut by_key: HashMap<String, (String, State)> = HashMap::new();
                for r in listed {
                    let (_, state) = by_key.entry(r.key).or_insert_with(|| (r.file, State::new()));
                    *state.entry(r.words).or_default() += r.count;
                }
                Rc::new(by_key)
            }
        };
        *self.last.borrow_mut() = Some((text, rows.clone()));
        self.read.borrow_mut().insert(commit.to_string(), rows.clone());
        Ok(rows)
    }

    fn state(&self, commit: &str, key: &str) -> Result<State, String> {
        Ok(self.rows_at(commit)?.get(key).map(|(_, s)| s.clone()).unwrap_or_default())
    }

    /// The commit of main that `d` undoes exactly. `raised`: the keys whose count `d` raises, which the undone commit must have lowered.
    fn undone_by(&self, d: &Commit, raised: &[&String]) -> Result<Option<String>, String> {
        let [before] = &d.parents[..] else { return Ok(None) };
        let mut paths = self.git.changed_paths(before, &d.id)?;
        paths.truncate(PATHS);
        if paths.is_empty() {
            return Ok(None);
        }
        let tree = self
            .git
            .object_id(&format!("{}^{{tree}}", d.id))?
            .ok_or_else(|| format!("{} has no tree here", short(&d.id)))?;
        let mut found: Vec<Commit> = history(&self.git, &self.base, &paths)?;
        found.retain(|u| u.covers(&paths));
        let ids = d.changes.first().cloned().unwrap_or_default();
        found.sort_by_key(|u| !u.reversed(&ids));
        let mut unread = None;
        let mut tries = 0;
        for u in &found {
            for parent in parents_before(&u.parents, &self.main) {
                match self.took_out(u, parent, raised) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(e) => {
                        unread = Some(e);
                        continue;
                    }
                }
                tries += 1;
                if tries > TRIES {
                    return Err(format!(
                        "{} could undo more than {TRIES} commits of main; only so many are tried",
                        short(&d.id)
                    ));
                }
                match self.git.undoes(&u.id, before, parent, &tree) {
                    Ok(true) => return Ok(Some(u.id.clone())),
                    Ok(false) => {}
                    Err(e) => unread = Some(e),
                }
            }
        }
        match unread {
            Some(why) => Err(format!("whether {} undoes a commit of main is not known: {why}", short(&d.id))),
            None => Ok(None),
        }
    }

    /// Whether `u` lowered every one of `keys` against `parent`. It decides nothing, it saves merges: undoing a commit exactly can't bring
    /// back what that commit left alone.
    fn took_out(&self, u: &Commit, parent: &str, keys: &[&String]) -> Result<bool, String> {
        for k in keys {
            if count(&self.state(&u.id, k)?) >= count(&self.state(parent, k)?) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn stood_on_main(&self, key: &str, now: &State) -> Result<bool, String> {
        let Main::Known(tips) = &self.main else { return Ok(true) };
        for t in tips {
            if self.state(t, key)? == *now {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The commits of `branch` that change the entry `key` or its `file`.
    fn steps(&self, branch: &[Commit], key: &str, file: &str, added: &BTreeSet<&String>, seen: &mut Seen) -> Result<Vec<Step>, String> {
        let mut steps = Vec::new();
        for d in branch {
            let after = self.state(&d.id, key)?;
            let before: Vec<State> = d.parents.iter().map(|p| self.state(p, key)).collect::<Result<_, _>>()?;
            let entry = d.changes_itself(self.list.file) && before.iter().all(|b| *b != after);
            if !entry && !d.changes_itself(file) {
                continue;
            }
            if !seen.contains_key(&d.id) {
                let mut raised = Vec::new();
                if let [parent] = &d.parents[..] {
                    for k in added {
                        if count(&self.state(parent, k)?) < count(&self.state(&d.id, k)?) {
                            raised.push(*k);
                        }
                    }
                }
                seen.insert(d.id.clone(), self.undone_by(d, &raised));
            }
            steps.push(Step {
                commit: d.id.clone(),
                before: before.into_iter().next().unwrap_or_default(),
                after,
                undoes: seen[&d.id].clone()?,
            });
        }
        Ok(steps)
    }

    /// The commits of main whose undoing brought `key` back, or why it isn't back.
    fn one(
        &self,
        head: &str,
        now: &Rows,
        branch: &[Commit],
        key: &str,
        added: &BTreeSet<&String>,
        seen: &mut Seen,
    ) -> Result<BTreeSet<String>, String> {
        let (file, state) = now.get(key).ok_or("an added entry isn't in the last commit")?;
        let undone = judged(state, &self.steps(branch, key, file, added, seen)?)?;
        if self.git.file_at(head, file)?.is_none() {
            return Err(format!(
                "the entry names {file}, which isn't there: undo the commit that removed it too"
            ));
        }
        if !self.stood_on_main(key, state)? {
            return Err("the entry never stood on main in these words, with this reason and count".into());
        }
        Ok(undone)
    }

    fn all(&self, head: &str, added: &BTreeSet<&String>) -> Result<Back, String> {
        let mut back = Back {
            left_to_the_landing: matches!(self.main, Main::LeftToTheLanding),
            ..Back::default()
        };
        let now = self.rows_at(head)?;
        let mut paths: BTreeSet<String> = added.iter().filter_map(|k| now.get(*k)).map(|(f, _)| f.clone()).collect();
        paths.insert(self.list.file.to_string());
        let paths: Vec<String> = paths.into_iter().collect();
        let branch = history(&self.git, &format!("{}..{head}", self.base), &paths)?;
        let mut seen = Seen::new();
        for key in added {
            match self.one(head, &now, &branch, key, added, &mut seen) {
                Ok(undone) => {
                    back.keys.insert((*key).clone());
                    back.undone.extend(undone);
                }
                Err(why) => {
                    back.why_not.insert(why);
                }
            }
        }
        Ok(back)
    }
}

/// What each commit of the branch undoes, as far as it was asked.
type Seen = HashMap<String, Result<Option<String>, String>>;

/// Which of the `added` keys of `list` come back by undoing commits of main (see the module). What can't be read brings nothing back, and
/// `why_not` says it.
pub fn comes_back(ctx: &Ctx, list: &List<'_>, added: &[String]) -> Back {
    let answer = || -> Result<Back, String> {
        let git = Git::new(ctx.root());
        let target = ctx.base_ref();
        let base = crate::base_ref::compare_base(ctx.root(), &target).map_err(|e| format!("{}: {}", e.command, e.why.trim()))?;
        let head = git.known_commit("HEAD")?;
        let main = main_steps(&git, &target, ctx.leaves_main_to_the_landing())?;
        let look = Look {
            git,
            list,
            main,
            base,
            read: RefCell::default(),
            last: RefCell::default(),
        };
        look.all(&head, &added.iter().collect())
    };
    answer().unwrap_or_else(|why| Back {
        why_not: BTreeSet::from([why]),
        ..Back::default()
    })
}

/// The lists an undo is judged for: what a CI job fetches older versions for ([`older_versions`]).
fn lists() -> [&'static str; 5] {
    [
        super::c131::ALLOW,
        super::c173::ALLOW,
        super::c186::ALLOW,
        super::c202::CONFIG,
        super::c53_liveness::LIVENESS_BASELINE,
    ]
}

/// The object ids of the older file versions that [`comes_back`] reads in a clone that has only this commit's contents: both sides of the
/// commits of main that a commit of the branch may undo. Empty for a branch that leaves the lists alone.
///
/// It says in `log` when it looks through main's commits and what that took: nobody could tell where a plan of a long branch spent its time.
pub fn older_versions(root: &Path, base: &str, log: &mut dyn Write) -> Result<BTreeSet<String>, String> {
    note(log, "undone: looking whether the branch changes a list that only shrinks");
    let (git, started) = (Git::new(root), Instant::now());
    let range = format!("{base}..{}", git.known_commit("HEAD")?);
    let mut ids = BTreeSet::new();
    if history(&git, &range, &lists().map(String::from))?.is_empty() {
        note(log, "undone: it changes none, so no older file version is needed");
        return Ok(ids);
    }
    let mut branch = history(&git, &range, &[])?;
    let listed = |d: &Commit| d.changes.iter().any(|c| lists().iter().any(|l| c.contains_key(*l)));
    branch.retain(|d| d.parents.len() == 1);
    branch.sort_by_key(|d| !listed(d));
    let all = branch.len();
    branch.truncate(COMMITS);
    note(
        log,
        &format!(
            "undone: looking through main for what the branch may undo: {} of its {all} commits",
            branch.len()
        ),
    );
    let asked: Vec<(&Commit, &BTreeMap<String, Ids>, Vec<String>)> = branch
        .iter()
        .filter_map(|d| d.changes.first().map(|own| (d, own, own.keys().take(PATHS).cloned().collect())))
        .collect();
    // One look at main for all of them, with one path of each: whoever changed all paths of a commit changed that one too. The longest name is
    // most often a file that few commits changed.
    let longest = |paths: &[String]| paths.iter().max_by_key(|p| p.len()).cloned();
    let one_each: BTreeSet<String> = asked.iter().filter_map(|(_, _, paths)| longest(paths)).collect();
    let near = match one_each.is_empty() {
        true => Vec::new(), // without a path git would list everything
        false => history(&git, base, &Vec::from_iter(one_each))?,
    };
    // That answers for a commit of one file. For the others git says all that the commits found changed.
    let several = || asked.iter().map(|(_, _, paths)| paths).filter(|paths| paths.len() > 1);
    let first: BTreeSet<String> = several().filter_map(|paths| longest(paths)).collect();
    let all_paths = Vec::from_iter(several().flatten().cloned().collect::<BTreeSet<_>>());
    let fit: Vec<&str> = near
        .iter()
        .filter(|u| u.changes.iter().flatten().any(|(p, _)| first.contains(p)))
        .map(|u| u.id.as_str())
        .collect();
    let mut whole = Vec::new();
    // per-item: one call for AT_ONCE commits, so that its answer stays below the limit for one of git's
    for some in fit.chunks(AT_ONCE) {
        whole.extend(in_full(&git, some)?.iter().map(|u| u.only(&all_paths)));
    }
    for (d, own, paths) in &asked {
        let main = if paths.is_empty() { &whole } else { &near };
        for u in main.iter().filter(|u| u.covers(paths)).take(TRIES).map(|u| u.only(paths)) {
            if listed(d) || u.reversed(own) {
                ids.extend(u.changes.iter().flatten().flat_map(|(_, (old, new))| [old.clone(), new.clone()]));
            }
        }
    }
    ids.retain(|id| id.bytes().any(|b| b != b'0'));
    note(
        log,
        &format!(
            "undone: commits looked at: {}, git calls: {}, older file versions: {}, {:.1} s",
            branch.len(),
            git.starts(),
            ids.len(),
            started.elapsed().as_secs_f64()
        ),
    );
    Ok(ids)
}

#[cfg(test)]
#[path = "undone_tests.rs"]
mod tests;

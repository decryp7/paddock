//! The roadmap of this repository: where its folder is, what the machine knows about it, and the changes that other commands make by
//! themselves. The rules, the files and the page are the crate `devkit-roadmap`'s; this module only connects it.
//!
//! - **Place:** `git config devkit.roadmap <folder>` (each machine's own), else the folder `roadmap/` of the main checkout. Without
//!   either there is no roadmap, and every command works as if this module did not exist.
//! - **`worktree add`** starts the entry of the branch, and is refused before anything is made when the place in building is taken;
//!   a measurement branch (`measure/*`) never lands, so it takes no place and has no entry;
//!   **`worktree drop`** of a pushed branch hands it back; **`land`** takes the cleared commit from the entry and closes it.
//! - A roadmap that cannot be written never stops a worktree or a landing: it is said on standard error and the work goes on.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::git::Git;
use crate::git_ask::Ancestry;
use crate::worktree::REMOTE_MAIN;
use crate::worktree::git::{Repo, git_at};
use devkit_roadmap::{
    Entry, Error, Fields, Now, OPEN_FILE, Push, Refusal, Roadmap, Settings, Sight, StartAs, State, Store, Text, about_record, idle,
};
use paddock_cli::CliError;
use paddock_env::{There, there};
use std::path::{Path, PathBuf};

mod ci_sight;
mod machine;
pub use ci_sight::{CiSight, in_words};
pub use machine::{Cleared, Machine, Merges};

/// The git setting that names the folder.
pub const SETTING: &str = "devkit.roadmap";
/// The git setting that names folders with notes on this machine, one value for each.
pub const NOTES: &str = "devkit.notes";
/// The folder in the main checkout when the setting is not there.
pub const FOLDER: &str = "roadmap";

/// Where the folder is, and whether the machine's setting names it.
pub fn place(repo: &Repo) -> Result<(PathBuf, bool), CliError> {
    let set = folders(repo, SETTING).map_err(CliError::failure)?;
    // Of several values the last one counts, as git reads a setting.
    Ok(match set.last() {
        None => (repo.primary.join(FOLDER), false),
        Some(folder) => (repo.primary.join(folder), true),
    })
}

/// The folders that a git setting of this machine names: none when it is not set, which is another answer than one git cannot give.
fn folders(repo: &Repo, setting: &str) -> Result<Vec<PathBuf>, String> {
    let set = repo.git().settings(&["--type=path"], setting);
    let set = set.map_err(|e| format!("the git setting {setting} cannot be read: {e}"))?;
    Ok(set.lines().filter(|l| !l.trim().is_empty()).map(PathBuf::from).collect())
}

/// The store of the folder, made or not.
pub fn store(folder: &Path) -> Result<Store, CliError> {
    Store::open(folder, crate::git_env::git).map_err(told)
}

/// The roadmap of `repo`; `None` when it has none. A folder that the setting names must be there.
pub fn find(repo: &Repo) -> Result<Option<Store>, CliError> {
    let (folder, set) = place(repo)?;
    if !set {
        let open = folder.join(OPEN_FILE);
        match there(open.metadata()) {
            There::Yes(m) if m.is_file() => {}
            There::Yes(_) | There::No => return Ok(None),
            There::NotKnown(e) => {
                return Err(CliError::failure(format!(
                    "whether this repository has a roadmap is not known: {} cannot be looked at ({e}).",
                    open.display()
                ))
                .with_hint("Give this user the right to read it, then run the command again."));
            }
        }
    }
    store(&folder).map(Some)
}

/// The notes of the roadmap: beside its entries, in the folders its settings name and in those of this machine ([`NOTES`]). Second, what was
/// not read.
pub fn notes(repo: &Repo, store: &Store, settings: &Settings) -> (Vec<Text>, Vec<String>) {
    let (own, why) = match folders(repo, NOTES) {
        Ok(own) => (own, None),
        Err(why) => (Vec::new(), Some(why)),
    };
    let more: Vec<PathBuf> = settings.notes.iter().map(PathBuf::from).chain(own).collect();
    let (texts, mut unread) = store.notes(&more);
    unread.extend(why);
    (texts, unread)
}

/// The moment of this command.
pub fn now() -> Result<Now, CliError> {
    Now::read(&paddock_env::clock::SystemClock).map_err(CliError::failure)
}

/// An error of the store with its exit code: a refusal is 4, everything else a failure.
pub fn told(e: Error) -> CliError {
    match e {
        Error::Refused(r) => refused(r),
        Error::Failed(r) => CliError::failure(format!("{}.", r.why)).with_hint(r.next),
        other => CliError::failure(other.to_string()),
    }
}

/// A refusal of a change.
pub fn refused(r: Refusal) -> CliError {
    CliError::refused(format!("{}.", r.why)).with_hint(typed(&r.next))
}

/// A text of the crate with its commands as they are typed here, so that they can be copied. The crate does not know how its commands
/// are started.
pub fn typed(text: &str) -> String {
    text.replace("`roadmap ", "`./dev roadmap ").replace("`roadmap`", "`./dev roadmap`")
}

/// Pushes what the last changes left, and says in lines what a person must know after a write: a push that did not go through and
/// cleared work that lies still.
pub fn after_write(store: &Store, map: &Roadmap, sight: &dyn Sight) -> Vec<String> {
    let mut lines = Vec::new();
    let push = store.push();
    match push {
        Push::Behind(..) | Push::NotKnown(_) => lines.push(format!("::warning::roadmap: {}", push.text(store.folder()))),
        Push::Shared => lines.push(format!("roadmap: {}", push.text(store.folder()))),
        Push::Done | Push::NoServer => {}
    }
    let (found, unread) = idle(map, sight);
    lines.extend(found.iter().map(|w| format!("::warning::roadmap: {}", typed(&w.text))));
    lines.extend(unread.iter().map(|what| format!("::warning::roadmap: not measured: {what}")));
    lines
}

/// What is there about the decision records of entry `id`: other entries, the texts, and the branches nobody should overlook before work
/// on it starts.
pub fn records_of(map: &Roadmap, settings: &Settings, sight: &dyn Sight, id: u32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for record in map.get(id).map(|e| e.adr.as_slice()).unwrap_or_default() {
        // per-item: one log for each record the entry names, a handful at most
        match about_record(map, settings, sight, record) {
            Ok(about) => lines.extend(about.into_iter().filter(|l| !lines.contains(l)).collect::<Vec<_>>()),
            Err(why) => lines.push(format!("{}. {}", why.why, why.next)),
        }
    }
    lines
}

/// Tells a hand edit that is committed on the way.
pub fn tell(line: &str) {
    eprintln!("roadmap: {}", typed(line));
}

/// The line for work that goes on although the roadmap could not be written.
fn goes_on(what: &str, e: &CliError) -> String {
    format!("::warning::roadmap: {what} goes on, but the roadmap was not written: {}", e.text())
}

/// The entry a new worktree started, until the worktree is there.
pub struct Started {
    store: Store,
    before: Entry,
    lines: Vec<String>,
    after: (Roadmap, Settings),
}

/// How `worktree add` names its entry.
#[derive(Debug, Clone, Copy, Default)]
pub struct Named<'a> {
    /// The entry, when it was given.
    pub entry: Option<u32>,
    /// Why it may pass the limit.
    pub urgent: Option<&'a str>,
}

/// Starts the entry of `branch` before its worktree is made: the entry given, the one that names the branch, or a new one. `None` when
/// there is no roadmap or it cannot be written (that is said, and the worktree is made all the same), and for a measurement branch: it never
/// lands, so it takes no place and has no entry (roadmap 1827).
///
/// # Errors
///
/// The start is refused: nothing was made and nothing was written.
pub fn before_add(repo: &Repo, branch: &str, owner: &str, named: Named<'_>, now: &Now) -> Result<Option<Started>, CliError> {
    if crate::trailers::is_measurement(branch) {
        if named.entry.is_some() || named.urgent.is_some() {
            return Err(CliError::usage(format!(
                "{branch} is a measurement branch: it takes no place in building and has no entry."
            ))
            .with_hint("Leave out `--entry` and `--urgent`. Work that is to land gets a branch of another name."));
        }
        return Ok(None);
    }
    let store = match find(repo) {
        Ok(Some(store)) => store,
        Ok(None) if named.entry.is_some() || named.urgent.is_some() => {
            return Err(
                CliError::usage("This repository has no roadmap, so there is no entry to start.").with_hint(format!(
                    "Make one with `./dev roadmap init`, or set `git config {SETTING} <folder>`."
                )),
            );
        }
        Ok(None) => return Ok(None),
        Err(e) => {
            eprintln!("{}", goes_on("the worktree", &e));
            return Ok(None);
        }
    };
    let mut before = None;
    let start = |map: &mut Roadmap, settings: &Settings, before: &mut Option<Entry>| -> Result<Vec<String>, Refusal> {
        let id = match named.entry {
            Some(id) => id,
            None => match map.by_branch(branch).map_err(|several| Refusal {
                next: format!("Name the one you mean with `--entry <number>`. {}", several.next),
                ..several
            })? {
                Some(id) => id,
                None => {
                    let fields = Fields {
                        title: Some(branch.to_string()),
                        branch: Some(vec![branch.to_string()]),
                        source: Some("worktree add".into()),
                        ..Fields::default()
                    };
                    let id = map.add(fields, State::Next, now)?;
                    // Made by this start alone: without its worktree nobody wants it.
                    *before = map.get(id).cloned().map(|e| Entry {
                        state: State::Dropped,
                        ..e
                    });
                    id
                }
            },
        };
        if before.is_none() {
            *before = map.get(id).cloned();
        }
        let how = StartAs {
            branch: Some(branch.to_string()),
            owner: Some(owner.to_string()),
            urgent: named.urgent.map(String::from),
        };
        Ok(vec![map.start(id, how, &settings.limits, now)?])
    };
    let written = store.write(&format!("start {branch}"), now, &mut tell, |map, settings| {
        start(map, settings, &mut before)
    });
    match written {
        Ok(w) => Ok(before.map(|before| Started {
            store,
            before,
            lines: w.said,
            after: (w.snapshot.roadmap, w.snapshot.settings),
        })),
        Err(Error::Refused(r)) => Err(refused(r)),
        Err(other) => {
            // The limit holds by the last good version even when nothing can be written. Nothing else it says may refuse: the entry
            // that is meant can be part of the edit that is broken.
            match store.read() {
                Ok(last)
                    if named.urgent.is_none() && !named.entry.is_some_and(|id| last.roadmap.get(id).is_some_and(|e| e.state.active())) =>
                {
                    last.roadmap.may_build(branch, &last.settings.limits).map_err(refused)?;
                }
                Ok(_) => {}
                Err(e) => eprintln!(
                    "::warning::roadmap: whether the place in building is free is not known: {}",
                    told(e).text()
                ),
            }
            eprintln!("{}", goes_on("the worktree", &told(other)));
            Ok(None)
        }
    }
}

impl Started {
    /// The worktree is there: what to print beside it.
    pub fn made(self, sight: &dyn Sight) -> Vec<String> {
        let mut lines: Vec<String> = self.lines.iter().map(|l| format!("roadmap: {}", typed(l))).collect();
        lines.extend(records_of(&self.after.0, &self.after.1, sight, self.before.id));
        lines.extend(after_write(&self.store, &self.after.0, sight));
        lines
    }

    /// The worktree was not made: the entry goes back to where it was.
    pub fn failed(self, now: &Now) {
        let before = self.before;
        let back = self.store.write(&format!("put back {}", before.id), now, &mut tell, |map, _| {
            Ok(vec![map.put_back(before)])
        });
        match back {
            Ok(w) => {
                w.said.iter().for_each(|l| tell(l));
                // A push that fails is said by the next command; this one ends with its own error.
                self.store.push();
            }
            Err(e) => eprintln!("::warning::roadmap: the entry could not be put back: {e}"),
        }
    }
}

/// The work a worktree holds, read before it is dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    branch: String,
    head: String,
}

/// The branch and commit of the worktree at `path`; `None` for a review copy without a branch. When git can't say it, a warning does: the
/// entry of that branch then stays where it is.
pub fn held_by(path: &Path) -> Option<Held> {
    let text = match git_at(path).text(&["rev-parse", "HEAD", "--abbrev-ref", "HEAD"]) {
        Ok(text) => text,
        Err(e) => {
            eprintln!(
                "::warning::roadmap: which branch {} holds is not known, so no entry is handed back for it: {e}",
                path.display()
            );
            return None;
        }
    };
    let mut lines = text.lines();
    let (head, branch) = (lines.next()?.to_string(), lines.next()?.to_string());
    (branch != "HEAD").then_some(Held { branch, head })
}

/// Hands the entry of a dropped worktree back when its branch is on the server and not on main. The lines say what happened.
pub fn after_drop(repo: &Repo, held: &Held, now: &Now, sight: &dyn Sight) -> Vec<String> {
    let store = match find(repo) {
        Ok(Some(store)) => store,
        Ok(None) => return Vec::new(),
        Err(e) => return vec![goes_on("the drop", &e)],
    };
    let entry = match store
        .read()
        .map_err(told)
        .and_then(|s| s.roadmap.by_branch(&held.branch).map_err(refused))
    {
        Ok(Some(id)) => id,
        Ok(None) => return Vec::new(),
        Err(e) => return vec![goes_on("the drop", &e)],
    };
    let git = repo.git();
    let free = format!("`./dev roadmap edit {entry} --state next`");
    let on_server = in_branch(&git, held, &format!("origin/{}", held.branch));
    let (on_server, on_main) = match on_server.and_then(|there| Ok((there, in_branch(&git, held, REMOTE_MAIN)?))) {
        Ok(seen) => seen,
        Err(why) => return vec![goes_on("the drop", &CliError::failure(why))],
    };
    match (on_server, on_main) {
        (true, false) => {}
        (_, true) => {
            return vec![format!(
                "roadmap: {entry} stays where it is: {} has nothing that is not on main. If it is finished: `./dev roadmap done {entry} \
                 --evidence <proof>`; if nobody goes on with it: {free}",
                held.branch
            )];
        }
        (false, _) => {
            return vec![format!(
                "roadmap: {entry} stays where it is: {} is not on the server. After its push: `./dev roadmap hand-back {entry}`; if nobody goes \
                 on with it: {free}",
                held.branch
            )];
        }
    }
    let written = store.write(&format!("hand back {entry}"), now, &mut tell, |map, settings| {
        // Work that was put aside meanwhile stays aside.
        if map.get(entry).is_some_and(|e| !e.state.active()) {
            return Ok(Vec::new());
        }
        Ok(vec![map.hand_back(entry, &settings.limits, now)?])
    });
    match written {
        Ok(w) => {
            let mut lines: Vec<String> = w.said.iter().map(|l| format!("roadmap: {}", typed(l))).collect();
            lines.extend(after_write(&store, &w.snapshot.roadmap, sight));
            lines
        }
        Err(e) => vec![goes_on("the drop", &told(e))],
    }
}

/// Whether the branch `of` is there and holds the work.
fn in_branch(git: &Git<'_>, held: &Held, of: &str) -> Result<bool, String> {
    Ok(git.is_ancestor(&held.head, of)? == Ancestry::Yes)
}

/// The command that clears `entry`, with the ones that must come before it.
fn clearing(entry: &Entry, head: Option<&str>) -> String {
    let id = entry.id;
    let mut steps = Vec::new();
    if !entry.state.active() {
        steps.push(format!("./dev roadmap start {id}"));
    }
    if !matches!(entry.state, State::Review | State::Landing) && !entry.ready {
        steps.push(format!("./dev roadmap hand-back {id}"));
    }
    steps.push(format!(
        "./dev roadmap cleared {id} --head {} --review <file>",
        head.unwrap_or("<commit>")
    ));
    steps.join(" && ")
}

/// The commit `branch` lands at, by its entry: the one a review cleared. `given` is a commit named by hand (`BRANCH@SHA`). The text is
/// a line for a branch that lands as it did before there was a roadmap.
///
/// # Errors
///
/// The entry is not cleared, or cleared at another commit than the one named.
pub fn cleared_head(map: &Roadmap, branch: &str, given: Option<&str>) -> Result<(Option<String>, Option<String>), Refusal> {
    let Some(entry) = map.by_branch(branch)?.and_then(|id| map.get(id)) else {
        return Ok((
            given.map(String::from),
            Some(format!("{branch} has no entry in the roadmap: it lands as named")),
        ));
    };
    let Some(cleared) = &entry.cleared else {
        let waits = if entry.ready { " and waits for the review place" } else { "" };
        return Err(Refusal {
            why: format!(
                "{branch} belongs to entry {}, which is in {}{waits} and not cleared; nothing was started",
                entry.id,
                entry.state.word()
            ),
            next: format!("After its review: `{}`.", clearing(entry, given)),
        });
    };
    match given {
        Some(given) if !cleared.head.starts_with(given) && !given.starts_with(&cleared.head) => Err(Refusal {
            why: format!(
                "{branch}@{given} is not the commit that was cleared: entry {} says {}",
                entry.id, cleared.head
            ),
            next: format!(
                "Nothing was started. Leave the commit out, or after a review of the new one: `{}`.",
                clearing(entry, Some(given))
            ),
        }),
        _ => Ok((Some(cleared.head.clone()), None)),
    }
}

#[cfg(test)]
mod tests {
    /// "Nothing lies still" and "it could not be looked at" are two answers.
    #[test]
    fn what_could_not_be_looked_at_is_said_after_a_write() {
        let d = tempfile::tempdir().unwrap();
        let out = crate::git_env::git().args(["init", "-q"]).current_dir(d.path()).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let store = super::store(d.path()).unwrap();
        let lines = |state: &str, more: &str| {
            let text = format!("format = 1\n\n[[entry]]\nid = 1\ntitle = \"t\"\nstate = \"{state}\"\nadded = 2026-03-02\n{more}");
            let open = devkit_roadmap::parse("roadmap.toml", &text).unwrap();
            let map = super::Roadmap::new(open.into_iter().map(|(_, e)| e).collect(), Vec::new());
            super::after_write(&store, &map, &devkit_roadmap::Blind)
        };
        let not_measured = |lines: &[String]| lines.iter().filter(|l| l.contains("not measured")).count();
        assert_eq!(not_measured(&lines("next", "")), 0, "the control: nothing to look at");
        let cleared = "branch = [\"w1\"]\ncleared = { head = \"0123456789\", review = \"r.md\", at = 2026-03-02 }\n";
        let said = lines("landing", cleared);
        assert_eq!(not_measured(&said), 2, "the landing and the branch: {said:?}");
    }

    /// `worktree add` and `drop` say nothing of a branch that waits at the commit that was cleared, and name one that has moved.
    #[test]
    fn a_branch_at_its_cleared_commit_is_nothing_to_say_after_a_write() {
        fn git(at: &std::path::Path, args: &[&str]) -> String {
            let out = crate::git_env::git().args(args).current_dir(at).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        }
        use paddock_testkit::git_fixture;
        // `refs/test/later` holds one commit more than the cleared one.
        let built = git_fixture::template("roadmap-cleared-branch", include_str!("mod.rs"), |b, _| {
            let commit = |message: &str| {
                let me = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
                git(b, &[&me[..], &["commit", "-q", "--allow-empty", "-m", message]].concat());
            };
            git(b, &["init", "-q"]);
            git_fixture::lf_only(b);
            commit("cleared");
            for branch in ["refs/remotes/origin/main", "refs/remotes/origin/w1"] {
                git(b, &["update-ref", branch, "HEAD"]);
            }
            commit("one more");
            git(b, &["update-ref", "refs/test/later", "HEAD"]);
            git(b, &["reset", "-q", "--hard", "HEAD^"]);
        });
        let d = tempfile::tempdir().unwrap();
        git_fixture::copy_tree(&built, d.path());
        let head = git(d.path(), &["rev-parse", "HEAD"]);
        let store = super::store(d.path()).unwrap();
        let text = format!(
            "format = 1\n\n[[entry]]\nid = 1\ntitle = \"t\"\nstate = \"landing\"\nadded = 2026-03-02\nbranch = [\"w1\"]\n\
             cleared = {{ head = \"{head}\", review = \"r.md\", at = 2026-03-02 }}\n"
        );
        let open = devkit_roadmap::parse("roadmap.toml", &text).unwrap();
        let map = super::Roadmap::new(open.into_iter().map(|(_, e)| e).collect(), Vec::new());
        let said = || {
            let machine = super::Machine::new(super::Repo::discover(d.path()).unwrap(), |_, _| Ok(false));
            super::after_write(&store, &map, &machine)
        };
        let still = said();
        assert!(still.iter().all(|l| !l.contains("not measured")), "{still:?}");
        git(d.path(), &["update-ref", "refs/remotes/origin/w1", "refs/test/later"]);
        let moved = said();
        assert_ne!(moved, still, "the control");
    }

    /// A roadmap that cannot be looked at (a link to itself, for root too) is not "none": a worktree would start without its entry.
    #[cfg(unix)]
    #[test]
    fn a_roadmap_that_cannot_be_looked_at_is_not_none() {
        let d = tempfile::tempdir().unwrap();
        let out = crate::git_env::git().args(["init", "-q"]).current_dir(d.path()).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let repo = super::Repo::discover(d.path()).unwrap();
        assert!(super::find(&repo).unwrap().is_none(), "the control");
        let open = d.path().join(super::FOLDER).join(super::OPEN_FILE);
        std::fs::create_dir_all(open.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&open, &open).unwrap();
        let Err(why) = super::find(&repo) else {
            panic!("it was taken for none")
        };
        assert!(
            why.message.contains("whether this repository has a roadmap is not known"),
            "{}",
            why.message
        );
    }
}

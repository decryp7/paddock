// ci-runs-reader: `./dev next` reads the runs of a few branches through the one Gitea reader; no pass/fail verdict on a commit
//! What `./dev next` sees: the facts of [`devkit_next`], each from the place that owns it. It changes nothing in the roadmap, on
//! the server or in a branch; the landing's judgement of a cleared commit may try a merge, which leaves loose objects in git's folder.
//!
//! What git or the server says never stands in a fact. The fact has a reason of our own, and the foreign words are kept, masked, for
//! somebody who asks for them ([`Place::words`]).

#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::ci_runs::client::{Client, RunInfo, encode_path};
use crate::ci_runs::dispatch_guards::passed_over;
use crate::ci_runs::first_red;
use crate::ci_runs::nightly_hold::{Change, Hold, Nightly as Night, Unread};
use crate::http::Http;
use crate::land::records;
use crate::land_hold::{self, Landing as Lock};
use crate::runs::watch::{Here, Watcher};
use crate::shown::safe;
use crate::worktree::git::{Folder, Repo, WorktreeInfo, canonical, git_at, worktrees};
use crate::worktree::overlap::status_paths;
use devkit_next::{AfterLanding, CiServer, Eyes, Fact, Landing, Nightly, RedRun, Run, Steps, Without};
use devkit_roadmap::Sight;
use paddock_env::{There, there};
use paddock_run::mask::Secrets;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// `name:branch` in the roadmap is a branch of another repository.
const ELSEWHERE: &str = "its branch is in another repository";
const UNREAD: &str = "the commands that run here can't all be read";
/// A machine that records no commands knows only that one runs.
const NO_FOLDER: &str = "a command runs and this computer doesn't record where (`record = true` in the config.toml of `run` changes that)";

const NO_STEP: &str = "its landing stopped at a step that the older record doesn't name; land it again, or read why it stopped";

/// How long all questions to the server may take together: a person waits for the page, which then names what was not read.
pub const TIME: Duration = Duration::from_secs(20);

/// Where the facts are.
pub struct Place<'a> {
    /// The repository.
    pub repo: Repo,
    /// The landing's own judgement of a cleared commit.
    pub sight: &'a dyn Sight,
    /// The folder of the logs of running commands.
    pub runs: PathBuf,
    /// The CI server.
    pub server: Server<'a>,
    /// What the project says it doesn't have.
    pub without: Without,
    /// What must not stand in a text.
    pub secrets: Secrets,
    /// How many helpers work in the session; only its own watcher knows.
    pub helpers: Fact<usize>,
    /// What was looked at once already.
    pub seen: Seen,
}

/// The helpers, for whoever isn't the watcher.
pub const UNSEEN: Fact<usize> = Fact::NotKnown("the helpers of a session can't be seen from here (whoever leads the session knows)");

/// The CI server.
pub struct Server<'a> {
    /// Its address.
    pub address: String,
    /// The repository on it, `owner/name`.
    pub repo: String,
    /// The token, or why there is none.
    pub token: Result<String, String>,
    /// The connection.
    pub http: RefCell<Box<dyn Http + 'a>>,
    /// What asks its health page, which wants no token.
    pub reach: RefCell<Box<dyn crate::health::Reacher + 'a>>,
}

/// What is read once for all entries, and the foreign words. It holds for one look: whoever looks again makes a new one, else he sees the
/// first look for ever.
#[derive(Default)]
pub struct Seen {
    commands: OnceCell<Result<Here, String>>,
    checkouts: OnceCell<Result<Vec<WorktreeInfo>, String>>,
    night: OnceCell<Result<Option<Night>, Unread>>,
    /// By branch.
    runs: RefCell<BTreeMap<String, Result<Vec<RunInfo>, String>>>,
    words: RefCell<Vec<String>>,
}

impl Place<'_> {
    /// What git, the server or this machine said where a fact is not known: foreign text, masked and each on one line.
    pub fn words(&self) -> Vec<String> {
        self.seen.words.borrow().clone()
    }

    /// Our own reason for the fact; what was said is kept.
    pub fn lost<T>(&self, reason: &'static str, said: &str) -> Fact<T> {
        let line = format!("{reason}: {}", safe(&self.secrets, said));
        let mut words = self.seen.words.borrow_mut();
        if !words.contains(&line) {
            words.push(line);
        }
        Fact::NotKnown(reason)
    }

    /// The newest runs of `branch`.
    fn runs_of(&self, branch: &str) -> Result<Vec<RunInfo>, String> {
        if let Some(known) = self.seen.runs.borrow().get(branch) {
            return known.clone();
        }
        let runs = self.ask_runs(branch);
        self.seen.runs.borrow_mut().insert(branch.into(), runs.clone());
        runs
    }

    /// The newest commit of `branch` that was pushed; `None`: never pushed, so the server has run nothing of it.
    fn pushed(&self, branch: &str) -> Fact<Option<String>> {
        if self.without.server {
            return Fact::HasNone;
        }
        if elsewhere(branch) {
            return Fact::NotKnown(ELSEWHERE);
        }
        match self.repo.git().commit_id(&format!("refs/remotes/origin/{branch}")) {
            Ok(head) => Fact::Is(head),
            Err(why) => self.lost("git can't say where the branch is", &why),
        }
    }

    fn no_runs<T>(&self, why: &str) -> Fact<T> {
        let reason = match self.server.token.is_ok() {
            true => "the server's list of runs can't be used",
            false => "GITEA_TOKEN is not set",
        };
        self.lost(reason, why)
    }

    /// Whether a job of the stopped `run` had shown a real red.
    fn red_before_its_stop(&self, run: &RunInfo) -> Result<bool, String> {
        let token = self.server.token.as_ref().map_err(String::clone)?;
        let mut http = self.server.http.borrow_mut();
        let mut client = Client::new(&mut **http, &self.server.address, &self.server.repo, token);
        Ok(first_red::shown(&mut client, run)?.red.is_some())
    }

    fn ask_runs(&self, branch: &str) -> Result<Vec<RunInfo>, String> {
        let token = self.server.token.as_ref().map_err(String::clone)?;
        let mut http = self.server.http.borrow_mut();
        let mut client = Client::new(&mut **http, &self.server.address, &self.server.repo, token);
        let page = client.runs_page_where(1, &format!("branch={}", encode_path(branch)))?;
        if let Some(other) = page.runs.iter().find(|r| r.head_branch != branch) {
            return Err(format!(
                "asked for the runs of {branch}, it gave run {} of another branch",
                other.id
            ));
        }
        Ok(page.runs)
    }

    /// Where `branch` is checked out; `None`: nowhere.
    fn checkout(&self, branch: &str) -> Fact<Option<PathBuf>> {
        if elsewhere(branch) {
            return Fact::NotKnown(ELSEWHERE);
        }
        let checkouts = self.seen.checkouts.get_or_init(|| worktrees(&self.repo).map_err(|e| e.to_string()));
        let checkouts = match checkouts {
            Ok(all) => all,
            Err(why) => return self.lost("git can't say where the branch is checked out", why),
        };
        match checkouts.iter().find(|w| w.branch.as_deref() == Some(branch)) {
            Some(w) => match &w.folder {
                Folder::There => Fact::Is(Some(canonical(Path::new(&w.path)))),
                Folder::Gone | Folder::NoGit => Fact::Is(None),
                Folder::NotKnown(why) => self.lost("the checkout of the branch can't be looked at", why),
            },
            None => Fact::Is(None),
        }
    }
}

impl Place<'_> {
    /// Whether the newest night holds `change`; `None`: any landing, whatever it changes. The server is asked once.
    fn held_by_the_night(&self, change: Option<&Change<'_>>) -> Fact<Nightly> {
        let night = self.seen.night.get_or_init(|| {
            let mut http = self.server.http.borrow_mut();
            let token = self.server.token.clone();
            crate::ci_runs::night_for_hold(&mut **http, &self.server.address, &self.server.repo, token, &self.repo.primary)
        });
        match nightly_of(crate::ci_runs::nightly_hold_of(night.clone(), &self.repo.primary, change)) {
            Ok(nightly) => Fact::Is(nightly),
            Err(why) => self.lost("the newest nightly can't be judged", &why),
        }
    }
}

impl Eyes for Place<'_> {
    fn landing(&self) -> Fact<Landing> {
        if self.without.landing {
            return Fact::HasNone;
        }
        match land_hold::probe(&self.repo.primary) {
            Lock::None => Fact::Is(Landing::None),
            Lock::Running(_) => Fact::Is(Landing::Runs(land_hold::branches(&self.repo.primary))),
            Lock::Unreadable(why) => self.lost("the lock of the landings can't be read", &why),
        }
    }

    fn nightly(&self) -> Fact<Nightly> {
        if self.without.nightly {
            return Fact::HasNone;
        }
        self.held_by_the_night(None)
    }

    fn night(&self, commit: &str) -> Fact<Nightly> {
        if self.without.nightly {
            return Fact::HasNone;
        }
        self.held_by_the_night(Some(&Change {
            main: "origin/main",
            head: if commit.is_empty() { commit } else { "origin/main" },
        }))
    }

    fn after_landing(&self) -> Fact<AfterLanding> {
        if self.without.nightly {
            return Fact::HasNone;
        }
        let mut http = self.server.http.borrow_mut();
        let token = self.server.token.clone();
        match crate::ci_runs::after_landing_through(&mut **http, &self.server.address, &self.server.repo, token, &self.repo.primary) {
            Ok(None) => Fact::Is(AfterLanding::Clear),
            Ok(Some((run, jobs))) => Fact::Is(AfterLanding::Red { run, jobs }),
            Err(why) => self.lost("the newest run after a landing can't be judged", &why),
        }
    }

    fn server(&self) -> Fact<CiServer> {
        if self.without.server {
            return Fact::HasNone;
        }
        let health = self
            .server
            .reach
            .borrow_mut()
            .healthz(&crate::health::healthz_url(&self.server.address));
        let ask = || {
            // An ill server needs no token to say so.
            let token = self.server.token.as_deref().or_else(|why| match health {
                // says-none: a stand-in for the token; nobody reads it.
                crate::health::Healthz::Fails(_) => Ok("none"),
                _ => Err(why.to_string()),
            })?;
            let mut http = self.server.http.borrow_mut();
            let mut client = Client::new(&mut **http, &self.server.address, &self.server.repo, token);
            crate::ci_runs::forgotten::server(&mut client, &health, crate::ci_runs::forgotten::now())
        };
        match ask() {
            Ok(server) => Fact::Is(server),
            Err(why) => self.lost("how the CI server is can't be read", &why),
        }
    }

    fn holds(&self, branch: &str, commit: &str) -> Fact<bool> {
        if elsewhere(branch) {
            return Fact::NotKnown(ELSEWHERE);
        }
        match self.sight.holds(branch, commit) {
            Ok(holds) => Fact::Is(holds),
            Err(why) => self.lost("the branch can't be compared with the cleared commit", &why),
        }
    }

    fn stopped(&self, branch: &str, since: i64) -> Fact<Option<i64>> {
        if self.without.landing {
            return Fact::HasNone;
        }
        let reason = "the record of the landings can't be read";
        let ends = match records::ended(&records::file_of(&self.repo.primary)) {
            Ok(ends) => ends,
            Err(why) => return self.lost(reason, &why),
        };
        match ends.last_of(branch, since) {
            Err(why) => self.lost(reason, why),
            Ok(None) => Fact::Is(None),
            Ok(Some(end)) => match end.outcome.as_str() {
                "landed" => Fact::Is(None),
                // Records of before 29 December 2026 have no step: it may have been the red nightly only.
                "stopped" if end.step.is_none() => Fact::NotKnown(NO_STEP),
                "stopped" | "skipped" => Fact::Is(Some(end.ended)),
                other => self.lost(reason, &format!("a landing that ended as {other}")),
            },
        }
    }

    fn red(&self, branch: &str) -> Fact<Option<RedRun>> {
        let head = match self.pushed(branch) {
            Fact::Is(Some(head)) => head,
            Fact::Is(None) => return Fact::Is(None),
            Fact::NotKnown(why) => return Fact::NotKnown(why),
            Fact::HasNone => return Fact::HasNone,
        };
        match self
            .runs_of(branch)
            .and_then(|runs| red_at(&runs, &head, &mut |run| self.red_before_its_stop(run)))
        {
            Ok(red) => Fact::Is(red),
            Err(why) => self.no_runs(&why),
        }
    }

    fn command(&self, branch: &str) -> Fact<bool> {
        let root = match self.checkout(branch) {
            Fact::Is(Some(root)) => root,
            Fact::Is(None) => return Fact::Is(false),
            Fact::NotKnown(why) => return Fact::NotKnown(why),
            Fact::HasNone => return Fact::HasNone,
        };
        match crate::wait_lock::waits_in(&crate::wait_lock::dir_for(&self.repo.common_dir), &root) {
            Ok(true) => return Fact::Is(true),
            Ok(false) => {}
            Err(why) => return self.lost("the lock of the waits can't be read", &why.to_string()),
        }
        let commands = self.seen.commands.get_or_init(|| Watcher::default().look(&self.runs));
        match commands {
            Err(why) => self.lost(UNREAD, why),
            Ok(here) => match runs_in(here, &root) {
                Ok(runs) => Fact::Is(runs),
                Err((reason, why)) => self.lost(reason, &why),
            },
        }
    }

    fn changed(&self, branch: &str) -> Fact<Option<i64>> {
        match self.checkout(branch) {
            Fact::Is(Some(root)) => match newest_change(&root) {
                Ok(at) => Fact::Is(Some(at)),
                Err(why) => self.lost("the changes in its checkout can't be read", &why),
            },
            Fact::Is(None) => Fact::Is(None),
            Fact::NotKnown(why) => Fact::NotKnown(why),
            Fact::HasNone => Fact::HasNone,
        }
    }

    fn runs(&self, branch: &str) -> Fact<Vec<Run>> {
        match self.pushed(branch) {
            Fact::Is(Some(_)) => {}
            Fact::Is(None) => return Fact::Is(vec![]),
            Fact::NotKnown(why) => return Fact::NotKnown(why),
            Fact::HasNone => return Fact::HasNone,
        }
        match self.runs_of(branch).and_then(|runs| times(&runs)) {
            Ok(runs) => Fact::Is(runs),
            Err(why) => self.no_runs(&why),
        }
    }

    fn helpers(&self) -> Fact<usize> {
        self.helpers.clone()
    }
}

/// When the newest commit was made or a changed file written in the checkout at `root`, whichever is later, in seconds.
fn newest_change(root: &Path) -> Result<i64, String> {
    let git = git_at(root);
    let ask = |args: &[&str]| git.text(args).map_err(|e| e.to_string());
    let commit = ask(&["log", "-1", "--format=%ct"])?;
    // says-none: the reason why it is not known.
    let commit = commit.trim().parse().map_err(|_| "git log gave no time".to_string())?;
    let changed = ask(&["status", "--porcelain", "-z", "--untracked-files=all"])?;
    let written = status_paths(&changed).map(|path| std::fs::symlink_metadata(root.join(path)).and_then(|m| m.modified()));
    newest_of(commit, written)
}

fn newest_of(commit: i64, written: impl Iterator<Item = std::io::Result<SystemTime>>) -> Result<i64, String> {
    let mut newest = commit;
    for at in written {
        let at = match there(at) {
            There::Yes(at) => at,
            // Deleted: nothing is left that says when.
            There::No => continue,
            There::NotKnown(e) => return Err(format!("a changed file can't be looked at: {e}")),
        };
        let secs = at.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        newest = newest.max(i64::try_from(secs).unwrap_or(i64::MAX));
    }
    Ok(newest)
}

/// The landing's answer about the nightly; an error when it had none.
fn nightly_of(hold: Hold) -> Result<Nightly, String> {
    match hold {
        Hold::Clear(_) => Ok(Nightly::Clear),
        Hold::Held { run, jobs, .. } => Ok(Nightly::Holds { run, jobs: jobs.len() }),
        Hold::NotMeasured(why) => Err(why),
    }
}

/// Git allows no colon in the name of a branch.
fn elsewhere(branch: &str) -> bool {
    branch.contains(':')
}

/// Whether one of the commands runs in the folder `root`; an error, with our reason first, when none is seen there and one may be missing.
fn runs_in(here: &Here, root: &Path) -> Result<bool, (&'static str, String)> {
    let mut unread = here.unread.first().map(|why| (UNREAD, why.clone()));
    for command in &here.commands {
        match &command.facts.folder {
            Some(folder) if canonical(Path::new(folder)).starts_with(root) => return Ok(true),
            Some(_) => {}
            None => unread = unread.or_else(|| Some((NO_FOLDER, command.log.display().to_string()))),
        }
    }
    unread.map_or(Ok(false), Err)
}

/// The oldest red run at the commit `head` that is the newest of its workflow. A newer run that goes on, or one of another commit, says that
/// the red one is not the last word. A skipped run says nothing, and neither does a cancelled one unless `shown` finds a real red in it.
fn red_at(runs: &[RunInfo], head: &str, shown: &mut dyn FnMut(&RunInfo) -> Result<bool, String>) -> Result<Option<RedRun>, String> {
    let mut stopped = BTreeSet::new();
    // Only a stopped run that is newer than each run with a word of its own can change the answer.
    for run in runs.iter().filter(|r| r.conclusion == "cancelled" && r.head_sha == head) {
        let later = |o: &RunInfo| o.workflow() == run.workflow() && o.id > run.id;
        if !runs.iter().any(|o| later(o) && !passed_over(&o.conclusion)) && shown(run)? {
            stopped.insert(run.id);
        }
    }
    let runs = || runs.iter().filter(|r| !passed_over(&r.conclusion) || stopped.contains(&r.id));
    let newest = |r: &&RunInfo| !runs().any(|o| o.workflow() == r.workflow() && o.id > r.id);
    let mut red: Option<RedRun> = None;
    for run in runs().filter(newest).filter(|r| r.finished() && r.head_sha == head) {
        match run.conclusion.as_str() {
            "failure" | "timed_out" | "cancelled" => {}
            "success" | "neutral" => continue,
            other => return Err(format!("run {} ended as {other:?}", run.id)),
        }
        if red.as_ref().is_none_or(|r| run.id < r.run) {
            // A time that is none leaves the age out of the line; the finding stands without it.
            let since = crate::rfc3339::parse_ms(&run.created_at).map(|ms| (ms / 1000.0) as i64);
            red = Some(RedRun { run: run.id, since });
        }
    }
    Ok(red)
}

/// When each of `runs` was made and ended. A cancelled one counts too: somebody cancelled it.
fn times(runs: &[RunInfo]) -> Result<Vec<Run>, String> {
    let of = |run: &RunInfo| {
        let secs = |text: &str, what: &str| {
            let ms = crate::rfc3339::parse_ms(text).ok_or_else(|| format!("run {} {what} without a time", run.id))?;
            Ok::<_, String>((ms / 1000.0) as i64)
        };
        let made = secs(&run.created_at, "was made")?;
        // Gitea gives one that hasn't ended the year 1970.
        let ended = run.finished().then(|| secs(&run.completed_at, "ended")).transpose()?;
        Ok(Run { made, ended })
    };
    runs.iter().map(of).collect()
}

/// The commands of this tool.
pub struct Commands;

impl Steps for Commands {
    fn land(&self, branch: &str, commit: &str) -> Option<String> {
        let plain = commit.bytes().all(|b| b.is_ascii_hexdigit()) && crate::ci_runs::trial::valid_branch(branch);
        plain.then(|| format!("./dev land {branch}@{commit}"))
    }
    fn clear(&self, entry: u32) -> String {
        format!("./dev roadmap cleared {entry} --head <commit> --review <file>")
    }
    fn show(&self, entry: u32) -> String {
        format!("./dev roadmap show {entry}")
    }
    fn why_red(&self, run: u64) -> String {
        format!("./dev ci triage {run}")
    }
    fn nightly(&self) -> String {
        "./dev ci fix-items --nightly names the jobs; record each pushed fix with ./dev ci nightly-ack".into()
    }
    fn after_landing(&self, run: u64) -> String {
        format!("./dev ci fix-items --nightly --run {run} names the jobs; record each pushed fix with ./dev ci nightly-ack --run {run}")
    }
    fn ill(&self) -> String {
        // says-none: what the tool does then, not what was found.
        "ask the user to repair that program first (`cache` is Redis on the NAS) and not to restart Gitea before, because it would not come up; no run is started until its health page says `pass`".into()
    }
    fn forgotten(&self, run: u64, works: bool) -> String {
        if works {
            format!("./dev ci cancel {run} --force, then start it again")
        } else {
            "start one small run, ./dev ci run-test on Linux; if it stands still too, tell the user: save Gitea's log, then restart Gitea"
                .into()
        }
    }
    fn overview(&self) -> String {
        "./dev roadmap".into()
    }
    fn again(&self) -> String {
        "./dev next --why".into()
    }
    fn woken(&self) -> String {
        "Run `./dev next` and go on as \"When the devkit wakes you\" in AGENTS.md says.".into()
    }
}

pub mod claude;
pub mod folder;
pub mod look;
pub mod session;
pub mod status;
pub mod switch;
#[cfg(test)]
mod tests;
pub mod watch;

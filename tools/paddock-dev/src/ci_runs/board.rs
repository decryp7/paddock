//! The board of the roadmap for a browser that is not on this machine: what is on it, the search for secrets before it, and the one way out.
//!
//! The entries are private. So the page is sent only to a run of a private repository, asked of the server just before ([`send`]), and it holds no
//! text of the roadmap that was not searched ([`Texts::cleared`]); the project's records are its own. Each text goes through the mask as well: that one knows the values of this process.

use super::client::Client;
use crate::ci_runs::main_state::{Judged, address, main_state};
use crate::http::Http;
use crate::roadmap::{self as own, CiSight, in_words};
use crate::secrets::{Found, in_texts};
use crate::wait::http_status;
use crate::worktree::git::git_at;
use devkit_roadmap::{
    Beside, Board, Change, DONE_FILE, Filter, Links, LongNotes, MERGES_FILE, Mask, Merge, NOTES_FOLDER, Now, OPEN_FILE, Repository,
    Roadmap, SETTINGS_FILE, Seen, Settings, Shelf, Store, Text, board,
};
use paddock_cli::{CliError, Exit};
use paddock_run::mask::Secrets;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

/// The page's file.
pub const PAGE: &str = "roadmap-board.html";
/// The commits of the roadmap that the page counts landing times from.
const SINCE: &str = "--since=60.days";
/// The name of the commits' first lines in the search.
const SUBJECTS: &str = "the first lines of the commits";

/// A server whose refusals a person can read. Reasons go onto the page as they are, and curl's own hold addresses and raw answers.
pub struct Readable<'a>(pub &'a mut dyn Http);

impl Readable<'_> {
    fn told<T>(said: Result<T, String>) -> Result<T, String> {
        said.map_err(|raw| match http_status(&raw) {
            // The readers know this answer by its number, and take it for "there is none".
            Some(404) => "the server has nothing there (HTTP 404)".into(),
            Some(401 | 403) => in_words("the server does not let this job read it", raw),
            Some(status) => in_words(&format!("the server answered with the error {status}"), raw),
            None => in_words("the server gave no answer that can be read", raw),
        })
    }
}

impl Http for Readable<'_> {
    fn get_json(&mut self, url: &str, token: &str) -> Result<Value, String> {
        Self::told(self.0.get_json(url, token))
    }
    fn get_json_many(&mut self, urls: &[String], token: &str) -> Vec<Result<Value, String>> {
        self.0.get_json_many(urls, token).into_iter().map(Self::told).collect()
    }
    fn get_text(&mut self, url: &str, token: &str) -> Result<String, String> {
        Self::told(self.0.get_text(url, token))
    }
    fn get_text_many(&mut self, urls: &[String], token: &str) -> Vec<Result<String, String>> {
        self.0.get_text_many(urls, token).into_iter().map(Self::told).collect()
    }
    fn get_bytes(&mut self, url: &str, token: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
        Self::told(self.0.get_bytes(url, token, max_bytes))
    }
}

/// The repositories whose main branch stands on the first lines of the page.
pub struct Mains<'a> {
    /// The project whose work the entries are.
    pub project: &'a str,
    /// What its main branch is judged by.
    pub lands: Judged<'a>,
    /// The repository of the roadmap.
    pub roadmap: &'a str,
    /// The run that makes the page, when it is one of the roadmap's repository.
    pub own_run: Option<u64>,
    /// Others.
    pub also: &'a [String],
}

impl Mains<'_> {
    /// Asks `server` about each. A reason why one is not known stands there for a person.
    pub fn read(&self, http: &mut dyn Http, server: &str, token: &str) -> Vec<Repository> {
        let mut http = Readable(http);
        let own = Judged::ByWorkflows { own: self.own_run };
        let also = self.also.iter().map(|repo| (repo.as_str(), Judged::ByReports));
        let all = [(self.project, self.lands), (self.roadmap, own)].into_iter().chain(also);
        all.map(|(repo, by)| Repository {
            // per-item: each repository has its own list of runs.
            main: main_state(&mut Client::new(&mut http, server, repo, token), &address(server, repo), by),
            name: repo.to_string(),
        })
        .collect()
    }
}

/// Everything a person wrote that comes onto the page.
pub struct Texts {
    map: Roadmap,
    settings: Settings,
    long_notes: LongNotes,
    /// Of each only what the page shows: its title.
    others: (Vec<Text>, Vec<String>),
    changes: Seen<Vec<Change>>,
    merges: Seen<Vec<Merge>>,
    /// The files that hold the entries, as they are.
    files: Vec<(String, String)>,
}

impl Texts {
    /// Reads the roadmap in `store` and writes nothing.
    pub fn read(store: &Store) -> Result<Texts, CliError> {
        let seen = store.read().map_err(own::told)?;
        if let Some(broken) = seen.broken {
            // Then the entries are those of an older commit, which nobody would have searched.
            return Err(CliError::failure(format!("no board: {broken}")).with_hint("Repair the file and push it."));
        }
        let mut files = Vec::new();
        for name in [OPEN_FILE, DONE_FILE, SETTINGS_FILE, MERGES_FILE] {
            let path = store.folder().join(name);
            // per-item: the files of the entries, a handful.
            match std::fs::read_to_string(&path) {
                Ok(text) => files.push((name.to_string(), text)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(CliError::failure(format!("no board: {} cannot be read: {e}.", path.display()))),
            }
        }
        // Without the folders of notes that a machine has for itself: this page leaves the machine.
        let folders: Vec<std::path::PathBuf> = seen.settings.notes.iter().map(Into::into).collect();
        let (others, unread) = store.notes(&folders);
        Ok(Texts {
            map: seen.roadmap,
            long_notes: store.long_notes(),
            others: (others.into_iter().map(only_its_title).collect(), unread),
            settings: seen.settings,
            changes: changes(store.folder()),
            merges: store.merges(),
            files,
        })
    }

    /// The texts after a search for secrets by the rules of the project at `root`. A find stops the page.
    pub fn cleared(self, root: &Path, env: &HashMap<String, String>) -> Result<Cleared, CliError> {
        self.after(|texts| in_texts(root, texts, env))
    }

    fn after(mut self, search: impl FnOnce(&[(String, String)]) -> Result<Vec<Found>, String>) -> Result<Cleared, CliError> {
        let mut texts = std::mem::take(&mut self.files);
        let long = self.long_notes.iter().flatten();
        texts.extend(long.filter_map(|(id, note)| Some((format!("{NOTES_FOLDER}/{id}.md"), note.as_ref().ok()?.clone()))));
        texts.extend(self.others.0.iter().map(|t| (t.file.clone(), t.text.clone())));
        // One line each, so the line of a find is the number of the commit.
        let subjects: Vec<&str> = self.changes.iter().flatten().map(|c| c.subject.as_str()).collect();
        texts.push((SUBJECTS.into(), subjects.join("\n")));

        let mut found = search(&texts).map_err(|why| {
            CliError::new(
                Exit::NotMeasured,
                format!("no board: whether the entries hold a secret is not known: {why}."),
            )
            .with_hint("Repair the search, then make the board again.")
        })?;
        // A commit cannot be reworded: the page goes without its line.
        found.retain(|f| {
            let commit = usize::try_from(f.line).ok().and_then(|n| n.checked_sub(1));
            let commit = commit.filter(|_| f.file == SUBJECTS);
            match (commit, self.changes.as_mut()) {
                (Some(n), Ok(changes)) if n < changes.len() => {
                    changes[n].subject = format!("(not shown: it looks like a secret, rule {})", f.rule);
                    false
                }
                _ => true,
            }
        });
        found.sort_by(|a, b| (&a.file, a.line, &a.rule).cmp(&(&b.file, b.line, &b.rule)));
        found.dedup();
        if found.is_empty() {
            return Ok(Cleared(self));
        }
        let lines = found.iter().map(|f| format!("{}, line {}: rule {}", f.file, f.line, f.rule));
        Err(CliError::new(
            Exit::Findings,
            format!(
                "no board: what stands here looks like a secret, and the value is not shown:\n{}.",
                lines.collect::<Vec<_>>().join("\n")
            ),
        )
        .with_hint("A real secret: tell its owner, who revokes it first. Anything else: reword the line in the roadmap and push it."))
    }
}

/// Texts in which a search found nothing.
pub struct Cleared(Texts);

impl Cleared {
    /// The board of them.
    pub fn board(self, sight: &CiSight, now: &Now, secrets: &Secrets, links: Links, repositories: Vec<Repository>) -> Board {
        let of = self.0;
        let hide = |text: &str| secrets.hide(text);
        let beside = Beside {
            long_notes: of.long_notes,
            texts: Ok(of.others),
            changes: of.changes,
            links,
            repositories: Ok(repositories),
            merges: of.merges,
            ..Beside::new(Mask::With(&hide), &[], None, "not read")
        };
        board(&of.map, &of.settings, sight, now, &Filter::default(), &beside)
    }
}

/// `text` with nothing but its first heading, in its own line: all that the page shows of it.
fn only_its_title(text: Text) -> Text {
    let is_title = |l: &str| l.strip_prefix('#').is_some_and(|l| !l.trim_start_matches('#').trim().is_empty());
    let title = text.text.lines().position(is_title);
    let title = title.map(|n| "\n".repeat(n) + text.text.lines().nth(n).unwrap_or_default());
    Text {
        file: text.file,
        text: title.unwrap_or_default(),
    }
}

/// The newest commits of the repository with the roadmap, the oldest first.
fn changes(folder: &Path) -> Seen<Vec<Change>> {
    let git = git_at(folder);
    if git.is_shallow().map_err(|e| in_words("git could not look at the checkout", e))? {
        return Err("this checkout holds only a part of the commits".into());
    }
    let log = git
        .text(&["log", SINCE, "--reverse", "--format=%ct%x09%s"])
        .map_err(|e| in_words("git could not list the commits", e))?;
    log.lines()
        .map(|l| {
            let (at, subject) = l.split_once('\t').ok_or("git named a commit without its time")?;
            Ok(Change {
                at: at.parse().map_err(|_| format!("git gave the time {at:?} for a commit"))?,
                subject: subject.into(),
            })
        })
        .collect()
}

/// Where the files below `folder` can be opened: `repo` on `server`, at the commit that is checked out.
pub fn shelf(server: &str, repo: &str, folder: &Path) -> Seen<Shelf> {
    let git = git_at(folder);
    let unread = |raw: String| in_words("git could not look at the checkout", raw);
    let commit = git.known_commit("HEAD").map_err(unread)?;
    let below = git.text(&["rev-parse", "--show-prefix"]).map_err(|e| unread(e.to_string()))?;
    let there = git
        .paths(&["ls-tree", "-r", "-z", "--name-only", &commit])
        .map_err(|e| unread(e.to_string()))?;
    Ok(Shelf {
        address: format!(
            "{}/src/commit/{commit}/{}",
            address(server, repo),
            below.trim_end_matches(['\n', '\r'])
        ),
        commit,
        there: there.into_iter().collect(),
    })
}

/// A run of a repository that the server called private. Only [`PrivateRun::asked`] makes one.
pub struct PrivateRun(u64);

impl PrivateRun {
    /// Asks the server for the repository of `run`. No other answer than `private: true` will do.
    pub fn asked(client: &mut Client<'_>, run: u64) -> Result<PrivateRun, CliError> {
        match client.run_is_private(run) {
            Ok(true) => Ok(PrivateRun(run)),
            Ok(false) => Err(
                CliError::refused("no board: this repository is public, and the entries are private. Nothing was sent.")
                    .with_hint("Make the repository private."),
            ),
            Err(why) => Err(CliError::new(
                Exit::NotMeasured,
                format!("no board: whether this repository is private is not known: {why}. Nothing was sent."),
            )
            .with_hint("Start the job again when the server answers its token.")),
        }
    }

    /// The number of the run.
    pub fn id(&self) -> u64 {
        self.0
    }
}

/// The page, by the one way out of this machine: `out` gets it only when the server says now that the run `run`, to which it goes, is of a
/// private repository. No other answer will do, and no option goes around the question.
pub fn send(board: &Board, client: &mut Client<'_>, run: u64, out: &mut dyn FnMut(&[u8]) -> Result<(), String>) -> Result<(), CliError> {
    let page = board
        .to_send()
        .map_err(|no| CliError::refused(format!("no board: {}.", no.why)).with_hint(no.next))?;
    PrivateRun::asked(client, run)?;
    out(own::typed(page).as_bytes()).map_err(|why| CliError::failure(format!("no board: {why}.")).with_hint("Start the job again."))
}

#[cfg(test)]
#[path = "board_tests.rs"]
mod tests;

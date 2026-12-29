use crate::cmd::{Flow, Io};
use crate::land::{self, Ended, Ports};
use crate::roadmap::{self as own, Machine};
use crate::worktree::REMOTE_MAIN;
use crate::worktree::git::Repo;
use devkit_roadmap::{
    BOARD_MARK, Branch, Fields, Filter, Found, Landing, Line, Now, Record, Refusal, Roadmap, Seen, Settings, Sight, Snapshot, Store, Text,
    Written, board, find, overview,
};
use paddock_cli::{CliError, Report};
use paddock_env::{There, there};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 148;

/// The one place for decisions, work and todos. Without a command it prints the page: what runs, what waits for you, what comes next,
/// what is left and what is wrong. Its folder is `git config devkit.roadmap`, else `roadmap/` in the main checkout. Every change is
/// checked as a whole and committed, and pushed when the folder is a repository of its own; `worktree add`, `worktree drop` and `land` write theirs by themselves.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: Option<Sub>,
    /// Only entries with this tag (a limit counts all of them).
    #[arg(long)]
    tag: Option<String>,
    /// The entries about decision records, instead of the page.
    #[arg(long)]
    adrs: bool,
    /// Write the board, one HTML file to read in a browser, and print where it is. Without a file it goes into the repository's git
    /// folder, over the one before.
    #[arg(long, value_name = "FILE", num_args = 0..=1, conflicts_with = "adrs")]
    board: Option<Option<PathBuf>>,
    /// Read the server first; without it the page says how old its view of the server is.
    #[arg(long)]
    fetch: bool,
}

// `Sub` (one variant per module of this folder) and `Sub::run` are written by build.rs from the file names: a new command is a new file.
// generated-mods:begin (`./dev check lists` writes these lines from the file names; never edited by hand, ER-40)
mod add;
mod answered;
mod ask;
mod back;
mod check;
mod cleared;
mod done;
mod edit;
mod find;
mod hand_back;
mod init;
mod move_;
mod show;
mod start;
// generated-mods:end
include!(concat!(env!("OUT_DIR"), "/cmd_roadmap.rs"));

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    match args.command {
        Some(command) => command.run(io),
        None => Flow::Report(page(&args)),
    }
}

fn page(args: &Args) -> Result<Report, CliError> {
    let here = Here::open()?;
    if args.fetch {
        here.sight
            .machine
            .repo
            .git()
            .with_own_environment()
            .text(&["fetch", "--quiet", "origin"])
            .map_err(|e| CliError::failure(e.to_string()).with_hint("Leave --fetch out to see the page without the server."))?;
    }
    let seen = here.read()?;
    let filter = Filter {
        tag: args.tag.clone(),
        adrs: args.adrs,
    };
    let mut head = vec![here.store.waiting().text(here.store.folder())];
    if seen.others > 0 {
        head.push(format!(
            "{} other files in {} are not committed",
            seen.others,
            here.store.folder().display()
        ));
    }
    let broken = seen.broken.as_ref().map(ToString::to_string);
    if let Some(file) = &args.board {
        let file = match file {
            Some(file) => std::path::absolute(file).map_err(|e| CliError::usage(format!("{} is no file: {e}.", file.display())))?,
            None => here.sight.machine.repo.common_dir.join(BOARD),
        };
        let html = board(
            &seen.roadmap,
            &seen.settings,
            &here.sight,
            &here.now,
            &filter,
            &head,
            broken.as_deref(),
        );
        write_page(&file, BOARD_MARK, &own::typed(&html))?;
        return Ok(Report::new(
            serde_json::json!({"board": file}),
            format!("the board is in {}", file.display()),
        ));
    }
    let o = overview(
        &seen.roadmap,
        &seen.settings,
        &here.sight,
        &here.now,
        &filter,
        &head,
        broken.as_deref(),
    );
    Ok(Report::new(o.json, own::typed(&o.text)))
}

/// The board's own file in the repository's git folder, where no commit and no clean-up sees it.
const BOARD: &str = "roadmap-board.html";

/// Refuses `file` when another file than a page with the first line `mark` is there.
pub(super) fn may_write(file: &std::path::Path, mark: &str) -> Result<(), CliError> {
    match std::fs::read(file) {
        Ok(old) if !old.starts_with(mark.as_bytes()) => {
            Err(CliError::refused(format!("{} is there already and is no such page.", file.display())).with_hint("Name another file."))
        }
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(CliError::failure(format!("{} cannot be read: {e}.", file.display())).with_hint("Name another file.")),
    }
}

/// Writes the page `html`, whose first line is `mark`, over an older one of its kind, never over another file.
pub(super) fn write_page(file: &std::path::Path, mark: &str, html: &str) -> Result<(), CliError> {
    may_write(file, mark)?;
    paddock_env::write_atomic(file, html.as_bytes(), false)
        .map_err(|e| CliError::failure(format!("The page cannot be written to {}: {e}.", file.display())).with_hint("Name another file."))
}

/// The fields a person writes, as options of `add` and `edit`. An empty text takes a field out.
#[derive(clap::Args, Debug, Default)]
pub(super) struct FieldArgs {
    /// `work` (the default) or `decision`.
    #[arg(long)]
    kind: Option<String>,
    /// The entries it is for (comma separated).
    #[arg(long, value_delimiter = ',')]
    serves: Option<Vec<Link>>,
    /// The entries that must be finished first (comma separated).
    #[arg(long, value_delimiter = ',')]
    needs: Option<Vec<Link>>,
    /// Who acts next.
    #[arg(long)]
    owner: Option<String>,
    /// Its branches (comma separated); `name:branch` is one of another repository.
    #[arg(long, value_delimiter = ',')]
    branch: Option<Vec<String>>,
    /// The decision records it is about (comma separated), for example `family/0118`.
    #[arg(long, value_delimiter = ',')]
    adr: Option<Vec<String>>,
    /// The estimate in hours.
    #[arg(long)]
    hours: Option<f64>,
    /// A date from outside (YYYY-MM-DD), not a wish.
    #[arg(long, value_parser = |t: &str| t.parse::<Date>())]
    due: Option<Date>,
    /// Whose words, report or review it comes from, with the time; a decision needs it.
    #[arg(long)]
    source: Option<String>,
    /// How one sees that it is finished.
    #[arg(long)]
    done_when: Option<String>,
    /// The next step, at most 500 characters.
    #[arg(long)]
    note: Option<String>,
    /// Words of the settings to filter by (comma separated).
    #[arg(long = "tags", value_delimiter = ',')]
    tags: Option<Vec<String>>,
}

/// A number of a link; `None` for the empty text that takes the field out.
#[derive(Debug, Clone, Copy)]
pub(super) struct Link(Option<u32>);

impl std::str::FromStr for Link {
    type Err = String;
    fn from_str(text: &str) -> Result<Link, String> {
        match text.trim() {
            "" => Ok(Link(None)),
            n => n.parse().map(|n| Link(Some(n))).map_err(|_| "not the number of an entry".into()),
        }
    }
}

/// A plain day of the command line.
#[derive(Debug, Clone, Copy)]
pub(super) struct Date(devkit_roadmap::Datetime);

impl std::str::FromStr for Date {
    type Err = String;
    fn from_str(text: &str) -> Result<Date, String> {
        match text.parse::<devkit_roadmap::Datetime>() {
            Ok(at) if at.date.is_some() && at.time.is_none() => Ok(Date(at)),
            _ => Err("not a day: write it like 2026-03-02".into()),
        }
    }
}

impl FieldArgs {
    pub(super) fn into_fields(self, title: Option<String>) -> Fields {
        // `--needs ""` and its like: an empty list takes the field out.
        let words = |l: Option<Vec<String>>| l.map(|l| l.into_iter().filter(|w| !w.is_empty()).collect());
        let links = |l: Option<Vec<Link>>| l.map(|l| l.into_iter().filter_map(|n| n.0).collect());
        Fields {
            title,
            kind: self.kind,
            serves: links(self.serves),
            needs: links(self.needs),
            owner: self.owner,
            branch: words(self.branch),
            adr: words(self.adr),
            hours: self.hours,
            due: self.due.map(|d| d.0),
            source: self.source,
            done_when: self.done_when,
            evidence: None,
            note: self.note,
            tags: words(self.tags),
        }
    }
}

/// What this repository and machine know, the landing's own judgement of a cleared commit included.
pub(crate) struct Eyes {
    pub(crate) machine: Machine,
}

impl Sight for Eyes {
    fn worktrees(&self) -> Seen<Vec<String>> {
        self.machine.worktrees()
    }

    fn landing(&self) -> Seen<Option<String>> {
        self.machine.landing()
    }

    /// The same answer `./dev land` gives: the branch is at the cleared commit, or at a pure merge of main into it.
    fn holds(&self, branch: &str, head: &str) -> Seen<bool> {
        let git = self.machine.repo.git();
        let read = |what: &str| git.commit_id(what)?.ok_or_else(|| format!("{what} is not known here"));
        let at = read(&format!("refs/remotes/origin/{branch}"))?;
        if at.starts_with(head) {
            return Ok(true);
        }
        let main = read(REMOTE_MAIN)?;
        let logs = tempfile::tempdir().map_err(|e| format!("no place for the logs: {e}"))?;
        let tool = crate::tool_cache::self_exe().map_err(|e| format!("this tool cannot name its own binary: {e}"))?;
        land::real::Real::new(
            self.machine.repo.primary.clone(),
            std::time::Duration::MAX,
            logs.path().to_path_buf(),
            (String::new(), String::new()),
            tool,
            None,
        )
        .quietly()
        .merges_cleared(&at, head, &main, branch)
    }

    fn branches(&self) -> Seen<Vec<Branch>> {
        self.machine.branches()
    }

    fn unmerged(&self, branches: &[String]) -> Seen<Vec<String>> {
        self.machine.unmerged(branches)
    }

    fn lines_with(&self, words: &[String], not_in: &[String]) -> Seen<Vec<Line>> {
        self.machine.lines_with(words, not_in)
    }

    fn records(&self, folders: &[String]) -> (Vec<Text>, Vec<String>) {
        self.machine.records(folders)
    }

    fn record(&self, folder: &str, key: &str) -> Seen<Record> {
        self.machine.record(folder, key)
    }

    fn land_command(&self, branch: &str) -> String {
        self.machine.land_command(branch)
    }

    fn branches_command(&self) -> String {
        self.machine.branches_command()
    }

    fn facts(&self) -> Vec<String> {
        self.machine.facts()
    }

    fn unread(&self) -> Vec<String> {
        self.machine.unread()
    }
}

/// The roadmap of the repository the command runs in.
pub(crate) struct Here {
    pub(crate) store: Store,
    pub(crate) sight: Eyes,
    pub(crate) now: Now,
}

impl Here {
    /// The repository of the current folder and its roadmap.
    pub(crate) fn open() -> Result<Here, CliError> {
        Here::in_repo(repo()?)
    }

    /// The roadmap of `repo`.
    pub(crate) fn in_repo(repo: Repo) -> Result<Here, CliError> {
        let store = own::find(&repo)?.ok_or_else(|| {
            CliError::failure("This repository has no roadmap.").with_hint(format!(
                "Make one with `./dev roadmap init`, or set `git config {} <folder>`.",
                own::SETTING
            ))
        })?;
        Here::of(repo, store)
    }

    pub(crate) fn of(repo: Repo, store: Store) -> Result<Here, CliError> {
        Ok(Here {
            store,
            sight: Eyes {
                machine: Machine::new(repo),
            },
            now: own::now()?,
        })
    }

    /// The roadmap for a landing in the checkout at `root`; `None` without one, or when it cannot be opened (that is said, and the
    /// landing goes on).
    pub(crate) fn for_landing(root: &std::path::Path) -> Option<Here> {
        let open = || -> Result<Option<Here>, CliError> {
            let repo = Repo::discover(root).map_err(|e| CliError::failure(e.to_string()))?;
            own::find(&repo)?.map(|store| Here::of(repo, store)).transpose()
        };
        open().unwrap_or_else(|e| {
            eprintln!("::warning::roadmap: the landing goes on without it: {}", e.text());
            None
        })
    }

    /// The entries as they are, with what landed meanwhile closed here only: it writes nothing.
    pub(crate) fn look(&self) -> Result<(Roadmap, Settings), String> {
        let seen = self.store.read().map_err(|e| own::told(e).text())?;
        if let Some(broken) = seen.broken {
            return Err(broken.to_string());
        }
        let mut map = seen.roadmap;
        map.landed(&self.landings().map_err(|e| e.text())?, &self.now);
        Ok((map, seen.settings))
    }

    /// The entries as they are, after what landed meanwhile was closed.
    pub(super) fn read(&self) -> Result<Snapshot, CliError> {
        let seen = self.store.read().map_err(own::told)?;
        if seen.broken.is_some() {
            return Ok(seen);
        }
        match self.close_landed(&seen.roadmap) {
            Ok(None) => Ok(seen),
            Ok(Some(after)) => Ok(after),
            Err(e) => {
                eprintln!("::warning::roadmap: what landed could not be closed: {}", e.text());
                Ok(seen)
            }
        }
    }

    /// What is written down about `question` in the entries, the decision records and the notes, and what could not be read.
    pub(super) fn search(&self, seen: &Snapshot, question: &str) -> Result<(Found, Vec<String>), CliError> {
        let mut unread = Vec::new();
        let mut texts = Vec::new();
        let folders: Vec<String> = seen.settings.adr.values().cloned().collect();
        for (what, places) in [("decision records", &folders), ("texts", &seen.settings.texts)] {
            if places.is_empty() {
                continue;
            }
            let (found, not_read) = self.sight.records(places);
            texts.extend(found);
            unread.extend(not_read.iter().map(|why| format!("{what} ({why})")));
        }
        let (notes, missing) = own::notes(&self.sight.machine.repo, &self.store, &seen.settings);
        texts.extend(notes);
        unread.extend(missing);
        let found = find(&seen.roadmap, &texts, question).map_err(own::refused)?;
        Ok((found, unread))
    }

    fn landings(&self) -> Result<Vec<Landing>, CliError> {
        let landed = land::records::landed(&land::records::file_of(&self.sight.machine.repo.primary)).map_err(CliError::failure)?;
        Ok(landed
            .into_iter()
            .map(|l| Landing {
                branch: l.branch,
                commit: l.head.chars().take(10).collect(),
                run: l.run.map(|r| r.to_string()),
                at: l.ended,
            })
            .collect())
    }

    /// Closes the entries whose branches landed, with a write only when there is one.
    fn close_landed(&self, map: &Roadmap) -> Result<Option<Snapshot>, CliError> {
        let landings = self.landings()?;
        if map.clone().landed(&landings, &self.now).is_empty() {
            return Ok(None);
        }
        let written = self
            .store
            .write("close what landed", &self.now, &mut own::tell, |map, _| {
                Ok(map.landed(&landings, &self.now))
            })
            .map_err(own::told)?;
        written.said.iter().for_each(|l| own::tell(l));
        Ok(Some(written.snapshot))
    }

    /// One change of a command: closes what landed first, writes, pushes and says what a person must know.
    pub(super) fn change(
        &self,
        what: &str,
        change: impl FnOnce(&mut Roadmap, &Settings, &Now) -> Result<Vec<String>, Refusal>,
    ) -> Result<Report, CliError> {
        self.read()?;
        let w = self
            .store
            .write(what, &self.now, &mut own::tell, |map, settings| change(map, settings, &self.now))
            .map_err(own::told)?;
        Ok(self.report(&w))
    }

    pub(super) fn report(&self, w: &Written) -> Report {
        let after = own::after_write(&self.store, &w.snapshot.roadmap, &self.sight);
        let said: Vec<String> = w.said.iter().map(|l| own::typed(l)).collect();
        let text: Vec<&str> = said.iter().chain(&after).map(String::as_str).collect();
        Report::new(
            serde_json::json!({"said": said, "changed": w.changed, "warnings": after}),
            text.join("\n"),
        )
    }

    /// The end of a landing run: closes what is on main, writes into the others why it is not, and names cleared work that lies still.
    /// The time is read again: the landing may have begun hours ago, on another day.
    pub(crate) fn after_land(&self, ended: &[Ended]) -> Result<Vec<String>, CliError> {
        let now = own::now()?;
        let mut landings = self.landings()?;
        landings.extend(on_main_before(ended, &now));
        let stopped = not_landed(ended);
        let w = self
            .store
            .write("the end of a landing", &now, &mut own::tell, |map, _| {
                let mut said = map.landed(&landings, &now);
                said.extend(stopped.iter().filter_map(|(branch, why)| map.not_landed(branch, why)));
                Ok(said)
            })
            .map_err(own::told)?;
        let after = own::after_write(&self.store, &w.snapshot.roadmap, &self.sight);
        Ok(w.said.iter().map(|l| format!("roadmap: {}", own::typed(l))).chain(after).collect())
    }
}

/// The branches that were on main before this run (one lay under another, or an earlier landing stopped before its record): they have
/// no record, and this run saw them there.
fn on_main_before<'a>(ended: &'a [Ended], now: &'a Now) -> impl Iterator<Item = Landing> + 'a {
    ended.iter().filter_map(|e| match e {
        Ended::AlreadyLanded { branch, sha } => Some(Landing {
            branch: branch.clone(),
            commit: sha.chars().take(10).collect(),
            run: None,
            at: now.secs,
        }),
        _ => None,
    })
}

/// The branches of a run that did not land, with the reason.
fn not_landed(ended: &[Ended]) -> Vec<(String, String)> {
    ended
        .iter()
        .filter_map(|e| match e {
            Ended::Stopped { branch, step, why, .. } => Some((branch.clone(), format!("stopped at {step}: {why}"))),
            Ended::Skipped { branch, step, why, .. } => Some((branch.clone(), format!("skipped at {step}: {why}"))),
            Ended::Landed { .. } | Ended::AlreadyLanded { .. } | Ended::Planned { .. } => None,
        })
        .collect()
}

/// The hits of a search as data.
pub(super) fn hits(found: &Found, unread: &[String]) -> serde_json::Value {
    let hits: Vec<serde_json::Value> = found
        .hits
        .iter()
        .map(|h| serde_json::json!({"place": h.place, "day": h.day, "words": h.has, "wording": h.wording}))
        .collect();
    serde_json::json!({"words": found.words, "hits": hits, "more": found.more, "not_measured": unread})
}

/// `text`, and what could not be read, which is never "not there".
pub(super) fn with_unread(text: String, unread: &[String]) -> String {
    if unread.is_empty() {
        text
    } else {
        format!("{text}\nnot measured: {}", unread.join(", "))
    }
}

/// The repository the command runs in.
pub(crate) fn repo() -> Result<Repo, CliError> {
    let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("The current folder cannot be read: {e}.")))?;
    Repo::discover(&cwd).map_err(|e| CliError::failure(e.to_string()).with_hint("Run it inside the repository."))
}

/// The file `name` of the command line, as the folder's own path when it lies in it.
pub(super) fn existing(store: &Store, name: &str) -> Result<String, CliError> {
    let inside: PathBuf = store.folder().join(name);
    let given = PathBuf::from(name);
    let mut found = None;
    for p in [inside, given] {
        match there(p.metadata()) {
            There::Yes(m) if m.is_file() => {
                found = Some(p);
                break;
            }
            There::Yes(_) | There::No => {}
            There::NotKnown(e) => {
                return Err(CliError::usage(format!("{} cannot be looked at: {e}.", p.display()))
                    .with_hint("Name the review as a path, or as a file of the roadmap's folder."));
            }
        }
    }
    let found = found.ok_or_else(|| {
        CliError::usage(format!("There is no file {name}.")).with_hint("Name the review as a path, or as a file of the roadmap's folder.")
    })?;
    let real = |p: &std::path::Path| {
        paddock_env::winpath::real(p).map_err(|e| CliError::failure(format!("The real place of {} is not known: {e}.", p.display())))
    };
    let (found, folder) = (real(&found)?, real(store.folder())?);
    Ok(found.strip_prefix(&folder).unwrap_or(&found).to_string_lossy().replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_env::clock::ManualClock;

    /// The landing began in 2026-03 by its clock. What it closes is moved at the time it ended, and a stop is told to its entry.
    #[test]
    fn the_end_of_a_landing_reads_the_time_again() {
        let dir = paddock_testkit::tempdir();
        let git = |args: &[&str]| {
            assert!(
                crate::git_env::git()
                    .arg("-C")
                    .arg(dir.path())
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            )
        };
        git(&["init", "-q", "."]);
        git(&["config", "user.name", "Test Writer"]);
        git(&["config", "user.email", "writer@example.invalid"]);
        let folder = dir.path().join(own::FOLDER);
        std::fs::create_dir(&folder).unwrap();
        let store = own::store(&folder).unwrap();
        store.init().unwrap();
        let mut here = Here::of(Repo::discover(dir.path()).unwrap(), store).unwrap();
        here.now = Now::in_zone(&ManualClock::at_unix(1_772_413_200), jiff::tz::TimeZone::UTC).unwrap();
        let limits = devkit_roadmap::Limits { building: 2, review: 1 };
        here.change("two at work", |map, _, now| {
            for branch in ["fix/a", "fix/b"] {
                let id = map.add(
                    Fields {
                        title: Some(branch.into()),
                        ..Fields::default()
                    },
                    devkit_roadmap::State::Next,
                    now,
                )?;
                let on = devkit_roadmap::StartAs {
                    branch: Some(branch.into()),
                    ..devkit_roadmap::StartAs::default()
                };
                map.start(id, on, &limits, now)?;
            }
            Ok(vec![])
        })
        .unwrap();
        let ended = [
            Ended::AlreadyLanded {
                branch: "fix/a".into(),
                sha: "0123456789abcdef".into(),
            },
            Ended::Stopped {
                branch: "fix/b".into(),
                step: land::Step::Verdict,
                kind: land::StopKind::Red,
                why: "the run was red".into(),
                next: "n".into(),
            },
        ];
        let lines = here.after_land(&ended).unwrap();
        assert!(lines[0].contains("1 is done: fix/a landed as 0123456789"), "{lines:?}");
        let map = here.store.read().unwrap().roadmap;
        let day = |id| map.get(id).unwrap().moved.unwrap().date.unwrap().to_string();
        assert_eq!(day(2), "2026-03-02", "the control: this one did not move");
        assert_ne!(day(1), "2026-03-02");
        let note = map.get(2).unwrap().note.clone().unwrap();
        assert!(
            note.contains("fix/b did not land: stopped at") && note.ends_with("the run was red"),
            "{note}"
        );
    }
}

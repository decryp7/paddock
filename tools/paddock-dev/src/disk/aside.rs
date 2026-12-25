//! `./dev disk aside` and `./dev disk back`: what the clean set aside instead of deleting it ([`crate::safe_remove::aside`]), and the way
//! back.

use super::config::{CommonArgs, Settings, gib};
use super::measure::folder_size;
use super::record::Kind;
use super::scan::{Found, discover};
use super::tally::{self, Tally};
use crate::safe_remove::aside::{self, DIR, Finished, Item, State};
use crate::safe_remove::{ProcessFolders, Seen};
use crate::worktree::git::{Repo, worktrees_aside};
use crate::worktree::note::{format_utc, now_secs};
use crate::worktree::pool;
use crate::worktree::procs;
use clap::Args;
use paddock_cli::{CliError, Report};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// `disk aside`'s arguments.
#[derive(Args, Debug, Clone)]
pub struct AsideArgs {
    #[command(flatten)]
    /// The shared settings flags.
    pub common: CommonArgs,
    /// Name each folder on its own line, test temp folders too.
    #[arg(long)]
    pub all: bool,
}

/// `disk back`'s arguments.
#[derive(Args, Debug, Clone)]
pub struct BackArgs {
    /// The name `./dev disk aside` gives it, or the path of its folder.
    pub id: String,
    /// Another place than where it stood.
    #[arg(long)]
    pub to: Option<PathBuf>,
    #[command(flatten)]
    /// The shared settings flags.
    pub common: CommonArgs,
}

/// The git folders of the worktrees among `found`.
pub fn repositories(found: &[Found]) -> Vec<String> {
    let records = found.iter().filter_map(|f| f.record.as_ref());
    let mut repos: Vec<String> = records
        .filter(|r| r.kind == Kind::Worktree && !r.repo.is_empty())
        .map(|r| r.repo.clone())
        .collect();
    repos.sort();
    repos.dedup();
    repos
}

/// THE set-aside folders there may be, for every command that looks at them: beside what lies under a root or in a container of it, in
/// the temp folder the environment names, and wherever a known repository has a worktree that is set aside (the records' repositories,
/// and the one the command stands in).
pub fn homes(common: &CommonArgs, s: &Settings, env: &dyn Fn(&str) -> Option<String>, found: &[Found]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for root in &s.roots {
        out.push(root.join(DIR));
        out.extend(s.containers.iter().map(|c| root.join(c).join(DIR)));
    }
    out.extend(super::temp::named_root(env).map(|t| t.join(DIR)));
    let mut repos: Vec<PathBuf> = repositories(found).into_iter().map(PathBuf::from).collect();
    repos.extend(common.started_in.clone());
    for at in repos {
        // per-item: one list per repository (a handful), never one per folder
        let aside = Repo::discover(&at).and_then(|r| worktrees_aside(&r)).unwrap_or_else(|e| {
            let said = e.stderr.trim();
            eprintln!(
                "::warning::what is set aside of {} beside its worktrees is not known: {said}",
                at.display()
            );
            Vec::new()
        });
        let home = |w: &str| {
            Path::new(w)
                .ancestors()
                .find(|a| a.file_name().is_some_and(|n| n == DIR))
                .map(Path::to_path_buf)
        };
        out.extend(aside.iter().filter_map(|w| home(&w.path)));
    }
    // One that is there and cannot be resolved stays, so reading it says why.
    let real = |p: PathBuf| match paddock_env::winpath::real(&p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        real => Some(real.unwrap_or(p)),
    };
    let mut out: Vec<PathBuf> = out.into_iter().filter_map(real).collect();
    out.sort();
    out.dedup();
    out
}

/// [`homes`] of the dev-targets folder `root` for a command that has not looked at its folders: those beside a worktree of another
/// repository than the one at `started_in` are not among them.
pub fn homes_near(root: &Path, started_in: Option<&Path>, env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let common = CommonArgs {
        started_in: started_in.map(Path::to_path_buf),
        ..CommonArgs::default()
    };
    let s = Settings::resolve_with(&common, env, &|| Ok(root.to_path_buf()));
    homes(&common, &s, env, &[])
}

/// Everything in `homes`, and the ones that could not be read, with the reason.
pub fn all_in(homes: &[PathBuf]) -> (Vec<Item>, Vec<String>) {
    let (mut items, mut unread) = (Vec::new(), Vec::new());
    for home in homes {
        match aside::items(home) {
            Ok(i) => items.extend(i),
            Err(why) => unread.push(why),
        }
    }
    (items, unread)
}

/// What a clean did with the things that had their week.
#[derive(Default)]
pub struct Tidied {
    /// One row for each that went, or would go.
    pub finished: Vec<Value>,
    /// Their numbers.
    pub tally: Tally,
    /// The report's lines.
    pub text: String,
}

/// Deletes what had its week in `homes` and finishes the deletes that stopped; without `apply` it only says so. What stays after its week
/// is said with the reason.
pub fn tidy(homes: &[PathBuf], seen: &Seen<'_>, apply: bool, note: &mut dyn FnMut(&str)) -> Tidied {
    let mut out = Tidied::default();
    let (items, unread) = all_in(homes);
    let mut lines: Vec<String> = unread.into_iter().map(|why| format!("::warning::{why}")).collect();
    for item in &items {
        // per-item: a walk and a delete for each thing that had its week
        match aside::finish(item, seen, apply) {
            Finished::Waits(_) | Finished::Tidied => {}
            Finished::Kept(why) | Finished::Unknown(why) => lines.push(format!("keep {} ({why})", item.dir().display())),
            Finished::Went(did, bytes) => {
                let (verb, after) = (tally::verb(&did, apply), tally::after(&did));
                lines.push(format!("{verb} {} ({}, set aside, its week is over){after}", item.id, gib(bytes)));
                out.tally.add(&did, bytes);
                out.finished
                    .push(tally::row(&did, json!({"id": item.id, "bytes": bytes, "dry_run": !apply})));
            }
        }
    }
    for line in lines {
        note(&format!("disk clean: {line}"));
        out.text.push_str(&format!("{line}\n"));
    }
    out
}

/// How [`view`] shows things.
#[derive(Debug, Clone, Copy, Default)]
pub struct Show {
    /// Test temp folders one by one too.
    pub all: bool,
    /// The whole path for the name: nobody else looks in this set-aside folder.
    pub paths: bool,
    /// A person reads it, so the week of what it shows begins.
    pub told: bool,
}

/// One thing as the view shows it.
#[derive(Debug, Clone)]
pub struct Row {
    /// The set-aside folder.
    pub home: PathBuf,
    /// Its name there.
    pub id: String,
    /// Where it is now, and where it stood.
    pub at: PathBuf,
    /// See `at`.
    pub from: String,
    /// Its class.
    pub class: String,
    /// How much it holds.
    pub bytes: u64,
    /// The end of its week, when that began.
    pub until: Option<u64>,
    /// What becomes of it.
    pub say: String,
}

impl Row {
    /// The row in a report's data.
    pub fn json(&self) -> Value {
        json!({"id": self.id, "at": self.at.display().to_string(), "from": self.from, "class": self.class, "bytes": self.bytes,
               "until": self.until.map(format_utc), "say": self.say})
    }
}

fn rows_of(items: &[Item], now: u64) -> Vec<Row> {
    let row = |item: &Item| {
        let (at, note, until, say) = match &item.state {
            State::Waits(n, at) => {
                let until = n.named.map(|t| t + aside::WEEK.as_secs());
                let say = match until {
                    None => "not shown to anybody yet".to_string(),
                    Some(u) if u <= now => "its week is over: a clean deletes it or says why it stays".to_string(),
                    Some(u) => format!("until {}", format_utc(u)),
                };
                (at.clone(), Some(n), until, say)
            }
            State::Going(n) => (item.dir(), Some(n), None, "being deleted".to_string()),
            State::Left(_) => return None,
            State::Unknown(why) => (item.dir(), None, None, format!("kept: {why}")),
        };
        Some(Row {
            home: item.home.clone(),
            id: item.id.clone(),
            bytes: note
                .and_then(|n| n.bytes)
                .unwrap_or_else(|| folder_size(&at, std::time::Duration::from_secs(20)).bytes),
            from: note.map_or_else(String::new, |n| n.from.display().to_string()),
            class: note.map_or_else(String::new, |n| n.class.clone()),
            at,
            until,
            say,
        })
    };
    items.iter().filter_map(row).collect()
}

/// The view: one row for each thing, and the lines for a person, by place and the biggest first.
pub fn view(homes: &[PathBuf], show: Show) -> (Vec<Row>, String) {
    let (mut items, unread) = all_in(homes);
    let now = now_secs();
    if show.told {
        items = aside::named(items, now);
    }
    let mut rows = rows_of(&items, now);
    rows.sort_by(|a, b| a.home.cmp(&b.home).then(b.bytes.cmp(&a.bytes)).then_with(|| a.id.cmp(&b.id)));
    let mut text = String::new();
    for place in rows.chunk_by(|a, b| a.home == b.home) {
        text.push_str(&format!("In {}:\n", place[0].home.display()));
        let (many, each): (Vec<&Row>, Vec<&Row>) = place.iter().partition(|r| r.class == "TestTmp" && !show.all);
        for r in each {
            let name = if show.paths {
                r.home.join(&r.id).display().to_string()
            } else {
                r.id.clone()
            };
            let from = if r.from.is_empty() {
                String::new()
            } else {
                format!("  from {}", r.from)
            };
            text.push_str(&format!("  {name}  {}  {}{from}\n", gib(r.bytes), r.say));
        }
        if !many.is_empty() {
            let bytes = many.iter().map(|r| r.bytes).sum();
            text.push_str(&format!(
                "  {} test temp folder(s), {} (--all names them): in a terminal this number begins their week\n",
                many.len(),
                gib(bytes)
            ));
        }
    }
    for why in unread {
        text.push_str(&format!("::warning::{why}\n"));
    }
    if rows.is_empty() {
        text.push_str(&format!("Nothing is set aside ({} set-aside folder(s) looked at).\n", homes.len()));
        return (rows, text);
    }
    text.push_str(&format!(
        "Set aside: {}, {}. `./dev disk back <name>` brings one back; a clean deletes it when its week is over.\n",
        rows.len(),
        gib(rows.iter().map(|r| r.bytes).sum())
    ));
    let unseen = rows.iter().filter(|r| r.until.is_none() && !r.from.is_empty()).count();
    if unseen > 0 {
        text.push_str(&format!(
            "The week of {unseen} has not begun: it begins when you run `./dev disk aside` in a terminal, which shows their names (of test \
             temp folders only how many).\n"
        ));
    }
    (rows, text)
}

/// The end of `disk temp --apply`, which has a set-aside folder of its own and perhaps no `disk clean` after it (a CI runner): deletes
/// what had its week there and shows the rest, by path.
pub fn of_temp(a: &super::temp::TempArgs, told: bool, mut report: Report, note: &mut dyn FnMut(&str)) -> Report {
    let root = report.data["root"].as_str().map(PathBuf::from);
    let Some(root) = root.filter(|_| a.apply) else {
        return report;
    };
    let homes = [root.join(DIR)];
    let week = tidy(&homes, &seen_with(procs::process_folders(), &procs::open_paths), true, note);
    let show = Show {
        paths: true,
        told,
        all: false,
    };
    report.text.push_str(&format!("\n{}{}", week.text, view(&homes, show).1));
    if let Value::Object(data) = &mut report.data {
        data.insert("finished".into(), json!(week.finished));
    }
    report
}

/// One sentence about what waits, for a full disk: how much, for how long, and the biggest.
pub fn waiting(homes: &[PathBuf]) -> Option<String> {
    let (mut items, unread) = all_in(homes);
    // What is being deleted, and what cannot be read, is not waiting.
    items.retain(|i| matches!(i.state, State::Waits(..)));
    let now = now_secs();
    let rows = rows_of(&items, now);
    let not_known = unread
        .first()
        .map(|why| format!("not everything that is set aside is known: {why}"));
    let Some(biggest) = rows.iter().max_by_key(|r| r.bytes) else {
        return not_known;
    };
    let unseen = rows.iter().filter(|r| r.until.is_none()).count();
    let until = rows.iter().filter_map(|r| r.until).max();
    Some(
        format!(
            "{} set aside hold {}{}; the biggest is {} ({}, {}). They keep their week. `./dev disk aside` names them all; delete by hand what you do not need",
            rows.len(),
            gib(rows.iter().map(|r| r.bytes).sum()),
            match (until, unseen) {
                (Some(u), 0) if u > now => format!(", the last until {}", format_utc(u)),
                (_, 0) => ", and their week is over: the next clean takes them".to_string(),
                (_, n) => format!(", {n} of them not shown to anybody yet"),
            },
            biggest.id,
            gib(biggest.bytes),
            biggest.from,
        ) + &not_known.map_or(String::new(), |why| format!("; {why}")),
    )
}

/// One line when something waits that nobody was shown, for the first heavy step of a command: read from the notes, so it costs no walk.
pub fn unseen(homes: &[PathBuf]) -> Option<String> {
    let (items, unread) = all_in(homes);
    if let Some(why) = unread.first() {
        return Some(format!("disk: what is set aside is not known: {why}"));
    }
    let notes: Vec<&aside::Note> = items
        .iter()
        .filter_map(|i| if let State::Waits(n, _) = &i.state { Some(n) } else { None })
        .collect();
    let new = notes.iter().filter(|n| n.named.is_none()).count();
    if new == 0 {
        return None;
    }
    let unweighed = notes.iter().filter(|n| n.bytes.is_none()).count();
    let more = if unweighed == 0 {
        String::new()
    } else {
        format!(" and {unweighed} not measured")
    };
    Some(format!(
        "disk: {} thing(s) are set aside ({}{more}), {new} of them not shown to you yet. `./dev disk aside` in a terminal names them and begins their week.",
        notes.len(),
        gib(notes.iter().filter_map(|n| n.bytes).sum())
    ))
}

fn resolve(common: &CommonArgs, env: &dyn Fn(&str) -> Option<String>) -> Result<Vec<PathBuf>, CliError> {
    let s = Settings::resolve(common, env);
    s.located_roots()?;
    Ok(homes(common, &s, env, &discover(&s).found))
}

/// `disk aside`.
pub fn run(a: &AsideArgs, env: &dyn Fn(&str) -> Option<String>) -> Result<Report, CliError> {
    let show = Show {
        all: a.all,
        paths: false,
        told: a.common.told,
    };
    let (rows, mut text) = view(&resolve(&a.common, env)?, show);
    for away in a.common.roots.iter().filter(|r| !r.is_dir()) {
        text.push_str(&format!(
            "::warning::{} is not there, so what is set aside in it is not known.\n",
            away.display()
        ));
    }
    Ok(Report::new(json!({"items": rows.iter().map(Row::json).collect::<Vec<_>>()}), text))
}

/// What `disk back` is asked for: by its path, or by its name where that says it.
fn find(a: &BackArgs, env: &dyn Fn(&str) -> Option<String>) -> Result<Item, CliError> {
    let look = "`./dev disk aside --all` names what is set aside.";
    let slot = Path::new(&a.id);
    if let (Some(home), Some(name)) = (slot.parent().filter(|h| h.file_name().is_some_and(|n| n == DIR)), slot.file_name()) {
        let (items, unread) = all_in(&[home.to_path_buf()]);
        if let Some(why) = unread.first() {
            return Err(CliError::refused(format!("{why}.")));
        }
        let found = items.into_iter().find(|i| i.id == name.to_string_lossy());
        return found.ok_or_else(|| CliError::refused(format!("Nothing is set aside at {}.", a.id)).with_hint(look));
    }
    let (mut items, unread) = all_in(&resolve(&a.common, env)?);
    items.retain(|i| i.id == a.id);
    match items.as_slice() {
        [_] => Ok(items.remove(0)),
        [] => {
            let why = unread.first().map_or(String::new(), |w| format!(" ({w})"));
            Err(CliError::refused(format!("Nothing named {} is set aside{why}.", a.id)).with_hint(look))
        }
        several => {
            let ways: Vec<String> = several.iter().map(|i| pool::way_back(&i.dir())).collect();
            Err(CliError::refused(format!("There are {} of the name {}.", ways.len(), a.id))
                .with_hint(format!("Say which: {}.", ways.join(" or "))))
        }
    }
}

/// `disk back`.
pub fn back(a: &BackArgs, env: &dyn Fn(&str) -> Option<String>) -> Result<Report, CliError> {
    let look = "`./dev disk aside --all` names what is set aside.";
    let item = find(a, env)?;
    let to =
        a.to.as_ref()
            .map(std::path::absolute)
            .transpose()
            .map_err(|e| CliError::usage(e.to_string()))?;
    let b = aside::back(&item, to.as_deref())
        .map_err(|why| CliError::failure(format!("{} was not brought back: {why}.", a.id)).with_hint(look))?;
    let branch = b.branch.as_ref().map_or(String::new(), |b| format!(" on branch {b}"));
    let mut note = if b.note.is_empty() {
        String::new()
    } else {
        format!(" Note: {}.", b.note)
    };
    if b.worktree {
        note.push_str(" What cargo and npm make again, such as target and node_modules, did not wait with it: `./dev worktree ready` makes what it needs.");
    }
    Ok(Report::new(
        json!({"id": a.id, "path": b.path.display().to_string(), "branch": b.branch, "note": b.note}),
        format!("{} is back at {}{branch}.{note}", a.id, b.path.display()),
    ))
}

/// What a clean asks before a delete: `processes`, with the open files from `open`.
pub fn seen_with<'a>(processes: ProcessFolders, open: &'a dyn Fn() -> super::idle::OpenPaths) -> Seen<'a> {
    Seen {
        open,
        ..Seen::with(processes)
    }
}

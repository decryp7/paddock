//! `./dev disk aside` and `./dev disk back`: what the clean set aside instead of deleting it ([`crate::safe_remove::aside`]), and the way
//! back.

use super::config::{CommonArgs, Settings, gib};
use super::measure::folder_size;
use super::record::Kind;
use super::scan::{Found, discover};
use crate::safe_remove::aside::{self, DIR, Finished, Item, State};
use crate::safe_remove::{ProcessFolders, Seen};
use crate::worktree::git::{Repo, worktrees_aside};
use crate::worktree::note::{format_utc, now_secs};
use crate::worktree::procs;
use clap::Args;
use paddock_cli::{CliError, Report};
use serde_json::{Value, json};
use std::collections::BTreeMap;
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
    /// The name `./dev disk aside` gives it.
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

/// The set-aside folders there may be: beside what lies under a root or in a container of it, in the temp folder the environment names,
/// and wherever a known repository has a worktree that is set aside (the records' repositories, and the one the command stands in).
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
    /// The bytes of those.
    pub bytes: u64,
    /// The report's lines.
    pub text: String,
}

/// Deletes what had its week in `homes` and finishes the deletes that stopped; without `apply` it only says so.
pub fn tidy(homes: &[PathBuf], seen: &Seen<'_>, apply: bool, note: &mut dyn FnMut(&str)) -> Tidied {
    let mut out = Tidied::default();
    let (items, unread) = all_in(homes);
    let mut lines: Vec<String> = unread.into_iter().map(|why| format!("::warning::{why}")).collect();
    for item in &items {
        // per-item: a walk and a delete for each thing that had its week
        match aside::finish(item, seen, apply) {
            Finished::Waits(_) => {}
            Finished::Gone(bytes) => {
                let verb = if apply { "deleted" } else { "would delete" };
                lines.push(format!("{verb} {} ({}, set aside, its week is over)", item.id, gib(bytes)));
                out.finished.push(json!({"id": item.id, "bytes": bytes, "dry_run": !apply}));
                out.bytes += bytes;
            }
            Finished::Stopped(why) => lines.push(format!(
                "::warning::{} was not deleted ({why}); the next clean tries again",
                item.id
            )),
        }
    }
    for line in lines {
        note(&format!("disk clean: {line}"));
        out.text.push_str(&format!("{line}\n"));
    }
    out
}

/// The view: one row for each thing, and the lines for a person. With `name` their week begins.
pub fn view(homes: &[PathBuf], all: bool, name: bool) -> (Vec<Value>, String) {
    let (items, unread) = all_in(homes);
    let now = now_secs();
    if name {
        aside::named(&items, now);
    }
    let (mut rows, mut lines) = (Vec::new(), Vec::new());
    let mut grouped: BTreeMap<String, (usize, u64)> = BTreeMap::new();
    let mut total = 0;
    for item in &items {
        let (at, from, until, say) = match &item.state {
            State::Waits(n, at) => {
                let since = n.named.or(name.then_some(now));
                let until = since.map(|t| format_utc(t + aside::WEEK.as_secs()));
                let say = until.as_ref().map_or_else(|| "not named yet".to_string(), |u| format!("until {u}"));
                (at.clone(), n.from.display().to_string(), until, say)
            }
            State::Going(_) => (item.home.join(&item.id), String::new(), None, "being deleted".to_string()),
            State::Left(_) => continue,
            State::Unknown(why) => (item.home.join(&item.id), String::new(), None, format!("kept: {why}")),
        };
        let bytes = folder_size(&at, std::time::Duration::from_secs(20)).bytes;
        total += bytes;
        let class = match &item.state {
            State::Waits(n, _) => n.class.clone(),
            _ => String::new(),
        };
        if class == "TestTmp" && !all {
            let group = grouped.entry(item.home.display().to_string()).or_default();
            *group = (group.0 + 1, group.1 + bytes);
        } else {
            lines.push((bytes, format!("{}  {}  {say}  from {from}", item.id, gib(bytes))));
        }
        rows.push(json!({"id": item.id, "at": at.display().to_string(), "from": from, "class": class, "bytes": bytes, "until": until, "say": say}));
    }
    // The biggest first.
    lines.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut text: String = lines.into_iter().map(|(_, l)| format!("{l}\n")).collect();
    for (home, (count, bytes)) in grouped {
        text.push_str(&format!(
            "{count} test temp folder(s), {}, in {home} (--all names them)\n",
            gib(bytes)
        ));
    }
    for why in unread {
        text.push_str(&format!("::warning::{why}\n"));
    }
    text.push_str(&if rows.is_empty() {
        "Nothing is set aside.\n".to_string()
    } else {
        format!(
            "Set aside: {}, {}. `./dev disk back <name>` brings one back; a clean deletes it a week after it was named here.\n",
            rows.len(),
            gib(total)
        )
    });
    (rows, text)
}

/// The end of `disk temp --apply`, which has a set-aside folder of its own and perhaps no `disk clean` after it (a CI runner): deletes
/// what had its week there and names the rest.
pub fn of_temp(
    a: &super::temp::TempArgs,
    env: &dyn Fn(&str) -> Option<String>,
    mut report: Report,
    note: &mut dyn FnMut(&str),
) -> Result<Report, CliError> {
    let Some(root) = a.root.clone().or_else(|| super::temp::temp_root(env)).filter(|_| a.apply) else {
        return Ok(report);
    };
    let homes = [root.join(DIR)];
    let week = tidy(&homes, &seen_with(procs::process_folders(), &procs::open_paths), true, note);
    report.text.push_str(&format!("\n{}{}", week.text, view(&homes, false, true).1));
    if let Value::Object(data) = &mut report.data {
        data.insert("finished".into(), json!(week.finished));
    }
    Ok(report)
}

/// One sentence about what waits below `root`, for a full disk: how much, until when, and the biggest.
pub fn waiting(roots: &[PathBuf], containers: &[&str]) -> Option<String> {
    let homes: Vec<PathBuf> = roots
        .iter()
        .flat_map(|r| std::iter::once(r.join(DIR)).chain(containers.iter().map(|c| r.join(c).join(DIR))))
        .collect();
    let (_, unread) = all_in(&homes);
    if let Some(why) = unread.first() {
        return Some(format!("what is set aside is not known: {why}"));
    }
    let (rows, _) = view(&homes, true, false);
    let bytes = |r: &Value| r["bytes"].as_u64().unwrap_or(0);
    let biggest = rows.iter().max_by_key(|r| bytes(r))?;
    let untold = rows.iter().filter(|r| r["until"].is_null()).count();
    let until = rows.iter().filter_map(|r| r["until"].as_str()).max();
    Some(format!(
        "{} set aside hold {}{}; the biggest is {} ({}, {}). They keep their week. `./dev disk aside` names them all; delete by hand what you do not need",
        rows.len(),
        gib(rows.iter().map(bytes).sum()),
        match (until, untold) {
            (Some(u), 0) => format!(", the last until {u}"),
            (_, n) => format!(", {n} of them not named yet"),
        },
        biggest["id"].as_str().unwrap_or("?"),
        gib(bytes(biggest)),
        biggest["from"].as_str().unwrap_or("?"),
    ))
}

fn resolve(common: &CommonArgs, env: &dyn Fn(&str) -> Option<String>) -> Result<Vec<PathBuf>, CliError> {
    let s = Settings::resolve(common, env);
    s.located_roots()?;
    Ok(homes(common, &s, env, &discover(&s).found))
}

/// `disk aside`.
pub fn run(a: &AsideArgs, env: &dyn Fn(&str) -> Option<String>) -> Result<Report, CliError> {
    let (rows, text) = view(&resolve(&a.common, env)?, a.all, true);
    Ok(Report::new(json!({"items": rows}), text))
}

/// `disk back`.
pub fn back(a: &BackArgs, env: &dyn Fn(&str) -> Option<String>) -> Result<Report, CliError> {
    let homes = resolve(&a.common, env)?;
    let look = "`./dev disk aside --all` names what is set aside.";
    let (mut items, unread) = all_in(&homes);
    items.retain(|i| i.id == a.id);
    let item = match items.as_slice() {
        [one] => one,
        [] => {
            let why = unread.first().map_or(String::new(), |w| format!(" ({w})"));
            return Err(CliError::refused(format!("Nothing named {} is set aside{why}.", a.id)).with_hint(look));
        }
        several => {
            // Two folders of ours may each have one of that name.
            let places: Vec<String> = several.iter().map(|i| i.home.display().to_string()).collect();
            return Err(CliError::refused(format!("{} is in {}.", a.id, places.join(" and "))).with_hint("Move the one you need by hand."));
        }
    };
    let to =
        a.to.as_ref()
            .map(std::path::absolute)
            .transpose()
            .map_err(|e| CliError::usage(e.to_string()))?;
    let b = aside::back(item, to.as_deref())
        .map_err(|why| CliError::failure(format!("{} was not brought back: {why}.", a.id)).with_hint(look))?;
    let branch = b.branch.as_ref().map_or(String::new(), |b| format!(" on branch {b}"));
    let note = if b.note.is_empty() {
        String::new()
    } else {
        format!(" Note: {}.", b.note)
    };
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

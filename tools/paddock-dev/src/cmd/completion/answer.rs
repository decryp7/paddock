// ci-runs-reader: offers the newest runs to a person who types a command, with no pass/fail on a commit
use crate::ci_runs::{
    SERVER,
    client::{Client, RunInfo},
    token,
};
use crate::ci_server::REPO;
use crate::cmd::{Flow, Io};
use crate::completion::{Fits, Kind, Offer, beginning, fits, lines};
use crate::log_text::eline;
use crate::roadmap;
use crate::wait::CurlUntil;
use crate::worktree::git::Repo;
use devkit_roadmap::Roadmap;
use std::path::Path;
use std::time::Duration;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;

/// A person waits at the keyboard: the list of runs is there by then, or the answer says that it is not.
const MOST: Duration = Duration::from_secs(3);

/// What the shell asks at Tab: the words that fit at the end of a line. Not for people.
#[derive(clap::Args)]
#[command(hide = true)]
pub(crate) struct Args {
    /// The words behind `./dev`, the last one as far as it is typed.
    #[arg(last = true)]
    words: Vec<String>,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let answer = match fits(crate::cli::tree(), &args.words) {
        Fits::Words(found) => lines(&found),
        Fits::Value { kind, before, part } => match look_up(kind, &part) {
            Ok(all) => match beginning(all, &before, &part) {
                found if found.is_empty() => format!("{}\n", nothing(kind)),
                found => lines(&found),
            },
            // A line without a tab: the shell shows it.
            Err(why) => format!("{}\n", crate::log_text::plain(&why)),
        },
    };
    match io.out.write_all(answer.as_bytes()) {
        Ok(()) => Flow::Exit(0),
        Err(e) => {
            eline(&format!("dev: the answer could not be written: {e}"));
            Flow::Exit(1)
        }
    }
}

fn nothing(kind: Kind) -> &'static str {
    match kind {
        Kind::Entry => "No entry of the roadmap begins like that.",
        Kind::Branch => "No branch begins like that.",
        Kind::Run => "None of the newest runs begins like that.",
    }
}

fn look_up(kind: Kind, part: &str) -> Result<Vec<Offer>, String> {
    let repo = || Repo::discover(Path::new(".")).map_err(|e| e.to_string());
    match kind {
        Kind::Entry => {
            let store = roadmap::find(&repo()?).map_err(|e| e.text())?;
            let store = store.ok_or("This repository has no roadmap.")?;
            let seen = store.read().map_err(|e| roadmap::told(e).text())?;
            Ok(entries(&seen.roadmap, part))
        }
        Kind::Branch => {
            let format = "--format=%(refname)%09%(contents:subject)";
            let order = "--sort=-committerdate";
            let git = repo()?.git();
            let refs = git.text(&["for-each-ref", order, format, "refs/heads", "refs/remotes/origin"]);
            Ok(branches(&refs.map_err(|e| e.to_string())?))
        }
        Kind::Run => {
            let token = token().map_err(|e| e.text())?;
            let mut http = CurlUntil::after(MOST);
            let page = Client::new(&mut http, SERVER, REPO, &token).runs_page(1)?;
            let run = |r: &RunInfo| {
                let state = if r.conclusion.is_empty() { &r.status } else { &r.conclusion };
                Offer {
                    word: r.id.to_string(),
                    about: format!("{} {state}, {}: {}", r.workflow(), r.head_branch, r.title),
                }
            };
            Ok(page.runs.iter().map(run).collect())
        }
    }
}

/// The open entries in the order of work. The finished ones come with the first digit: there are too many to read through.
fn entries(map: &Roadmap, part: &str) -> Vec<Offer> {
    let finished: &[_] = if part.is_empty() { map.finished() } else { map.finished() };
    let all = map.open().iter().chain(finished.iter().rev());
    all.map(|e| Offer {
        word: e.id.to_string(),
        about: e.title.clone(),
    })
    .collect()
}

/// The branches here and on origin, each once, out of lines of the full name, a tab and the last subject.
fn branches(refs: &str) -> Vec<Offer> {
    let mut seen = std::collections::HashSet::new();
    let named = refs.lines().filter_map(|line| {
        let (name, about) = line.split_once('\t')?;
        let word = name
            .strip_prefix("refs/heads/")
            .or_else(|| name.strip_prefix("refs/remotes/origin/"))?;
        (word != "HEAD").then(|| Offer {
            word: word.to_string(),
            about: about.to_string(),
        })
    });
    named.filter(|o| seen.insert(o.word.clone())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_entries_come_with_the_first_digit() {
        let entry = |id: u32, state: &str| -> devkit_roadmap::Entry {
            let text = format!("id = {id}\ntitle = \"title {id}\"\nstate = \"{state}\"\nadded = 2026-12-01\n");
            toml::from_str(&text).unwrap()
        };
        let map = Roadmap::new(
            vec![entry(12, "next"), entry(3, "inbox")],
            vec![entry(1, "done"), entry(10, "done")],
        );
        let words = |part: &str| -> Vec<String> { entries(&map, part).into_iter().map(|o| o.word).collect() };
        assert_eq!(words(""), ["12", "3"]);
        assert_eq!(words("1"), ["12", "3", "10", "1"]);
        assert_eq!(entries(&map, "")[0].about, "title 12");
    }

    #[test]
    fn a_branch_is_named_once_as_a_command_takes_it() {
        let refs = "refs/remotes/origin/fix/a\tfix: one\nrefs/heads/fix/a\tfix: one\nrefs/remotes/origin/HEAD\tx\nrefs/heads/b\t\n";
        let found: Vec<(String, String)> = branches(refs).into_iter().map(|o| (o.word, o.about)).collect();
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(found, [pair("fix/a", "fix: one"), pair("b", "")]);
    }
}

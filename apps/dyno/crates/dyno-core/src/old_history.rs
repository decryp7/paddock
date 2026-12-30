//! What became of the history of the Dyno that was installed before this one (roadmap 937). The agent copies it once, at a start; the window
//! shows the answer in Health.

use crate::time::Timestamp;
use serde::{Deserialize, Serialize};

/// The answer.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OldHistory {
    /// Nobody looked: this agent runs on a folder that somebody named for it, or it can keep nothing on the disk.
    #[default]
    NotLooked,
    /// This user has no history of an earlier Dyno.
    NoOldDyno,
    /// It was copied, now or at an earlier start. What the earlier Dyno measures after that stays with it.
    TakenOver(TakenOver),
    /// It is there and could not be copied. Nothing of it was kept; the next start tries again.
    Failed(NotTaken),
    /// Whether there is one could not be found out. The next start looks again.
    NotKnown {
        /// What the system said.
        why: String,
    },
}

/// What was copied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakenOver {
    /// When.
    pub at: Timestamp,
    /// The newest measurement in it: the copied history reaches to here. `None`: it holds no measurements.
    pub until: Option<Timestamp>,
    /// The tables, each with its number of rows.
    pub rows: Vec<TableRows>,
    /// Tables that the earlier Dyno did not have yet.
    pub missing: Vec<String>,
    /// Tables of it that this Dyno doesn't know, and so left behind.
    pub unknown: Vec<String>,
    /// The files beside the database.
    pub files: Vec<TakenFile>,
    /// How many lists of internet addresses are off now, because the address to fetch them from may have held a key.
    pub lists_without_key: u32,
    /// How many plugins the earlier Dyno had: they are programs of others and stay behind. `None`: not known.
    pub plugins: Option<u32>,
}

/// One copied table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableRows {
    /// Its name.
    pub table: String,
    /// How many rows came along.
    pub rows: u64,
}

/// A file that comes along.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakenFile {
    /// Its name.
    pub name: String,
    /// What became of it.
    pub became: FileBecame,
}

/// What became of a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileBecame {
    /// It was copied.
    Copied,
    /// The earlier Dyno has none.
    NotThere,
    /// This Dyno has one of its own, which stays.
    OwnKept,
    /// It can't be used, and why.
    Unusable(String),
}

/// Why a history that is there was not copied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotTaken {
    /// The earlier Dyno was writing all the time.
    Busy,
    /// It was stopped in the middle and left changes that only it can finish.
    NotFinished,
    /// A newer Dyno wrote it, with this form.
    Newer(i64),
    /// The file is damaged.
    Damaged(String),
    /// It isn't in a form that a Dyno wrote.
    OtherForm(String),
    /// Something else, for example a full disk.
    Other(String),
}

/// A line for the user, and what to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Told {
    /// What is wrong.
    pub what: String,
    /// The next step.
    pub next: &'static str,
}

impl OldHistory {
    /// What the user can bring along by hand, in sentences. Empty: nothing.
    pub fn left_to_do(&self) -> Vec<String> {
        let OldHistory::TakenOver(taken) = self else {
            return Vec::new();
        };
        let mut left = Vec::new();
        match taken.plugins {
            Some(0) => {}
            Some(1) => left.push("The earlier Dyno had 1 plugin, which did not come along. Install it here again if you want it.".into()),
            Some(n) => left.push(format!("The earlier Dyno had {n} plugins, which did not come along. Install them here again if you want them.")),
            None => left.push("Plugins of the earlier Dyno don't come along, and it is not known whether it had any. Install them here again if you want them.".into()),
        }
        match taken.lists_without_key {
            0 => {}
            1 => left.push("1 list of addresses is off, because the address to fetch it from may have held a key. Enter that address again.".into()),
            n => left.push(format!("{n} lists of addresses are off, because the addresses to fetch them from may have held a key. Enter those addresses again.")),
        }
        for file in &taken.files {
            if let FileBecame::Unusable(why) = &file.became {
                left.push(format!("The earlier Dyno's file {} did not come along: {why}", file.name));
            }
        }
        left
    }

    /// What the user has to know. `None`: nothing is wrong.
    pub fn problem(&self) -> Option<Told> {
        const TRY_AGAIN: &str = "Dyno tries again when it starts the next time. The earlier history stays where it is.";
        const FINISH: &str = "Start the earlier Dyno once and quit it. Then start this one again.";
        let (what, next) = match self {
            OldHistory::NotLooked | OldHistory::NoOldDyno | OldHistory::TakenOver(_) => return None,
            OldHistory::NotKnown { why } => (format!("It is not known whether an earlier Dyno left a history: {why}"), TRY_AGAIN),
            OldHistory::Failed(why) => match why {
                NotTaken::Busy => (
                    "The history of the earlier Dyno was not copied, because it was in use.".into(),
                    TRY_AGAIN,
                ),
                NotTaken::NotFinished => (
                    "The history of the earlier Dyno was not copied: the earlier Dyno was stopped before it had saved everything.".into(),
                    FINISH,
                ),
                NotTaken::Newer(form) => (
                    format!("The history of the earlier Dyno was not copied: a newer Dyno wrote it (form {form})."),
                    "Install the newest Dyno.",
                ),
                NotTaken::Damaged(why) => (
                    format!("The history of the earlier Dyno was not copied, because its file is damaged: {why}"),
                    FINISH,
                ),
                NotTaken::OtherForm(why) => (
                    format!("The history of the earlier Dyno was not copied: this Dyno can't read its form ({why})."),
                    FINISH,
                ),
                NotTaken::Other(why) => (format!("The history of the earlier Dyno was not copied: {why}"), TRY_AGAIN),
            },
        };
        Some(Told { what, next })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taken() -> TakenOver {
        TakenOver {
            at: Timestamp(2),
            until: Some(Timestamp(1)),
            rows: Vec::new(),
            missing: vec!["power_events".into()],
            unknown: Vec::new(),
            files: Vec::new(),
            lists_without_key: 0,
            plugins: Some(0),
        }
    }

    #[test]
    fn what_did_not_come_along_is_named_with_its_number() {
        let left = |change: fn(&mut TakenOver)| {
            let mut taken = taken();
            change(&mut taken);
            OldHistory::TakenOver(taken).left_to_do().join(" ")
        };
        assert_eq!(left(|_| {}), "");
        assert_eq!(OldHistory::NoOldDyno.left_to_do().len(), 0);
        assert!(left(|t| t.plugins = Some(1)).contains("had 1 plugin,"));
        assert!(left(|t| t.plugins = Some(3)).contains("had 3 plugins,"));
        assert!(left(|t| t.plugins = None).contains("not known whether it had any"));
        assert!(left(|t| t.lists_without_key = 1).starts_with("1 list of"));
        assert!(left(|t| t.lists_without_key = 2).starts_with("2 lists of"));
        let damaged = left(|t| {
            t.files = vec![
                TakenFile {
                    name: "a.json".into(),
                    became: FileBecame::Copied,
                },
                TakenFile {
                    name: "b.json".into(),
                    became: FileBecame::Unusable("it is damaged".into()),
                },
            ];
        });
        assert_eq!(damaged, "The earlier Dyno's file b.json did not come along: it is damaged");
    }

    #[test]
    fn only_what_went_wrong_is_a_problem() {
        for fine in [OldHistory::NotLooked, OldHistory::NoOldDyno, OldHistory::TakenOver(taken())] {
            assert_eq!(fine.problem(), None);
        }
        let failed = |why| OldHistory::Failed(why).problem().unwrap();
        let text = || "disk full".to_string();
        assert!(failed(NotTaken::Busy).what.ends_with("because it was in use."));
        assert!(failed(NotTaken::NotFinished).next.starts_with("Start the earlier Dyno once"));
        assert!(failed(NotTaken::Newer(9)).what.contains("form 9"));
        for why in [NotTaken::Damaged(text()), NotTaken::OtherForm(text()), NotTaken::Other(text())] {
            assert!(failed(why).what.contains("disk full"));
        }
        let unknown = OldHistory::NotKnown { why: text() }.problem().unwrap();
        assert!(unknown.what.contains("not known") && unknown.what.contains("disk full"));
    }
}

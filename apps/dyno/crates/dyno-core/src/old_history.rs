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
    /// It is there and could not be copied. Nothing of the database was kept; the next start tries again.
    Failed(Failed),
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
    /// The folder of the earlier Dyno.
    pub folder: String,
    /// The tables, each with its number of rows.
    pub rows: Vec<TableRows>,
    /// Tables that the earlier Dyno did not have yet.
    pub missing: Vec<String>,
    /// Tables of it that this Dyno doesn't know, and so left behind.
    pub unknown: Vec<String>,
    /// Databases that the earlier Dyno could not read itself and put aside, by their names. They did not come along.
    pub set_aside: Vec<String>,
    /// How many planned wakes came along, each switched off.
    pub wakes: u32,
    /// How many Wake-on-LAN devices the earlier Dyno has. They stay with it.
    pub wol_devices: u32,
    /// What became of the files beside the database.
    pub files: TakenFiles,
    /// Whether the user has seen [`OldHistory::to_tell`].
    pub seen: bool,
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

/// What became of the files beside the database.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TakenFiles {
    /// Each file.
    pub files: Vec<TakenFile>,
    /// What was on in the copied settings and is off now.
    pub switched_off: Vec<SwitchedOff>,
    /// How many lists of internet addresses are off now, because the address to fetch them from may have held a key.
    pub lists_without_key: u32,
    /// How many plugins the earlier Dyno had: they are programs of others and stay behind. `None`: not known.
    pub plugins: Option<u32>,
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

/// A setting that starts or stops something by itself. It comes along switched off, because the earlier Dyno may still do the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SwitchedOff {
    /// Dyno starts at login.
    StartAtLogin,
    /// The computer sleeps, hibernates or shuts down when it is idle.
    SleepWhenIdle,
    /// The computer sleeps, hibernates or shuts down at a time of day.
    SleepAtATime,
    /// Dyno wakes the computer at planned times.
    PlannedWakes,
}

impl SwitchedOff {
    const fn words(self) -> &'static str {
        match self {
            SwitchedOff::StartAtLogin => "start at login",
            SwitchedOff::SleepWhenIdle => "sleep when idle",
            SwitchedOff::SleepAtATime => "sleep at a time of day",
            SwitchedOff::PlannedWakes => "planned wakes",
        }
    }
}

/// A history that is there and was not copied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Failed {
    /// Why.
    pub why: NotTaken,
    /// The folder of the earlier Dyno.
    pub folder: String,
    /// What became of the files beside the database: they come along even so.
    pub files: TakenFiles,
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
    /// The earlier Dyno put a damaged file aside, under these names, and has measured nothing since.
    SetAside(Vec<String>),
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
    pub next: String,
}

impl OldHistory {
    /// Everything that stayed behind or is switched off now, in sentences: the one place for it. Health shows it until the user has seen it;
    /// from then on it is empty.
    pub fn to_tell(&self) -> Vec<String> {
        let mut tell = Vec::new();
        let files = match self {
            OldHistory::TakenOver(taken) if !taken.seen => {
                taken.tell(&mut tell);
                &taken.files
            }
            OldHistory::Failed(failed) => &failed.files,
            _ => return tell,
        };
        files.tell(&mut tell);
        tell
    }

    /// What the user has to know. `None`: nothing is wrong.
    pub fn problem(&self) -> Option<Told> {
        const TRY_AGAIN: &str = "Dyno tries again when it starts the next time. The earlier history stays where it is.";
        let Failed { why, folder, .. } = match self {
            OldHistory::NotLooked | OldHistory::NoOldDyno | OldHistory::TakenOver(_) => return None,
            OldHistory::NotKnown { why } => {
                return Some(Told {
                    what: format!("It is not known whether an earlier Dyno left a history: {why}"),
                    next: TRY_AGAIN.into(),
                })
            }
            OldHistory::Failed(failed) => failed,
        };
        // The earlier Dyno repairs nothing: it puts a file that it can't read aside and begins an empty one.
        let stays = format!(
            "The file dyno.db stays in {folder}. If you have a backup of it, quit the earlier Dyno and put the backup there. Dyno tries again when it starts the next time. If you don't need this history, delete the file."
        );
        let (what, next) = match why {
            NotTaken::Busy => ("it was in use.".into(), TRY_AGAIN.into()),
            NotTaken::NotFinished => (
                "the earlier Dyno was stopped before it had saved everything.".into(),
                "Start the earlier Dyno once and quit it. Then start this one again.".into(),
            ),
            NotTaken::Newer(form) => (format!("a newer Dyno wrote it (form {form})."), "Install the newest Dyno.".into()),
            NotTaken::Damaged(why) => (format!("its file is damaged ({why})."), stays),
            NotTaken::SetAside(names) => (
                "its file is damaged. The earlier Dyno put it aside and has measured nothing since.".into(),
                format!(
                    "The damaged file stays in {folder} as {}. If you have a backup of dyno.db, quit the earlier Dyno and put the backup there. Dyno tries again when it starts the next time. If you don't need this history, delete the damaged file.",
                    names.join(", ")
                ),
            ),
            NotTaken::OtherForm(why) => (format!("this Dyno can't read its form ({why})."), stays),
            NotTaken::Other(why) => (why.clone(), TRY_AGAIN.into()),
        };
        Some(Told {
            what: format!("The history of the earlier Dyno was not copied: {what}"),
            next,
        })
    }
}

impl TakenOver {
    fn tell(&self, tell: &mut Vec<String>) {
        if !self.set_aside.is_empty() {
            tell.push(format!(
                "A part of the earlier Dyno's history did not come along, because it is damaged. The earlier Dyno put it aside as {} in {}.",
                self.set_aside.join(", "),
                self.folder
            ));
        }
        let devices = match self.wol_devices {
            0 => "Wake-on-LAN devices, passwords and keys of AI programs stay with the earlier Dyno. It has no such devices.".into(),
            1 => "Wake-on-LAN devices, passwords and keys of AI programs stay with the earlier Dyno. It has 1 such device; add it here again."
                .into(),
            n => format!(
                "Wake-on-LAN devices, passwords and keys of AI programs stay with the earlier Dyno. It has {n} such devices; add them here again."
            ),
        };
        tell.push(devices);
        match self.wakes {
            0 => {}
            1 => tell.push("1 planned wake came along, switched off and without the devices it woke. Switch it on if you want it.".into()),
            n => tell.push(format!(
                "{n} planned wakes came along, switched off and without the devices they woke. Switch on those you want."
            )),
        }
    }
}

impl TakenFiles {
    fn tell(&self, tell: &mut Vec<String>) {
        if !self.switched_off.is_empty() {
            let off: Vec<_> = self.switched_off.iter().map(|off| off.words()).collect();
            tell.push(format!(
                "These were on in the earlier Dyno and are off here until you switch them on: {}.",
                off.join(", ")
            ));
        }
        match self.plugins {
            Some(0) => {}
            Some(1) => tell.push("The earlier Dyno had 1 plugin, which did not come along. Install it here again if you want it.".into()),
            Some(n) => tell.push(format!(
                "The earlier Dyno had {n} plugins, which did not come along. Install them here again if you want them."
            )),
            None => tell.push("Plugins of the earlier Dyno don't come along, and it is not known whether it had any. Install them here again if you want them.".into()),
        }
        match self.lists_without_key {
            0 => {}
            1 => tell.push("1 list of addresses is off, because the address to fetch it from may have held a key. Enter that address again.".into()),
            n => tell.push(format!("{n} lists of addresses are off, because the addresses to fetch them from may have held a key. Enter those addresses again.")),
        }
        for file in &self.files {
            if let FileBecame::Unusable(why) = &file.became {
                tell.push(format!("The earlier Dyno's file {} did not come along: {why}", file.name));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taken() -> TakenOver {
        TakenOver {
            at: Timestamp(2),
            until: Some(Timestamp(1)),
            folder: "/earlier".into(),
            rows: Vec::new(),
            missing: vec!["power_events".into()],
            unknown: Vec::new(),
            set_aside: Vec::new(),
            wakes: 0,
            wol_devices: 0,
            files: TakenFiles {
                plugins: Some(0),
                ..Default::default()
            },
            seen: false,
        }
    }

    fn failed(why: NotTaken) -> OldHistory {
        OldHistory::Failed(Failed {
            why,
            folder: "/earlier".into(),
            files: taken().files,
        })
    }

    #[test]
    fn what_did_not_come_along_is_named_with_its_number() {
        let tell = |change: fn(&mut TakenOver)| {
            let mut taken = taken();
            change(&mut taken);
            OldHistory::TakenOver(taken).to_tell()
        };
        let devices = "Wake-on-LAN devices, passwords and keys of AI programs stay with the earlier Dyno. It has";
        assert_eq!(tell(|_| {}), [format!("{devices} no such devices.")]);
        assert_eq!(
            tell(|t| t.wol_devices = 1),
            [format!("{devices} 1 such device; add it here again.")]
        );
        assert_eq!(
            tell(|t| t.wol_devices = 4),
            [format!("{devices} 4 such devices; add them here again.")]
        );
        assert_eq!(OldHistory::NoOldDyno.to_tell().len(), 0);
        let last = |change| tell(change).pop().unwrap();
        assert!(last(|t| t.wakes = 1).starts_with("1 planned wake came along, switched off"));
        assert!(last(|t| t.wakes = 2).starts_with("2 planned wakes came along, switched off"));
        assert!(last(|t| t.files.plugins = Some(1)).contains("had 1 plugin,"));
        assert!(last(|t| t.files.plugins = Some(3)).contains("had 3 plugins,"));
        assert!(last(|t| t.files.plugins = None).contains("not known whether it had any"));
        assert!(last(|t| t.files.lists_without_key = 1).starts_with("1 list of"));
        assert!(last(|t| t.files.lists_without_key = 2).starts_with("2 lists of"));
        assert_eq!(
            last(|t| {
                t.files.switched_off = vec![
                    SwitchedOff::StartAtLogin,
                    SwitchedOff::SleepWhenIdle,
                    SwitchedOff::SleepAtATime,
                    SwitchedOff::PlannedWakes,
                ];
            }),
            "These were on in the earlier Dyno and are off here until you switch them on: start at login, sleep when idle, sleep at a time of day, planned wakes."
        );
        let aside = tell(|t| t.set_aside = vec!["dyno.damaged-7".into()]);
        assert!(
            aside[0].contains("damaged") && aside[0].ends_with("as dyno.damaged-7 in /earlier."),
            "{aside:?}"
        );
        let damaged = tell(|t| {
            t.files.files = vec![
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
        assert_eq!(damaged[1..], ["The earlier Dyno's file b.json did not come along: it is damaged"]);
    }

    #[test]
    fn what_was_seen_is_not_told_again() {
        let mut all = taken();
        all.wakes = 2;
        all.files.plugins = Some(1);
        assert_eq!(OldHistory::TakenOver(all.clone()).to_tell().len(), 3);
        all.seen = true;
        assert_eq!(OldHistory::TakenOver(all).to_tell().len(), 0);
    }

    /// The files come along also when the database can't yet.
    #[test]
    fn a_history_that_was_not_copied_names_what_is_switched_off_already() {
        let OldHistory::Failed(mut all) = failed(NotTaken::Newer(9)) else {
            unreachable!()
        };
        assert_eq!(OldHistory::Failed(all.clone()).to_tell().len(), 0);
        all.files.switched_off = vec![SwitchedOff::StartAtLogin];
        assert_eq!(OldHistory::Failed(all).to_tell().len(), 1);
    }

    #[test]
    fn only_what_went_wrong_is_a_problem() {
        for fine in [OldHistory::NotLooked, OldHistory::NoOldDyno, OldHistory::TakenOver(taken())] {
            assert_eq!(fine.problem(), None);
        }
        let failed = |why| failed(why).problem().unwrap();
        let text = || "disk full".to_string();
        assert!(failed(NotTaken::Busy).what.ends_with("it was in use."));
        assert!(failed(NotTaken::Newer(9)).what.contains("form 9"));
        for why in [NotTaken::Damaged(text()), NotTaken::OtherForm(text()), NotTaken::Other(text())] {
            assert!(failed(why).what.contains("disk full"));
        }
        let unknown = OldHistory::NotKnown { why: text() }.problem().unwrap();
        assert!(unknown.what.contains("not known") && unknown.what.contains("disk full"));
    }

    /// The earlier Dyno puts a file that it can't read aside and begins an empty one, so nobody is told to start it for that.
    #[test]
    fn nobody_is_sent_to_the_earlier_dyno_with_a_file_that_it_cannot_read() {
        let next = |why| failed(why).problem().unwrap().next;
        assert!(next(NotTaken::NotFinished).starts_with("Start the earlier Dyno once"));
        for why in [
            NotTaken::Damaged("x".into()),
            NotTaken::OtherForm("x".into()),
            NotTaken::SetAside(vec!["dyno.damaged-7".into()]),
        ] {
            let next = next(why);
            assert!(!next.to_lowercase().contains("start the earlier"), "{next}");
            assert!(next.contains("/earlier") && next.contains("tries again"), "{next}");
        }
        assert!(next(NotTaken::SetAside(vec!["dyno.damaged-7".into()])).contains("dyno.damaged-7"));
    }
}

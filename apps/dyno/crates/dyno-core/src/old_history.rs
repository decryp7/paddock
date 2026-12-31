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
    /// How many rules of alarms the user silenced in the earlier Dyno. They stay silent here.
    #[serde(default)]
    pub muted: u32,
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
    /// The earlier Dyno's quiet hours held back critical alarms too. Here nothing does (roadmap 1968).
    pub critical_heard: bool,
    /// How many lists of internet addresses are off now, because the address to fetch them from may have held a key.
    pub lists_without_key: u32,
    /// How many plugins the earlier Dyno had: they are programs of others and stay behind. `None`: not known.
    pub plugins: Option<u32>,
    /// This Dyno's own folder for plugins.
    pub plugins_go_to: String,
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
    fn tell(self) -> Behind {
        let (what, again) = match self {
            SwitchedOff::StartAtLogin => ("Start at login", Again::StartAtLogin),
            SwitchedOff::SleepWhenIdle => ("Sleep when idle", Again::SleepAndShutDown),
            SwitchedOff::SleepAtATime => ("Sleep at a time of day", Again::SleepAndShutDown),
            SwitchedOff::PlannedWakes => ("Waking at planned times", Again::Schedule),
        };
        Behind::at(
            again,
            format!("{what} was on in the earlier Dyno. It is off here until you switch it on."),
        )
    }
}

/// Something that stayed behind or is switched off now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Behind {
    /// What it is, and what the user can do.
    pub what: String,
    /// Where it is set again.
    pub again: Option<Again>,
}

impl Behind {
    fn at(again: Again, what: impl Into<String>) -> Self {
        Self {
            what: what.into(),
            again: Some(again),
        }
    }

    fn only(what: impl Into<String>) -> Self {
        Self {
            what: what.into(),
            again: None,
        }
    }
}

/// A place in Dyno where something is set again. The window knows the way there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Again {
    /// Whether Dyno starts at login.
    StartAtLogin,
    /// When the computer sleeps or shuts down.
    SleepAndShutDown,
    /// The planned wakes.
    Schedule,
    /// The computers that Dyno wakes.
    WakeDevices,
    /// The switches and keys of AI programs.
    AiAccess,
    /// The lists of internet addresses.
    IpLists,
    /// The rules of the alarms.
    AlarmRules,
}

impl Again {
    /// Every place.
    pub const ALL: [Again; 7] = [
        Again::StartAtLogin,
        Again::SleepAndShutDown,
        Again::Schedule,
        Again::WakeDevices,
        Again::AiAccess,
        Again::IpLists,
        Again::AlarmRules,
    ];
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
    pub fn to_tell(&self) -> Vec<Behind> {
        let mut tell = Vec::new();
        let (files, folder) = match self {
            OldHistory::TakenOver(taken) if !taken.seen => {
                taken.tell(&mut tell);
                (&taken.files, &taken.folder)
            }
            OldHistory::Failed(failed) => {
                tell.push(Behind::only(
                    "Planned wakes, Wake-on-LAN devices, silenced alarms and AI access did not come along either.",
                ));
                (&failed.files, &failed.folder)
            }
            _ => return tell,
        };
        files.tell(folder, &mut tell);
        tell
    }

    /// What became of the files, where there is something to say of them.
    pub fn files_mut(&mut self) -> Option<&mut TakenFiles> {
        match self {
            OldHistory::TakenOver(taken) => Some(&mut taken.files),
            OldHistory::Failed(failed) => Some(&mut failed.files),
            _ => None,
        }
    }

    /// What the user has to know. `None`: nothing is wrong.
    pub fn problem(&self) -> Option<Told> {
        // Nobody is told to change anything in the old folder: such advice led to losses twice. Who puts a backup there knows how.
        const GOES_ON: &str =
            "Dyno goes on without it. Nothing in the earlier Dyno's folder was changed, and Dyno looks there again at each start.";
        let Failed { why, folder, .. } = match self {
            OldHistory::NotLooked | OldHistory::NoOldDyno | OldHistory::TakenOver(_) => return None,
            OldHistory::NotKnown { why } => {
                return Some(Told {
                    what: format!("It is not known whether an earlier Dyno left a history: {why}"),
                    next: GOES_ON.into(),
                })
            }
            OldHistory::Failed(failed) => failed,
        };
        let lies = |names: &str| format!("The file lies in {folder} as {names}. {GOES_ON}");
        let (what, next) = match why {
            NotTaken::Busy => ("it was in use.".into(), GOES_ON.into()),
            NotTaken::NotFinished => (
                "the earlier Dyno was stopped before it had saved everything.".into(),
                "Start the earlier Dyno once and quit it. Then start this one again.".into(),
            ),
            NotTaken::Newer(form) => (format!("a newer Dyno wrote it (form {form})."), "Install the newest Dyno.".into()),
            NotTaken::Damaged(why) => (format!("its file is damaged ({why})."), lies("dyno.db")),
            NotTaken::SetAside(names) => (
                "its file is damaged. The earlier Dyno put it aside and has measured nothing since.".into(),
                lies(&names.join(", ")),
            ),
            NotTaken::OtherForm(why) => (format!("this Dyno can't read its form ({why})."), lies("dyno.db")),
            NotTaken::Other(why) => (why.clone(), GOES_ON.into()),
        };
        Some(Told {
            what: format!("The history of the earlier Dyno was not copied: {what}"),
            next,
        })
    }
}

impl TakenOver {
    fn tell(&self, tell: &mut Vec<Behind>) {
        if !self.set_aside.is_empty() {
            tell.push(Behind::only(format!(
                "A part of the earlier Dyno's history did not come along, because it is damaged. The earlier Dyno put it aside as {} in {}.",
                self.set_aside.join(", "),
                self.folder
            )));
        }
        const STAYS: &str = "Wake-on-LAN devices and their passwords stay with the earlier Dyno.";
        tell.push(match self.wol_devices {
            0 => Behind::only(format!("{STAYS} It has no such devices.")),
            1 => Behind::at(Again::WakeDevices, format!("{STAYS} It has 1 such device. Add it here again.")),
            n => Behind::at(Again::WakeDevices, format!("{STAYS} It has {n} such devices. Add them here again.")),
        });
        tell.push(Behind::at(
            Again::AiAccess,
            "The switches and keys of AI access stay with the earlier Dyno. If you use it, set it up again.",
        ));
        match self.wakes {
            0 => {}
            1 => tell.push(Behind::at(
                Again::Schedule,
                "1 planned wake came along, switched off and without the devices it woke. Switch it on if you want it.",
            )),
            n => tell.push(Behind::at(
                Again::Schedule,
                format!("{n} planned wakes came along, switched off and without the devices they woke. Switch on those you want."),
            )),
        }
        match self.muted {
            0 => {}
            1 => tell.push(Behind::at(Again::AlarmRules, "1 alarm rule that you silenced stays silent.")),
            n => tell.push(Behind::at(
                Again::AlarmRules,
                format!("{n} alarm rules that you silenced stay silent."),
            )),
        }
    }
}

impl TakenFiles {
    fn tell(&self, folder: &str, tell: &mut Vec<Behind>) {
        tell.extend(self.switched_off.iter().map(|off| off.tell()));
        if self.critical_heard {
            tell.push(Behind::only(
                "Critical alarms are always announced, in quiet hours too. In the earlier Dyno you had switched that off.",
            ));
        }
        // Settings only shows plugins; they are added by hand (docs/plugins.md).
        let copies = |what: &str| {
            format!(
                "To have {what} here, copy its folder from the folder plugins in {folder} to {}, and start Dyno again.",
                self.plugins_go_to
            )
        };
        match self.plugins {
            Some(0) => {}
            Some(1) => tell.push(Behind::only(format!(
                "The earlier Dyno had 1 plugin, which did not come along. {}",
                copies("it")
            ))),
            Some(n) => tell.push(Behind::only(format!(
                "The earlier Dyno had {n} plugins, which did not come along. {}",
                copies("one")
            ))),
            None => tell.push(Behind::only(format!(
                "Plugins of the earlier Dyno don't come along, and it is not known whether it had any. {}",
                copies("one")
            ))),
        }
        match self.lists_without_key {
            0 => {}
            1 => tell.push(Behind::at(
                Again::IpLists,
                "1 list of addresses is off, because the address to fetch it from may have held a key. Add the list again with its whole address, and remove the one that is off.",
            )),
            n => tell.push(Behind::at(
                Again::IpLists,
                format!("{n} lists of addresses are off, because the addresses to fetch them from may have held a key. Add the lists again with their whole addresses, and remove those that are off."),
            )),
        }
        for file in &self.files {
            if let FileBecame::Unusable(why) = &file.became {
                tell.push(Behind::only(format!(
                    "The earlier Dyno's file {} did not come along: {why}",
                    file.name
                )));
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
            muted: 0,
            files: TakenFiles {
                plugins: Some(0),
                plugins_go_to: "/own/plugins".into(),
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

    /// What is told of a history with this change.
    fn tell(change: impl Fn(&mut TakenOver)) -> Vec<Behind> {
        let mut taken = taken();
        change(&mut taken);
        OldHistory::TakenOver(taken).to_tell()
    }

    #[test]
    fn what_did_not_come_along_is_named_with_its_number_and_its_place() {
        let always = tell(|_| {});
        let devices = "Wake-on-LAN devices and their passwords stay with the earlier Dyno. It has";
        assert_eq!(always[0], Behind::only(format!("{devices} no such devices.")));
        assert!(always[1].what.starts_with("The switches and keys of AI access"));
        assert_eq!((always[1].again, always.len()), (Some(Again::AiAccess), 2));
        for (count, words) in [(1, "1 such device."), (4, "4 such devices.")] {
            let told = &tell(|t| t.wol_devices = count)[0];
            assert!(told.what.starts_with(&format!("{devices} {words}")), "{told:?}");
            assert_eq!(told.again, Some(Again::WakeDevices));
        }
        assert_eq!(OldHistory::NoOldDyno.to_tell(), []);
        type Change = fn(&mut TakenOver, u32);
        let counted: [(Change, [&str; 2], Option<Again>); 4] = [
            (
                |t, n| t.wakes = n,
                ["1 planned wake came", "2 planned wakes came"],
                Some(Again::Schedule),
            ),
            (
                |t, n| t.muted = n,
                ["1 alarm rule that", "2 alarm rules that"],
                Some(Again::AlarmRules),
            ),
            (
                |t, n| t.files.lists_without_key = n,
                ["1 list of", "2 lists of"],
                Some(Again::IpLists),
            ),
            (
                |t, n| t.files.plugins = Some(n),
                ["The earlier Dyno had 1 plugin,", "The earlier Dyno had 2 plugins,"],
                None,
            ),
        ];
        for (change, words, again) in counted {
            for (n, words) in [1, 2].into_iter().zip(words) {
                let told = tell(|t| change(t, n));
                assert_eq!((told.len(), told[2].again), (3, again));
                assert!(told[2].what.starts_with(words), "{told:?}");
            }
        }
        for plugins in [Some(1), Some(2), None] {
            let told = tell(|t| t.files.plugins = plugins).remove(2);
            let way = "from the folder plugins in /earlier to /own/plugins, and start Dyno again.";
            assert!(told.what.ends_with(way), "{told:?}");
            assert_eq!(plugins.is_none(), told.what.contains("not known whether it had any"));
        }
        let aside = tell(|t| t.set_aside = vec!["dyno.damaged-7".into()]).remove(0).what;
        assert!(
            aside.contains("damaged") && aside.ends_with("as dyno.damaged-7 in /earlier."),
            "{aside}"
        );
        let file = |name: &str, became| TakenFile { name: name.into(), became };
        let damaged = tell(|t| {
            let why = FileBecame::Unusable("it is damaged".into());
            t.files.files = vec![file("a.json", FileBecame::Copied), file("b.json", why)];
        });
        let why = "The earlier Dyno's file b.json did not come along: it is damaged";
        assert_eq!(damaged[2..], [Behind::only(why)]);
    }

    #[test]
    fn each_thing_that_is_switched_off_has_the_place_where_it_is_switched_on() {
        let all = [
            (SwitchedOff::StartAtLogin, "Start at login", Again::StartAtLogin),
            (SwitchedOff::SleepWhenIdle, "Sleep when idle", Again::SleepAndShutDown),
            (SwitchedOff::SleepAtATime, "Sleep at a time of day", Again::SleepAndShutDown),
            (SwitchedOff::PlannedWakes, "Waking at planned times", Again::Schedule),
        ];
        let told = tell(|t| t.files.switched_off = all.map(|(off, ..)| off).to_vec());
        let off = all.map(|(_, what, again)| {
            let what = format!("{what} was on in the earlier Dyno. It is off here until you switch it on.");
            Behind::at(again, what)
        });
        assert_eq!(told[2..], off);
    }

    #[test]
    fn what_was_seen_is_not_told_again() {
        assert_eq!(tell(|t| (t.wakes, t.files.plugins) = (2, Some(1))).len(), 4);
        assert_eq!(tell(|t| (t.wakes, t.files.plugins, t.seen) = (2, Some(1), true)), []);
    }

    /// The files come along also when the database can't yet.
    #[test]
    fn a_history_that_was_not_copied_names_what_is_missing_and_what_is_off_already() {
        let OldHistory::Failed(mut all) = failed(NotTaken::Newer(9)) else {
            unreachable!()
        };
        all.files.switched_off = vec![SwitchedOff::StartAtLogin];
        let told = OldHistory::Failed(all).to_tell();
        assert!(told[0]
            .what
            .starts_with("Planned wakes, Wake-on-LAN devices, silenced alarms and AI access"));
        assert_eq!((told.len(), told[1].again), (2, Some(Again::StartAtLogin)));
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

    /// Advice about the files in the old folder led to losses twice: the earlier Dyno begins an empty file, and SQLite lays an old
    /// dyno.db-wal over a backup.
    #[test]
    fn nobody_is_told_to_touch_the_files_of_the_earlier_dyno() {
        let next = |why| failed(why).problem().unwrap().next;
        assert!(next(NotTaken::NotFinished).starts_with("Start the earlier Dyno once"));
        for (why, name) in [
            (NotTaken::Damaged("x".into()), "dyno.db"),
            (NotTaken::OtherForm("x".into()), "dyno.db"),
            (NotTaken::SetAside(vec!["dyno.damaged-7".into()]), "dyno.damaged-7"),
        ] {
            assert_eq!(
                next(why),
                format!(
                    "The file lies in /earlier as {name}. Dyno goes on without it. Nothing in the earlier Dyno's folder was changed, and Dyno looks there again at each start."
                )
            );
        }
        for why in [NotTaken::Busy, NotTaken::Other("x".into())] {
            assert!(next(why).starts_with("Dyno goes on without it."));
        }
    }
}

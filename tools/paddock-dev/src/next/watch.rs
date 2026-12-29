//! The watcher of a session: one loop, from the end of a turn until somebody has to be woken or nobody would hear it any more.
//!
//! What it does next is decided by [`Watcher::next`], what is due by [`crate::next::folder::Watch::look`]. Here is only the order in which the
//! machine is asked, and what goes into the log.

use super::Commands;
use super::folder::{Folder, Outcome, Watch};
use super::look::{LONGEST, Looked};
use devkit_next::{Answer, Around, CheckIn, End, Fact, Judged, Next, Process, Quiet, Silence, Watcher, Why, wake};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;

/// The time between two looks at the session and the place. A closed window waits no longer than that for the watcher.
pub const PAUSE: Duration = Duration::from_secs(2);

/// What a person can set.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// How long an entry may be silent.
    pub silence: Silence,
    /// The time between two check-ins.
    pub every: CheckIn,
    /// When nobody is woken.
    pub quiet: Option<Quiet>,
}

/// What a watcher needs of the machine. Each answer is new: nothing here is kept from the look before.
pub trait World {
    /// Seconds since the Unix epoch.
    fn now(&self) -> i64;
    /// The time of day on the clock on the wall, in minutes since midnight.
    fn minute(&self) -> u16;
    /// Whether the process of the session runs.
    fn session(&self) -> Fact<bool>;
    /// Whether the program runs that would tell the session.
    fn hook(&self) -> Fact<bool>;
    /// Begins a look at everything beside the watcher, which goes on meanwhile. `last` are the settings that held before. There is only one at a
    /// time.
    fn begin(&self, last: Settings);
    /// What came of it; `None`: it isn't there yet.
    fn looked(&self) -> Option<Looked>;
    /// Whether the session may be woken now.
    fn may_wake(&self) -> Fact<bool>;
    /// Waits for [`PAUSE`].
    fn rest(&self);
    /// Writes a line for somebody who asks later why it did or didn't wake.
    fn log(&self, line: &str);
}

/// How often a watcher asks again when nobody knows whether its session may be watched.
const AGAIN: i64 = 60;
/// How long it goes on asking. The next end of a turn brings a watcher of its own, which asks too, so these must not pile up.
pub const ASKS: i64 = 30 * 60;

/// Whether the session gets the place. `ask` asks for it; when the answer is not known, it is asked again each minute for half an hour.
pub fn claim(world: &dyn World, ask: &dyn Fn() -> Result<Answer, String>) -> bool {
    let began = world.now();
    let mut asked: Option<i64> = None;
    let mut noted = String::new();
    loop {
        for (runs, end) in [(world.session(), End::Session), (world.hook(), End::Hook)] {
            if runs == Fact::Is(false) {
                world.log(&format!("ends: {}", end.words()));
                return false;
            }
        }
        let now = world.now();
        if asked.is_none_or(|at| at > now || now - at >= AGAIN) {
            let why = match ask() {
                Ok(Answer::Mine) => return true,
                // That happens at each end of a turn in every other window.
                Ok(Answer::Others | Answer::Free | Answer::MayNot | Answer::Overtaken) => return false,
                Ok(Answer::NotKnown(why)) => why.to_string(),
                Err(why) => why,
            };
            if why != noted {
                world.log(&format!("not watched yet, and asked again each minute: {why}"));
                noted = why;
            }
            asked = Some(now);
        }
        if now - began >= ASKS {
            world.log("ends: for half an hour nobody knew whether this session may be watched. The next normal end of a turn asks again");
            return false;
        }
        world.rest();
    }
}

/// What keeps it from looking or from waking now, one line of each kind with the time of day when that began.
///
/// The log gets a line only when this changes, and then all that holds: `./dev next` shows the last line, and that is the whole truth.
#[derive(Default)]
struct Troubles(BTreeMap<&'static str, (String, String)>);

impl Troubles {
    /// `line` is empty when all is well with this kind.
    fn note(&mut self, world: &dyn World, kind: &'static str, line: &str) {
        let before = self.0.get(kind);
        if before.map_or(line.is_empty(), |(held, _)| held == line) {
            return;
        }
        let minute = world.minute();
        if line.is_empty() {
            self.0.remove(kind);
        } else {
            // Another reason has a time of its own.
            self.0.insert(kind, (line.into(), format!("{:02}:{:02}", minute / 60, minute % 60)));
        }
        let all = self.0.values().map(|(line, since)| format!("{line} (since {since})"));
        let all = all.collect::<Vec<_>>().join("; ");
        world.log(if all.is_empty() { "all is well again" } else { &all });
    }
}

/// Watches as `me`, whom the place names, and returns the words that wake the session; `None`: it ended without a reason to wake anybody.
pub fn watch(folder: &Folder, me: Process, world: &dyn World) -> Option<String> {
    let mut troubles = Troubles::default();
    let looked = folder.said().unwrap_or_else(|why| {
        troubles.note(world, "record", &why);
        None
    });
    let mut watcher = Watcher {
        process: me,
        began: world.now(),
        // The watcher before it looked for this one too.
        looked: looked.and_then(|r| r.looked()),
        tries: 0,
    };
    let mut settings: Option<Settings> = None;
    let mut lock: Option<Watch<'_>> = None;
    let mut looking: Option<i64> = None;
    world.log("begins to watch");
    loop {
        let around = around(folder, world);
        let lost = around.place.not_known().map_or(String::new(), |why| format!("wakes nobody: {why}"));
        troubles.note(world, "place", &lost);
        let next = watcher.next(&around, world.now());
        if let Next::End(why) = next {
            world.log(&format!("ends: {}", why.words()));
            return None;
        }
        if lock.is_none() && next != Next::Wait {
            let why = match folder.watch() {
                Ok(mine) => {
                    lock = mine;
                    // The one before it sees the new one within a moment and ends.
                    lock.is_none().then(|| "another watcher still has the right to wake".to_string())
                }
                Err(why) => Some(why),
            };
            troubles.note(world, "lock", &why.map_or(String::new(), |why| format!("wakes nobody: {why}")));
        }
        if next == Next::Renew {
            watcher.tries += 1;
            watcher.looked = Some(world.now());
        }
        if let Some(lock) = &lock {
            let one = One {
                folder,
                world,
                lock,
                watcher,
                jobs: around.place.is().and_then(Option::as_ref).and_then(|p| p.jobs),
            };
            let text = match (next, looking) {
                (Next::Renew, _) => one.renew(),
                (Next::Look, None) => {
                    looking = Some(world.now());
                    world.begin(settings.unwrap_or_default());
                    Ok(None)
                }
                _ => Ok(None),
            };
            let text = match (text, looking) {
                (Ok(None), Some(since)) => match one.answer(since, &mut settings, &mut troubles) {
                    Some((text, looked)) => {
                        looking = None;
                        watcher.looked = looked;
                        text
                    }
                    None => Ok(None),
                },
                (text, _) => text,
            };
            match text {
                Ok(Some(text)) => {
                    world.log(&format!("wakes the session:\n{text}"));
                    return Some(text);
                }
                Ok(None) => {}
                Err(why) => troubles.note(world, "wake", &format!("wakes nobody: {why}")),
            }
        }
        world.rest();
    }
}

fn around(folder: &Folder, world: &dyn World) -> Around {
    Around {
        session: world.session(),
        hook: world.hook(),
        place: match folder.place() {
            Ok(place) => Fact::Is(place),
            // conformance: dropped-error — the page of `./dev next` reads the same file and has the words
            Err(_) => Fact::NotKnown("the file with the watched session can't be read; look at it with `./dev next`"),
        },
    }
}

/// The words that wake the session; `None`: nothing is due. An error says why something that is due waits.
type Words = Result<Option<String>, String>;

/// One round of a watcher that has the right to wake.
struct One<'a> {
    folder: &'a Folder,
    world: &'a dyn World,
    lock: &'a Watch<'a>,
    watcher: Watcher,
    /// How many jobs the session has scheduled for itself, if that is known.
    jobs: Option<usize>,
}

impl One<'_> {
    /// What the look that began at `since` comes to, and when it counts as done; `None` for that: it looks
    /// anew at once. `None` for all: it goes on.
    fn answer(&self, since: i64, settings: &mut Option<Settings>, troubles: &mut Troubles) -> Option<(Words, Option<i64>)> {
        let looked = self.world.looked()?;
        let now = self.world.now();
        if let Some(new) = looked.settings {
            *settings = Some(new);
            troubles.note(self.world, "settings", &looked.wrong);
        }
        // clock: matter — the facts are only of use while they are new
        let late = !(0..=LONGEST).contains(&(now - since));
        let (judged, why, done) = match looked.judged {
            Err(why) => (Judged::unread("the look failed"), why, Some(now)),
            Ok(None) => {
                troubles.note(self.world, "look", "");
                return Some((Err(QUIET.into()), Some(now)));
            }
            // The machine slept: whoever opens it wants to know at once.
            Ok(Some(_)) if late => (
                Judged::unread("the look took too long"),
                "it took longer than 5 minutes".into(),
                None,
            ),
            Ok(Some(judged)) => (judged, String::new(), Some(now)),
        };
        let line = match (&settings, why.as_str()) {
            (_, "") => String::new(),
            (Some(_), why) => format!("it can't look, so only the check-in is left: {why}"),
            // Before the first answer nobody knows whether there is a check-in at all.
            // says-none: the reason stands behind it.
            (None, why) => format!("it can't look, and its settings are not known, so it says nothing: {why}"),
        };
        troubles.note(self.world, "look", &line);
        let words = settings.map_or(Ok(None), |s| self.due(&judged, s, now, troubles));
        if words == Ok(None) {
            troubles.note(self.world, "wake", "");
        }
        Some((words, done))
    }

    fn due(&self, judged: &Judged, settings: Settings, now: i64, troubles: &mut Troubles) -> Words {
        let may = || {
            // They may have begun during the look.
            if settings.quiet.is_some_and(|q| q.holds(self.world.minute())) {
                return Err(QUIET.into());
            }
            self.may()
        };
        let (outcome, wrong) = self.lock.look(judged, settings.every, self.watcher.began, now, &may);
        troubles.note(self.world, "record", &wrong.unwrap_or_default());
        match outcome {
            Outcome::Nothing => Ok(None),
            Outcome::Say(due) => Ok(wake(Why::Due(&due, settings.every), self.jobs, now, &Commands)),
            Outcome::NotNow(_, why) => Err(why),
        }
    }

    /// It comes in the quiet hours too.
    fn renew(&self) -> Words {
        self.may()?;
        let now = self.world.now();
        // It is the last chance before the harness ends the watcher, so it also wakes when the record can't be written.
        if let Err(why) = self.lock.renewed(now) {
            self.world.log(&why);
        }
        Ok(wake(Why::Renewed, self.jobs, now, &Commands))
    }

    /// Whether the session may be woken now, asked right before it: whatever was seen a moment ago may have changed.
    fn may(&self) -> Result<(), String> {
        // It may take 10 seconds, in which a person can press Esc. So all the rest is read after it.
        let open = self.world.may_wake();
        let around = around(self.folder, self.world);
        let anew = Watcher {
            looked: None,
            tries: 0,
            ..self.watcher
        };
        match (anew.next(&around, self.world.now()), &around.place) {
            (Next::End(why), _) => return Err(why.words().into()),
            (_, Fact::NotKnown(_)) => return Err("nobody knows which session is watched".into()),
            (Next::Look | Next::Renew | Next::Wait, _) => {}
        }
        let asks = [
            (around.session, "the session is gone"),
            (around.hook, "the harness ended the hook"),
            (open, "a question or a permission is open in the session"),
        ];
        for (fact, no) in asks {
            match fact {
                Fact::Is(true) => {}
                Fact::Is(false) => return Err(no.into()),
                Fact::NotKnown(why) => return Err(why.into()),
                // says-none: each of the three has an answer, so this is one that nobody understands.
                Fact::HasNone => return Err("the system says nothing about the session".into()),
            }
        }
        Ok(())
    }
}

// says-none: the settings and the clock say it.
const QUIET: &str = "these are the quiet hours";

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;

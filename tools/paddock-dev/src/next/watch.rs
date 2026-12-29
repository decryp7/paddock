//! The watcher of a session: one loop, from the end of a turn until somebody has to be woken or nobody would hear it any more.
//!
//! What it does next is decided by [`Watcher::next`], what is due by [`crate::next::folder::Watch::look`]. Here is only the order in which the
//! machine is asked, and what goes into the log.

use super::Commands;
use super::folder::{Folder, Outcome, Watch};
use devkit_next::{Answer, Around, CheckIn, End, Fact, Judged, Next, Process, Quiet, Silence, Watcher, Why, wake};
use std::time::Duration;

/// The time between two looks at the session and the place. A closed window waits no longer than that for the watcher.
pub const PAUSE: Duration = Duration::from_secs(2);

/// What a person can set.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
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
    /// The settings; what can't be used keeps its value of `last`.
    fn settings(&self, last: Settings) -> Settings;
    /// What stands still.
    fn judged(&self, silence: Silence) -> Judged;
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
const ASKS: i64 = 30 * 60;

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

/// Watches as `me`, whom the place names, and returns the words that wake the session; `None`: it ended without a reason to wake anybody.
pub fn watch(folder: &Folder, me: Process, world: &dyn World) -> Option<String> {
    let mut watcher = Watcher {
        process: me,
        began: world.now(),
        looked: None,
    };
    let mut settings = world.settings(Settings::default());
    let mut lock: Option<Watch<'_>> = None;
    let mut noted = String::new();
    // Said once: the same line every five minutes hides the others.
    let mut note = |line: String| {
        if line != noted {
            world.log(&line);
            noted = line;
        }
    };
    world.log("begins to watch");
    loop {
        let around = around(folder, world);
        if let Fact::NotKnown(why) = &around.place {
            note(format!("wakes nobody: {why}"));
        }
        let next = watcher.next(&around, world.now());
        match next {
            Next::End(why) => {
                world.log(&format!("ends: {}", why.words()));
                return None;
            }
            Next::Look | Next::Renew if lock.is_none() => match folder.watch() {
                Ok(Some(mine)) => lock = Some(mine),
                // The one before it sees the new one within a moment and ends.
                Ok(None) => {}
                Err(why) => note(format!("wakes nobody: {why}")),
            },
            Next::Look | Next::Renew | Next::Wait => {}
        }
        if let (Some(lock), Next::Look | Next::Renew) = (&lock, next) {
            let jobs = around.place.is().and_then(Option::as_ref).and_then(|p| p.jobs);
            settings = world.settings(settings);
            let may = || may(folder, world, &watcher);
            let text = match next {
                Next::Renew => renew(lock, world, jobs, &may),
                _ if settings.quiet.is_some_and(|q| q.holds(world.minute())) => Err("these are the quiet hours".into()),
                _ => look(lock, world, settings, jobs, watcher.began, &may, &mut note),
            };
            match text {
                Ok(Some(text)) => {
                    world.log(&format!("wakes the session:\n{text}"));
                    return Some(text);
                }
                Ok(None) => {}
                Err(why) => note(format!("wakes nobody: {why}")),
            }
            watcher.looked = Some(world.now());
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

/// The words of the look; `None`: nothing is due. An error says why something that is due waits.
fn look(
    lock: &Watch<'_>,
    world: &dyn World,
    settings: Settings,
    jobs: Option<usize>,
    began: i64,
    may: &dyn Fn() -> Result<(), String>,
    note: &mut dyn FnMut(String),
) -> Result<Option<String>, String> {
    // It can take a while: the server is asked.
    let judged = world.judged(settings.silence);
    let now = world.now();
    let (outcome, wrong) = lock.look(&judged, settings.every, began, now, may);
    if let Some(wrong) = wrong {
        note(wrong);
    }
    match outcome {
        Outcome::Nothing => Ok(None),
        Outcome::Say(due) => Ok(wake(Why::Due(&due, settings.every), jobs, now, &Commands)),
        Outcome::NotNow(_, why) => Err(why),
    }
}

fn renew(lock: &Watch<'_>, world: &dyn World, jobs: Option<usize>, may: &dyn Fn() -> Result<(), String>) -> Result<Option<String>, String> {
    may()?;
    let now = world.now();
    // It is the last chance before the harness ends the watcher, so it also wakes when the record can't be written.
    if let Err(why) = lock.renewed(now) {
        world.log(&why);
    }
    Ok(wake(Why::Renewed, jobs, now, &Commands))
}

/// Whether the session may be woken now, asked right before it. The look itself took a while, so everything is looked at again.
fn may(folder: &Folder, world: &dyn World, watcher: &Watcher) -> Result<(), String> {
    let anew = Watcher { looked: None, ..*watcher };
    match anew.next(&around(folder, world), world.now()) {
        Next::Look | Next::Renew => {}
        Next::Wait => return Err("nobody knows which session is watched".into()),
        Next::End(why) => return Err(End::words(why).into()),
    }
    match world.may_wake() {
        Fact::Is(true) => Ok(()),
        Fact::Is(false) => Err("a question or a permission is open in the session".into()),
        Fact::NotKnown(why) => Err(why.into()),
        // says-none: every session has a state, so this is an answer that nobody understands.
        Fact::HasNone => Err("the session says nothing about itself".into()),
    }
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;

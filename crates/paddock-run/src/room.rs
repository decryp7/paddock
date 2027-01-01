//! The short wait: each step that compiles or runs tests looks at the processors before it starts, pauses a few seconds of random length, looks
//! again, and starts when both looks found idle time. While every processor is in use it goes on looking; after the longest wait it starts all the same, with
//! one thread. There is no line and no count: programs know nothing of each other, and the random pause keeps two that looked at the same
//! moment from starting at the same moment. That is a best effort. Within one program, whose steps do know of each other, one looks at a
//! time ([`Turn`]), so each look sees what the step before it brought. What cannot be read holds nobody up. Who waits, and what a step
//! gets from it, is [`Admission`]'s to say.

mod admission;

pub use admission::{Admission, Asks};

use crate::clock::Clock;
use crate::machine::LoadSource;
use crate::programs::Work;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Set for what a step starts once it has waited, or was told not to, so that nothing below it waits.
pub const PASSED_VAR: &str = "DEVKIT_RUN_ROOM";

/// When the machine is full, and how long anyone waits. The numbers belong to the machine ([`SETTINGS`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// Under this share of idle processor time, 0 to 100, every processor is in use. Over 100 it always is, for a test.
    pub idle: f64,
    /// The time over which that is read, when a first short look finds none.
    pub look: Duration,
    /// The longest pause between the two looks; the shortest is a fifth of it.
    pub pause: Duration,
    /// The longest wait, the time behind other steps of the same program included; zero: no wait.
    pub longest: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            idle: 5.0,
            look: Duration::from_secs(3),
            pause: Duration::from_secs(5),
            longest: Duration::from_secs(600),
        }
    }
}

/// One setting: its variable, its key in `config.toml`, the values it takes, and where it goes.
type Setting = (
    &'static str,
    &'static str,
    std::ops::RangeInclusive<f64>,
    fn(&mut Limits, f64),
);

/// The settings of a machine.
pub const SETTINGS: [Setting; 4] = [
    ("DEVKIT_RUN_WAIT_IDLE", "wait_idle", 0.0..=101.0, |l, v| {
        l.idle = v;
    }),
    ("DEVKIT_RUN_WAIT_LOOK", "wait_look", 0.2..=60.0, |l, v| {
        l.look = Duration::from_secs_f64(v);
    }),
    ("DEVKIT_RUN_WAIT_PAUSE", "wait_pause", 0.0..=60.0, |l, v| {
        l.pause = Duration::from_secs_f64(v);
    }),
    ("DEVKIT_RUN_WAIT_MAX", "wait_max", 0.0..=86400.0, |l, v| {
        l.longest = Duration::from_secs_f64(v);
    }),
];

impl Limits {
    /// The limits of this machine: a variable first, then the key in the text of its settings file. With each value that is none, and why.
    pub fn of(get: &dyn Fn(&str) -> Option<String>, file: Option<&str>) -> (Limits, Vec<String>) {
        let (mut limits, mut wrong) = (Limits::default(), Vec::new());
        for (var, key, range, set) in SETTINGS {
            let said = get(var).map(|v| (var, v));
            let said = said.or_else(|| Some((key, crate::places::key_from_config(file?, key)?)));
            let Some((name, text)) = said else { continue };
            match text.trim().parse::<f64>() {
                Ok(v) if range.contains(&v) => set(&mut limits, v),
                _ => wrong.push(format!(
                    "{name} = {text:?} is no number from {} to {}; the default stays",
                    range.start(),
                    range.end()
                )),
            }
        }
        (limits, wrong)
    }

    /// Whether every processor is in use at this share of idle time. `None`, one that cannot be read, holds nobody up.
    pub fn full(&self, idle: Option<f64>) -> bool {
        idle.is_some_and(|idle| idle < self.idle)
    }

    /// The pause between two looks for `random`, a number from 0 to 1.
    fn pause_of(&self, random: f64) -> Duration {
        self.pause.mul_f64(0.2 + 0.8 * random.clamp(0.0, 1.0))
    }
}

/// Why a step waits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Why {
    /// Every processor is in use: the idle share, 0 to 100.
    Processor(f64),
    /// Another step of the same program looks for room.
    Behind,
}

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Why::Processor(idle) => write!(f, "every processor is in use ({idle:.0} % idle)"),
            Why::Behind => f.write_str("another step of this program looks for room"),
        }
    }
}

/// The share of idle processor time in words.
pub fn idle_text(idle: Option<f64>) -> String {
    let share = idle.map_or_else(|| "not measured".into(), |i| format!("{i:.0} %"));
    format!("processor idle {share}")
}

/// What a step does after a look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// It starts as it is.
    Start,
    /// It starts with one thread: the longest wait is over and the machine is still full.
    Late,
    /// It looks again.
    Again,
}

/// What a step does when this look found room or not (`free`), the one before it did or not (`before`), and it has `waited` so long. The one
/// rule of the wait.
pub fn next(free: bool, before: bool, waited: Duration, longest: Duration) -> Next {
    match (free, before) {
        (true, true) => Next::Start,
        _ if waited < longest => Next::Again,
        (true, false) => Next::Start,
        (false, _) => Next::Late,
    }
}

/// The turn to look, one for the steps that a program runs side by side. Nobody has a place in a line: who asks first when it is free has it.
#[derive(Debug, Default)]
pub struct Turn(AtomicBool);

/// The turn while somebody has it.
struct Taken<'a>(&'a Turn);

impl Turn {
    fn take(&self) -> Option<Taken<'_>> {
        (!self.0.swap(true, Ordering::SeqCst)).then(|| Taken(self))
    }
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        self.0.0.store(false, Ordering::SeqCst);
    }
}

/// What a wait needs of the world.
pub struct World<'a> {
    /// The processors.
    pub load: &'a dyn LoadSource,
    /// The time.
    pub clock: &'a dyn Clock,
    /// Shared with the other steps of this program.
    pub turn: &'a Turn,
    /// A number from 0 to 1, another one each time ([`random`]).
    pub random: &'a dyn Fn() -> f64,
    /// Whether the caller was asked to stop.
    pub stopped: &'a dyn Fn() -> bool,
    /// Told what is missing, at once and then every minute.
    pub say: &'a dyn Fn(&str),
}

/// How a wait ended.
#[derive(Debug, Clone, Default)]
pub struct Room {
    /// How long it took.
    pub waited: Duration,
    /// How often it looked at the machine.
    pub looks: u32,
    /// The idle share the last look found, 0 to 100; `None` when it cannot be read.
    pub idle: Option<f64>,
    /// What was missing last; `None`: there was room at once.
    pub why: Option<Why>,
    /// What was still missing at the end of the longest wait: the step starts with one thread.
    pub late: Option<Why>,
}

/// The first look at the processors: long enough for the system's own count to move, and short for a machine with room.
const SHORT: Duration = Duration::from_millis(250);
/// How often a step that has not got the turn asks again, and how often one that pauses or looks asks whether it was stopped.
const AGAIN: Duration = Duration::from_millis(500);
/// How often a waiter says that it still waits.
const SAY: Duration = Duration::from_secs(60);

/// A number from 0 to 1 that differs from call to call and from program to program. It spreads starts and protects nothing.
pub fn random() -> f64 {
    // Each of these has keys of its own, drawn from the system's random numbers.
    let drawn = std::hash::RandomState::new().build_hasher().finish();
    (drawn >> 32) as f64 / f64::from(u32::MAX)
}

/// Waits until there is room. No longest wait: no wait and no look.
pub fn wait(world: &World<'_>, limits: &Limits) -> Room {
    let mut room = Room::default();
    if limits.longest.is_zero() {
        return room;
    }
    let begun = world.clock.passed();
    let mut said: Option<Duration> = None;
    let mut turn = None;
    // What the look before found; `None`: there was none.
    let mut before: Option<Option<Why>> = None;
    loop {
        turn = turn.or_else(|| world.turn.take());
        let why = match &turn {
            Some(_) => {
                let waits = matches!(before, Some(Some(Why::Processor(_))));
                look(world, limits, &mut room, waits)
            }
            None => Some(Why::Behind),
        };
        room.waited = world.clock.passed().saturating_sub(begun);
        room.why = why.or(room.why);
        if (world.stopped)() {
            return room;
        }
        match next(
            why.is_none(),
            before == Some(None),
            room.waited,
            limits.longest,
        ) {
            Next::Start => return room,
            Next::Late => {
                room.late = why;
                return room;
            }
            Next::Again => {}
        }
        if let Some(why) = why
            && said.is_none_or(|at| room.waited >= at + SAY)
        {
            said = Some(room.waited);
            (world.say)(&format!(
                "waits for room: {why}; it starts after {} s at the latest",
                limits.longest.saturating_sub(room.waited).as_secs()
            ));
        }
        let left = limits.longest.saturating_sub(room.waited);
        match why {
            None => rest(world, limits.pause_of((world.random)()).min(left)),
            Some(Why::Behind) => rest(world, AGAIN),
            // The next look is a long one.
            Some(Why::Processor(_)) => {}
        }
        before = Some(why);
    }
}

/// Looks at the processors. A machine with idle time shows it in a moment; only one without is looked at for [`Limits::look`], and so is
/// one that was full at the look before (`waits`).
fn look(world: &World<'_>, limits: &Limits, room: &mut Room, waits: bool) -> Option<Why> {
    room.looks += 1;
    let full = |idle: Option<f64>| idle.filter(|_| limits.full(idle)).map(Why::Processor);
    if !waits {
        room.idle = read(world, SHORT);
        full(room.idle)?;
    }
    // A longest wait that is nearly over makes the look short, and never none.
    let left = limits.longest.saturating_sub(room.waited);
    room.idle = read(world, limits.look.min(left).max(SHORT));
    full(room.idle)
}

/// The share of idle time over the next `during`.
fn read(world: &World<'_>, during: Duration) -> Option<f64> {
    // The reading is the share since the one before.
    let _ = world.load.idle_percent();
    rest(world, during);
    world.load.idle_percent()
}

/// Lets `during` pass, or less when the caller is asked to stop.
fn rest(world: &World<'_>, during: Duration) {
    let mut left = during;
    while !left.is_zero() && !(world.stopped)() {
        let part = left.min(AGAIN);
        world.clock.sleep(part);
        left -= part;
    }
}

impl Room {
    /// What it waited for, by the name in a record. `None`: nothing was in its way. One that ended at the longest wait has the answer `silent`.
    pub fn service(&self) -> Option<&'static str> {
        Some(match self.why? {
            Why::Processor(_) => "room-processor",
            Why::Behind => "room-behind",
        })
    }

    /// What to tell once the wait is over. `None`: it took no time and nothing is wrong.
    pub fn text(&self) -> Option<String> {
        let secs = self.waited.as_secs();
        let over = match (self.late, self.why) {
            (Some(why), _) => Some(format!("no room after {secs} s: {why}")),
            (None, _) if secs == 0 => None,
            (None, Some(why)) => Some(format!("waited {secs} s for room; last in the way: {why}")),
            (None, None) => Some(format!(
                "paused {secs} s between its two looks at the machine"
            )),
        };
        let unread = (self.looks > 0 && self.idle.is_none()).then(|| idle_text(None));
        let all: Vec<String> = [over, unread].into_iter().flatten().collect();
        (!all.is_empty()).then(|| all.join("; "))
    }
}

/// Whether what started this process has waited.
pub fn passed(get: &dyn Fn(&str) -> Option<String>) -> bool {
    get(PASSED_VAR).is_some()
}

/// The subcommands of cargo that build and take `--jobs`; `cargo xwin` hands the same ones on.
const BUILDS: &[&str] = &[
    "build", "b", "check", "c", "clippy", "test", "t", "doc", "d", "bench", "install",
];

/// Where the subcommand stands that comes after `args[from - 1]`: the first word that is no option, and no value of one of `valued`. `None`:
/// there is none, or an option before it is not known here, which may take the next word as its value.
fn subcommand(args: &[String], from: usize, flags: &[&str], valued: &[&str]) -> Option<usize> {
    let mut at = from;
    while let Some(word) = args.get(at) {
        let attached = || {
            let name = word.split('=').next().unwrap_or(word);
            let short = |v: &str| v.len() == 2 && word.starts_with(v);
            (word.contains('=') && valued.contains(&name)) || valued.iter().any(|v| short(v))
        };
        at += match word.as_str() {
            "--" => return None,
            w if !w.starts_with('-') => return Some(at),
            w if valued.contains(&w) => 2,
            w if flags.contains(&w) || attached() => 1,
            _ => return None,
        };
    }
    None
}

/// Cargo's subcommand in `args` and the options that set its threads, for the subcommands that are known to take them. Another tool's
/// (`cargo fuzz build`, `cargo deny check`) gets none: it may refuse them.
fn cargo(args: &[String]) -> Option<(usize, &'static [&'static str])> {
    const FLAGS: &[&str] = &[
        "-v",
        "-vv",
        "--verbose",
        "-q",
        "--quiet",
        "--locked",
        "--offline",
        "--frozen",
    ];
    const VALUED: &[&str] = &["--color", "--config", "-Z", "-C"];
    const NEXTEST: &[&str] = &[
        "--color",
        "--manifest-path",
        "--config-file",
        "--tool-config-file",
        "--user-config-file",
    ];
    let toolchain = args.get(1).is_some_and(|a| a.starts_with('+'));
    let at = subcommand(args, 1 + usize::from(toolchain), FLAGS, VALUED)?;
    match args[at].as_str() {
        "xwin" => {
            let at = subcommand(args, at + 1, &[], &[])?;
            BUILDS
                .contains(&args[at].as_str())
                .then_some((at, &["--jobs"]))
        }
        "nextest" => {
            let at = subcommand(args, at + 1, FLAGS, NEXTEST)?;
            let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
            let reads_an_archive = || {
                args[at + 1..end]
                    .iter()
                    .any(|a| a.split('=').next() == Some("--archive-file"))
            };
            let options: &[&str] = match args[at].as_str() {
                // From an archive nothing is built, and nextest refuses the option.
                "run" if reads_an_archive() => &["--test-threads"],
                "run" => &["--build-jobs", "--test-threads"],
                "archive" | "list" => &["--build-jobs"],
                _ => return None,
            };
            Some((at, options))
        }
        word => BUILDS.contains(&word).then_some((at, &["--jobs"])),
    }
}

/// Whether a cargo command names a build at any word: another tool's subcommand builds too (`cargo fuzz build`). `cargo deny check` compiles
/// nothing.
fn names_a_build(args: &[String]) -> bool {
    let mut words = args.iter().skip(1).take_while(|a| *a != "--");
    program(args) == Some("cargo")
        && !words.clone().any(|a| a == "deny")
        && words.any(|a| BUILDS.contains(&a.as_str()))
}

/// The program of a command, by its file name without an ending.
fn program(args: &[String]) -> Option<&str> {
    args.first()?.rsplit(['/', '\\']).next()?.split('.').next()
}

/// Where the thread options of the command `args` go, and which they are. `None`: a command that takes none, or an unknown one.
fn threads(args: &[String]) -> Option<(usize, &'static [&'static str])> {
    match program(args)? {
        "cargo" => cargo(args),
        "playwright" => Some((args.iter().position(|a| a == "test")?, &["--workers"])),
        "vitest" => Some((0, &["--maxWorkers"])),
        _ => None,
    }
}

/// Whether `args` is a command that waits for room: one that compiles or runs tests, as far as its own words say.
pub fn is_heavy(args: &[String]) -> bool {
    let script = |a: &String| ["build", "test"].contains(&a.split(':').next().unwrap_or(a));
    threads(args).is_some()
        || names_a_build(args)
        || (crate::quiet::classify(args) == crate::quiet::Class::Npm && args.iter().any(script))
}

/// Whether a step waits for room: `work` is what its caller says it is for, `args` its command. The one place that decides it.
pub fn waits_for_room(work: Option<Work>, args: &[String]) -> bool {
    matches!(work, Some(Work::Compile | Work::Test)) || is_heavy(args)
}

/// `args` with `n` threads, its own numbers taken out. `None`: a command that takes no such option, or an unknown one.
pub fn with_threads(args: &[String], n: u32) -> Option<Vec<String>> {
    let (at, options) = threads(args)?;
    let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let short = options != ["--maxWorkers"];
    let mut out = args[..=at].to_vec();
    out.extend(options.iter().map(|o| format!("{o}={n}")));
    let mut own = args[at + 1..end].iter();
    while let Some(a) = own.next() {
        let name = a.split('=').next().unwrap_or(a);
        // `--jobs` is nextest's other name for the number of its tests: given twice, it is refused.
        let other_name = name == "--jobs" && options.contains(&"--test-threads");
        if options.contains(&name) || other_name || (short && a == "-j") {
            if !a.contains('=') {
                own.next();
            }
        } else if !(short && a.starts_with("-j")) {
            out.push(a.clone());
        }
    }
    out.extend_from_slice(&args[end..]);
    Some(out)
}

#[cfg(test)]
mod tests;

//! The short wait: a run looks at the machine once, before its first compile or test step, and waits while the machine is full: every
//! processor in use, or less free memory than such a step needs. Nothing is counted and nobody has a place in a queue. Whoever looks holds
//! one lock and keeps it for a moment after the start, so waiters start one after the other and each sees what the last one brought. After
//! the longest wait the step starts all the same, with one thread. What cannot be read holds nobody up. Who waits, and what a step gets from
//! it, is [`Admission`]'s to say.

mod admission;

pub use admission::Once;
pub use admission::{Admission, Asks, learn};

use crate::clock::Clock;
use crate::machine::LoadSource;
use paddock_env::held_lock::{Attempt, HeldLock, Mode, is_held};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Set for what a run starts once it has waited, or was told not to, so that nothing below it waits.
pub const PASSED_VAR: &str = "DEVKIT_RUN_ROOM";
/// `1` for the work that goes first: others wait while it does.
pub const FIRST_VAR: &str = "DEVKIT_RUN_FIRST";

/// When the machine is full, and how long anyone waits. The numbers belong to the machine ([`SETTINGS`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// Under this share of idle processor time, 0 to 100, every processor is in use.
    pub idle: f64,
    /// The time over which that is read, when the first short look finds none.
    pub look: Duration,
    /// The free memory a step needs when nothing is known of it, MiB.
    pub memory_mb: u64,
    /// How long after a start the next one may look.
    pub apart: Duration,
    /// The longest wait, the time behind others included; zero: no wait.
    pub longest: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            idle: 5.0,
            look: Duration::from_secs(3),
            memory_mb: 8 * 1024,
            apart: Duration::from_secs(5),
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
pub const SETTINGS: [Setting; 5] = [
    ("DEVKIT_RUN_WAIT_IDLE", "wait_idle", 0.0..=100.0, |l, v| {
        l.idle = v;
    }),
    ("DEVKIT_RUN_WAIT_LOOK", "wait_look", 0.2..=60.0, |l, v| {
        l.look = Duration::from_secs_f64(v);
    }),
    (
        "DEVKIT_RUN_WAIT_MEMORY_GB",
        "wait_memory_gb",
        0.0..=4096.0,
        |l, v| l.memory_mb = (v * 1024.0) as u64,
    ),
    ("DEVKIT_RUN_WAIT_APART", "wait_apart", 0.0..=60.0, |l, v| {
        l.apart = Duration::from_secs_f64(v);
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
}

/// Why a step waits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Why {
    /// Every processor is in use: the idle share, 0 to 100.
    Processor(f64),
    /// The free memory, MiB.
    Memory(u64),
    /// Work that goes first waits too.
    First,
    /// Another one looks, or started a moment ago.
    Behind,
}

/// What a look found: the share of idle processor time and the free memory in MiB, each `None` when it cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Seen {
    /// 0 to 100.
    pub idle: Option<f64>,
    /// MiB.
    pub memory_mb: Option<u64>,
}

impl Seen {
    /// Why there is no room now; `None`: there is, or nothing says that there is none.
    pub fn full(self, limits: &Limits) -> Option<Why> {
        let memory = self.memory_mb.filter(|mb| *mb < limits.memory_mb);
        let idle = self.idle.filter(|idle| *idle < limits.idle);
        memory.map(Why::Memory).or(idle.map(Why::Processor))
    }

    /// In words.
    pub fn text(self) -> String {
        let of = |v: Option<String>| v.unwrap_or_else(|| "not measured".into());
        format!(
            "processor idle {}, free memory {}",
            of(self.idle.map(|i| format!("{i:.0} %"))),
            of(self
                .memory_mb
                .map(|mb| format!("{:.1} GB", mb as f64 / 1024.0)))
        )
    }
}

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Why::Processor(idle) => write!(f, "every processor is in use ({idle:.0} % idle)"),
            Why::Memory(mb) => write!(f, "only {:.1} GB of memory is free", *mb as f64 / 1024.0),
            Why::First => f.write_str("work that goes first is waiting"),
            Why::Behind => f.write_str("another step looks for room or has just started"),
        }
    }
}

/// The order in which waiters look.
pub trait Line {
    /// The right to look, when nobody else has it.
    fn front(&self) -> Front;
    /// Whether work that goes first waits.
    fn first_waits(&self) -> bool;
    /// Tells the others that work that goes first waits, for as long as the answer is held. One try.
    fn announce(&self) -> Announced;
}

/// What [`Line::announce`] got.
#[derive(Debug)]
pub enum Announced {
    /// The others see it until this is dropped. `None` in a test that has no file.
    Held(Option<HeldLock>),
    /// Not yet, and why.
    NotYet(Unheard),
}

/// Why the others do not know of work that goes first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unheard {
    /// Another one asked just then whether such work waits, for which it takes the same lock for a moment.
    Asked,
    /// The lock cannot be had, and why.
    NoLock(String),
}

impl std::fmt::Display for Unheard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unheard::Asked => f.write_str("another step was asking at that moment"),
            Unheard::NoLock(why) => f.write_str(why),
        }
    }
}

/// What [`Line::front`] got.
#[derive(Debug)]
pub enum Front {
    /// The right, until it is dropped. `None` in a test that has no file.
    Mine(Option<HeldLock>),
    /// Another one has it.
    Taken,
    /// There is no such thing here, and why: everyone looks for itself.
    Without(String),
}

/// The line as two files in the state folder. The system frees a lock when its process ends.
#[derive(Debug)]
pub struct Files {
    front: PathBuf,
    first: PathBuf,
}

impl Files {
    /// The line of everyone who keeps its state in `root`.
    pub fn of(root: &Path) -> Files {
        Files {
            front: root.join("room.lock"),
            first: root.join("room-first.lock"),
        }
    }

    fn open(path: &Path) -> std::io::Result<File> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)
    }
}

impl Line for Files {
    fn front(&self) -> Front {
        match Files::open(&self.front).and_then(|f| HeldLock::attempt(f, Mode::Exclusive)) {
            Ok(Attempt::Held(lock)) => Front::Mine(Some(lock)),
            Ok(Attempt::Busy(_)) => Front::Taken,
            Err(e) => Front::Without(e.to_string()),
        }
    }
    fn first_waits(&self) -> bool {
        // conformance: dropped-error — it decides only who starts first, and whoever goes first says in [`Self::announce`] why it cannot hold this file
        Files::open(&self.first).is_ok_and(|f| is_held(f, Mode::Exclusive).unwrap_or(false))
    }
    fn announce(&self) -> Announced {
        match Files::open(&self.first).and_then(|f| HeldLock::attempt(f, Mode::Shared)) {
            Ok(Attempt::Held(lock)) => Announced::Held(Some(lock)),
            // Others that go first hold it as this one does, so only [`Files::first_waits`] can be in the way.
            Ok(Attempt::Busy(_)) => Announced::NotYet(Unheard::Asked),
            Err(e) => Announced::NotYet(Unheard::NoLock(e.to_string())),
        }
    }
}

/// What a wait needs of the world.
pub struct World<'a> {
    /// The processor and the memory.
    pub load: &'a dyn LoadSource,
    /// The time.
    pub clock: &'a dyn Clock,
    /// Who looks next.
    pub line: &'a dyn Line,
    /// The free memory needed, MiB, asked at each look: another step may have joined the wait.
    pub need: &'a dyn Fn() -> u64,
    /// Whether this is work that goes first.
    pub first: bool,
    /// Whether the caller was asked to stop.
    pub stopped: &'a dyn Fn() -> bool,
    /// Told what is missing, at once and then every minute, and why others do not know that this work goes first.
    pub say: &'a dyn Fn(&str),
}

/// How a wait ended.
#[derive(Debug, Default)]
pub struct Room {
    /// How long it took.
    pub waited: Duration,
    /// What the last look found.
    pub seen: Seen,
    /// What was missing last; `None`: there was room at once.
    pub why: Option<Why>,
    /// What was still missing at the end of the longest wait: the step starts with one thread.
    pub late: Option<Why>,
    /// Why nobody else is seen: everyone looks for itself.
    pub alone: Option<String>,
    /// Why the others did not know until the end that this work goes first.
    pub unheard: Option<Unheard>,
    /// The right to look, to be kept for [`Limits::apart`].
    lock: Option<HeldLock>,
}

/// The first look at the processor: long enough for the system's own count to move, and short for a machine with room.
const SHORT: Duration = Duration::from_millis(250);
/// How often a waiter who may not look asks again.
const AGAIN: Duration = Duration::from_millis(500);
/// How often a waiter says that it still waits.
const SAY: Duration = Duration::from_secs(60);

/// Waits until there is room.
pub fn wait(world: &World<'_>, limits: &Limits) -> Room {
    let begun = world.clock.passed();
    let waited = || world.clock.passed().saturating_sub(begun);
    let mut room = Room::default();
    let mut said: Option<Duration> = None;
    // Held until the wait is over.
    let mut told: Option<Announced> = None;
    loop {
        // Tried again in each round: a single try is lost when another one asks at that moment.
        if world.first && told.is_none() {
            match world.line.announce() {
                held @ Announced::Held(_) => {
                    told = Some(held);
                    room.unheard = None;
                }
                Announced::NotYet(why) => {
                    if room.unheard.as_ref() != Some(&why) {
                        (world.say)(&format!(
                            "others do not know yet that this work goes first: {why}; it tries again"
                        ));
                    }
                    room.unheard = Some(why);
                }
            }
        }
        let why = if !world.first && world.line.first_waits() {
            room.lock = None;
            Some(Why::First)
        } else if room.lock.is_none() && room.alone.is_none() {
            match world.line.front() {
                Front::Mine(lock) => {
                    room.lock = lock;
                    look(world, limits, &mut room, said.is_some())
                }
                Front::Taken => Some(Why::Behind),
                Front::Without(why) => {
                    room.alone = Some(why);
                    continue;
                }
            }
        } else {
            look(world, limits, &mut room, said.is_some())
        };
        room.waited = waited();
        let Some(why) = why else { return room };
        room.why = Some(why);
        if (world.stopped)() {
            return room;
        }
        if room.waited >= limits.longest {
            room.late = Some(why);
            return room;
        }
        if said.is_none_or(|at| room.waited >= at + SAY) {
            said = Some(room.waited);
            (world.say)(&format!(
                "waits for room: {why}; it starts after {} s at the latest",
                limits.longest.saturating_sub(room.waited).as_secs()
            ));
        }
        if matches!(why, Why::First | Why::Behind) {
            world.clock.sleep(AGAIN);
        }
    }
}

/// Looks at the machine. A machine with idle time shows it in a moment; only one without is looked at for [`Limits::look`]. A waiter always
/// takes the long look.
fn look(world: &World<'_>, limits: &Limits, room: &mut Room, long: bool) -> Option<Why> {
    // Asked after each reading, which takes some seconds: work that goes first may have come meanwhile, or one that joined the wait.
    let full = |seen: Seen| {
        let first = !world.first && world.line.first_waits();
        let need = Limits {
            memory_mb: (world.need)(),
            ..*limits
        };
        seen.full(&need).or(first.then_some(Why::First))
    };
    if !long {
        room.seen = read(world, SHORT);
        let why = full(room.seen);
        if !matches!(why, Some(Why::Processor(_))) {
            return why;
        }
    }
    // A longest wait that is nearly over makes the look short, and never none.
    let left = limits.longest.saturating_sub(room.waited);
    room.seen = read(world, limits.look.min(left).max(SHORT));
    full(room.seen)
}

/// The share of idle time over the next `during`, and the memory after it.
fn read(world: &World<'_>, during: Duration) -> Seen {
    // The reading is the share since the one before.
    let _ = world.load.idle_percent();
    let mut left = during;
    while !left.is_zero() && !(world.stopped)() {
        let part = left.min(AGAIN);
        world.clock.sleep(part);
        left -= part;
    }
    Seen {
        idle: world.load.idle_percent(),
        memory_mb: world.load.available_memory_mb(),
    }
}

/// What someone brings who asks for room.
pub struct Ask<'a> {
    /// The folder with the line: everyone who shares it waits in one.
    pub root: &'a Path,
    /// The limits of the machine.
    pub limits: Limits,
    /// See [`World::need`].
    pub need: &'a dyn Fn() -> u64,
    /// See [`World::first`].
    pub first: bool,
    /// See [`World::load`].
    pub load: &'a dyn LoadSource,
    /// See [`World::clock`].
    pub clock: &'a dyn Clock,
    /// See [`World::stopped`].
    pub stopped: &'a dyn Fn() -> bool,
    /// See [`World::say`].
    pub say: &'a dyn Fn(&str),
}

impl Ask<'_> {
    /// Waits in the line of [`Ask::root`], and keeps the next one from looking for a moment. No longest wait: no wait and no look.
    pub fn wait(self) -> Room {
        if self.limits.longest.is_zero() {
            return Room::default();
        }
        let line = Files::of(self.root);
        let world = World {
            load: self.load,
            clock: self.clock,
            line: &line,
            need: self.need,
            first: self.first,
            stopped: self.stopped,
            say: self.say,
        };
        let mut room = wait(&world, &self.limits);
        room.keep(self.limits.apart);
        room
    }
}

impl Room {
    /// What it waited for, by the name in a record. `None`: it did not wait. One that ended at the longest wait has the answer `silent`.
    pub fn service(&self) -> Option<&'static str> {
        Some(match self.why? {
            Why::Processor(_) => "room-processor",
            Why::Memory(_) => "room-memory",
            Why::First => "room-behind-first",
            Why::Behind => "room-behind",
        })
    }

    /// What to tell once the wait is over. `None`: it took no time and nothing is wrong.
    pub fn text(&self) -> Option<String> {
        let secs = self.waited.as_secs();
        let over = match self.late {
            Some(why) => Some(format!("no room after {secs} s: {why}")),
            None => (secs > 0).then(|| format!("waited {secs} s for room")),
        };
        let alone = self.alone.as_ref();
        let alone = alone.map(|why| format!("other waiting steps are not seen: {why}"));
        // One that found room at its first look had nobody to tell.
        let unheard = self.unheard.as_ref().filter(|_| self.why.is_some());
        let unheard = unheard.map(|why| format!("others never knew that it goes first: {why}"));
        let unread = self.seen.idle.is_none() || self.seen.memory_mb.is_none();
        let unread = (unread && self.seen != Seen::default()).then(|| self.seen.text());
        let all: Vec<String> = [over, alone, unheard, unread]
            .into_iter()
            .flatten()
            .collect();
        (!all.is_empty()).then(|| all.join("; "))
    }

    /// Keeps the right to look for `apart`, so that the next one sees what this step brings. A process that ends sooner gives it back.
    pub fn keep(&mut self, apart: Duration) {
        if let Some(lock) = self.lock.take() {
            let thread = std::thread::Builder::new()
                .name("run-room".into())
                .spawn(move || {
                    std::thread::sleep(apart);
                    drop(lock);
                });
            // The next one then looks at once.
            paddock_proc::cleanup::logged("keeping the next step from its look", thread);
        }
    }
}

/// Whether what started this process has waited.
pub fn passed(get: &dyn Fn(&str) -> Option<String>) -> bool {
    get(PASSED_VAR).is_some()
}

/// The subcommands of cargo that build and take `--jobs`; `cargo xwin` hands the same ones on.
const BUILDS: &[&str] = &[
    "build", "b", "check", "c", "clippy", "test", "t", "doc", "d", "bench",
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

/// Whether a cargo command names a build at any word: another tool's subcommand builds too (`cargo fuzz build`).
fn names_a_build(args: &[String]) -> bool {
    let mut words = args.iter().skip(1).take_while(|a| *a != "--");
    program(args) == Some("cargo") && words.any(|a| BUILDS.contains(&a.as_str()))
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

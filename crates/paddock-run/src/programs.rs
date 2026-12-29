//! The record of the programs a step ran: one CLEF line (one JSON object) per event (ADR 0118, amendment of 2026-12-22). This is the
//! contract between the launcher that writes it and the views that read it; it starts and writes nothing.
//!
//! - **One launcher writes one step into one file of its own,** [`file_of`]: `<folder>/<TraceId>/programs-<SpanId of the step>.clef`. A launcher
//!   inside another, or beside it, has another span and so another file; nothing is ever appended to a file that exists. The file opens with
//!   `step.start` and closes with `record.end`, which counts the lines before it. Between them the lines need not be in the order of `@t`.
//! - **A run is the folder of its `TraceId`** ([`read::read_folder`]). Folders of other runs beside it are not looked at.
//! - **A program can stand in two files:** a launcher also sees what a launcher inside it started, under the same `SpanId`. It is counted
//!   once, in the innermost whole step, and not at all when it is the command of a step ([`read::RunRecord::programs`]). The numbers of a `step.end` cover everything below the step, so
//!   steps inside one another are never added up.
//! - **Every start has its end.** A program's end is written exactly when its start was ([`Room`]); one that is left to run ends as
//!   `released`. A step with a start or an end alone is not whole.
//! - **The reader is strict** ([`Line::parse`], [`read::read_step`]). Every line carries the format version [`V`]. A file of a version
//!   that is not in [`READ`] is refused as a whole, naming its version; what version 1 did not have yet reads as nothing said. An unknown event, an unknown key, a missing key or a value of the wrong kind
//!   refuses that line, and its step is then not whole. So a misspelled key is an error on the first run, not a view that says "not
//!   measured" for ever. A new event or key raises [`V`].
//! - **A value that could not be read is `null` with its reason** in `<Key>Why`, one of [`Unread`]; never 0 (ER-33). `null` without a reason
//!   is itself an answer and stands only in `Job`, `ParentSpanId`, `Signal`, `EndedBy`, `ReusedFrom`, `Reason` and the keys of [`About`].
//! - **Never in a line:** arguments, paths, variables. A program is written only through [`Program::of`], which knows the settings' list and
//!   writes [`OTHER`] for the rest; a [`Slug`] holds no dot, so no address; a [`Key`] is a hash; a reason comes from a closed list. `Job` and
//!   `Step` are text a person wrote: in a [`Title`] a word with the marks of a command, a path or an address is replaced by `?`, but it cannot
//!   know a secret word, so a step's title is the name given to the launcher, never its command ([`Title::given`]).
//! - **The file has no size limit; the memory has one** ([`Room`]): the lines that wait for the disk have a share for programs, samples and
//!   facts each. What a slow disk leaves no room for is left out and counted in `Dropped`.

mod keys;
pub mod read;

use crate::timefmt::{parse_rfc3339_micros, rfc3339_micros};
use keys::{Keys, Out};
use paddock_proc::{ProcessId, StartTime};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

/// The format version, the key `V` of every line.
pub const V: u64 = 3;
/// The versions a reader takes. An older one is read as long as a record of it can be there: 14 days after the tool that writes the next one
/// has landed. 2 brought the run, the machine and more counts; 3 brought the disk's answer and `cut`.
pub const READ: std::ops::RangeInclusive<u64> = 1..=V;
/// The most a reader takes into memory of one file: a guard against a broken file, far above any record.
pub const MAX_BYTES: usize = 256 << 20;
/// The most a writer keeps in memory for a slow disk ([`Room`]).
pub const WAITING: usize = 3 << 20;
/// The longest line, its line break not counted.
pub const MAX_LINE: usize = 4096;
/// The program name written for a program the settings do not list.
pub const OTHER: &str = "other";
/// The title written when a step or job was given none, or one of which no word can be kept.
pub const UNNAMED: &str = "unnamed";

/// `1` switches the recording on. Unset or anything else: the launcher only starts the command.
pub const RECORD_VAR: &str = "DEVKIT_RECORD";
/// The id of the whole run, `TraceId`: the landing's, or in CI `ci-<run>-<attempt>-<job slug>`.
pub const RUN_ID_VAR: &str = "DEVKIT_RUN_ID";
/// The span that started this program, `ParentSpanId`.
pub const PARENT_ID_VAR: &str = "DEVKIT_PARENT_ID";
/// What the run is for, in words: `Purpose`.
pub const PURPOSE_VAR: &str = "DEVKIT_PURPOSE";
/// The id of the run this one repeats or goes on with: `Repeats`.
pub const REPEATS_VAR: &str = "DEVKIT_REPEATS";
/// The file a tool appends its [`FactLine`]s to. The launcher makes one for each step. Unset: the tool writes nothing.
pub const FACTS_FILE_VAR: &str = "DEVKIT_FACTS_FILE";

/// Appends what a tool did to the facts file of its step ([`FACTS_FILE_VAR`]). Without a launcher around it nothing is written, and a file that
/// cannot be written costs only the facts, never the tool's work: the tool says so on its own output, which is the step's log.
///
/// # Errors
///
/// When the file cannot be written.
pub fn tell(facts: impl IntoIterator<Item = Fact>) -> std::io::Result<()> {
    match std::env::var_os(FACTS_FILE_VAR).filter(|f| !f.is_empty()) {
        Some(file) => tell_to(Path::new(&file), facts),
        None => Ok(()),
    }
}

pub(crate) fn tell_to(file: &Path, facts: impl IntoIterator<Item = Fact>) -> std::io::Result<()> {
    let at = crate::clock::Clock::now_micros(&crate::clock::SystemClock);
    let lines: String = facts
        .into_iter()
        .map(|fact| FactLine { at, fact }.text() + "\n")
        .collect();
    // One write: another tool of the step may append at the same time.
    let mut to = std::fs::File::options()
        .append(true)
        .create(true)
        .open(file)?;
    std::io::Write::write_all(&mut to, lines.as_bytes())
}

/// The file of the step `span` of the run `trace`. Both are plain names, so it stays in `folder`. The launcher makes it new; when it is
/// there already, or cannot be made, the step runs and is not recorded.
pub fn file_of(folder: &Path, trace: &Id, span: &Span) -> PathBuf {
    folder
        .join(trace.as_str())
        .join(format!("programs-{}.clef", span.as_str()))
}

/// The step whose file has this name; `None` for another file, `Some(None)` for a record's file with no usable span.
fn span_of(file_name: &str) -> Option<Option<Span>> {
    let span = file_name.strip_prefix("programs-")?.strip_suffix(".clef")?;
    Some(Span::read(span).filter(|s| !s.is_program()))
}

/// Why a line, or a whole file, was not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Written in another version of the format.
    Version(u64),
    /// Not one JSON object: a line cut off, or something else.
    NotAnObject,
    /// Longer than [`MAX_LINE`].
    TooLong(usize),
    /// An event this version does not have.
    Event(String),
    /// A key this event does not have.
    UnknownKey(String),
    /// A key this event must have.
    Missing(&'static str),
    /// A key holds a value it cannot hold.
    Value(&'static str),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Version(v) => write!(
                f,
                "the line has format version {v}, this reader knows {} to {V}: read it with the tool of the commit that wrote it",
                READ.start()
            ),
            Refusal::NotAnObject => write!(f, "the line is not one JSON object (cut off?)"),
            Refusal::TooLong(n) => write!(f, "the line has {n} bytes, more than {MAX_LINE}"),
            Refusal::Event(e) => write!(f, "unknown event {e:?}"),
            Refusal::UnknownKey(k) => write!(f, "unknown key {k:?} for this event"),
            Refusal::Missing(k) => write!(f, "`{k}` is missing"),
            Refusal::Value(k) => write!(f, "`{k}` holds a value it cannot hold"),
        }
    }
}

impl std::error::Error for Refusal {}

/// A closed list of words: the enum, its words and the way back.
macro_rules! words {
    ($(#[$m:meta])* $name:ident { $($(#[$d:meta])* $v:ident = $w:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($(#[$d])* $v),+ }
        impl $name {
            /// Every value.
            pub const ALL: &'static [$name] = &[$($name::$v),+];
            /// Its word in a line.
            pub fn word(self) -> &'static str {
                match self { $($name::$v => $w),+ }
            }
            /// The value of a word.
            pub fn of(word: &str) -> Option<$name> {
                $name::ALL.iter().copied().find(|v| v.word() == word)
            }
        }
    };
}

words! {
    /// Why a value could not be read (`<Key>Why`).
    Unread {
        /// This system, or its container, does not tell it.
        NotOffered = "not offered",
        /// The system refused to tell it.
        NotAllowed = "not allowed",
        /// The program was gone before the first look.
        Gone = "gone before a look",
        /// It still runs (a released helper has no exit code).
        StillRunning = "still running",
        /// The part that would read it is switched off.
        SwitchedOff = "switched off",
        /// No look has ended since the line before.
        NoLook = "no look since the line before",
        /// The reading itself failed.
        Failed = "reading failed",
    }
}

words! {
    /// The last sign of life the launcher saw.
    Sign {
        /// It printed something.
        Output = "output",
        /// It used the processor.
        Cpu = "cpu",
        /// It read or wrote.
        Io = "io",
    }
}

words! {
    /// What the judge found. In report mode the program goes on, so every word also stands beside an outcome of its own.
    Judged {
        /// Less than the limit has passed since the last sign of life, or since the start, at least one look could read it, and it was called
        /// nothing else before.
        Alive = "alive",
        /// No output, processor time, reading or writing for longer than the limit.
        Silence = "silence",
        /// Processor time over the limit with no output, reading or writing.
        Spin = "spin",
        /// Silent for longer than the limit, and proven to wait for a lock: the last thing the step printed is cargo's line "Blocking
        /// waiting for file lock on ...". Silence, no processor time or a lock file on the disk prove nothing. It is no reason to end the
        /// program: the job's own limit ends a wait that never does.
        Waiting = "waiting",
        /// Silent for longer than the limit, and a program of the step is paused (`kill -STOP`, App Tamer): it may go on when that one does.
        Paused = "paused",
    }
}

words! {
    /// How a program ended.
    Outcome {
        /// Exit code 0.
        Ok = "ok",
        /// Another exit code, or a signal nobody here sent.
        Failed = "failed",
        /// It ended, and nobody could read how: a program below the step's command, on a system that tells its exit code only to the
        /// program that started it.
        NotKnown = "not known",
        /// Ended because the run was cancelled (`EndedBy` `cancel`).
        Cancelled = "cancelled",
        /// Ended because its step had failed (`EndedBy` `failed step`).
        SteppedDown = "ended with its step",
        /// Ended by the judge (`EndedBy` `judge`); `Judged` says for what.
        EndedByJudge = "ended by judge",
        /// Still running after its step succeeded, and left to run.
        Released = "released",
        /// Told to end with its step, and still running at the launcher's last look.
        NotEnded = "not ended",
    }
}

impl Outcome {
    /// Who ended it (`EndedBy`); `None` when it ended by itself or still runs.
    pub fn ended_by(self) -> Option<&'static str> {
        match self {
            Outcome::Ok
            | Outcome::Failed
            | Outcome::NotKnown
            | Outcome::Released
            | Outcome::NotEnded => None,
            Outcome::Cancelled => Some("cancel"),
            Outcome::SteppedDown => Some("failed step"),
            Outcome::EndedByJudge => Some("judge"),
        }
    }

    /// Whether a program that left `left` behind can have ended this way. The reader refuses the rest, so a result nobody read is never
    /// shown as good or bad (ER-33).
    pub fn fits(self, left: Left) -> bool {
        let still = matches!(left, Left::Unread(Unread::StillRunning));
        match self {
            Outcome::Ok => left == Left::Code(0),
            Outcome::Failed => !matches!(left, Left::Code(0) | Left::Unread(_)),
            Outcome::NotKnown => matches!(left, Left::Unread(_)) && !still,
            Outcome::Released | Outcome::NotEnded => still,
            // Ended from here: whatever it left, it does not run any more.
            Outcome::Cancelled | Outcome::SteppedDown | Outcome::EndedByJudge => !still,
        }
    }
}

words! {
    /// What a step is for, as its caller says (`Kind`): a view sums time by it. The program cannot tell, `npm` installs, builds and tests.
    Work {
        /// Fetches or installs what the work needs.
        Setup = "setup",
        /// Builds code.
        Compile = "compile",
        /// Runs tests.
        Test = "test",
        /// Judges code without running it: lint, format, a gate.
        Check = "check",
        /// Packs an installer.
        Installer = "installer",
        /// Anything else, and a step whose caller said nothing.
        Other = "other",
    }
}

words! {
    /// Why a result was not reused.
    MissReason {
        /// Nothing is stored for this key.
        NoRecord = "no record",
        /// Whether something is stored, or whether it is whole, could not be read.
        Unread = "could not be read",
        /// The inputs could not be named, so there is no safe key.
        InputsUnknown = "inputs unknown",
        /// The stored result is past its age limit.
        TooOld = "too old",
        /// The stored result comes from a source this reader does not trust.
        NotTrusted = "not trusted",
        /// The reuse is switched off.
        SwitchedOff = "switched off",
        /// A run that must do everything again (nightly, tag).
        FreshOnPurpose = "fresh on purpose",
    }
}

/// Room for the lines a step always writes: `step.start`, `step.end` and `record.end`, each as long as a line can be.
const OWN: usize = 3 * (MAX_LINE + 1);
/// The most a `program.end` is longer than its `program.start`: both have the same place, and the rest of an end is numbers and words.
const END_MORE: usize = 1024;

/// What a share of [`Room`] is kept for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Share {
    /// The step's own lines, which always have room.
    Own,
    /// Starts and ends of programs.
    Programs,
    /// Samples of the machine.
    Samples,
    /// Facts of the step's tools.
    Facts,
}

/// The memory left for lines that wait for the disk. Asked for every line, before it is handed to a writer, so that `Lines` and `Dropped`
/// together are everything that was offered; the writer gives the room back when a line is written ([`Room::written`]). The lines of
/// programs, of samples and of facts have a share each: on a disk that does not keep up, a step that starts thousands of programs loses some
/// of them, never its result, a sample or a fact.
#[derive(Debug)]
pub struct Room {
    programs: usize,
    samples: usize,
    facts: usize,
    /// The programs whose start was written, with the room kept for their end.
    open: BTreeMap<Span, usize>,
    lines: u64,
    dropped: u64,
}

impl Default for Room {
    /// The room before anything waits.
    fn default() -> Room {
        let share = (WAITING - OWN) / 8;
        Room {
            programs: 6 * share,
            samples: share,
            facts: share,
            open: BTreeMap::new(),
            lines: 0,
            dropped: 0,
        }
    }
}

impl Room {
    /// Whether this line is written; asked once for each. `text` is [`Line::text`]. A start takes the room of its end with it, so the end
    /// is written exactly when the start was, however late it comes.
    pub fn takes(&mut self, line: &Line, text: &str) -> bool {
        let size = text.len() + 1;
        let fits = |left: &mut usize, size: usize| {
            let fits = size <= *left;
            *left -= if fits { size } else { 0 };
            fits
        };
        let span = &line.place.span;
        let taken = match &line.event {
            Event::StepStart(..) | Event::StepEnd(_) => true,
            // Counts the lines before it, not itself.
            Event::RecordEnd { .. } => return true,
            Event::ProgramStart(_) => {
                let end = size + END_MORE;
                let taken = !self.open.contains_key(span) && fits(&mut self.programs, size + end);
                if taken {
                    self.open.insert(span.clone(), end);
                }
                taken
            }
            Event::ProgramEnd(_) => match self.open.remove(span) {
                Some(kept) => {
                    self.programs += kept.saturating_sub(size);
                    true
                }
                None => false,
            },
            Event::Sample(_) => fits(&mut self.samples, size),
            Event::Fact(_) => fits(&mut self.facts, size),
        };
        *(if taken {
            &mut self.lines
        } else {
            &mut self.dropped
        }) += 1;
        taken
    }

    /// The share a line takes its room from.
    pub fn share(line: &Line) -> Share {
        match &line.event {
            Event::StepStart(..) | Event::StepEnd(_) | Event::RecordEnd { .. } => Share::Own,
            Event::ProgramStart(_) | Event::ProgramEnd(_) => Share::Programs,
            Event::Sample(_) => Share::Samples,
            Event::Fact(_) => Share::Facts,
        }
    }

    /// A line of `size` bytes with its line break is on the disk: its room is free again.
    pub fn written(&mut self, share: Share, size: usize) {
        match share {
            Share::Own => {}
            Share::Programs => self.programs += size,
            Share::Samples => self.samples += size,
            Share::Facts => self.facts += size,
        }
    }

    /// Whether any fact has room now.
    pub fn has_room_for_a_fact(&self) -> bool {
        self.facts > MAX_LINE
    }

    /// Counts lines that never became one of the record: the refused ones of the facts file ([`read::Facts::lost`]).
    pub fn lost(&mut self, lines: u64) {
        self.dropped += lines;
    }

    /// The programs whose start was written and whose end is still due. Each gets one before `step.end`, `released` when it is left to run.
    pub fn open(&self) -> impl Iterator<Item = &Span> {
        self.open.keys()
    }

    /// The last line's event: what was written and what was not.
    pub fn end(&self) -> Event {
        Event::RecordEnd {
            lines: self.lines,
            dropped: self.dropped,
        }
    }
}

/// A reading: the value, or why there is none.
pub type Reading<T> = Result<T, Unread>;

/// A checked piece of text: the type, its longest form, what it accepts.
macro_rules! text {
    ($(#[$m:meta])* $name:ident, $max:literal, $ok:expr) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);
        impl $name {
            /// The text, when it is one this type accepts.
            pub fn new(text: &str) -> Option<$name> {
                let ok: fn(&str) -> bool = $ok;
                (!text.is_empty() && text.chars().count() <= $max && ok(text)).then(|| $name(text.into()))
            }
            /// The text.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
    };
}

text! {
    /// The id of a run: `TraceId`, `ReusedFrom`. ASCII letters, digits, `.`, `_`, `-`, with a letter or digit at both ends:
    /// it names a folder on every system ([`file_of`]). What stands in it is its maker's business.
    Id, 128, |t| t.starts_with(|c: char| c.is_ascii_alphanumeric())
        && t.ends_with(|c: char| c.is_ascii_alphanumeric())
        && t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}
text! {
    /// The plain name of a service or a kind of key: lower-case words with hyphens, each begins with a letter and has at most 20
    /// characters. No dot, so no address; no long word, so no token.
    Slug, 64, |t| t.split('-').all(|w| w.len() <= 20
        && w.starts_with(|c: char| c.is_ascii_lowercase())
        && w.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()))
}
text! {
    /// A job's or a step's title: words of at most 32 characters with the marks of a sentence. A command, a path, an address, a file
    /// name or a setting is refused by its marks, and a token by its length.
    Title, 200, |t| t.split(' ').all(title_word)
}
text! {
    /// The hash of a result's inputs, lower-case hexadecimal.
    Key, 128, |t| t.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

text! {
    /// A version as a tool names it (`1.100.0`), or a commit's hash.
    Version, 48, |t| t.starts_with(|c: char| c.is_ascii_alphanumeric())
        && t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
}
text! {
    /// The name of a file without its folder.
    FileName, 200, |t| !t.starts_with(['.', '-', ' ']) && !t.ends_with(['.', ' '])
        && t.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | ' ' | '(' | ')'))
}

text! {
    /// A pattern of files as a workflow asks for it: relative to the step's checkout, so no drive, address or leading `/`.
    Asked, 200, |t| !t.starts_with(['/', ' ']) && !t.ends_with(' ')
        && t.chars().all(|c| c.is_ascii_alphanumeric()
            || matches!(c, '.' | '_' | '-' | '+' | '/' | '*' | '?' | '{' | '}' | '[' | ']' | '(' | ')' | ',' | ' '))
}

/// Whether a word may stand in a [`Title`]. A dot or a colon only ends a word (`172.16.1.1`, `host.net` and `http://` do not pass), and a
/// slash stands only between digits (`2/3`). `?` stands for a word that was refused.
fn title_word(word: &str) -> bool {
    if word == "?" {
        return true;
    }
    let plain = word.trim_end_matches(['.', ':', ')', ',']);
    let chars: Vec<char> = plain.chars().collect();
    let digit = |i: Option<usize>| {
        i.and_then(|i| chars.get(i))
            .is_some_and(char::is_ascii_digit)
    };
    word.chars().count() <= 32
        && !plain.starts_with('-')
        && chars.iter().enumerate().all(|(i, c)| match c {
            '/' => digit(i.checked_sub(1)) && digit(Some(i + 1)),
            c => {
                c.is_alphanumeric()
                    || matches!(
                        c,
                        '-' | '_' | '+' | '&' | '\'' | '#' | '%' | '(' | ')' | ','
                    )
            }
        })
}

impl Title {
    /// The title of a step or a job: the name it was given, with `?` for each word a title cannot hold (`Build ./dev` is `Build ?`) and
    /// for what is past its length. [`UNNAMED`] when nothing was given or no word is left. Never the command in its place. A view that
    /// compares a record with the job's list of steps sends the names of the list through here too.
    pub fn given(name: Option<&str>) -> Title {
        let mut title = String::new();
        for word in name.unwrap_or_default().split_whitespace() {
            let word = if title_word(word) { word } else { "?" };
            let gap = if title.is_empty() { "" } else { " " };
            // Two characters stay free for the last `?`.
            if title.chars().count() + gap.len() + word.chars().count() > 198 {
                title += " ?";
                break;
            }
            title = title + gap + word;
        }
        let kept = title.split(' ').any(|w| !matches!(w, "" | "?"));
        Title(if kept { title } else { UNNAMED.into() })
    }
}

/// A program as a line names it. [`Program::of`] is the only way to make one, so a name the settings do not list is never written.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Program(String);

impl Program {
    /// The program with this file name (`Cargo.EXE` is `cargo`): its name when `listed` knows it, else [`OTHER`].
    pub fn of(file_name: &str, listed: impl Fn(&str) -> bool) -> Program {
        let low = file_name.to_ascii_lowercase();
        let name = low.strip_suffix(".exe").unwrap_or(&low);
        Program::read(name)
            .filter(|p| listed(p.as_str()))
            .unwrap_or_else(|| Program(OTHER.into()))
    }

    /// The name in a line. The reader cannot know the writer's list; it holds the form.
    fn read(name: &str) -> Option<Program> {
        let ok = |c: char| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-' | '+')
        };
        ((1..=64).contains(&name.len()) && name.chars().all(ok)).then(|| Program(name.into()))
    }

    /// The name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An amount with two decimals (`3.25`), kept in hundredths so that a line reads back as it was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hundredths(pub u32);

/// The span of a step or of a program, made from a process and nothing else: `<pid>-<start in microseconds>` is a program,
/// `<pid>-<start>-<n>` the `n`th step of the launcher that is this process. So two launchers that see one program give it one span, and no
/// span is written that no process stands behind.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Span(String);

impl Span {
    /// The span of a program.
    pub fn program(process: ProcessId) -> Span {
        Span(format!(
            "{}-{}",
            process.pid(),
            process.started().as_micros()
        ))
    }

    /// The span of a launcher's step; `n` counts the steps this launcher process ran.
    pub fn step(launcher: ProcessId, n: u32) -> Span {
        Span(format!("{}-{n}", Span::program(launcher).0))
    }

    /// The span of a text, for [`PARENT_ID_VAR`] and a line: `None` unless it is written as the functions above write it.
    pub fn read(text: &str) -> Option<Span> {
        let span = Span(text.into());
        let (pid, start, n) = span.parts()?;
        let n = n.map(|n| format!("-{n}")).unwrap_or_default();
        (format!("{pid}-{start}{n}") == text).then_some(span)
    }

    /// The span.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether it is a program's, not a step's.
    pub fn is_program(&self) -> bool {
        matches!(self.parts(), Some((_, _, None)))
    }

    /// The process of a program's span; `None` for a step's.
    pub fn process(&self) -> Option<ProcessId> {
        let (pid, start, None) = self.parts()? else {
            return None;
        };
        Some(ProcessId::new(pid, StartTime::from_micros(start)))
    }

    /// The pid, the start and the number of a step.
    fn parts(&self) -> Option<(u32, u64, Option<u32>)> {
        let mut parts = self.0.split('-');
        let (pid, start) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
        let n = match parts.next() {
            Some(n) => Some(n.parse().ok()?),
            None => None,
        };
        parts.next().is_none().then_some((pid, start, n))
    }
}

/// Where a line belongs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The run ([`RUN_ID_VAR`]).
    pub trace: Id,
    /// The step's or the program's own span. A `sample`, a fact and `record.end` carry their step's.
    pub span: Span,
    /// The span that started it. For a step that is the step of the launcher around it ([`PARENT_ID_VAR`]), `None` when there is none.
    pub parent: Option<Span>,
    /// The CI job; `None` outside CI.
    pub job: Option<Title>,
    /// The step, by the name given to the launcher ([`Title::given`]).
    pub step: Title,
}

impl Place {
    /// The place of a program that `parent` started, below the step at this place.
    pub fn program(&self, process: ProcessId, parent: &Span) -> Place {
        Place {
            span: Span::program(process),
            parent: Some(parent.clone()),
            ..self.clone()
        }
    }
}

/// What the caller of a step says of the run it belongs to, and the machine it runs on. All of it stands in `step.start`, so a step's
/// file can be read alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct About {
    /// The session of the agent program that started it (`SessionId`): the value of the one variable the settings name.
    pub session: Option<Id>,
    /// What the run is for, in the caller's words ([`PURPOSE_VAR`]).
    pub purpose: Option<Title>,
    /// The run this one repeats or goes on with ([`REPEATS_VAR`]).
    pub repeats: Option<Id>,
    /// The commit it works on.
    pub commit: Option<Version>,
    /// The machine; `None` in version 1.
    pub host: Option<Host>,
}

/// The machine a step runs on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    /// The system and its version (`macos-27.3`).
    pub os: Option<Version>,
    /// Its processors.
    pub cores: Reading<u64>,
    /// All of its memory.
    pub memory_bytes: Reading<u64>,
}

impl About {
    /// What the environment says of the run, with the values of `secrets` taken out of the words. `session_var`: the variable that holds the
    /// session's id.
    pub fn of(
        get: impl Fn(&str) -> Option<String>,
        session_var: Option<&str>,
        secrets: &crate::mask::Secrets,
    ) -> About {
        let id = |name: &str| Id::new(&get(name)?);
        About {
            session: session_var.and_then(id),
            purpose: get(PURPOSE_VAR)
                .map(|p| Title::given(Some(secrets.own(&p).as_str())))
                .filter(|p| p.as_str() != UNNAMED),
            repeats: id(REPEATS_VAR),
            ..About::default()
        }
    }

    fn write(&self, o: &mut Out) {
        o.opt_text("SessionId", self.session.as_ref().map(Id::as_str));
        o.opt_text("Purpose", self.purpose.as_ref().map(Title::as_str));
        o.opt_text("Repeats", self.repeats.as_ref().map(Id::as_str));
        o.opt_text("Commit", self.commit.as_ref().map(Version::as_str));
        let host = self.host.as_ref();
        let unread = Err(Unread::Failed);
        o.opt_text("Os", host.and_then(|h| h.os.as_ref()).map(Version::as_str));
        o.reading("Cores", host.map_or(unread, |h| h.cores));
        o.reading("MemoryBytes", host.map_or(unread, |h| h.memory_bytes));
    }

    fn read(k: &mut Keys) -> Result<About, Refusal> {
        if k.version() < 2 {
            return Ok(About::default());
        }
        Ok(About {
            session: k.opt_typed("SessionId", Id::new)?,
            purpose: k.opt_typed("Purpose", Title::new)?,
            repeats: k.opt_typed("Repeats", Id::new)?,
            commit: k.opt_typed("Commit", Version::new)?,
            host: Some(Host {
                os: k.opt_typed("Os", Version::new)?,
                cores: k.reading("Cores")?,
                memory_bytes: k.reading("MemoryBytes")?,
            }),
        })
    }
}

/// The start of a step or a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    /// The program.
    pub program: Program,
    /// Its process; of a step the one its command runs as. In the text its pid (`Pid`) stands beside its span, for a reader of the machine's own
    /// logs; never something to act on (rule 53).
    pub process: ProcessId,
}

/// What a program left behind. In a line: `ExitCode` and `Signal`, of which one is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Left {
    /// An exit code, as the system gave it (a Windows crash code is negative).
    Code(i32),
    /// The signal that ended it.
    Signal(i32),
    /// Neither, and why.
    Unread(Unread),
}

/// What a program and everything it started used. Bytes are bytes, times are milliseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Used {
    /// Processor time.
    pub cpu_ms: Reading<u64>,
    /// The sum of the looks in which nothing moved: no output, processor time, reading or writing.
    pub idle_ms: Reading<u64>,
    /// The most memory held at one look, never 0.
    pub peak_bytes: Reading<u64>,
    /// Bytes read.
    pub read_bytes: Reading<u64>,
    /// Bytes written.
    pub written_bytes: Reading<u64>,
    /// Bytes printed.
    pub output_bytes: Reading<u64>,
    /// The longest stretch in which nothing moved.
    pub longest_quiet_ms: Reading<u64>,
    /// The last thing that moved.
    pub last_sign: Reading<Sign>,
}

/// How often the launcher looked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Looks {
    /// Looks taken.
    pub taken: u64,
    /// Those of them in which a reading was missing.
    pub not_measured: u64,
}

/// The judge's own proof that it looked. All counts are 0 where nobody judges, and `Judged` says so: `run`'s judge looks at a step as a
/// whole, not at each program below it. Without a finding `Judged` is no answer (`failed`) when the last sign of life, or the
/// start, is longer ago than the limit; a finding stays, because it was made from what was seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Judge {
    /// What it found.
    pub found: Reading<Judged>,
    /// The looks that were due.
    pub due: u64,
    /// The looks it took.
    pub looks: u64,
    /// Those in which it could not tell.
    pub not_measured: u64,
}

/// The end of a step or a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct End {
    /// Its exit code or signal.
    pub left: Left,
    /// How it ended.
    pub outcome: Outcome,
    /// How long it ran.
    pub duration_ms: u64,
    /// What it used.
    pub used: Used,
    /// The looks behind `used`.
    pub looks: Looks,
    /// The judge's looks.
    pub judge: Judge,
}

/// The machine at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    /// Cores in use, by everything.
    pub cores_busy: Reading<Hundredths>,
    /// Memory that could be had.
    pub free_bytes: Reading<u64>,
    /// The share of time, in percent, in which work waited for a processor (Linux only).
    pub pressure: Reading<Hundredths>,
    /// Cores in use by programs outside this step.
    pub other_cores: Reading<Hundredths>,
    /// Room on the disk of the step's folder.
    pub disk_free_bytes: Reading<u64>,
    /// The step's programs and their threads, waiting ones too.
    pub step_programs: Reading<u64>,
    /// See `step_programs`.
    pub step_threads: Reading<u64>,
    /// All programs of the machine and their threads.
    pub all_programs: Reading<u64>,
    /// See `all_programs`.
    pub all_threads: Reading<u64>,
    /// How long the disk of the record took to take in a small file; since version 3.
    pub disk_answer: Reading<DiskAnswer>,
}

/// The answer of the disk to a small file that is written and flushed, the longest one since the line before. The time holds what the
/// writer waited for a processor too, so a full machine makes it longer. In a line: `DiskAnswerMicros`, and `DiskAnswered` beside a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskAnswer {
    /// It came after this many microseconds.
    After(u64),
    /// None yet, for this many microseconds: to the file, or to the question for the free room.
    NotYet(u64),
}

/// One result that was asked for by its key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reuse {
    /// The hash of the inputs.
    pub key: Key,
    /// Which kind of key: two keys are compared only within one kind. `tree` is the launcher's own coarse one.
    pub kind: Slug,
    /// Whether there was a result, and from where, or why not.
    pub answer: ReuseAnswer,
}

/// Whether a result was reused. In a line: `Hit`, `ReusedFrom`, `Reason`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReuseAnswer {
    /// Reused, from this run when the store says which.
    Hit(Option<Id>),
    /// Done again, and why.
    Miss(MissReason),
}

/// One piece of work asked of a service outside the step, its tries together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    /// The service, by the plain name the tool gives it (`package-registry`), never an address.
    pub service: Slug,
    /// How often it was asked.
    pub tries: u32,
    /// How long all tries took.
    pub duration_ms: u64,
    /// The last answer.
    pub answer: Answer,
}

impl Service {
    /// The step waited `held` for `service`, once. `None`: no time worth a line.
    pub fn waited_for(
        service: &str,
        held: std::time::Duration,
        answer: AnswerWord,
    ) -> Option<Service> {
        let duration_ms = u64::try_from(held.as_millis()).unwrap_or(u64::MAX);
        let service = Slug::new(service).filter(|_| duration_ms > 0)?;
        Some(Service {
            service,
            tries: 1,
            duration_ms,
            answer: Answer::Word(answer),
        })
    }
}

/// A service's last answer. In a line: the HTTP status, or a word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// An HTTP status.
    Status(u16),
    /// Another ending.
    Word(AnswerWord),
}

words! {
    /// An answer that is no HTTP status.
    AnswerWord {
        /// Done, over a protocol without a status.
        Ok = "ok",
        /// No connection.
        Unreachable = "unreachable",
        /// It stopped answering.
        Silent = "silent",
        /// The connection broke.
        Cut = "cut",
        /// The answer did not have the expected content.
        Wrong = "wrong content",
        /// What was to be done for the step was not done: it went on as it was.
        Unchanged = "unchanged",
    }
}

/// What a tool says about its own work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fact {
    /// `reuse`.
    Reuse(Reuse),
    /// `service`.
    Service(Service),
    /// `build`.
    Build(Build),
    /// `output`.
    Output(Made),
    /// `leftover`: who still runs of a step that was ended. `Err` when it could not be found out; nothing is written when nobody is left.
    /// Each program that could be named has its own end too ([`Outcome::NotEnded`]).
    Leftover(Reading<StillRuns>),
    /// `cut`: the step's output is not whole, or may not be.
    Cut(Cut),
}

words! {
    /// What is known of the output that is not there (`Output`).
    Cut {
        /// Somebody still held the output open when the launcher stopped reading it.
        MayMissLast = "its last lines may be missing",
        /// A piece could not be read or written.
        Lost = "a part is lost",
    }
}

/// The programs of a step that was ended and that still run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StillRuns {
    /// How many are known, never 0.
    pub programs: u64,
    /// Whether it is not known of others: then there may be more.
    pub others_unknown: bool,
}

/// A file the step made for others (an installer, a package), or one it was asked for and that the record cannot hold (ER-33).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Made {
    /// A file.
    File {
        /// Its name.
        file: FileName,
        /// Its size; `Err` when it was not measured, in time or at all.
        bytes: Reading<u64>,
        /// The SHA-256 of its content, likewise.
        sha256: Reading<Key>,
    },
    /// None for a pattern that was asked for, or one of its files.
    Missed {
        /// The pattern.
        asked: Asked,
        /// What kept it out.
        why: Missing,
    },
}

words! {
    /// Why a file that was asked for is not in the record.
    Missing {
        /// The pattern matched no file.
        NotThere = "not there",
        /// Its name cannot stand in a record, so it is not measured.
        NameRefused = "name refused",
        /// A folder on its way could not be read, so nobody knows whether it is there.
        Unread = "unread",
    }
}

/// What one build did, as its program told it. With the samples it says why the same build takes longer another time: more packages were
/// built, or others used the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Build {
    /// The program that built.
    pub program: Program,
    /// Packages cargo began to build, the ones that failed included.
    pub built: Reading<u64>,
    /// Packages taken from the build folder as they were.
    pub fresh: Reading<u64>,
    /// Compiler calls the compiler cache answered. A package can need several, so this is not a part of `built`.
    pub from_cache: Reading<u64>,
    /// Why the first of the built ones was not fresh; [`Stale::Nothing`] exactly when none was built.
    pub stale: Reading<Stale>,
}

impl Build {
    /// Whether the reason goes with the number of built packages.
    fn fits(&self) -> bool {
        match (self.built, self.stale) {
            (Ok(built), Ok(stale)) => (built == 0) == (stale == Stale::Nothing),
            // conformance: dropped-error — a reading that is not there is no contradiction, and the record says that it is not there
            _ => true,
        }
    }
}

words! {
    /// Why a package had to be built.
    Stale {
        /// Nothing had to be.
        Nothing = "nothing",
        /// The build folder did not have it.
        NotBuilt = "not built before",
        /// One of its own files, or the time of one, changed.
        Source = "source",
        /// A package it needs was built.
        Dependency = "dependency",
        /// Flags, features, profile or compiler changed.
        Settings = "settings",
        /// A variable it reads changed.
        Environment = "environment",
        /// Another reason.
        Other = "other",
    }
}

/// One line of the facts file: a fact and its time. The launcher knows the place; a line that names one is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactLine {
    /// Epoch microseconds.
    pub at: u64,
    /// The fact.
    pub fact: Fact,
}

/// What happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// `step.start`: the first line of a step's record, with what the step is for.
    StepStart(Start, Work, About),
    /// `step.end`: the last line before `record.end`.
    StepEnd(End),
    /// `program.start`.
    ProgramStart(Start),
    /// `program.end`.
    ProgramEnd(End),
    /// `sample`.
    Sample(Sample),
    /// What a tool or the launcher says of the step's work ([`Fact::word`]).
    Fact(Fact),
    /// `record.end`: the last line of a file ([`Room::end`]).
    RecordEnd {
        /// The lines before this one.
        lines: u64,
        /// The lines that were left out: past a share, an end whose start was left out, a refused fact.
        dropped: u64,
    },
}

/// One line of the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Epoch microseconds.
    pub at: u64,
    /// Where it belongs.
    pub place: Place,
    /// What happened.
    pub event: Event,
}

impl Line {
    /// The line's text, without a line break.
    pub fn text(&self) -> String {
        let mut o = Out::new(self.event.word(), &rfc3339_micros(self.at));
        o.text("TraceId", self.place.trace.as_str());
        o.text("SpanId", self.place.span.as_str());
        o.opt_text("ParentSpanId", self.place.parent.as_ref().map(Span::as_str));
        o.opt_text("Job", self.place.job.as_ref().map(Title::as_str));
        o.text("Step", self.place.step.as_str());
        match &self.event {
            Event::StepStart(s, work, about) => {
                s.write(&mut o);
                o.text("CommandSpan", Span::program(s.process).as_str());
                o.text("Kind", work.word());
                about.write(&mut o);
            }
            Event::ProgramStart(s) => s.write(&mut o),
            Event::StepEnd(e) | Event::ProgramEnd(e) => e.write(&mut o),
            Event::Sample(s) => {
                o.hundredths("CoresBusy", s.cores_busy);
                o.reading("FreeBytes", s.free_bytes);
                o.hundredths("Pressure", s.pressure);
                o.hundredths("OtherCores", s.other_cores);
                o.reading("DiskFreeBytes", s.disk_free_bytes);
                o.reading("StepPrograms", s.step_programs);
                o.reading("StepThreads", s.step_threads);
                o.reading("AllPrograms", s.all_programs);
                o.reading("AllThreads", s.all_threads);
                let micros = s.disk_answer.map(|a| match a {
                    DiskAnswer::After(micros) | DiskAnswer::NotYet(micros) => micros,
                });
                o.reading("DiskAnswerMicros", micros);
                // conformance: dropped-error — the reading above writes it down
                if let Ok(answer) = s.disk_answer {
                    o.flag("DiskAnswered", matches!(answer, DiskAnswer::After(_)));
                }
            }
            Event::Fact(f) => f.write(&mut o),
            Event::RecordEnd { lines, dropped } => {
                o.num("Lines", *lines);
                o.num("Dropped", *dropped);
            }
        }
        o.done()
    }

    /// The line of a text. Strict: see the module's text.
    pub fn parse(bytes: &[u8]) -> Result<Line, Refusal> {
        let mut k = Keys::open(bytes)?;
        let (at, word) = head(&mut k)?;
        let place = Place {
            trace: k.typed("TraceId", Id::new)?,
            span: k.typed("SpanId", Span::read)?,
            parent: k.opt_typed("ParentSpanId", Span::read)?,
            job: k.opt_typed("Job", Title::new)?,
            step: k.typed("Step", Title::new)?,
        };
        let event = match word.as_str() {
            "step.start" => {
                let command = k.typed("CommandSpan", |s| Span::read(s)?.process())?;
                let start = Start::read(&mut k, command)?;
                let work = k.typed("Kind", Work::of)?;
                Event::StepStart(start, work, About::read(&mut k)?)
            }
            "program.start" => {
                let process = place.span.process().ok_or(Refusal::Value("SpanId"))?;
                Event::ProgramStart(Start::read(&mut k, process)?)
            }
            // The launcher waits for the step's own command, so that one is never left to run.
            "step.end" => match End::read(&mut k)? {
                e if matches!(e.outcome, Outcome::Released | Outcome::NotEnded) => {
                    return Err(Refusal::Value("Outcome"));
                }
                e => Event::StepEnd(e),
            },
            "program.end" => Event::ProgramEnd(End::read(&mut k)?),
            "sample" => Event::Sample(Sample {
                cores_busy: k.hundredths("CoresBusy")?,
                free_bytes: k.reading("FreeBytes")?,
                pressure: k.hundredths("Pressure")?,
                other_cores: k.hundredths("OtherCores")?,
                disk_free_bytes: k.reading_since(2, "DiskFreeBytes")?,
                step_programs: k.reading_since(2, "StepPrograms")?,
                step_threads: k.reading_since(2, "StepThreads")?,
                all_programs: k.reading_since(2, "AllPrograms")?,
                all_threads: k.reading_since(2, "AllThreads")?,
                disk_answer: match k.reading_since(3, "DiskAnswerMicros")? {
                    Err(why) => Err(why),
                    Ok(micros) if k.flag("DiskAnswered")? => Ok(DiskAnswer::After(micros)),
                    Ok(micros) => Ok(DiskAnswer::NotYet(micros)),
                },
            }),
            "record.end" => Event::RecordEnd {
                lines: k.num("Lines")?,
                dropped: k.num("Dropped")?,
            },
            _ => Event::Fact(Fact::read(&word, &mut k)?),
        };
        k.close()?;
        if matches!(event, Event::ProgramStart(_) | Event::ProgramEnd(_)) != place.span.is_program()
        {
            return Err(Refusal::Value("SpanId"));
        }
        Ok(Line { at, place, event })
    }
}

/// The time and the event of a line.
fn head(k: &mut Keys) -> Result<(u64, String), Refusal> {
    let at = parse_rfc3339_micros(&k.string("@t")?).ok_or(Refusal::Value("@t"))?;
    Ok((at, k.string("Event")?))
}

impl Event {
    /// The event's word in a line.
    pub fn word(&self) -> &'static str {
        match self {
            Event::StepStart(..) => "step.start",
            Event::StepEnd(_) => "step.end",
            Event::ProgramStart(_) => "program.start",
            Event::ProgramEnd(_) => "program.end",
            Event::Sample(_) => "sample",
            Event::Fact(f) => f.word(),
            Event::RecordEnd { .. } => "record.end",
        }
    }
}

impl Start {
    fn write(&self, o: &mut Out) {
        o.text("Program", self.program.as_str());
        o.num("Pid", self.process.pid().into());
    }

    fn read(k: &mut Keys, process: ProcessId) -> Result<Start, Refusal> {
        if k.small("Pid")? != process.pid() {
            return Err(Refusal::Value("Pid"));
        }
        Ok(Start {
            program: k.typed("Program", Program::read)?,
            process,
        })
    }
}

impl End {
    fn write(&self, o: &mut Out) {
        let (code, signal) = match self.left {
            Left::Code(c) => (Ok(i64::from(c)), None),
            Left::Signal(s) => (Ok(0), Some(i64::from(s))),
            Left::Unread(why) => (Err(why), None),
        };
        match signal {
            Some(_) => o.opt_int("ExitCode", None),
            None => o.int_reading("ExitCode", code),
        }
        o.opt_int("Signal", signal);
        o.text("Outcome", self.outcome.word());
        o.opt_text("EndedBy", self.outcome.ended_by());
        o.num("DurationMs", self.duration_ms);
        let u = &self.used;
        o.reading("CpuMs", u.cpu_ms);
        o.reading("IdleMs", u.idle_ms);
        o.reading("PeakBytes", u.peak_bytes);
        o.reading("ReadBytes", u.read_bytes);
        o.reading("WrittenBytes", u.written_bytes);
        o.reading("OutputBytes", u.output_bytes);
        o.reading("LongestQuietMs", u.longest_quiet_ms);
        o.word_reading("LastSign", u.last_sign.map(Sign::word));
        o.num("Looks", self.looks.taken);
        o.num("LooksNotMeasured", self.looks.not_measured);
        o.word_reading("Judged", self.judge.found.map(Judged::word));
        o.num("JudgeDue", self.judge.due);
        o.num("JudgeLooks", self.judge.looks);
        o.num("JudgeNotMeasured", self.judge.not_measured);
    }

    fn read(k: &mut Keys) -> Result<End, Refusal> {
        let signal = k.opt_int("Signal")?;
        let left = match signal {
            Some(s) => {
                if k.opt_int("ExitCode")?.is_some() {
                    return Err(Refusal::Value("ExitCode"));
                }
                Left::Signal(s)
            }
            None => k
                .int_reading("ExitCode")?
                .map_or_else(Left::Unread, Left::Code),
        };
        let outcome = k.typed("Outcome", Outcome::of)?;
        if !outcome.fits(left) {
            return Err(Refusal::Value("Outcome"));
        }
        if k.opt_string("EndedBy")?.as_deref() != outcome.ended_by() {
            return Err(Refusal::Value("EndedBy"));
        }
        let end = End {
            left,
            outcome,
            duration_ms: k.num("DurationMs")?,
            used: Used {
                cpu_ms: k.reading("CpuMs")?,
                idle_ms: k.reading("IdleMs")?,
                // A 0 is from before 30 December 2026, for a program that had ended before the first look: nobody read it.
                peak_bytes: k
                    .reading("PeakBytes")?
                    .and_then(|bytes| (bytes > 0).then_some(bytes).ok_or(Unread::Failed)),
                read_bytes: k.reading("ReadBytes")?,
                written_bytes: k.reading("WrittenBytes")?,
                output_bytes: k.reading("OutputBytes")?,
                longest_quiet_ms: k.reading("LongestQuietMs")?,
                last_sign: k.word_reading("LastSign", Sign::of)?,
            },
            looks: Looks {
                taken: k.num("Looks")?,
                not_measured: k.num("LooksNotMeasured")?,
            },
            judge: Judge {
                found: k.word_reading("Judged", Judged::of)?,
                due: k.num("JudgeDue")?,
                looks: k.num("JudgeLooks")?,
                not_measured: k.num("JudgeNotMeasured")?,
            },
        };
        // The judge ends a program only for a reason it names.
        if outcome == Outcome::EndedByJudge
            // conformance: dropped-error — a record whose reason was not read is refused too
            && !matches!(end.judge.found, Ok(Judged::Silence | Judged::Spin))
        {
            return Err(Refusal::Value("Judged"));
        }
        Ok(end)
    }
}

impl Fact {
    /// The event's word in a line.
    pub fn word(&self) -> &'static str {
        match self {
            Fact::Reuse(_) => "reuse",
            Fact::Service(_) => "service",
            Fact::Build(_) => "build",
            Fact::Output(_) => "output",
            Fact::Leftover(_) => "leftover",
            Fact::Cut(_) => "cut",
        }
    }

    fn write(&self, o: &mut Out) {
        match self {
            Fact::Reuse(r) => {
                o.text("Key", r.key.as_str());
                o.text("KeyKind", r.kind.as_str());
                let (hit, from, reason) = match &r.answer {
                    ReuseAnswer::Hit(from) => (true, from.as_ref().map(Id::as_str), None),
                    ReuseAnswer::Miss(why) => (false, None, Some(why.word())),
                };
                o.flag("Hit", hit);
                o.opt_text("ReusedFrom", from);
                o.opt_text("Reason", reason);
            }
            Fact::Service(s) => {
                o.text("Service", s.service.as_str());
                o.num("Tries", s.tries.into());
                o.num("DurationMs", s.duration_ms);
                match s.answer {
                    Answer::Status(n) => o.num("Answer", n.into()),
                    Answer::Word(w) => o.text("Answer", w.word()),
                }
            }
            Fact::Build(b) => {
                o.text("Program", b.program.as_str());
                o.reading("Built", b.built);
                o.reading("Fresh", b.fresh);
                o.reading("FromCache", b.from_cache);
                o.word_reading("Stale", b.stale.map(Stale::word));
            }
            Fact::Output(Made::File {
                file,
                bytes,
                sha256,
            }) => {
                o.text("File", file.as_str());
                o.reading("Bytes", *bytes);
                o.text_reading(
                    "Sha256",
                    sha256.as_ref().map(Key::as_str).map_err(|why| *why),
                );
            }
            Fact::Output(Made::Missed { asked, why }) => {
                o.text("Asked", asked.as_str());
                o.text("Missing", why.word());
            }
            Fact::Leftover(still) => {
                o.reading("Programs", still.map(|s| s.programs));
                // conformance: dropped-error — the reading above writes it down
                if let Ok(still) = still {
                    o.flag("OthersUnknown", still.others_unknown);
                }
            }
            Fact::Cut(cut) => o.text("Output", cut.word()),
        }
    }

    fn read(word: &str, k: &mut Keys) -> Result<Fact, Refusal> {
        match word {
            "reuse" => {
                let (key, kind) = (k.typed("Key", Key::new)?, k.typed("KeyKind", Slug::new)?);
                let (hit, from) = (k.flag("Hit")?, k.opt_typed("ReusedFrom", Id::new)?);
                let reason = k.opt_typed("Reason", MissReason::of)?;
                let answer = match (hit, from, reason) {
                    (true, from, None) => ReuseAnswer::Hit(from),
                    (false, None, Some(why)) => ReuseAnswer::Miss(why),
                    (false, Some(_), _) => return Err(Refusal::Value("ReusedFrom")),
                    _ => return Err(Refusal::Value("Reason")),
                };
                Ok(Fact::Reuse(Reuse { key, kind, answer }))
            }
            "service" => Ok(Fact::Service(Service {
                service: k.typed("Service", Slug::new)?,
                tries: k.small("Tries")?,
                duration_ms: k.num("DurationMs")?,
                answer: k.answer("Answer")?,
            })),
            "build" => {
                let build = Build {
                    program: k.typed("Program", Program::read)?,
                    built: k.reading("Built")?,
                    fresh: k.reading("Fresh")?,
                    from_cache: k.reading("FromCache")?,
                    stale: k.word_reading("Stale", Stale::of)?,
                };
                build
                    .fits()
                    .then_some(Fact::Build(build))
                    .ok_or(Refusal::Value("Stale"))
            }
            "output" => Ok(Fact::Output(if k.has("Asked") {
                Made::Missed {
                    asked: k.typed("Asked", Asked::new)?,
                    why: k.typed("Missing", Missing::of)?,
                }
            } else {
                Made::File {
                    file: k.typed("File", FileName::new)?,
                    bytes: k.reading("Bytes")?,
                    sha256: k.word_reading("Sha256", |s| Key::new(s).filter(|_| s.len() == 64))?,
                }
            })),
            "leftover" => match k.reading("Programs")? {
                Ok(0) => Err(Refusal::Value("Programs")),
                Ok(programs) => Ok(Fact::Leftover(Ok(StillRuns {
                    programs,
                    others_unknown: k.flag("OthersUnknown")?,
                }))),
                Err(why) => Ok(Fact::Leftover(Err(why))),
            },
            "cut" => Ok(Fact::Cut(k.typed("Output", Cut::of)?)),
            other => Err(Refusal::Event(keys::shown(other))),
        }
    }
}

impl FactLine {
    /// The line's text, without a line break. A tool appends it and a line break in one write.
    pub fn text(&self) -> String {
        let mut o = Out::new(self.fact.word(), &rfc3339_micros(self.at));
        self.fact.write(&mut o);
        o.done()
    }

    /// The fact of a text; as strict as [`Line::parse`].
    pub fn parse(bytes: &[u8]) -> Result<FactLine, Refusal> {
        let mut k = Keys::open(bytes)?;
        let (at, word) = head(&mut k)?;
        let fact = Fact::read(&word, &mut k)?;
        k.close()?;
        Ok(FactLine { at, fact })
    }

    /// The record's line of this fact, in the step the launcher runs.
    pub fn at_place(self, place: Place) -> Line {
        Line {
            at: self.at,
            place,
            event: Event::Fact(self.fact),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_tools_tell_one_step_and_the_reader_gets_every_fact() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("facts.clef");
        let fact = |key: &str| {
            Fact::Reuse(Reuse {
                key: Key::new(key).unwrap(),
                kind: Slug::new("tests").unwrap(),
                answer: ReuseAnswer::Miss(MissReason::NoRecord),
            })
        };
        tell_to(&file, [fact("aa"), fact("ab")]).unwrap();
        tell_to(&file, [fact("ac")]).unwrap();
        let read = read::read_facts(&std::fs::read(&file).unwrap());
        assert_eq!(read.lost, 0);
        let got: Vec<Fact> = read.facts.into_iter().map(|f| f.fact).collect();
        assert_eq!(got, [fact("aa"), fact("ab"), fact("ac")]);
        // A folder that is not there costs the facts and nothing else.
        assert!(tell_to(&dir.path().join("none/facts.clef"), [fact("aa")]).is_err());
    }
}

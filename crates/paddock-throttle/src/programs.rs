//! The record of the programs a step ran: one CLEF line (one JSON object) per event, in the file [`FILE`] (ADR 0118, amendment of
//! 2026-12-22). This is the contract between the launcher that writes it and the views that read it; it starts and writes nothing.
//!
//! - **One launcher writes one step.** Its lines open with `step.start` and close with `record.end`, which counts the lines before it. The
//!   steps of a job follow one another in the file and never mix: a launcher that runs beside another writes a file of its own.
//! - **The reader is strict** ([`Line::parse`], [`read::read_all`]). Every line carries the format version [`V`]. A record of another version
//!   is refused as a whole, naming both versions. An unknown event, an unknown key, a missing key or a value of the wrong kind
//!   refuses that line, and its step is then not whole. So a misspelled key is an error on the first run, not a view that says "not
//!   measured" for ever. A new event or key raises [`V`].
//! - **A value that could not be read is `null` with its reason** in `<Key>Why`, one of [`Unread`]; never 0 (ER-33). `null` without a reason
//!   is itself an answer and stands only in `Job`, `ParentSpanId`, `Signal`, `EndedBy`, `ReusedFrom` and `Reason`.
//! - **Never in a line:** arguments, paths, variables. A program is written only through [`Program::of`], which knows the settings' list and
//!   writes [`OTHER`] for the rest; a [`Slug`] holds no dot, so no address; a [`Key`] is a hash; a reason comes from a closed list. `Job` and
//!   `Step` are text a person wrote: a [`Title`] refuses the marks of a command, a path or an address, but it cannot know a secret word, so
//!   a step's title is the name given to the launcher, never its command ([`Title::given`]).
//! - **The size is bounded by dropping, never by refusing** ([`Room`]): a step has a share of the file, and only the lines of its programs,
//!   samples and facts are left out, counted in `Dropped`.

mod keys;
pub mod read;

use crate::timefmt::{parse_rfc3339_micros, rfc3339_micros};
use keys::{Keys, Out};
use std::fmt;

/// The record's name, inside a job's record artifact and in a local run's folder.
pub const FILE: &str = "programs.clef";
/// The format version, the key `V` of every line.
pub const V: u64 = 1;
/// The largest record a reader takes. A writer keeps below it with [`Room`].
pub const MAX_BYTES: usize = 2 << 20;
/// The longest line, its line break not counted.
pub const MAX_LINE: usize = 4096;
/// The program name written for a program the settings do not list.
pub const OTHER: &str = "other";
/// The title written when a step or job was given none, or one a [`Title`] cannot hold.
pub const UNNAMED: &str = "unnamed";

/// `1` switches the recording on. Unset or anything else: the launcher only starts the command.
pub const RECORD_VAR: &str = "DEVKIT_RECORD";
/// The id of the whole run, `TraceId`: the landing's, or in CI `ci-<run>-<attempt>-<job slug>`.
pub const RUN_ID_VAR: &str = "DEVKIT_RUN_ID";
/// The span that started this program, `ParentSpanId`.
pub const PARENT_ID_VAR: &str = "DEVKIT_PARENT_ID";
/// The file a tool appends its [`FactLine`]s to. The launcher makes one for each step. Unset: the tool writes nothing.
pub const FACTS_FILE_VAR: &str = "DEVKIT_FACTS_FILE";

/// Why a line, or a whole record, was not taken.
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
                "the line has format version {v}, this reader knows version {V}: read it with the tool of the commit that wrote it"
            ),
            Refusal::NotAnObject => write!(f, "the line is not one JSON object (cut off?)"),
            Refusal::TooLong(n) => write!(f, "the line has {n} bytes, more than {MAX_LINE}"),
            Refusal::Event(e) => write!(f, "unknown event {e:?} in version {V}"),
            Refusal::UnknownKey(k) => write!(f, "unknown key {k:?} for this event in version {V}"),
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
    /// What the judge found. In report mode the program goes on, so `silence` and `spin` also stand beside an outcome of its own.
    Judged {
        /// Working all the time.
        Alive = "alive",
        /// No output, processor time, reading or writing for longer than the limit.
        Silence = "silence",
        /// Processor time over the limit with no output, reading or writing.
        Spin = "spin",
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
    }
}

impl Outcome {
    /// Who ended it (`EndedBy`); `None` when it ended by itself or still runs.
    pub fn ended_by(self) -> Option<&'static str> {
        match self {
            Outcome::Ok | Outcome::Failed | Outcome::NotKnown | Outcome::Released => None,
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
            Outcome::Released => still,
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

/// The lines a step always writes: `step.start`, `step.end` and `record.end`, each as long as a line can be.
const OWN: usize = 3 * (MAX_LINE + 1);
/// The steps of one file whose own lines always have room.
pub const STEPS: usize = 40;

/// What one step may still write. Its own three lines always fit; the lines of its programs, its samples and its facts are left out when
/// its share is used, and the launcher counts them in `Dropped`. So a step that starts thousands of programs loses some of them, never
/// its result, and takes no room from the steps after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    share: usize,
    programs: usize,
}

impl Room {
    /// The room of a step whose record begins after `file` bytes: half of what is free beside the own lines of [`STEPS`] steps. `None`
    /// when not even its own lines fit: the step is then not recorded.
    pub fn after(file: usize) -> Option<Room> {
        (file + OWN <= MAX_BYTES).then(|| {
            let share = MAX_BYTES.saturating_sub(STEPS * OWN + file) / 2;
            // Programs stop first, so that samples and facts go on.
            Room {
                share,
                programs: share / 4 * 3,
            }
        })
    }

    /// Whether this line is written. Asked once for each line; `text` is [`Line::text`].
    pub fn takes(&mut self, event: &Event, text: &str) -> bool {
        let size = text.len() + 1;
        let program = match event {
            Event::StepStart(..) | Event::StepEnd(_) | Event::RecordEnd { .. } => return true,
            Event::ProgramStart(_) | Event::ProgramEnd(_) => size,
            Event::Sample(_) | Event::Fact(_) => 0,
        };
        let fits = size <= self.share && program <= self.programs;
        if fits {
            self.share -= size;
            self.programs -= program;
        }
        fits
    }
}

/// What a launcher writes before its first line into a file whose last byte is `last`: a line break when an earlier launcher was ended in
/// the middle of a line, so that the broken line stays that step's.
pub fn before_first_line(last: Option<u8>) -> &'static str {
    match last {
        None | Some(b'\n') => "",
        Some(_) => "\n",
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
    /// An id: `TraceId`, `SpanId`, `ParentSpanId`, `ReusedFrom`. ASCII letters, digits, `.`, `_`, `-`.
    Id, 128, |t| t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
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

/// Whether a word may stand in a [`Title`]. A dot or a colon only ends a word (`172.16.1.1`, `host.net` and `http://` do not pass), and a
/// slash stands only between digits (`2/3`).
fn title_word(word: &str) -> bool {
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
    /// The title of a step or a job: the name it was given, [`UNNAMED`] when it was given none or one that does not fit. Never the
    /// command in its place.
    pub fn given(name: Option<&str>) -> Title {
        name.and_then(Title::new)
            .unwrap_or_else(|| Title(UNNAMED.into()))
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

/// Where a line belongs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The run ([`RUN_ID_VAR`]).
    pub trace: Id,
    /// The step's or the program's own span. A `sample`, a fact and `record.end` carry their step's.
    pub span: Id,
    /// The span that started it; `None` when nothing named one.
    pub parent: Option<Id>,
    /// The CI job; `None` outside CI.
    pub job: Option<Title>,
    /// The step, by the name given to the launcher ([`Title::given`]).
    pub step: Title,
}

/// The start of a step or a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    /// The program.
    pub program: Program,
    /// Its process id, for a reader of the machine's own logs; never something to act on (rule 53).
    pub pid: u32,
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
    /// The most memory held at one look.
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

/// The judge's own proof that it looked. All counts are 0 while it is switched off, and `Judged` says so.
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
    }
}

/// What a tool says about its own work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fact {
    /// `reuse`.
    Reuse(Reuse),
    /// `service`.
    Service(Service),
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
    StepStart(Start, Work),
    /// `step.end`: the last line before `record.end`.
    StepEnd(End),
    /// `program.start`.
    ProgramStart(Start),
    /// `program.end`.
    ProgramEnd(End),
    /// `sample`.
    Sample(Sample),
    /// `reuse` or `service`.
    Fact(Fact),
    /// `record.end`: the last line of a step's record.
    RecordEnd {
        /// The lines before this one, from the step's `step.start` on.
        lines: u64,
        /// The lines the writer left out (the size limit, a full queue, a refused fact).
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
        o.opt_text("ParentSpanId", self.place.parent.as_ref().map(Id::as_str));
        o.opt_text("Job", self.place.job.as_ref().map(Title::as_str));
        o.text("Step", self.place.step.as_str());
        match &self.event {
            Event::StepStart(s, work) => {
                s.write(&mut o);
                o.text("Kind", work.word());
            }
            Event::ProgramStart(s) => s.write(&mut o),
            Event::StepEnd(e) | Event::ProgramEnd(e) => e.write(&mut o),
            Event::Sample(s) => {
                o.hundredths("CoresBusy", s.cores_busy);
                o.reading("FreeBytes", s.free_bytes);
                o.hundredths("Pressure", s.pressure);
                o.hundredths("OtherCores", s.other_cores);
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
            span: k.typed("SpanId", Id::new)?,
            parent: k.opt_typed("ParentSpanId", Id::new)?,
            job: k.opt_typed("Job", Title::new)?,
            step: k.typed("Step", Title::new)?,
        };
        let event = match word.as_str() {
            "step.start" => Event::StepStart(Start::read(&mut k)?, k.typed("Kind", Work::of)?),
            "program.start" => Event::ProgramStart(Start::read(&mut k)?),
            // The launcher waits for the step's own command, so that one is never left to run.
            "step.end" => match End::read(&mut k)? {
                e if e.outcome == Outcome::Released => return Err(Refusal::Value("Outcome")),
                e => Event::StepEnd(e),
            },
            "program.end" => Event::ProgramEnd(End::read(&mut k)?),
            "sample" => Event::Sample(Sample {
                cores_busy: k.hundredths("CoresBusy")?,
                free_bytes: k.reading("FreeBytes")?,
                pressure: k.hundredths("Pressure")?,
                other_cores: k.hundredths("OtherCores")?,
            }),
            "record.end" => Event::RecordEnd {
                lines: k.num("Lines")?,
                dropped: k.num("Dropped")?,
            },
            _ => Event::Fact(Fact::read(&word, &mut k)?),
        };
        k.close()?;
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
        o.num("Pid", self.pid.into());
    }

    fn read(k: &mut Keys) -> Result<Start, Refusal> {
        Ok(Start {
            program: k.typed("Program", Program::read)?,
            pid: k.small("Pid")?,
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
                peak_bytes: k.reading("PeakBytes")?,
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

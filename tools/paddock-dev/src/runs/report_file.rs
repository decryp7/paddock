//! `run-page.json`, the file for programs that lies beside a run's page: a [`Report`] as JSON and back. Pure.
//!
//! - A value that is not known is `{"notKnown": "<why>"}`, never 0, `null` or a gap (ER-33). `null` says that there is known to be none.
//! - A section that an older file does not have reads as "not in this report". Every other gap in the file is an error, and so is a word that
//!   this version does not know: a file is read whole or not at all.
//! - A field or a word is written here by hand and not taken from its Rust name, so that a new name in the code never changes the file.
//! - A new section needs no new [`FORM`]; a changed one does.

use super::advice::{Advice, Again, Saving, Tip, What};
use super::compare::{Against, Comparison, Held, Pair};
use super::report::{
    Asked, Before, Blind, BlindTest, BusyShare, CacheUse, Cause, Chain, Counted, Curve, Error, FailedTest, Failure, Gap, Here, Holder, Job,
    JobAt, JobLoad, Kind, LandingEnd, LastLine, LeftOut, Link, Load, Machine, MachineFault, Moment, NotMeasured, OtherWork, Outcome,
    Places, Program, Quiet, Repeat, Report, Round, Run, Share, Step, Tests, Time, TimePart, ToDo, Tools, Used, Wait, WaitedFor, Warned,
};
use crate::ci_runs::role::Role;
use crate::shown::{Known, Shown, log_text};
use paddock_run::mask::Secrets;
use serde_json::{Map, Value};

/// The name of the file.
pub const NAME: &str = "run-page.json";
/// The number of the form that this version writes, and the only one that it reads.
pub const FORM: u64 = 1;
/// No file of ours is longer; a longer one is not read.
pub const MOST: usize = 32 << 20;
/// Why a section is not known that the file does not have.
const NOT_HERE: &str = "not in this report";
const WHY: &str = "notKnown";

/// The file of `report`.
pub fn write(report: &Report) -> String {
    let mut all = Map::from_iter([("form".to_string(), Value::from(FORM))]);
    if let Value::Object(fields) = report.put() {
        all.extend(fields);
    }
    Value::Object(all).to_string()
}

/// The report in the file `text`, or why it can't be read.
pub fn read(text: &str) -> Result<Report, String> {
    Report::take(&parsed(text)?)
}

/// What an earlier run's file says of the tests that could not look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    /// The jobs that ran.
    pub jobs: Vec<RanJob>,
    /// The log of each of them was read.
    pub every_log: bool,
}

/// A job of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RanJob {
    /// Its name.
    pub name: Shown,
    /// What it asked of its machine; empty when that is not known.
    pub labels: Vec<Shown>,
    /// Its tests that could not look.
    pub blind: Vec<RanBlind>,
    /// There may be more of these.
    pub maybe_more: bool,
}

/// A test that could not look in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RanBlind {
    /// Its package and name.
    pub test: Shown,
    /// Why.
    pub why: Shown,
    /// Where that run did it on this system.
    pub places: Places,
}

/// [`Ran`] from the file `text`. Only the fields that it needs are read, so a file that was written before another part of the report changed
/// says it too.
pub fn ran(text: &str) -> Result<Ran, String> {
    struct Blinds(JobAt, Vec<RanBlind>, bool);
    impl Filed for Blinds {
        fn put(&self) -> Value {
            Value::Null
        }
        fn take(from: &Value) -> Result<Self, String> {
            let tests: Vec<Value> = field(from, "tests")?;
            let test = |t: &Value| {
                Ok::<_, String>(RanBlind {
                    test: field(t, "what")?,
                    why: field(t, "why")?,
                    places: field(t, "places")?,
                })
            };
            let tests = tests.iter().map(test).collect::<Result<_, _>>()?;
            Ok(Blinds(
                field(from, "job")?,
                tests,
                !field::<Vec<Shown>>(from, "maybeMore")?.is_empty(),
            ))
        }
    }
    let all = parsed(text)?;
    let listed: Vec<Value> = field(&all, "jobs")?;
    let not_measured: Value = field(&all, "notMeasured")?;
    let logs: Share = field(&not_measured, "logs")?;
    let mut blind: Vec<Blinds> = field(&not_measured, "couldNotLook")?;
    let mut jobs = Vec::new();
    for (i, job) in listed.iter().enumerate() {
        let (own, others) = blind.into_iter().partition(|b| b.0 == JobAt(i));
        blind = others;
        let own: Vec<Blinds> = own;
        if matches!(field(job, "outcome")?, Outcome::DidNotRun(_) | Outcome::Open) {
            continue;
        }
        let machine: Known<Option<Machine>> = field(job, "machine")?;
        jobs.push(RanJob {
            name: field(job, "name")?,
            // conformance: dropped-error — empty is the word for "not known" here
            labels: machine.ok().flatten().map(|m| m.labels).unwrap_or_default(),
            maybe_more: own.iter().any(|b| b.2),
            blind: own.into_iter().flat_map(|b| b.1).collect(),
        });
    }
    Ok(Ran {
        jobs,
        every_log: logs.read == logs.of,
    })
}

fn parsed(text: &str) -> Result<Value, String> {
    if text.len() > MOST {
        return Err(format!("it has {} bytes, and no file of ours has more than {MOST}", text.len()));
    }
    // says-none: the text was read, and this is what the parser says of it
    let all: Value = serde_json::from_str(text).map_err(|e| format!("it is no JSON: {e}"))?;
    match all["form"].as_u64() {
        Some(FORM) => Ok(all),
        Some(other) => Err(format!("it has the form {other}, and this version of the tool reads only {FORM}")),
        None => Err("it does not say in which form it is written".into()),
    }
}

/// A value of the report in the file.
trait Filed: Sized {
    /// As it stands in the file.
    fn put(&self) -> Value;
    /// From the file.
    fn take(from: &Value) -> Result<Self, String>;
    /// What a missing field means; `None` when it must be there.
    fn missing() -> Option<Self> {
        None
    }
}

/// The field `key` of an object.
fn field<T: Filed>(from: &Value, key: &str) -> Result<T, String> {
    let object = from.as_object().ok_or_else(|| format!("{} is no object", short(from)))?;
    let found = match object.get(key) {
        Some(value) => T::take(value),
        None => T::missing().ok_or_else(|| "it is missing".into()),
    };
    found.map_err(|why| format!("{key}: {why}"))
}

/// The beginning of a value, for an error.
fn short(value: &Value) -> String {
    let text = value.to_string();
    let cut: String = text.chars().take(60).collect();
    if cut.len() < text.len() { cut + "…" } else { cut }
}

macro_rules! numbers {
    ($($t:ty),+) => { $(
        impl Filed for $t {
            fn put(&self) -> Value {
                Value::from(*self)
            }
            fn take(from: &Value) -> Result<Self, String> {
                let read = serde_json::from_value(from.clone());
                read.map_err(|e| format!("{} is not the number it should be: {e}", short(from)))
            }
        }
    )+ };
}
numbers!(u32, u64, usize, i64);

impl Filed for Value {
    fn put(&self) -> Value {
        self.clone()
    }
    fn take(from: &Value) -> Result<Self, String> {
        Ok(from.clone())
    }
}

impl Filed for bool {
    fn put(&self) -> Value {
        Value::from(*self)
    }
    fn take(from: &Value) -> Result<Self, String> {
        from.as_bool().ok_or_else(|| format!("{} is neither true nor false", short(from)))
    }
}

impl Filed for Shown {
    fn put(&self) -> Value {
        Value::from(self.as_str())
    }
    /// The file came from outside, so its texts are made fit for a page again.
    fn take(from: &Value) -> Result<Self, String> {
        let text = from.as_str().ok_or_else(|| format!("{} is no text", short(from)))?;
        Ok(log_text(&Secrets::default(), text))
    }
}

impl<T: Filed> Filed for Vec<T> {
    fn put(&self) -> Value {
        self.iter().map(Filed::put).collect()
    }
    fn take(from: &Value) -> Result<Self, String> {
        let list = from.as_array().ok_or_else(|| format!("{} is no list", short(from)))?;
        let one = |(i, v)| T::take(v).map_err(|why| format!("[{i}]: {why}"));
        list.iter().enumerate().map(one).collect()
    }
}

impl<T: Filed> Filed for Option<T> {
    fn put(&self) -> Value {
        self.as_ref().map_or(Value::Null, Filed::put)
    }
    fn take(from: &Value) -> Result<Self, String> {
        if from.is_null() { Ok(None) } else { T::take(from).map(Some) }
    }
}

impl<T: Filed> Filed for Known<T> {
    fn put(&self) -> Value {
        match self {
            Ok(value) => value.put(),
            Err(why) => Value::Object(Map::from_iter([(WHY.to_string(), why.put())])),
        }
    }
    fn take(from: &Value) -> Result<Self, String> {
        match from.get(WHY) {
            Some(why) => Ok(Err(Shown::take(why)?)),
            None => T::take(from).map(Ok),
        }
    }
    fn missing() -> Option<Self> {
        Some(Err(NOT_HERE.into()))
    }
}

impl<A: Filed, B: Filed> Filed for (A, B) {
    fn put(&self) -> Value {
        Value::Array(vec![self.0.put(), self.1.put()])
    }
    fn take(from: &Value) -> Result<Self, String> {
        match from.as_array().map(Vec::as_slice) {
            Some([a, b]) => Ok((A::take(a)?, B::take(b)?)),
            _ => Err(format!("{} is no pair", short(from))),
        }
    }
}

impl Filed for JobAt {
    fn put(&self) -> Value {
        self.0.put()
    }
    fn take(from: &Value) -> Result<Self, String> {
        usize::take(from).map(JobAt)
    }
}

/// A type with fields. It is taken apart without `..`: a new field does not compile until it stands here.
macro_rules! object {
    ($t:ident { $($f:ident = $key:literal),+ $(,)? }) => {
        impl Filed for $t {
            fn put(&self) -> Value {
                let $t { $($f),+ } = self;
                Value::Object(Map::from_iter([$(($key.to_string(), $f.put())),+]))
            }
            fn take(from: &Value) -> Result<Self, String> {
                Ok($t { $($f: field(from, $key)?),+ })
            }
        }
    };
}

/// A type that is one of several: a word, or `{"<word>": <what it holds>}`.
macro_rules! choice {
    ($t:ident { $($unit:ident = $word:literal),* $(,)? } $({ $($held:ident($inner:ty) = $name:literal),+ $(,)? })?) => {
        impl Filed for $t {
            fn put(&self) -> Value {
                match self {
                    $($t::$unit => Value::from($word),)*
                    $($($t::$held(inner) => Value::Object(Map::from_iter([($name.to_string(), inner.put())])),)+)?
                }
            }
            fn take(from: &Value) -> Result<Self, String> {
                match from.as_str() {
                    $(Some($word) => return Ok($t::$unit),)*
                    _ => {}
                }
                $($(if let Some(inner) = from.get($name) {
                    return <$inner>::take(inner).map($t::$held).map_err(|why| format!("{}: {why}", $name));
                })+)?
                Err(format!("{} is no word that this version of the tool knows", short(from)))
            }
        }
    };
}

object!(Report {
    run = "run",
    jobs = "jobs",
    chain = "chain",
    time = "time",
    failures = "failures",
    not_measured = "notMeasured",
    load = "load",
    here = "here",
    repeat = "repeat",
    beside = "beside",
    advice = "advice",
});
object!(Advice {
    faster = "faster",
    logs = "logs",
    again = "again",
    records = "records",
});
object!(Tip {
    what = "what",
    jobs = "jobs",
    saves = "savesMicros",
});
choice!(What {} { Before(Shown) = "before", Place(Shown) = "place", PlaceNotKnown(Shown) = "placeNotKnown" });
object!(Saving {
    least = "least",
    most = "most",
});
object!(Again {
    what = "what",
    jobs = "jobs",
    cost = "costMicros",
});
object!(Comparison { runs = "runs", run = "run", jobs = "jobs", not = "not" });
object!(Pair { job = "job", tests = "tests", held = "held" });
object!(Held { took = "took", unsure = "unsure", waited = "waited" });
object!(Against { here = "here", least = "least", middle = "middle", most = "most", of = "of" });
choice!(Asked { Whole = "whole", Part = "part" } { FailedOf(u64) = "failedOf" });
object!(Run {
    id = "id",
    attempt = "attempt",
    url = "url",
    workflow = "workflow",
    role = "role",
    title = "title",
    commit = "commit",
    git_ref = "ref",
    asked = "asked",
    compared_with = "comparedWith",
    created = "created",
    as_of = "asOf",
});
object!(Job {
    id = "id",
    name = "name",
    url = "url",
    outcome = "outcome",
    optional = "optional",
    calls = "calls",
    machine = "machine",
    created = "created",
    started = "started",
    ended = "ended",
    needs = "needs",
    steps = "steps",
    waits = "waits",
    last_line = "lastLine",
    tests = "tests",
});
object!(LastLine { at = "at", text = "text", cut = "cut" });
object!(Machine { name = "name", labels = "labels" });
object!(Step { name = "name", outcome = "outcome", started = "started", ended = "ended" });
object!(Wait { from = "from", to = "to", on = "for" });
object!(OtherWork { what = "what", held_by = "heldBy" });
choice!(WaitedFor { Room = "room" } { Other(OtherWork) = "otherJob" });
object!(Chain { links = "links", ran_on = "ranOn" });
object!(Link { job = "job", cause = "cause" });
object!(Time { length = "length", parts = "parts" });
object!(TimePart { kind = "kind", took = "took", longest_step = "longestStep", longest_took = "longestStepTook" });
object!(Failure {
    job = "job",
    step = "step",
    error = "error",
    tests = "tests",
    round = "round",
    seen_before = "seenBefore",
    programs = "programs",
    machines = "machines",
    machine_fault = "machineFault",
    kept = "kept",
    todo = "toDo",
});
object!(MachineFault { what = "what", next = "next" });
object!(Tests { failed = "failed", flaky = "flaky", more = "more" });
object!(FailedTest { name = "name", said = "said" });
object!(Round { nth = "nth", of = "of" });
object!(Moment {
    from = "from",
    to = "to",
    tests = "tests",
    machines = "machines",
    not_known = "jobsNotKnown",
    sentence = "sentence",
});
object!(NotMeasured { blind = "couldNotLook", left_out = "leftOut", gaps = "gaps", logs = "logs", records = "records", unrecorded = "keepNoRecord" });
object!(Blind { job = "job", tests = "tests", maybe_more = "maybeMore" });
object!(BlindTest { what = "what", why = "why", places = "places", before = "before" });
object!(Places { looked = "couldLook", blind = "couldNot" });
choice!(Before {} {
    Also(u64) = "alsoIn",
    Better((u64, Places)) = "betterIn",
    OtherReason((u64, Shown)) = "otherReasonIn",
    NotNamed(u64) = "notNamedIn",
});
object!(LeftOut { job = "job", tests = "tests" });
object!(Counted { ran = "ran", left_out = "leftOut" });
object!(Gap { what = "what", why = "why" });
object!(Share { read = "read", of = "of" });
object!(Load { machines = "machines", jobs = "jobs", warnings = "warnings", in_code = "warningsInCode", in_code_by = "warningsInCodeBy" });
object!(Curve {
    machine = "machine",
    from = "from",
    to = "to",
    every = "every",
    busy = "busyHundredths",
    most = "mostHundredths",
    all = "allHundredths",
});
object!(JobLoad { job = "job", did = "did" });
object!(Used {
    own = "ownHundredths",
    busy = "machine",
    least_free = "leastFreeBytes",
    quiet = "longestQuiet",
    programs = "programs",
    cache = "compileCache",
    killed = "memoryFull",
});
object!(BusyShare { all = "allHundredths", seen = "seen" });
object!(Quiet { long = "long", step = "step" });
object!(Program { name = "name", count = "count", took = "processorTime" });
object!(CacheUse { hits = "hits", misses = "misses", refused = "cannotBeCached" });
object!(Warned { text = "text", times = "times", differs = "otherNumbers", jobs = "jobs", helper = "helper" });
object!(Repeat { command = "command", tools = "tools" });
object!(Tools { machine = "machine", versions = "versions" });

choice!(Role {
    Landing = "landing",
    Rule54 = "rule54",
    Trial = "trial",
    Main = "main",
    Scheduled = "scheduled",
    Other = "other",
});
choice!(Outcome {
    Passed = "passed",
    Failed = "failed",
    NotMeasured = "notMeasured",
    Cancelled = "cancelled",
    Open = "open",
} {
    NotKnown(Shown) = "notKnown",
    DidNotRun(Known<Shown>) = "didNotRun",
});
choice!(Kind {
    WaitedForMachine = "waitedForMachine",
    WaitedForJob = "waitedForJob",
    EarlierTry = "earlierTry",
    Other = "other",
    NotKnown = "notKnown",
} {
    Work(Shown) = "work",
});
choice!(Error {} { Why(Shown) = "why", Only(Shown) = "onlyThatItFailed" });
choice!(ToDo {
    Test = "test",
    Build = "build",
    Lint = "lint",
    Hung = "hung",
    Network = "network",
    Machine = "machine",
    NotKnown = "notKnown",
});
choice!(LandingEnd { Goes = "goes" } {
    Landed(i64) = "landed",
    DidNotLand(Shown) = "didNotLand",
    WentOn(u64) = "wentOnWithRun",
    NotKnown(Shown) = "notKnown",
});

/// The one that holds a type of several fields itself: `{"<word>": {..}}`.
fn under(word: &str, fields: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    let inner = Map::from_iter(fields.into_iter().map(|(key, value)| (key.to_string(), value)));
    Value::Object(Map::from_iter([(word.to_string(), Value::Object(inner))]))
}

impl Filed for Holder {
    fn put(&self) -> Value {
        match self {
            Holder::Job(job) => under("ofThisRun", [("job", job.put())]),
            Holder::OtherRun { run, job } => under("ofAnotherRun", [("run", run.put()), ("job", job.put())]),
        }
    }
    fn take(from: &Value) -> Result<Self, String> {
        if let Some(own) = from.get("ofThisRun") {
            return field(own, "job").map(Holder::Job);
        }
        let other = from.get("ofAnotherRun").ok_or_else(|| format!("{} names no job", short(from)))?;
        Ok(Holder::OtherRun {
            run: field(other, "run")?,
            job: field(other, "job")?,
        })
    }
}

impl Filed for Cause {
    fn put(&self) -> Value {
        match self {
            Cause::First => "first".into(),
            Cause::StartedAgain => "startedAgain".into(),
            Cause::NotKnown(why) => Value::Object(Map::from_iter([(WHY.to_string(), why.put())])),
            Cause::Needed(job) => under("needed", [("job", job.put())]),
            Cause::Place { waited, held_by } => under("place", [("waited", waited.put()), ("heldBy", held_by.put())]),
        }
    }
    fn take(from: &Value) -> Result<Self, String> {
        match from.as_str() {
            Some("first") => return Ok(Cause::First),
            Some("startedAgain") => return Ok(Cause::StartedAgain),
            _ => {}
        }
        if let Some(why) = from.get(WHY) {
            return Shown::take(why).map(Cause::NotKnown);
        }
        if let Some(needed) = from.get("needed") {
            return field(needed, "job").map(Cause::Needed);
        }
        let place = from
            .get("place")
            .ok_or_else(|| format!("{} is no cause that this version of the tool knows", short(from)))?;
        Ok(Cause::Place {
            waited: field(place, "waited")?,
            held_by: field(place, "heldBy")?,
        })
    }
}

impl Filed for Here {
    fn put(&self) -> Value {
        match self {
            Here::NotAsked => "notAsked".into(),
            Here::NoLanding => "noLanding".into(),
            Here::NotKnown(why) => Value::Object(Map::from_iter([(WHY.to_string(), why.put())])),
            Here::Landing { end, steps, gaps } => under("landing", [("end", end.put()), ("steps", steps.put()), ("gaps", gaps.put())]),
        }
    }
    fn take(from: &Value) -> Result<Self, String> {
        match from.as_str() {
            Some("notAsked") => return Ok(Here::NotAsked),
            Some("noLanding") => return Ok(Here::NoLanding),
            _ => {}
        }
        if let Some(why) = from.get(WHY) {
            return Shown::take(why).map(Here::NotKnown);
        }
        let landing = from
            .get("landing")
            .ok_or_else(|| format!("{} is nothing that this version of the tool knows", short(from)))?;
        Ok(Here::Landing {
            end: field(landing, "end")?,
            steps: field(landing, "steps")?,
            gaps: field(landing, "gaps")?,
        })
    }
}

#[cfg(test)]
#[path = "report_file_tests.rs"]
mod tests;

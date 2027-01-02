//! The results as events of Debrief's own in a NetTrace file (ADR 0019, decision 3), and back.
//!
//! The library writes a whole file each time and puts it in the place of the old one. So the newest sums are always there, and a file never grows.
//! Every event has a version. A reader refuses an event or a version that it doesn't know: a part left out without a word would look like a count.

use crate::counts::{Lost, MethodSum, PairSum};
use crate::heap::{Alive, Chain, FollowedSum, Holding, Link, RootKind, Size, Summary};
use crate::names::Name;
use crate::who::{By, Class, ClassNumber, Method};
use debrief_nettrace_writer::{utf16z, EventType, NetTraceWriter, TraceHeader};
use std::fmt;
use std::io::{self, Write};
use std::num::NonZeroU32;

/// The provider of these events.
pub const PROVIDER: &str = "Debrief-Exact";
/// The version of every event here.
pub const VERSION: u32 = 1;

/// One event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    /// The first one: what was chosen and where it runs.
    Start(Start),
    /// A counted method with its sums.
    Method(MethodRecord),
    /// How often one method called another. It has no mark of its own: where the mark of `method` says "at least", this number is "at least" too.
    /// What a melted method called itself stands under the method that it was melted into.
    Caller {
        /// Who called.
        caller: By,
        /// The called one.
        method: Method,
        /// How often.
        calls: u64,
    },
    /// A type.
    Class {
        /// Its number in this file.
        class: ClassNumber,
        /// Its name.
        name: Name,
    },
    /// New objects of a type, made in a method. Those of a melted method stand under the method that it was melted into.
    Allocation {
        /// Who made them.
        by: By,
        /// The type.
        class: Class,
        /// How many, and their bytes.
        sum: PairSum,
    },
    /// One collection.
    Collection(Collection),
    /// A picture of memory.
    Picture(PictureRecord),
    /// A type in the picture before this event.
    Alive(Alive),
    /// What holds a type in the picture before this event.
    Holder {
        /// The type that was asked for.
        name: String,
        /// What was found.
        found: Holding<NamedChain>,
    },
    /// What isn't in the numbers.
    Lost(Lost),
    /// The last one. A file without it was cut.
    End(End),
}

/// What was chosen and where it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Start {
    /// The process.
    pub process: u32,
    /// 1: .NET Framework, 2: modern .NET, 0: not known.
    pub runtime: u8,
    /// The runtime's version in four parts.
    pub version: [u16; 4],
    /// How much is recorded of each call, 0 to 3 (see [`crate::settings::Calls`]).
    pub calls: u8,
    /// What happens to small methods, 0 to 2 (see [`crate::small::SmallMethods`]).
    pub small: u8,
    /// Memory: 1 collections, 2 allocations, 4 pictures.
    pub memory: u8,
}

/// A counted method with its sums.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodRecord {
    /// Its number in this file.
    pub method: Method,
    /// Its name with type and parameters.
    pub name: Name,
    /// The file that holds it. `None`: .NET didn't say.
    pub module: Option<String>,
    /// The sums.
    pub sum: MethodSum,
    /// .NET melted it into others somewhere: every count is "at least". Nobody may show it as exact, nor a number that is derived from it.
    pub at_least: bool,
}

/// One collection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Collection {
    /// Its number, from 1.
    pub number: u64,
    /// Why it ran, as .NET numbers it: 1 asked for, 0 another reason.
    pub reason: u32,
    /// Which generations were collected, one bit each.
    pub generations: u32,
    /// When it began, in ticks.
    pub start: u64,
    /// How long it took, in ticks.
    pub took: u64,
    /// How long the program stood still for it, in ticks. `None`: .NET didn't say, or the program hasn't gone on yet.
    pub pause: Option<u64>,
    /// The memory after it. `None`: .NET didn't say.
    pub after: Option<After>,
}

/// The memory after a collection, for generation 0, 1, 2, large objects and pinned objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct After {
    /// Bytes in use.
    pub sizes: [u64; 5],
    /// Bytes reserved.
    pub reserved: [u64; 5],
}

/// A picture of memory without its types, which follow as events of their own.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PictureRecord {
    /// The name that Debrief gave it.
    pub label: String,
    /// When it was taken, in ticks.
    pub taken: u64,
    /// The sums. Its `types` stay empty here.
    pub summary: Summary,
    /// Objects that are followed, when that was chosen.
    pub followed: FollowedSum,
}

/// A chain with names instead of numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedChain {
    /// What keeps the first object alive.
    pub root: RootKind,
    /// The objects, the held one last.
    pub links: Vec<NamedLink>,
    /// Links that were left out in the middle.
    pub left_out: u64,
}

/// One object of a chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedLink {
    /// Its type.
    pub class: Name,
    /// The field or entry that holds the next one. `None`: it isn't known.
    pub field: Option<String>,
    /// Its size.
    pub bytes: Size,
}

impl NamedChain {
    /// Puts names to a chain.
    pub fn of(chain: &Chain, mut name: impl FnMut(&Link) -> (Name, Option<String>)) -> NamedChain {
        NamedChain {
            root: chain.root,
            links: chain
                .links
                .iter()
                .map(|link| {
                    let (class, field) = name(link);
                    NamedLink {
                        class,
                        field,
                        bytes: link.bytes,
                    }
                })
                .collect(),
            left_out: chain.left_out,
        }
    }
}

/// The end of a file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct End {
    /// The program ended in the ordinary way, and these are the last numbers.
    pub last: bool,
    /// Exceptions thrown.
    pub exceptions: u64,
    /// Methods that .NET compiled.
    pub compiled: u64,
    /// Tables in use; a thread that ended leaves its table to the next.
    pub threads: u32,
    /// Faults in our own code that were caught.
    pub caught: u64,
    /// Files that could not be written. The next one that could holds everything up to then.
    pub writes_failed: u64,
    /// Why the latest of them failed, in the words of the system; empty when none did.
    pub write_error: String,
    /// Collections that are not listed one by one.
    pub collections_not_listed: u64,
    /// Pictures that are not in this file, because there were too many.
    pub pictures_not_kept: u64,
    /// Modules that .NET unloaded. A number that it gives anew after that is asked about anew.
    pub modules_unloaded: u64,
}

/// Why an event can't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportError {
    /// An event that this version doesn't know.
    UnknownEvent(u32),
    /// A version that this one doesn't know.
    UnknownVersion {
        /// The event.
        event: u32,
        /// Its version.
        version: u32,
    },
    /// The event ends too early.
    Cut(u32),
    /// More bytes than the event has fields.
    TooLong(u32),
    /// A field holds a value that it can't have.
    BadValue {
        /// The event.
        event: u32,
        /// The field.
        field: &'static str,
    },
}

impl fmt::Display for ReportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReportError::UnknownEvent(id) => write!(f, "{PROVIDER}: event {id} is not known to this version of Debrief"),
            ReportError::UnknownVersion { event, version } => {
                write!(
                    f,
                    "{PROVIDER}: version {version} of event {event} is not known to this version of Debrief"
                )
            }
            ReportError::Cut(id) => write!(f, "{PROVIDER}: event {id} ends too early"),
            ReportError::TooLong(id) => write!(f, "{PROVIDER}: event {id} is longer than its fields"),
            ReportError::BadValue { event, field } => write!(f, "{PROVIDER}: event {event} has an impossible {field}"),
        }
    }
}

impl std::error::Error for ReportError {}

/// Writes the fields of one event.
#[derive(Default)]
struct Fields(Vec<u8>);

impl Fields {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn numbers(&mut self, all: &[u64]) {
        all.iter().for_each(|v| self.u64(*v));
    }
    fn text(&mut self, v: &str) {
        utf16z(&mut self.0, &crate::names::clean(v));
    }
    fn maybe(&mut self, v: Option<&String>) {
        self.u8(u8::from(v.is_some()));
        if let Some(v) = v {
            self.text(v);
        }
    }
    fn name(&mut self, v: &Name) {
        match v {
            Name::Unknown => self.u8(0),
            Name::Part(text) => {
                self.u8(1);
                self.text(text);
            }
            Name::Whole(text) => {
                self.u8(2);
                self.text(text);
            }
        }
    }
    /// Which case it is, and its number where the case has one.
    fn by(&mut self, v: By) {
        match v {
            By::Unknown => self.u8(0),
            By::Outside => self.u8(1),
            By::Method(m) => {
                self.u8(2);
                self.u32(m.number());
            }
        }
    }
    fn class(&mut self, v: Class) {
        match v {
            Class::Unknown => self.u8(0),
            Class::Known(c) => {
                self.u8(1);
                self.u32(c.number());
            }
        }
    }
}

/// Reads them back.
struct Payload<'a> {
    event: u32,
    rest: &'a [u8],
}

impl Payload<'_> {
    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], ReportError> {
        let (first, rest) = self.rest.split_first_chunk::<N>().ok_or(ReportError::Cut(self.event))?;
        self.rest = rest;
        Ok(*first)
    }
    fn u8(&mut self) -> Result<u8, ReportError> {
        Ok(u8::from_le_bytes(self.bytes()?))
    }
    fn u16(&mut self) -> Result<u16, ReportError> {
        Ok(u16::from_le_bytes(self.bytes()?))
    }
    fn u32(&mut self) -> Result<u32, ReportError> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }
    fn u64(&mut self) -> Result<u64, ReportError> {
        Ok(u64::from_le_bytes(self.bytes()?))
    }
    fn numbers<const N: usize>(&mut self) -> Result<[u64; N], ReportError> {
        let mut all = [0; N];
        for v in &mut all {
            *v = self.u64()?;
        }
        Ok(all)
    }
    fn flag(&mut self, field: &'static str) -> Result<bool, ReportError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(self.bad(field)),
        }
    }
    fn text(&mut self, field: &'static str) -> Result<String, ReportError> {
        let mut units = Vec::new();
        loop {
            match self.u16()? {
                0 => return String::from_utf16(&units).map_err(|_| self.bad(field)),
                _ if units.len() >= 2 * crate::limits::NAME => return Err(self.bad(field)),
                unit => units.push(unit),
            }
        }
    }
    fn maybe(&mut self, field: &'static str) -> Result<Option<String>, ReportError> {
        self.flag(field)?.then(|| self.text(field)).transpose()
    }
    fn name(&mut self, field: &'static str) -> Result<Name, ReportError> {
        Ok(match self.u8()? {
            0 => Name::Unknown,
            1 => Name::Part(self.text(field)?),
            2 => Name::Whole(self.text(field)?),
            _ => return Err(self.bad(field)),
        })
    }
    fn method(&mut self) -> Result<Method, ReportError> {
        Method::new(self.u32()?).ok_or(self.bad("method"))
    }
    fn class_number(&mut self) -> Result<ClassNumber, ReportError> {
        ClassNumber::new(self.u32()?).ok_or(self.bad("type"))
    }
    fn by(&mut self) -> Result<By, ReportError> {
        Ok(match self.u8()? {
            0 => By::Unknown,
            1 => By::Outside,
            2 => By::Method(self.method()?),
            _ => return Err(self.bad("maker or caller")),
        })
    }
    fn class(&mut self) -> Result<Class, ReportError> {
        Ok(match self.u8()? {
            0 => Class::Unknown,
            1 => Class::Known(self.class_number()?),
            _ => return Err(self.bad("type")),
        })
    }
    fn bad(&self, field: &'static str) -> ReportError {
        ReportError::BadValue { event: self.event, field }
    }
}

mod id {
    pub const START: u32 = 1;
    pub const METHOD: u32 = 2;
    pub const CALLER: u32 = 3;
    pub const CLASS: u32 = 4;
    pub const ALLOCATION: u32 = 5;
    pub const COLLECTION: u32 = 6;
    pub const PICTURE: u32 = 7;
    pub const ALIVE: u32 = 8;
    pub const HOLDER: u32 = 9;
    pub const LOST: u32 = 10;
    pub const END: u32 = 11;
}

fn root_number(kind: RootKind) -> u8 {
    match kind {
        RootKind::Other => 0,
        RootKind::Stack => 1,
        RootKind::Finalizer => 2,
        RootKind::Handle => 3,
    }
}

impl Record {
    /// The event's number and name.
    pub fn event(&self) -> (u32, &'static str) {
        match self {
            Record::Start(_) => (id::START, "Start"),
            Record::Method(_) => (id::METHOD, "Method"),
            Record::Caller { .. } => (id::CALLER, "Caller"),
            Record::Class { .. } => (id::CLASS, "Class"),
            Record::Allocation { .. } => (id::ALLOCATION, "Allocation"),
            Record::Collection(_) => (id::COLLECTION, "Collection"),
            Record::Picture(_) => (id::PICTURE, "Picture"),
            Record::Alive(_) => (id::ALIVE, "Alive"),
            Record::Holder { .. } => (id::HOLDER, "Holder"),
            Record::Lost(_) => (id::LOST, "Lost"),
            Record::End(_) => (id::END, "End"),
        }
    }

    /// The event's bytes.
    pub fn payload(&self) -> Vec<u8> {
        let mut f = Fields::default();
        match self {
            Record::Start(s) => {
                f.u32(s.process);
                f.u8(s.runtime);
                s.version.iter().for_each(|v| f.u16(*v));
                [s.calls, s.small, s.memory].iter().for_each(|v| f.u8(*v));
            }
            Record::Method(m) => {
                f.u32(m.method.number());
                f.u8(u8::from(m.at_least));
                let s = &m.sum;
                f.numbers(&[s.entered, s.left, s.tail, s.unwound, s.open, s.total, s.own]);
                f.name(&m.name);
                f.maybe(m.module.as_ref());
            }
            Record::Caller { caller, method, calls } => {
                f.by(*caller);
                f.u32(method.number());
                f.u64(*calls);
            }
            Record::Class { class, name } => {
                f.u32(class.number());
                f.name(name);
            }
            Record::Allocation { by, class, sum } => {
                f.by(*by);
                f.class(*class);
                f.numbers(&[sum.count, sum.amount]);
            }
            Record::Collection(c) => {
                f.u64(c.number);
                f.u32(c.reason);
                f.u32(c.generations);
                f.numbers(&[c.start, c.took]);
                f.u8(u8::from(c.pause.is_some()));
                c.pause.iter().for_each(|v| f.u64(*v));
                f.u8(u8::from(c.after.is_some()));
                if let Some(after) = &c.after {
                    f.numbers(&after.sizes);
                    f.numbers(&after.reserved);
                }
            }
            Record::Picture(p) => {
                f.text(&p.label);
                f.u64(p.taken);
                f.0.extend_from_slice(&p.summary.answer.to_le_bytes());
                let s = &p.summary;
                f.numbers(&[s.types_in_all, s.objects, s.bytes, s.roots, s.missing, s.of_unknown_type]);
                let w = &p.followed;
                f.numbers(&[w.made, w.alive, w.moves, w.gone, w.missing]);
            }
            Record::Alive(a) => {
                f.class(a.class);
                f.numbers(&[a.objects, a.bytes]);
            }
            Record::Holder { name, found } => {
                f.text(name);
                f.u8(match found {
                    Holding::Unknown => 0,
                    Holding::NoneAlive => 1,
                    Holding::Chain(_) => 2,
                });
                if let Holding::Chain(c) = found {
                    f.u8(root_number(c.root));
                    f.u64(c.left_out);
                    f.u32(c.links.len() as u32);
                    for link in &c.links {
                        // No object has 0 bytes, so 0 is free for "not known".
                        f.u32(link.bytes.map_or(0, NonZeroU32::get));
                        f.name(&link.class);
                        f.maybe(link.field.as_ref());
                    }
                }
            }
            Record::Lost(l) => f.numbers(&[
                l.calls_without_table,
                l.calls_too_deep,
                l.callers,
                l.allocations,
                l.mismatches,
                l.methods,
                l.methods_not_known,
                l.sizes,
                l.names,
            ]),
            Record::End(e) => {
                f.u8(u8::from(e.last));
                f.numbers(&[e.exceptions, e.compiled, u64::from(e.threads), e.caught]);
                f.numbers(&[e.writes_failed, e.collections_not_listed, e.pictures_not_kept, e.modules_unloaded]);
                f.text(&e.write_error);
            }
        }
        f.0
    }

    /// Reads an event of [`PROVIDER`] back.
    pub fn read(event: u32, version: u32, payload: &[u8]) -> Result<Record, ReportError> {
        if !(id::START..=id::END).contains(&event) {
            return Err(ReportError::UnknownEvent(event));
        }
        if version != VERSION {
            return Err(ReportError::UnknownVersion { event, version });
        }
        let mut p = Payload { event, rest: payload };
        let record = match event {
            id::START => Record::Start(Start {
                process: p.u32()?,
                runtime: p.u8()?,
                version: [p.u16()?, p.u16()?, p.u16()?, p.u16()?],
                calls: p.u8()?,
                small: p.u8()?,
                memory: p.u8()?,
            }),
            id::METHOD => {
                let (method, at_least) = (p.method()?, p.flag("mark")?);
                let [entered, left, tail, unwound, open, total, own] = p.numbers()?;
                Record::Method(MethodRecord {
                    method,
                    at_least,
                    sum: MethodSum {
                        entered,
                        left,
                        tail,
                        unwound,
                        open,
                        total,
                        own,
                    },
                    name: p.name("name")?,
                    module: p.maybe("module")?,
                })
            }
            id::CALLER => Record::Caller {
                caller: p.by()?,
                method: p.method()?,
                calls: p.u64()?,
            },
            id::CLASS => Record::Class {
                class: p.class_number()?,
                name: p.name("name")?,
            },
            id::ALLOCATION => Record::Allocation {
                by: p.by()?,
                class: p.class()?,
                sum: PairSum {
                    count: p.u64()?,
                    amount: p.u64()?,
                },
            },
            id::COLLECTION => Record::Collection(Collection {
                number: p.u64()?,
                reason: p.u32()?,
                generations: p.u32()?,
                start: p.u64()?,
                took: p.u64()?,
                pause: p.flag("mark")?.then(|| p.u64()).transpose()?,
                after: match p.flag("mark")? {
                    true => Some(After {
                        sizes: p.numbers()?,
                        reserved: p.numbers()?,
                    }),
                    false => None,
                },
            }),
            id::PICTURE => {
                let (label, taken, answer) = (p.text("label")?, p.u64()?, i32::from_le_bytes(p.bytes()?));
                let [types_in_all, objects, bytes, roots, missing, of_unknown_type] = p.numbers()?;
                let summary = Summary {
                    answer,
                    types: Vec::new(),
                    types_in_all,
                    objects,
                    bytes,
                    roots,
                    missing,
                    of_unknown_type,
                };
                let [made, alive, moves, gone, missing] = p.numbers()?;
                Record::Picture(PictureRecord {
                    label,
                    taken,
                    summary,
                    followed: FollowedSum {
                        made,
                        alive,
                        moves,
                        gone,
                        missing,
                    },
                })
            }
            id::ALIVE => Record::Alive(Alive {
                class: p.class()?,
                objects: p.u64()?,
                bytes: p.u64()?,
            }),
            id::HOLDER => Record::Holder {
                name: p.text("name")?,
                found: match p.u8()? {
                    0 => Holding::Unknown,
                    1 => Holding::NoneAlive,
                    2 => Holding::Chain(chain(&mut p)?),
                    _ => return Err(p.bad("case")),
                },
            },
            id::LOST => {
                let [calls_without_table, calls_too_deep, callers, allocations, mismatches, methods, methods_not_known, sizes, names] =
                    p.numbers()?;
                Record::Lost(Lost {
                    calls_without_table,
                    calls_too_deep,
                    callers,
                    allocations,
                    mismatches,
                    methods,
                    methods_not_known,
                    sizes,
                    names,
                })
            }
            _ => {
                let last = p.flag("mark")?;
                let [exceptions, compiled, threads, caught, writes_failed, collections_not_listed, pictures_not_kept, modules_unloaded] =
                    p.numbers()?;
                Record::End(End {
                    last,
                    exceptions,
                    compiled,
                    threads: u32::try_from(threads).map_err(|_| p.bad("number of threads"))?,
                    caught,
                    writes_failed,
                    collections_not_listed,
                    pictures_not_kept,
                    modules_unloaded,
                    write_error: p.text("reason")?,
                })
            }
        };
        if p.rest.is_empty() {
            Ok(record)
        } else {
            Err(ReportError::TooLong(event))
        }
    }
}

fn chain(p: &mut Payload<'_>) -> Result<NamedChain, ReportError> {
    let root = match p.u8()? {
        n @ 0..=3 => RootKind::of(u32::from(n)),
        _ => return Err(p.bad("root")),
    };
    let (left_out, count) = (p.u64()?, p.u32()? as usize);
    if count > crate::limits::CHAIN {
        return Err(p.bad("length"));
    }
    let mut links = Vec::with_capacity(count);
    for _ in 0..count {
        links.push(NamedLink {
            bytes: NonZeroU32::new(p.u32()?),
            class: p.name("type")?,
            field: p.maybe("field")?,
        });
    }
    Ok(NamedChain { root, links, left_out })
}

/// Writes a whole file. All events stand at the time `at`.
pub fn write<W: Write>(out: W, header: &TraceHeader, at: i64, records: impl IntoIterator<Item = Record>) -> io::Result<W> {
    let mut w = NetTraceWriter::new(out, header)?;
    for r in records {
        let (id, name) = r.event();
        let ty = EventType {
            provider: PROVIDER,
            id,
            version: VERSION,
            name,
        };
        w.event(ty, 0, at, &[], &r.payload())?;
    }
    w.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: Method = Method::new(1).unwrap();
    const THREE: ClassNumber = ClassNumber::new(3).unwrap();

    fn one_of_each() -> Vec<Record> {
        vec![
            Record::Start(Start {
                process: 42,
                runtime: 2,
                version: [10, 0, 7, 1],
                calls: 3,
                small: 1,
                memory: 7,
            }),
            Record::Method(MethodRecord {
                method: ONE,
                name: Name::Whole("Shop.Orders.Save(System.Int32)".into()),
                module: Some("Shop.dll".into()),
                sum: MethodSum {
                    entered: 1,
                    left: 2,
                    tail: 3,
                    unwound: 4,
                    open: 5,
                    total: 6,
                    own: 7,
                },
                at_least: true,
            }),
            Record::Caller {
                caller: By::Outside,
                method: ONE,
                calls: u64::MAX,
            },
            Record::Caller {
                caller: By::Method(ONE),
                method: ONE,
                calls: 1,
            },
            Record::Class {
                class: THREE,
                name: Name::Whole("Shop.Größe".into()),
            },
            Record::Allocation {
                by: By::Unknown,
                class: Class::Known(THREE),
                sum: PairSum { count: 8, amount: 9 },
            },
            Record::Allocation {
                by: By::Outside,
                class: Class::Unknown,
                sum: PairSum { count: 8, amount: 9 },
            },
            Record::Collection(Collection::default()),
            Record::Collection(Collection {
                number: 1,
                reason: 1,
                generations: 7,
                start: 10,
                took: 11,
                pause: Some(12),
                after: Some(After {
                    sizes: [1, 2, 3, 4, 5],
                    reserved: [6, 7, 8, 9, 10],
                }),
            }),
            Record::Picture(PictureRecord {
                label: "round 1".into(),
                taken: 13,
                summary: Summary {
                    answer: -2_146_233_082,
                    types: Vec::new(),
                    types_in_all: 1,
                    objects: 2,
                    bytes: 3,
                    roots: 4,
                    missing: 5,
                    of_unknown_type: 6,
                },
                followed: FollowedSum {
                    made: 5,
                    alive: 4,
                    moves: 3,
                    gone: 2,
                    missing: 1,
                },
            }),
            Record::Alive(Alive {
                class: Class::Known(THREE),
                objects: 4,
                bytes: 5,
            }),
            Record::Holder {
                name: "Shop.Order".into(),
                found: Holding::Chain(NamedChain {
                    root: RootKind::Handle,
                    links: vec![
                        NamedLink {
                            class: Name::Part("Shop.Cache<?>".into()),
                            field: Some("_items".into()),
                            bytes: NonZeroU32::new(24),
                        },
                        NamedLink {
                            class: Name::Unknown,
                            field: None,
                            bytes: None,
                        },
                    ],
                    left_out: 6,
                }),
            },
            Record::Holder {
                name: "Shop.Nothing".into(),
                found: Holding::NoneAlive,
            },
            Record::Holder {
                name: "Shop.Hidden".into(),
                found: Holding::Unknown,
            },
            Record::Lost(Lost {
                calls_without_table: 1,
                calls_too_deep: 2,
                callers: 3,
                allocations: 4,
                mismatches: 5,
                methods: 6,
                methods_not_known: 7,
                sizes: 8,
                names: 9,
            }),
            Record::End(End {
                last: true,
                exceptions: 1,
                compiled: 2,
                threads: 3,
                caught: 4,
                writes_failed: 5,
                collections_not_listed: 6,
                pictures_not_kept: 7,
                modules_unloaded: 8,
                write_error: "no space left".into(),
            }),
        ]
    }

    #[test]
    fn what_is_written_reads_back_the_same() {
        let all = one_of_each();
        let kinds: std::collections::BTreeSet<u32> = all.iter().map(|r| r.event().0).collect();
        assert_eq!(kinds.len() as u32, id::END, "each event is in this test");
        for r in all {
            assert_eq!(Record::read(r.event().0, VERSION, &r.payload()), Ok(r));
        }
    }

    #[test]
    fn every_cut_and_every_addition_is_refused() {
        for r in one_of_each() {
            let (event, mut bytes) = (r.event().0, r.payload());
            for n in 0..bytes.len() {
                let cut = Record::read(event, VERSION, &bytes[..n]);
                assert_eq!(cut, Err(ReportError::Cut(event)), "{n} of {r:?}");
            }
            bytes.push(0);
            assert_eq!(Record::read(event, VERSION, &bytes), Err(ReportError::TooLong(event)));
        }
    }

    #[test]
    fn what_is_not_known_is_refused() {
        assert_eq!(Record::read(0, VERSION, &[]), Err(ReportError::UnknownEvent(0)));
        assert_eq!(Record::read(id::END + 1, VERSION, &[]), Err(ReportError::UnknownEvent(12)));
        assert_eq!(
            Record::read(id::LOST, 2, &[]),
            Err(ReportError::UnknownVersion {
                event: id::LOST,
                version: 2
            })
        );
        let bad = |event, field| Err(ReportError::BadValue { event, field });
        let mut end = Record::End(End::default()).payload();
        end[0] = 2;
        assert_eq!(Record::read(id::END, VERSION, &end), bad(id::END, "mark"));
        let half = [1, 0, 0, 0, 2, 0x00, 0xd8, 0, 0];
        assert_eq!(Record::read(id::CLASS, VERSION, &half), bad(id::CLASS, "name"), "half a letter");
        assert_eq!(
            Record::read(id::CLASS, VERSION, &[1, 0, 0, 0, 3]),
            bad(id::CLASS, "name"),
            "no such case"
        );
        let none = [1, 1, 0, 0, 0, 0];
        assert_eq!(
            Record::read(id::ALLOCATION, VERSION, &none),
            bad(id::ALLOCATION, "type"),
            "no type has number 0"
        );
        assert_eq!(Record::read(id::ALLOCATION, VERSION, &[3]), bad(id::ALLOCATION, "maker or caller"));
        let class = [vec![1, 0, 0, 0, 1], [b'a', 0].repeat(2 * crate::limits::NAME + 1), vec![0, 0]].concat();
        assert_eq!(
            Record::read(id::CLASS, VERSION, &class),
            bad(id::CLASS, "name"),
            "longer than we write"
        );
    }

    proptest::proptest! {
        #[test]
        fn reading_never_panics(event in 0u32..14, bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            if let Ok(r) = Record::read(event, VERSION, &bytes) {
                proptest::prop_assert_eq!(r.payload(), bytes);
            }
        }
    }
}

//! The results of one run, read through the library's own reader, in the form that the checks ask for.

use crate::container;
use crate::judge::{row, Row};
use debrief_exact::counts::{Lost, MethodSum, PairSum};
use debrief_exact::heap::{growth, Holding, Summary};
use debrief_exact::names::Name;
use debrief_exact::report::{Collection, End, MethodRecord, NamedChain, PictureRecord, Record, Start, PROVIDER};
use debrief_exact::who::{By, Class, ClassNumber, Method};
use std::collections::BTreeMap;
use std::path::Path;

pub struct Picture {
    pub record: PictureRecord,
    /// Its types are filled in again.
    pub summary: Summary,
    pub holders: BTreeMap<String, Holding<NamedChain>>,
}

pub struct Results {
    pub ticks_per_second: f64,
    pub start: Start,
    pub methods: Vec<MethodRecord>,
    pub callers: BTreeMap<(By, Method), u64>,
    pub classes: BTreeMap<ClassNumber, Name>,
    pub allocations: BTreeMap<(String, String), PairSum>,
    pub collections: Vec<Collection>,
    pub pictures: Vec<Picture>,
    pub lost: Lost,
    pub end: End,
}

/// Reads a results' file. An event that nobody knows, a second start or a missing end is an error.
pub fn read(file: &Path) -> Result<Results, String> {
    let bytes = std::fs::read(file).map_err(|e| format!("the library wrote no results: {e}"))?;
    let container = container::read(&bytes)?;
    if container.pointer_bytes != 4 && container.pointer_bytes != 8 {
        return Err(format!("{} bytes in a pointer", container.pointer_bytes));
    }
    let mut r = Results {
        ticks_per_second: container.ticks_per_second as f64,
        start: Start::default(),
        methods: Vec::new(),
        callers: BTreeMap::new(),
        classes: BTreeMap::new(),
        allocations: BTreeMap::new(),
        collections: Vec::new(),
        pictures: Vec::new(),
        lost: Lost::default(),
        end: End::default(),
    };
    let (mut made, mut ended) = (Vec::new(), false);
    for (i, e) in container.events.iter().enumerate() {
        if e.provider != PROVIDER {
            return Err(format!("an event of {}", e.provider));
        }
        let record = Record::read(e.id, e.version, &e.payload).map_err(|e| e.to_string())?;
        if ended || (i == 0) != matches!(record, Record::Start(_)) {
            return Err(format!("event {i} stands in the wrong place: {record:?}"));
        }
        let no_picture = "a part of a picture without a picture";
        match record {
            Record::Start(s) if s.process == container.process => r.start = s,
            Record::Start(s) => return Err(format!("process {} in a file of process {}", s.process, container.process)),
            Record::Method(m) => r.methods.push(m),
            Record::Caller { caller, method, calls } => *r.callers.entry((caller, method)).or_default() += calls,
            Record::Class { class, name } => {
                r.classes.insert(class, name);
            }
            Record::Allocation { by, class, sum } => made.push((by, class, sum)),
            Record::Collection(c) => r.collections.push(c),
            Record::Picture(p) => r.pictures.push(Picture {
                summary: p.summary.clone(),
                record: p,
                holders: BTreeMap::new(),
            }),
            Record::Alive(a) => r.pictures.last_mut().ok_or(no_picture)?.summary.types.push(a),
            Record::Holder { name, found } => {
                r.pictures.last_mut().ok_or(no_picture)?.holders.insert(name, found);
            }
            Record::Lost(l) => r.lost = l,
            Record::End(e) => (r.end, ended) = (e, true),
        }
    }
    if !ended {
        return Err("the file has no last event".to_string());
    }
    for (by, class, sum) in made {
        let to = r.allocations.entry((r.by(by), r.class(class))).or_default();
        to.count += sum.count;
        to.amount += sum.amount;
    }
    Ok(r)
}

impl Results {
    fn name(&self, method: Method) -> String {
        self.methods
            .iter()
            .find(|m| m.method == method)
            .map_or("a method without a name".to_string(), |m| m.name.to_string())
    }
    fn by(&self, by: By) -> String {
        match by {
            By::Method(m) => self.name(m),
            By::Outside | By::Unknown => by.to_string(),
        }
    }
    fn class(&self, class: Class) -> String {
        let named = match class {
            Class::Known(number) => self.classes.get(&number).map(Name::to_string),
            Class::Unknown => None,
        };
        named.unwrap_or_else(|| class.to_string())
    }

    /// A method by its whole name with parameters. One that isn't there was never called.
    pub fn method(&self, name: &str) -> MethodSum {
        self.methods
            .iter()
            .find(|m| m.name.is(name) == Some(true))
            .map_or(MethodSum::default(), |m| m.sum)
    }
    /// The sum over all methods.
    pub fn sum(&self, of: impl Fn(&MethodSum) -> u64) -> u64 {
        self.methods.iter().map(|m| of(&m.sum)).sum()
    }
    pub fn at_least(&self, name: &str) -> bool {
        self.methods.iter().any(|m| m.name.is(name) == Some(true) && m.at_least)
    }
    pub fn ms(&self, ticks: u64) -> f64 {
        ticks as f64 * 1000.0 / self.ticks_per_second
    }
    pub fn calls(&self, caller: &str, method: &str) -> u64 {
        let calls = self
            .callers
            .iter()
            .filter(|((c, m), _)| self.by(*c) == caller && self.name(*m) == method);
        calls.map(|(_, n)| n).sum()
    }
    /// Objects and bytes of a type in a picture.
    pub fn alive(&self, picture: usize, class: &str) -> (u64, u64) {
        let of = |p: &Picture| {
            let all = p.summary.types.iter().filter(|t| self.class(t.class) == class);
            all.fold((0, 0), |sum, t| (sum.0 + t.objects, sum.1 + t.bytes))
        };
        self.pictures.get(picture).map_or((0, 0), of)
    }
    /// How a type grew over the last pictures.
    pub fn growth(&self, class: &str, rounds: usize) -> Vec<Option<i64>> {
        let pictures: Vec<Summary> = self.pictures.iter().map(|p| p.summary.clone()).collect();
        let number = self
            .classes
            .iter()
            .find(|(_, name)| name.is(class) == Some(true))
            .map(|(n, _)| Class::Known(*n));
        growth(&pictures, number, rounds)
    }
    /// What holds a type in the last picture: `root: Type.field -> Type`.
    pub fn holder(&self, class: &str) -> String {
        match self.pictures.last().and_then(|p| p.holders.get(class)) {
            Some(Holding::Chain(chain)) => {
                let known = |text: &Option<String>| text.clone().unwrap_or_else(|| "?".to_string());
                let link = |l: &debrief_exact::report::NamedLink| format!("{}.{}", l.class, known(&l.field));
                format!(
                    "{:?}: {}",
                    chain.root,
                    chain.links.iter().map(link).collect::<Vec<_>>().join(" -> ")
                )
            }
            Some(Holding::NoneAlive) => "none is alive".to_string(),
            Some(Holding::Unknown) => "not known".to_string(),
            None => "nobody looked".to_string(),
        }
    }

    /// Nothing is missing in the counts.
    pub fn whole(&self) -> Row {
        let own = (self.end.caught, self.end.writes_failed, self.end.write_error.as_str());
        row(
            "the library lost nothing",
            "nothing, and no fault of its own",
            format!("{:?}, {own:?}", self.lost.sentences()),
            self.lost.nothing() && own == (0, 0, ""),
        )
    }
    /// Every call has an end.
    pub fn balanced(&self) -> Row {
        let off = self.methods.iter().filter(|m| !m.sum.is_balanced()).count();
        let all = self.methods.len();
        let measured = format!("{off} off of {all}");
        row(
            "entered = returned + tail call + unwound + still open, for every method",
            "none off, of more than 0",
            measured,
            off == 0 && all > 0,
        )
    }
}

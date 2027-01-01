//! Which rows the list of processes has, and in which order.

use crate::pages::words::{self, Short};
use dyno_core::grouping::AppGroup;
use dyno_core::others::OtherUsers;
use dyno_core::process::{Measured, Owner, Pid, ProcessRef, ProcessSample, RunState};
use dyno_core::protocol::LiveUpdate;
use dyno_core::read_via::ReadVia;
use gpui::table::{Order, Sort};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

/// The one row for all processes of other accounts.
pub(super) const OTHERS: &str = "Other users";

/// What stands below what.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Shape {
    /// The processes of an app below the app.
    #[default]
    Apps,
    /// A process below the one that started it.
    Tree,
    /// Every process by itself.
    All,
}

/// What a row is known by, whatever its numbers are. A process is its number with its start: the system gives the number again.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Key {
    App(String),
    Process(ProcessRef),
    Others,
}

/// A number, or why there is none.
pub(super) type Cell = Result<f64, &'static str>;

/// One row.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Row {
    pub key: Key,
    pub level: usize,
    pub name: String,
    /// The name as it is compared.
    lower: String,
    /// How many processes it stands for.
    pub count: usize,
    pub cpu: Cell,
    pub memory: Cell,
    /// Read and written together, each second.
    pub disk: Cell,
    pub partial: Partial,
    pub user: Short,
    pub pid: Option<Pid>,
    /// The process, when it is one: an app with a single process is that process too.
    pub process: Option<ProcessRef>,
    /// Whether the rows below it show; `None` without any.
    pub open: Option<bool>,
    pub suspended: bool,
}

/// The order that it begins with.
pub(super) const BUSIEST_FIRST: Sort = Sort {
    column: "cpu",
    order: Order::Down,
};

fn cell<T: Copy>(value: &Measured<T>, number: impl Fn(T) -> f64) -> Cell {
    match value {
        Measured::Value(v) => Ok(number(*v)),
        Measured::Unavailable { reason } => Err(words::why(*reason)),
    }
}

fn account(p: &ProcessSample) -> Short {
    Short::measured(&p.user, Clone::clone)
}

/// The account of all of them. One that isn't known could be another one.
fn accounts(members: &[&ProcessSample]) -> Short {
    let known: HashSet<&str> = members.iter().filter_map(|m| m.user_name()).collect();
    if known.len() > 1 {
        return Short::Says("Several".into());
    }
    let mut all = members.iter().map(|m| account(m));
    let first = all.next().unwrap_or(Short::Nothing);
    all.find(|one| matches!(one, Short::NotKnown(_))).unwrap_or(first)
}

/// Both halves together, or the one that could be read.
fn disk(p: &ProcessSample) -> Cell {
    let halves = [cell(&p.disk_read_bps, |v| v), cell(&p.disk_write_bps, |v| v)];
    match halves {
        [Ok(read), Ok(written)] => Ok(read + written),
        [Ok(one), Err(_)] | [Err(_), Ok(one)] => Ok(one),
        [Err(why), Err(_)] => Err(why),
    }
}

/// Which numbers are only a part of the whole, because the rest could not be read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Partial {
    pub cpu: bool,
    pub memory: bool,
    pub disk: bool,
}

impl Partial {
    /// `whole`: whether these are all processes that the numbers stand for.
    fn of(members: &[&ProcessSample], whole: bool) -> Self {
        let any = |unread: fn(&ProcessSample) -> bool| !whole || members.iter().any(|m| unread(m));
        Self {
            cpu: any(|m| m.cpu.is_unavailable()),
            memory: any(|m| m.memory.is_unavailable()),
            disk: any(|m| m.disk_read_bps.is_unavailable() || m.disk_write_bps.is_unavailable()),
        }
    }
}

impl Row {
    fn process(p: &ProcessSample, level: usize, open: Option<bool>) -> Self {
        Self {
            key: Key::Process(p.reference()),
            level,
            name: p.name.clone(),
            lower: p.name.to_lowercase(),
            count: 1,
            cpu: cell(&p.cpu, f64::from),
            memory: cell(&p.memory, |v| v as f64),
            disk: disk(p),
            partial: Partial::of(&[p], true),
            user: account(p),
            pid: Some(p.pid),
            process: Some(p.reference()),
            open,
            suspended: p.state == RunState::Suspended,
        }
    }

    fn app(app: &AppGroup, members: &[&ProcessSample], open: Option<bool>) -> Self {
        Self {
            key: Key::App(app.id.clone()),
            level: 0,
            name: app.name.clone(),
            lower: app.name.to_lowercase(),
            count: app.pids.len(),
            cpu: cell(&app.cpu, f64::from),
            memory: cell(&app.memory, |v| v as f64),
            disk: cell(&app.disk_bps, |v| v),
            // A search may leave some of its processes out.
            partial: if app.partial {
                Partial::of(members, members.len() == app.pids.len())
            } else {
                Partial::default()
            },
            user: accounts(members),
            pid: match app.pids[..] {
                [one] => Some(one),
                _ => None,
            },
            process: match (&app.pids[..], members) {
                ([_], [one]) => Some(one.reference()),
                _ => None,
            },
            open,
            suspended: members.iter().all(|m| m.state == RunState::Suspended),
        }
    }

    fn others(all: &OtherUsers) -> Self {
        Self {
            key: Key::Others,
            level: 0,
            name: OTHERS.into(),
            lower: OTHERS.to_lowercase(),
            count: all.count as usize,
            cpu: cell(&all.cpu, f64::from),
            memory: cell(&all.memory, |v| v as f64),
            disk: Err("Dyno does not total disk for other users"),
            partial: Partial {
                cpu: all.partial,
                memory: all.partial,
                disk: false,
            },
            user: Short::Nothing,
            pid: None,
            process: None,
            open: None,
            suspended: false,
        }
    }
}

/// What isn't known stands last, whatever the order is.
fn known_first(a: &Cell, b: &Cell, order: Order) -> Ordering {
    match (a, b) {
        (Ok(a), Ok(b)) => turned(a.total_cmp(b), order),
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        (Err(_), Err(_)) => Ordering::Equal,
    }
}

fn turned(ordering: Ordering, order: Order) -> Ordering {
    match order {
        Order::Up => ordering,
        Order::Down => ordering.reverse(),
    }
}

/// Rows that are alike stand by their names, so that they don't jump.
fn compare(a: &Row, b: &Row, by: Sort) -> Ordering {
    let lower = |r: &Row| r.user.text().to_lowercase();
    let first = match by.column {
        "name" => turned(a.lower.cmp(&b.lower), by.order),
        "user" => (a.user.rank().cmp(&b.user.rank())).then_with(|| turned(lower(a).cmp(&lower(b)), by.order)),
        "pid" => turned(a.pid.cmp(&b.pid), by.order),
        "memory" => known_first(&a.memory, &b.memory, by.order),
        "disk" => known_first(&a.disk, &b.disk, by.order),
        _ => known_first(&a.cpu, &b.cpu, by.order),
    };
    first.then_with(|| a.lower.cmp(&b.lower)).then_with(|| a.pid.cmp(&b.pid))
}

/// The first process of a system may name itself.
fn parent(p: &ProcessSample) -> Option<Pid> {
    p.parent.filter(|parent| *parent != p.pid)
}

/// What a search finds: a part of the name, the account or the program's file, or the whole number.
fn found(p: &ProcessSample, search: &str) -> bool {
    let has = |text: &str| text.to_lowercase().contains(search);
    search.is_empty() || has(&p.name) || p.user_name().is_some_and(has) || p.exe.as_deref().is_some_and(has) || p.pid.to_string() == search
}

/// How the person looks at the processes.
#[derive(Debug, Clone)]
pub(super) struct Look {
    pub shape: Shape,
    pub sort: Sort,
    /// As it was typed.
    pub search: String,
    opened: HashSet<Key>,
    /// Of a tree the first processes are open by themselves. These were folded.
    folded: HashSet<Key>,
    /// While something is searched, all is open but these.
    folded_in_search: HashSet<Key>,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            shape: Shape::default(),
            sort: BUSIEST_FIRST,
            search: String::new(),
            opened: HashSet::new(),
            folded: HashSet::new(),
            folded_in_search: HashSet::new(),
        }
    }
}

impl Look {
    /// What is searched for, as it is compared.
    fn needle(&self) -> String {
        self.search.trim().to_lowercase()
    }
}

fn is_another(process: ProcessRef, now: &ProcessSample) -> bool {
    match (process.started, now.started.copied()) {
        (Some(then), Some(now)) => then != now,
        _ => false,
    }
}

/// What became of a process that the page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fate {
    Runs,
    Ended,
    /// It is of another account, and those are not in the list one by one now. It may still run.
    Hidden,
}

/// The processes, as they came last, and how the person looks at them.
#[derive(Debug, Default)]
pub(super) struct Model {
    processes: Vec<ProcessSample>,
    apps: Vec<AppGroup>,
    others: Option<OtherUsers>,
    /// Whether the processes of other people are in the list one by one.
    lists_others: bool,
    look: Look,
    rows: Vec<Row>,
    /// The memory of the largest of them, 0 without any.
    most_memory: f64,
    places: HashMap<Key, usize>,
}

impl Model {
    pub fn new(look: Look) -> Self {
        Self { look, ..Self::default() }
    }

    pub fn look(&self) -> &Look {
        &self.look
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn most_memory(&self) -> f64 {
        self.most_memory
    }

    pub fn place(&self, key: &Key) -> Option<usize> {
        self.places.get(key).copied()
    }

    pub fn row(&self, key: &Key) -> Option<&Row> {
        self.rows.get(self.place(key)?)
    }

    pub fn process(&self, pid: Pid) -> Option<&ProcessSample> {
        self.processes.iter().find(|p| p.pid == pid)
    }

    /// The process that started `child`. The system may have given its number to a later one since.
    pub fn starter(&self, pid: Pid, child: ProcessRef) -> Option<&ProcessSample> {
        self.process(pid).filter(|p| match (p.started.copied(), child.started) {
            (Some(parent), Some(child)) => parent <= child,
            _ => true,
        })
    }

    /// Whether the search left out what the processes of other accounts are: they are one number, without names.
    pub fn searches_past_others(&self) -> bool {
        !self.look.needle().is_empty() && self.others.is_some() && !self.places.contains_key(&Key::Others)
    }

    /// New readings. False when they hold no processes.
    pub fn came(&mut self, update: &LiveUpdate) -> bool {
        let Some(processes) = &update.processes else { return false };
        // A process that can't be opened tells its start only sometimes. It stays the same row.
        let before = std::mem::replace(&mut self.processes, processes.clone());
        let starts: HashMap<_, _> = before
            .iter()
            .filter_map(|p| Some(((p.pid, &p.name), p.started.copied()?)))
            .collect();
        for p in &mut self.processes {
            if let Some(start) = starts.get(&(p.pid, &p.name)).filter(|_| p.started.is_unavailable()) {
                p.started = Measured::Value(*start);
            }
        }
        self.apps = update.groups.clone().unwrap_or_default();
        self.others = update.other_users.clone();
        self.lists_others = self.others.is_none() && update.via.processes == ReadVia::Helper;
        self.forget();
        self.arrange();
        true
    }

    /// What was opened or folded is forgotten with the process or the app.
    fn forget(&mut self) {
        let processes = self.processes.iter().map(|p| Key::Process(p.reference()));
        let there: HashSet<_> = processes.chain(self.apps.iter().map(|a| Key::App(a.id.clone()))).collect();
        for set in [&mut self.look.opened, &mut self.look.folded, &mut self.look.folded_in_search] {
            set.retain(|key| there.contains(key));
        }
    }

    /// This process now. Without a start only its number says which one it is.
    pub fn now(&self, process: ProcessRef) -> Option<&ProcessSample> {
        self.process(process.pid).filter(|now| !is_another(process, now))
    }

    /// What became of a process. `was` is its last reading.
    pub fn fate(&self, process: ProcessRef, was: Option<&ProcessSample>) -> Fate {
        match self.process(process.pid) {
            Some(now) if is_another(process, now) => Fate::Ended,
            Some(_) => Fate::Runs,
            // Those of other people are listed one by one only while the helper reads them.
            None if was.is_none_or(|p| p.owner == Owner::Other) && !self.lists_others => Fate::Hidden,
            None => Fate::Ended,
        }
    }

    pub fn show(&mut self, shape: Shape) {
        self.look.shape = shape;
        self.arrange();
    }

    pub fn sort(&mut self, by: Sort) {
        self.look.sort = by;
        self.arrange();
    }

    pub fn search(&mut self, text: &str) {
        self.look.search = text.to_owned();
        self.look.folded_in_search.clear();
        self.arrange();
    }

    /// Opens a row, or folds it.
    pub fn toggle(&mut self, key: &Key) {
        let Some(open) = self.row(key).and_then(|r| r.open) else { return };
        let turn = |set: &mut HashSet<Key>, on| {
            if on {
                set.insert(key.clone());
            } else {
                set.remove(key);
            }
        };
        if self.look.needle().is_empty() {
            turn(&mut self.look.opened, !open);
            turn(&mut self.look.folded, open);
        } else {
            turn(&mut self.look.folded_in_search, open);
        }
        self.arrange();
    }

    /// Opens every row that has others below it.
    pub fn open_all(&mut self) {
        self.look.folded.clear();
        self.look.folded_in_search.clear();
        self.look.opened = match self.look.shape {
            Shape::All => HashSet::new(),
            Shape::Apps => self.apps.iter().map(|a| Key::App(a.id.clone())).collect(),
            Shape::Tree => self.processes.iter().map(|p| Key::Process(p.reference())).collect(),
        };
        self.arrange();
    }

    pub fn fold_all(&mut self) {
        self.look.opened.clear();
        self.look.folded = match self.look.shape {
            Shape::Tree => self.processes.iter().map(|p| Key::Process(p.reference())).collect(),
            Shape::Apps | Shape::All => HashSet::new(),
        };
        self.look.folded_in_search = self.rows.iter().filter(|r| r.open.is_some()).map(|r| r.key.clone()).collect();
        self.arrange();
    }

    fn is_open(&self, key: &Key, by_itself: bool) -> bool {
        if self.look.needle().is_empty() {
            self.look.opened.contains(key) || (by_itself && !self.look.folded.contains(key))
        } else {
            !self.look.folded_in_search.contains(key)
        }
    }

    fn arrange(&mut self) {
        let needle = self.look.needle();
        let kept: Vec<_> = self.processes.iter().filter(|p| found(p, &needle)).collect();
        let mut rows = match self.look.shape {
            Shape::Apps => self.by_app(&kept),
            Shape::Tree => self.by_parent(&kept),
            Shape::All => {
                let mut rows: Vec<_> = kept.iter().map(|p| Row::process(p, 0, None)).collect();
                rows.sort_by(|a, b| compare(a, b, self.look.sort));
                rows
            }
        };
        // It is the rest, so it stands last in every order.
        let others = self.others.as_ref().map(Row::others);
        rows.extend(others.filter(|r| r.lower.contains(&needle)));
        self.places = rows.iter().enumerate().map(|(i, r)| (r.key.clone(), i)).collect();
        self.most_memory = rows.iter().filter_map(|r| r.memory.as_ref().ok()).fold(0.0, |most, m| m.max(most));
        self.rows = rows;
    }

    fn by_app(&self, kept: &[&ProcessSample]) -> Vec<Row> {
        let kept: HashMap<_, _> = kept.iter().map(|p| (p.pid, *p)).collect();
        let apps = self.apps.iter().filter_map(|app| {
            let members: Vec<_> = app.pids.iter().filter_map(|pid| kept.get(pid).copied()).collect();
            let open = (app.pids.len() > 1).then(|| self.is_open(&Key::App(app.id.clone()), false));
            (!members.is_empty()).then(|| (Row::app(app, &members, open), members))
        });
        let mut apps: Vec<_> = apps.collect();
        apps.sort_by(|(a, _), (b, _)| compare(a, b, self.look.sort));
        let mut rows = Vec::with_capacity(apps.len());
        for (app, members) in apps {
            let open = app.open == Some(true);
            rows.push(app);
            if open {
                let first = rows.len();
                rows.extend(members.into_iter().map(|m| Row::process(m, 1, None)));
                rows[first..].sort_by(|a, b| compare(a, b, self.look.sort));
            }
        }
        rows
    }

    fn by_parent(&self, kept: &[&ProcessSample]) -> Vec<Row> {
        let at: HashMap<_, _> = kept.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
        let mut below = vec![Vec::new(); kept.len()];
        let mut first = Vec::new();
        for (i, p) in kept.iter().enumerate() {
            // One whose parent is gone, or wasn't found, stands at the top, so that nothing hides.
            match parent(p).and_then(|parent| at.get(&parent)) {
                Some(parent) => below[*parent].push(i),
                None => first.push(i),
            }
        }
        // Numbers that are given again can close a ring of parents, and nothing leads into a ring. One of it stands at the top.
        let mut reached = vec![false; kept.len()];
        let mut left = first.clone();
        for i in 0..kept.len() {
            while let Some(i) = left.pop() {
                if !std::mem::replace(&mut reached[i], true) {
                    left.extend(&below[i]);
                }
            }
            if !reached[i] {
                first.push(i);
                left.push(i);
            }
        }
        let alone: Vec<_> = kept.iter().map(|p| Row::process(p, 0, None)).collect();
        // The last one is the next. A chain of parents can be long, so this doesn't call itself.
        let sorted = |mut places: Vec<usize>, level| {
            places.sort_by(|a, b| compare(&alone[*b], &alone[*a], self.look.sort));
            places.into_iter().map(move |i| (i, level))
        };
        let (mut rows, mut seen) = (Vec::with_capacity(kept.len()), vec![false; kept.len()]);
        let mut left: Vec<_> = sorted(first, 0).collect();
        while let Some((i, level)) = left.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            let mut row = Row { level, ..alone[i].clone() };
            if !below[i].is_empty() {
                let open = self.is_open(&row.key, level == 0 && parent(kept[i]).is_none());
                row.open = Some(open);
                if open {
                    left.extend(sorted(std::mem::take(&mut below[i]), level + 1));
                }
            }
            rows.push(row);
        }
        rows
    }
}

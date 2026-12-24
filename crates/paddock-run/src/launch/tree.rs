//! What a step and each program below it used, from the looks at its processes. Pure: rows, times and names come in, lines go out.

use crate::programs::{
    End, Event, Judge, Left, Looks, Outcome, Program, Reading, Sign, Span, Start, Unread, Used,
};
use paddock_proc::{IoBytes, ProcessId, TreeRow, TreeTotals};
use std::collections::{BTreeMap, BTreeSet};

/// A program's line, for the caller to put into its place: the program, the span that started it, the time and what happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Said {
    pub id: ProcessId,
    pub parent: Span,
    pub at: u64,
    pub event: Event,
}

/// How often the misses of one program are said: one that comes and goes would fill the output.
pub(super) const MISSES_SAID: u32 = 3;

/// One look, as it came.
pub(super) struct Look<'a> {
    /// Epoch microseconds.
    pub at: u64,
    /// The time since the look before, as far as it counts: a paused machine is no quiet program.
    pub passed_ms: u64,
    pub rows: &'a [TreeRow],
    /// The bytes the step has printed so far.
    pub output: u64,
    /// Of the known processes the look does not hold: those confirmed gone. A look can miss one that has not ended.
    pub gone: &'a dyn Fn(&[ProcessId]) -> Vec<ProcessId>,
}

/// How the step ended, for the programs that were below it.
pub(super) struct Rest<'a> {
    /// What still ran when the step's command had ended.
    pub left: &'a [ProcessId],
    /// What became of them.
    pub outcome: Outcome,
    /// Those that were told to end and still run.
    pub still: &'a [ProcessId],
}

/// Processor time and bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Work {
    cpu: u64,
    io: IoBytes,
}

impl Work {
    fn add(&mut self, other: Work) {
        self.cpu = self.cpu.saturating_add(other.cpu);
        self.io.read = self.io.read.saturating_add(other.io.read);
        self.io.written = self.io.written.saturating_add(other.io.written);
        self.io.other = self.io.other.saturating_add(other.io.other);
    }

    fn at_least(&mut self, other: Work) {
        self.cpu = self.cpu.max(other.cpu);
        self.io.read = self.io.read.max(other.io.read);
        self.io.written = self.io.written.max(other.io.written);
        self.io.other = self.io.other.max(other.io.other);
    }
}

/// What the looks at one program and everything below it add up to.
#[derive(Debug, Clone, Default)]
struct Sums {
    /// The most ever seen: a sum falls while an ended child is not waited for yet.
    work: Work,
    peak: u64,
    /// Whether its own processor time, bytes and memory were read at least once.
    read: (bool, bool, bool),
    looks: u64,
    not_measured: u64,
    idle_ms: u64,
    quiet_ms: u64,
    longest_ms: u64,
    output: u64,
    sign: Option<Sign>,
}

impl Sums {
    /// Takes one look. `None` for what could not be read: the quiet stretch then begins again, because unknown is not idle.
    fn take(&mut self, now: Option<Work>, memory: Option<u64>, output: u64, passed_ms: u64) {
        self.looks += 1;
        if now.is_none() || memory.is_none() {
            self.not_measured += 1;
        }
        self.peak = self.peak.max(memory.unwrap_or(0));
        self.read.2 |= memory.is_some();
        let moved = self.moves(now, output);
        if moved.is_none() && now.is_some() {
            self.idle_ms += passed_ms;
            self.quiet_ms += passed_ms;
            self.longest_ms = self.longest_ms.max(self.quiet_ms);
        } else {
            self.quiet_ms = 0;
        }
        self.sign = moved.or(self.sign);
    }

    /// The newest numbers, and what moved since the ones before.
    fn moves(&mut self, now: Option<Work>, output: u64) -> Option<Sign> {
        let before = self.work;
        self.work.at_least(now.unwrap_or_default());
        let printed = output > self.output;
        self.output = output;
        if printed {
            Some(Sign::Output)
        } else if self.work.io != before.io {
            Some(Sign::Io)
        } else {
            (self.work.cpu != before.cpu).then_some(Sign::Cpu)
        }
    }

    /// `output` is left out for a program below the step: nobody can tell who of them printed a line.
    fn used(&self, output: Reading<u64>) -> Used {
        let why = |read: bool| if read { Ok(()) } else { Err(Unread::Failed) };
        let (cpu, io, memory) = (why(self.read.0), why(self.read.1), why(self.read.2));
        Used {
            cpu_ms: cpu.map(|()| self.work.cpu / 1000),
            idle_ms: cpu.map(|()| self.idle_ms),
            peak_bytes: memory.map(|()| self.peak),
            read_bytes: io.map(|()| self.work.io.read),
            written_bytes: io.map(|()| self.work.io.written),
            output_bytes: output,
            longest_quiet_ms: cpu.map(|()| self.longest_ms),
            last_sign: self.sign.ok_or(if cpu.is_ok() {
                Unread::Gone
            } else {
                Unread::Failed
            }),
        }
    }

    fn looks(&self) -> Looks {
        Looks {
            taken: self.looks,
            not_measured: self.not_measured,
        }
    }
}

/// The judge is a part of its own; until it looks, a line says so.
const NO_JUDGE: Judge = Judge {
    found: Err(Unread::SwitchedOff),
    due: 0,
    looks: 0,
    not_measured: 0,
};

/// A process that runs, or ran at the look before.
struct Known {
    parent: Option<ProcessId>,
    /// Its own newest numbers, and those of its ended children that the system does not add to it.
    own: Work,
    gone: Work,
    /// Whether the system adds an ended child's processor time to the one that waited for it.
    adds_up: bool,
    sums: Sums,
    name: Option<String>,
    /// The span of what started it, once its start was written.
    below: Option<Span>,
}

impl Known {
    fn new(name: Option<String>) -> Known {
        Known {
            parent: None,
            own: Work::default(),
            gone: Work::default(),
            adds_up: false,
            sums: Sums::default(),
            name,
            below: None,
        }
    }
}

/// No tree of programs is deeper; a walk up ends here whatever the rows say.
const DEEPEST: usize = 1000;

/// The step's processes.
pub(super) struct Tree<'a> {
    root: ProcessId,
    span: Span,
    program: Program,
    step: Sums,
    known: BTreeMap<ProcessId, Known>,
    /// The step's own process under the name of the program it became (`bash -c "cargo test"` runs as cargo).
    became: bool,
    /// Known programs the last look did not hold and that were not confirmed gone.
    unsure: BTreeSet<ProcessId>,
    /// Those of them that were not said yet ([`Tree::take_missed`]).
    missed: Vec<ProcessId>,
    /// How often each was missed anew.
    times_missed: BTreeMap<ProcessId, u32>,
    /// The misses that are not said, of programs that came and went more often than [`MISSES_SAID`].
    misses_left_out: u64,
    counts: (Reading<u64>, Reading<u64>),
    listed: &'a dyn Fn(&str) -> bool,
    name: &'a dyn Fn(ProcessId) -> Option<String>,
}

impl<'a> Tree<'a> {
    /// The tree of the step `span`, whose command runs as `root` and was started as `program`.
    pub fn new(
        root: ProcessId,
        span: Span,
        program: Program,
        listed: &'a dyn Fn(&str) -> bool,
        name: &'a dyn Fn(ProcessId) -> Option<String>,
    ) -> Tree<'a> {
        Tree {
            root,
            span,
            program,
            step: Sums::default(),
            known: BTreeMap::new(),
            became: false,
            unsure: BTreeSet::new(),
            missed: Vec::new(),
            times_missed: BTreeMap::new(),
            misses_left_out: 0,
            counts: (Err(Unread::Gone), Err(Unread::Gone)),
            listed,
            name,
        }
    }

    /// Every process of the last look: the next one finds those of them whose parent has ended.
    pub fn known(&self) -> Vec<ProcessId> {
        self.known.keys().copied().collect()
    }

    /// The most memory the step used at once, in bytes; `None`: it could not be read.
    pub fn peak(&self) -> Option<u64> {
        self.step.read.2.then_some(self.step.peak)
    }

    /// The programs a look has missed since this was asked last.
    pub fn take_missed(&mut self) -> Vec<ProcessId> {
        std::mem::take(&mut self.missed)
    }

    /// How many misses [`Tree::take_missed`] left out.
    pub fn misses_left_out(&self) -> u64 {
        self.misses_left_out
    }

    /// The step's processor time so far, microseconds.
    pub fn cpu_micros(&self) -> u64 {
        self.step.work.cpu
    }

    /// How many programs ran at the last look, and their threads.
    pub fn counts(&self) -> (Reading<u64>, Reading<u64>) {
        self.counts
    }

    /// Takes one look and says which programs began and ended.
    pub fn look(&mut self, look: &Look<'_>) -> Vec<Said> {
        // One that could not be read is no zero.
        let threads: Option<u64> = look.rows.iter().map(|r| r.threads.map(u64::from)).sum();
        self.counts = (
            u64::try_from(look.rows.len()).map_err(|_| Unread::Failed),
            threads.ok_or(Unread::Failed),
        );
        let mut said = Vec::new();
        let here: BTreeSet<ProcessId> = look.rows.iter().map(|r| r.id).collect();
        for r in look.rows {
            let k = self.known.entry(r.id).or_insert_with(|| Known::new(None));
            k.parent = r.parent.or(k.parent);
            if let Some(s) = r.sample {
                k.own.at_least(Work {
                    cpu: s.micros.saturating_add(s.waited_micros.unwrap_or(0)),
                    io: s.io.unwrap_or_default(),
                });
                k.adds_up |= s.waited_micros.is_some();
                k.sums.read.0 = true;
                k.sums.read.1 |= s.io.is_some();
            }
        }
        self.unsure.retain(|id| !here.contains(id));
        // The youngest first, so that what a program left goes to a parent that is still in the table.
        let missing = self.known.keys().copied().rev();
        let missing: Vec<ProcessId> = missing.filter(|id| !here.contains(id)).collect();
        let gone = if missing.is_empty() {
            Vec::new()
        } else {
            (look.gone)(&missing)
        };
        let gone: BTreeSet<ProcessId> = gone.into_iter().collect();
        for id in missing {
            // One that was only missed is not over: it would be written as ended, and then as started a second time.
            if !gone.contains(&id) {
                if self.unsure.insert(id) {
                    let times = self.times_missed.entry(id).or_default();
                    *times += 1;
                    if *times <= MISSES_SAID {
                        self.missed.push(id);
                    } else {
                        self.misses_left_out += 1;
                    }
                }
                // Nothing of it was seen: the look is one in which it was not measured, and its numbers are not whole.
                if let Some(k) = self.known.get_mut(&id) {
                    k.sums.take(None, None, 0, look.passed_ms);
                }
                continue;
            }
            self.unsure.remove(&id);
            self.leaves(id);
            if id != self.root {
                let end = (Outcome::NotKnown, Unread::NotOffered);
                self.write_start(id, &mut said);
                self.write_end(id, look.at, end, &mut said);
                self.forget(id);
            }
        }
        let sums = self.below(look.rows);
        for r in look.rows {
            let Some(k) = self.known.get_mut(&r.id) else {
                continue;
            };
            let (work, memory) = sums.get(&r.id).copied().unwrap_or_default();
            let work = r.sample.map(|_| work);
            k.sums
                .take(work, r.memory.map(|_| memory), 0, look.passed_ms);
            // Again at the second look: a shell or a starter may have become its program meanwhile.
            if k.sums.looks <= 2 {
                k.name = (self.name)(r.id).or(k.name.take());
            }
        }
        let own = look.rows.iter().find(|r| r.id == self.root);
        let whole = sums.get(&self.root).copied().unwrap_or_default();
        self.step.read.0 |= own.is_some_and(|r| r.sample.is_some());
        self.step.read.1 |= own.is_some_and(|r| r.sample.is_some_and(|s| s.io.is_some()));
        self.step.take(
            own.and_then(|r| r.sample).map(|_| whole.0),
            own.and_then(|r| r.memory).map(|_| whole.1),
            look.output,
            look.passed_ms,
        );
        // Written at the second look, when the name is right; a program that ends before it is written at its end.
        for id in here {
            if self.known.get(&id).is_some_and(|k| k.sums.looks >= 2) {
                self.write_start(id, &mut said);
            }
        }
        // A parent's line stands before those of what it started.
        said.sort_by_key(|s| s.at);
        said
    }

    /// The step has ended: what is still open is closed. `totals` is the system's own count, read before the step was reaped.
    pub fn finish(
        &mut self,
        at: u64,
        output: u64,
        totals: Option<TreeTotals>,
        end: &End,
        rest: &Rest<'_>,
    ) -> (End, Vec<Said>) {
        if let Some(t) = totals {
            let work = Work {
                cpu: t.cpu_micros,
                io: t.io.unwrap_or_default(),
            };
            self.step.read.0 = true;
            self.step.read.1 |= t.io.is_some();
            self.step.sign = self.step.moves(Some(work), output).or(self.step.sign);
        } else {
            self.step.sign = self.step.moves(None, output).or(self.step.sign);
        }
        let step = End {
            used: self.step.used(Ok(output)),
            looks: self.step.looks(),
            judge: NO_JUDGE,
            ..end.clone()
        };
        let mut said = Vec::new();
        for id in rest.left.iter().chain(rest.still) {
            // Started between the last look and the step's end.
            let name = self.name;
            self.known
                .entry(*id)
                .or_insert_with(|| Known::new(name(*id)));
        }
        for id in self.known() {
            if id == self.root {
                continue;
            }
            let how = match rest.outcome {
                _ if rest.still.contains(&id) => (Outcome::NotEnded, Unread::StillRunning),
                // Missed by the last look and never confirmed gone: that it ended could not be read.
                _ if self.unsure.contains(&id) && !rest.left.contains(&id) => {
                    (Outcome::NotKnown, Unread::Failed)
                }
                _ if !rest.left.contains(&id) => (Outcome::NotKnown, Unread::NotOffered),
                Outcome::Released => (Outcome::Released, Unread::StillRunning),
                ended => (ended, Unread::NotOffered),
            };
            self.write_start(id, &mut said);
            self.write_end(id, at, how, &mut said);
        }
        if self.became {
            let used = Used {
                output_bytes: Err(Unread::NotOffered),
                ..step.used.clone()
            };
            let event = Event::ProgramEnd(End {
                used,
                ..step.clone()
            });
            said.push(Said {
                id: self.root,
                parent: self.span.clone(),
                at,
                event,
            });
        }
        said.sort_by_key(|s| s.at);
        (step, said)
    }

    /// Hands what an ended program used on to its parent where the system does not.
    fn leaves(&mut self, id: ProcessId) {
        let Some(k) = self.known.get(&id) else {
            return;
        };
        let Some(parent) = k.parent else { return };
        let mut left = k.gone;
        let mut own = k.own;
        // Also when its parent went with it: the time is then with the parent's own parent.
        if k.adds_up {
            own.cpu = 0;
        }
        if IoBytes::HOLDS_WAITED {
            own.io = IoBytes::default();
        }
        left.add(own);
        if let Some(p) = self.known.get_mut(&parent) {
            p.gone.add(left);
        }
    }

    /// Takes an ended program out; what it started belongs to its own parent from now on.
    fn forget(&mut self, id: ProcessId) {
        let parent = self.known.remove(&id).and_then(|k| k.parent);
        for k in self.known.values_mut().filter(|k| k.parent == Some(id)) {
            k.parent = parent;
        }
    }

    /// Of each process of the look the sum over itself and everything below it: its work and its memory.
    fn below(&self, rows: &[TreeRow]) -> BTreeMap<ProcessId, (Work, u64)> {
        let mut sums: BTreeMap<ProcessId, (Work, u64)> = BTreeMap::new();
        for r in rows {
            let Some(k) = self.known.get(&r.id) else {
                continue;
            };
            let mut work = k.own;
            work.add(k.gone);
            let memory = r.memory.unwrap_or(0);
            let mut at = Some(r.id);
            // One without a known parent was started by the step.
            let mut reached = false;
            for _ in 0..DEEPEST {
                let Some(id) = at else { break };
                let sum = sums.entry(id).or_default();
                sum.0.add(work);
                sum.1 = sum.1.saturating_add(memory);
                reached |= id == self.root;
                at = self.known.get(&id).and_then(|k| k.parent);
            }
            if !reached {
                let sum = sums.entry(self.root).or_default();
                sum.0.add(work);
                sum.1 = sum.1.saturating_add(memory);
            }
        }
        sums
    }

    fn write_start(&mut self, id: ProcessId, said: &mut Vec<Said>) {
        let Some(k) = self.known.get(&id) else {
            return;
        };
        if k.below.is_some() {
            return;
        }
        let program = Program::of(k.name.as_deref().unwrap_or(""), self.listed);
        let parent = k.parent;
        if id == self.root {
            // The program the step was started as has the step's own line.
            if program == self.program || k.name.is_none() {
                return;
            }
            self.became = true;
        }
        let parent = parent
            .filter(|p| *p != self.root)
            .filter(|p| self.known.get(p).is_some_and(|k| k.below.is_some()))
            .or(Some(self.root).filter(|root| self.became && id != *root))
            .map_or_else(|| self.span.clone(), Span::program);
        if let Some(k) = self.known.get_mut(&id) {
            k.below = Some(parent.clone());
        }
        said.push(Said {
            id,
            parent,
            at: id.started().as_micros(),
            event: Event::ProgramStart(Start {
                program,
                process: id,
            }),
        });
    }

    fn write_end(
        &self,
        id: ProcessId,
        at: u64,
        (outcome, why): (Outcome, Unread),
        said: &mut Vec<Said>,
    ) {
        let Some(k) = self.known.get(&id) else {
            return;
        };
        let Some(parent) = k.below.clone() else {
            return;
        };
        said.push(Said {
            id,
            parent,
            at,
            event: Event::ProgramEnd(End {
                left: Left::Unread(why),
                outcome,
                duration_ms: at.saturating_sub(id.started().as_micros()) / 1000,
                used: k.sums.used(Err(Unread::NotOffered)),
                looks: k.sums.looks(),
                judge: NO_JUDGE,
            }),
        });
    }
}

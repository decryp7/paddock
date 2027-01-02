//! The judgement: facts in, findings out.

use crate::fact::{
    Active, AfterLanding, CiServer, Clearance, Fact, Facts, Landing, Nightly, Stage, Work,
};
use crate::sign::{Hands, hands};
use serde::{Deserialize, Serialize};

/// Something that stands still.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// What.
    pub kind: Kind,
    /// Since when, in seconds since the Unix epoch, when the roadmap or the run says it.
    pub since: Option<i64>,
}

/// What stands still.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// Parts of the CI server fail.
    Ill {
        /// Which.
        parts: Vec<String>,
    },
    /// Runs wait for jobs that the CI server doesn't start.
    Forgotten {
        /// The newest of them.
        run: u64,
        /// How many there are.
        runs: usize,
        /// Whether the server starts waiting jobs again.
        works: bool,
    },
    /// The nightly is red without a recorded fix.
    Nightly {
        /// Its run.
        run: u64,
        /// At least so many jobs are red without one: where several entries are held by different jobs, the most that hold one of them.
        jobs: usize,
        /// The cleared entries that can't land because of it.
        holds: Vec<u32>,
    },
    /// The run after a landing is red without a recorded fix. It holds nothing until the nightly finds the same.
    AfterLanding {
        /// Its run.
        run: u64,
        /// How many jobs are red without one.
        jobs: usize,
    },
    /// An entry is cleared and no landing runs.
    Cleared {
        /// The entry.
        entry: u32,
        /// Its branch.
        branch: String,
        /// The cleared commit.
        commit: String,
    },
    /// The last landing of a cleared entry stopped, and nobody works on it.
    Stopped {
        /// The entry.
        entry: u32,
    },
    /// The branch moved on after its review, and nobody works on it.
    Changed {
        /// The entry.
        entry: u32,
    },
    /// The branch has a red run, and nobody works on it.
    Red {
        /// The entry.
        entry: u32,
        /// The run.
        run: u64,
    },
    /// An entry is in building or in review, and shows no sign of work. The finding says since when.
    Idle {
        /// The entry.
        entry: u32,
        /// Whether it is in review.
        review: bool,
    },
    /// Nothing is built, and there is work that could begin.
    Free {
        /// How many entries could.
        ready: usize,
        /// The cleared entries that a red nightly holds.
        held: Vec<u32>,
        /// That nightly.
        by: Option<u64>,
    },
}

impl Kind {
    /// Its name.
    pub fn word(&self) -> &'static str {
        match self {
            Kind::Ill { .. } => "ill",
            Kind::Forgotten { .. } => "forgotten",
            Kind::Nightly { .. } => "nightly",
            Kind::AfterLanding { .. } => "after-landing",
            Kind::Cleared { .. } => "cleared",
            Kind::Stopped { .. } => "stopped",
            Kind::Changed { .. } => "changed",
            Kind::Red { .. } => "red",
            Kind::Idle { .. } => "idle",
            Kind::Free { .. } => "free",
        }
    }

    /// Two findings are the same when their keys are: the kind with its entry or run. How many jobs or entries there are, and which ones wait,
    /// can change without a new finding. Whoever remembers findings compares this and nothing else.
    pub fn key(&self) -> String {
        let word = self.word();
        match self {
            Kind::Nightly { run, .. } | Kind::AfterLanding { run, .. } => format!("{word} {run}"),
            Kind::Red { entry, run } => format!("{word} {entry} {run}"),
            Kind::Cleared { entry, .. }
            | Kind::Stopped { entry }
            | Kind::Changed { entry }
            | Kind::Idle { entry, .. } => format!("{word} {entry}"),
            // One finding for the server, however many runs there are: the cause is one.
            Kind::Ill { .. } | Kind::Forgotten { .. } | Kind::Free { .. } => word.into(),
        }
    }
}

/// Whether the finding with this [`Kind::key`] can stand there although it isn't said, because a fact that it needs is not known. What is not
/// known about another entry hides nothing of this one; a free place needs to know that no entry at all can land.
pub(crate) fn hidden(key: &str, judged: &Judged) -> bool {
    let mut words = key.split(' ');
    let word = words.next().unwrap_or_default();
    // A key without an entry's number is about no single one
    let entry: Option<u32> = words.next().and_then(|n| n.parse().ok());
    judged.not_known.iter().any(|lost| match lost.what {
        What::Nightly => matches!(word, "nightly" | "cleared" | "stopped" | "free"),
        What::AfterLanding => word == "after-landing",
        What::Landing => matches!(word, "cleared" | "free"),
        What::Roadmap => !matches!(word, "nightly" | "after-landing" | "ill" | "forgotten"),
        What::Server => matches!(word, "ill" | "forgotten"),
        What::Runs => word == "red" && entry.is_some_and(|e| lost.entries.contains(&e)),
        What::Clearance | What::Stopped => match word {
            "free" => true,
            "cleared" | "stopped" | "changed" => entry.is_some_and(|e| lost.entries.contains(&e)),
            _ => false,
        },
    })
}

/// Something nobody can say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotKnown {
    /// What.
    pub what: What,
    /// The entries it is about.
    pub entries: Vec<u32>,
    /// Why. Whoever reads the written form gets no reasons: they stay with whoever looked.
    #[serde(skip)]
    pub why: &'static str,
}

/// What is not known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum What {
    /// What the roadmap says.
    Roadmap,
    /// Whether a landing runs.
    Landing,
    /// Whether the nightly holds landings.
    Nightly,
    /// What the run after a landing says.
    AfterLanding,
    /// How the CI server is.
    Server,
    /// Whether a clearance still holds.
    Clearance,
    /// How the last landing of an entry ended.
    Stopped,
    /// Whether a branch has a red run.
    Runs,
}

/// It stands still if nobody works on it, and whether somebody does is not known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Maybe {
    /// What would stand still.
    pub finding: Finding,
    /// Every reason why it is not known, as in [`NotKnown::why`].
    #[serde(skip)]
    pub why: Vec<&'static str>,
}

/// The judgement.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Judged {
    /// What stands still.
    pub findings: Vec<Finding>,
    /// What stands still if nobody works on it.
    pub maybe: Vec<Maybe>,
    /// What else nobody can say.
    pub not_known: Vec<NotKnown>,
    /// How many facts were read. 0: nothing could be.
    pub read: usize,
}

impl Judged {
    /// What is left of a look that failed as a whole, for the reason `why`: nothing is known, so nothing that stood there is gone.
    pub fn unread(why: &'static str) -> Judged {
        let mut judged = Judged::default();
        judged.miss(What::Roadmap, None, why);
        judged.miss(What::Nightly, None, why);
        judged.miss(What::AfterLanding, None, why);
        judged.miss(What::Server, None, why);
        judged
    }

    /// Counts `fact`, and notes when it is not known.
    fn look<T>(&mut self, fact: &Fact<T>, what: What, entry: Option<u32>) {
        self.read += usize::from(fact.is().is_some());
        if let Some(why) = fact.not_known() {
            self.miss(what, entry, why);
        }
    }

    fn miss(&mut self, what: What, entry: Option<u32>, why: &'static str) {
        let same = |n: &&mut NotKnown| n.what == what && n.why == why;
        match self.not_known.iter_mut().find(same) {
            Some(known) => known.entries.extend(entry),
            None => self.not_known.push(NotKnown {
                what,
                entries: entry.into_iter().collect(),
                why,
            }),
        }
    }
}

/// The nightly that holds the landing of `c`, as its run and how many of its jobs; `None`: not known. What holds every landing holds this one.
fn held_by(facts: &Facts, c: &Clearance) -> Option<Option<(u64, usize)>> {
    let of = |nightly: &Fact<Nightly>| match nightly {
        Fact::Is(Nightly::Holds { run, jobs }) => Some(Some((*run, *jobs))),
        Fact::Is(Nightly::Clear) | Fact::HasNone => Some(None),
        Fact::NotKnown(_) => None,
    };
    match (of(&c.night), of(&facts.nightly)) {
        (Some(Some(holds)), _) | (_, Some(Some(holds))) => Some(Some(holds)),
        (Some(None), Some(None)) => Some(None),
        (None, _) | (_, None) => None,
    }
}

/// Judges `facts`. A finding needs all its facts: with one of them not known it isn't said, and the missing fact is.
pub fn judge(facts: &Facts) -> Judged {
    let mut out = Judged::default();
    out.look(&facts.work, What::Roadmap, None);
    out.look(&facts.landing, What::Landing, None);
    out.look(&facts.nightly, What::Nightly, None);
    out.look(&facts.after_landing, What::AfterLanding, None);
    out.look(&facts.server, What::Server, None);
    out.read += usize::from(facts.helpers.is().is_some());
    let none = Work {
        free: false,
        ready: 0,
        active: Vec::new(),
    };
    let work = facts.work.is().unwrap_or(&none);
    for e in &work.active {
        entry(facts, e, &mut out);
    }
    let cleared = || {
        work.active.iter().filter_map(|e| match &e.stage {
            Stage::Cleared(c) => Some((e.id, c)),
            Stage::Building | Stage::Review => None,
        })
    };
    let (mut held, mut red) = (Vec::new(), None);
    if let Fact::Is(Nightly::Holds { run, jobs }) = facts.nightly {
        red = Some((run, jobs));
    }
    for (id, c) in cleared().filter(|(_, c)| c.holds == Fact::Is(true)) {
        if let Some(Some(by)) = held_by(facts, c) {
            held.push(id);
            red = red.max(Some(by));
        }
    }
    if let Fact::Is(AfterLanding::Red { run, jobs }) = facts.after_landing {
        let kind = Kind::AfterLanding { run, jobs };
        out.findings.insert(0, Finding { kind, since: None });
    }
    if let Some((run, jobs)) = red {
        let holds = held.clone();
        let kind = Kind::Nightly { run, jobs, holds };
        out.findings.insert(0, Finding { kind, since: None });
    }
    // The server comes first of all: while it starts no job, no run ends and nothing lands.
    let server = match &facts.server {
        Fact::Is(CiServer::Ill(parts)) => Some(Kind::Ill {
            parts: parts.iter().map(ToString::to_string).collect(),
        }),
        Fact::Is(CiServer::Forgot { runs, works }) => runs.first().map(|run| Kind::Forgotten {
            run: *run,
            runs: runs.len(),
            works: *works,
        }),
        Fact::Is(CiServer::Well) | Fact::NotKnown(_) | Fact::HasNone => None,
    };
    if let Some(kind) = server {
        out.findings.insert(0, Finding { kind, since: None });
    }
    // Building, review and landing go on side by side, so a free place is one also while a landing runs. Only something that can land now
    // comes first, and that was said above.
    let known = cleared().all(|(_, c)| {
        let unread = [
            c.holds.not_known(),
            c.stopped.not_known(),
            c.night.not_known(),
        ];
        unread.iter().all(Option::is_none)
    });
    let lands = |f: &Finding| matches!(f.kind, Kind::Cleared { .. });
    let place = work.free && work.ready > 0 && !out.findings.iter().any(lands);
    let nightly = facts.nightly.not_known().is_none();
    if place && known && nightly && facts.landing.not_known().is_none() {
        let by = red.map(|(run, _)| run);
        let ready = work.ready;
        let kind = Kind::Free { ready, held, by };
        out.findings.push(Finding { kind, since: None });
    }
    out
}

/// What is said of one entry: the nearest step only.
fn entry(facts: &Facts, e: &Active, out: &mut Judged) {
    let entry = e.id;
    out.look(&e.red, What::Runs, Some(entry));
    out.read += e.signs.iter().filter(|s| s.is().is_some()).count();
    let cleared = match &e.stage {
        Stage::Cleared(c) => Some(c),
        Stage::Building | Stage::Review => None,
    };
    if let Some(c) = cleared {
        out.look(&c.holds, What::Clearance, Some(entry));
        out.look(&c.stopped, What::Stopped, Some(entry));
        // What is not known for every landing was said once.
        if facts.nightly.not_known().is_none() {
            out.look(&c.night, What::Nightly, Some(entry));
        }
    }
    let holds = |c: &&Clearance| c.holds == Fact::Is(true) && held_by(facts, c) == Some(None);
    let free = facts.landing == Fact::Is(Landing::None);
    // What needs a repair waits for whoever makes it, so these are said only when nobody works on the entry.
    let repair = if let Some(Some(red)) = e.red.is() {
        let run = red.run;
        Some((Kind::Red { entry, run }, red.since))
    } else if cleared.is_some_and(|c| c.holds == Fact::Is(false)) {
        Some((Kind::Changed { entry }, None))
    } else if let Some(Some(at)) = cleared.filter(holds).and_then(|c| c.stopped.is()) {
        Some((Kind::Stopped { entry }, Some(*at)))
    } else if cleared.is_none() {
        let review = e.stage == Stage::Review;
        Some((Kind::Idle { entry, review }, None))
    } else {
        None
    };
    if let Some((kind, since)) = repair {
        let idle = matches!(kind, Kind::Idle { .. });
        let mut finding = Finding { kind, since };
        match works(facts, e) {
            Hands::Busy => {}
            Hands::None(last) => {
                if idle {
                    finding.since = last;
                }
                out.findings.push(finding);
            }
            Hands::NotKnown(why) => out.maybe.push(Maybe { finding, why }),
        }
    } else if let Some(c) = cleared
        .filter(holds)
        .filter(|c| free && c.stopped.is() == Some(&None))
    {
        let kind = Kind::Cleared {
            entry,
            branch: c.branch.clone(),
            commit: c.commit.clone(),
        };
        out.findings.push(Finding {
            kind,
            since: e.since,
        });
    }
}

/// Who works on `e`, from its own signs and a landing of it.
fn works(facts: &Facts, e: &Active) -> Hands {
    let landing = match &facts.landing {
        Fact::Is(Landing::Runs(Some(branches))) => {
            let mine = branches.iter().any(|b| e.branches.contains(b));
            Fact::Is(mine.then_some(facts.now))
        }
        Fact::Is(Landing::Runs(None)) => Fact::NotKnown("a landing runs and doesn't say of what"),
        Fact::Is(Landing::None) => Fact::Is(None),
        Fact::NotKnown(why) => Fact::NotKnown(why),
        Fact::HasNone => Fact::HasNone,
    };
    let mut signs = e.signs.clone();
    signs.push(landing);
    if let Stage::Cleared(c) = &e.stage {
        // One that can't be read has a line of its own.
        signs.extend(c.stopped.is().map(|at| Fact::Is(*at)));
    }
    let silence = facts.silence.of(e.stage == Stage::Review);
    hands(&signs, e.since, &facts.helpers, facts.now, silence)
}

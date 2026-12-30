//! The changes: each takes the whole roadmap, keeps the limits and says in words what it did.

use crate::entry::{Cleared, Entry, Kind, State};
use crate::format;
use crate::roadmap::{NOTE_MAX, Refusal, Roadmap, blank, counts, is_commit, numbers};
use crate::settings::Limits;
use crate::time::{Now, seconds};
use crate::ways::{Stand, to_clear, to_next};
use serde::Deserialize;
use toml::value::Datetime;

/// What a person or an agent may write into an entry; the state, the dates and what a review or a landing says come from commands.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Fields {
    /// See [`Entry::title`].
    pub title: Option<String>,
    /// `work` or `decision`.
    pub kind: Option<String>,
    /// See [`Entry::serves`].
    pub serves: Option<Vec<u32>>,
    /// See [`Entry::needs`].
    pub needs: Option<Vec<u32>>,
    /// See [`Entry::owner`].
    pub owner: Option<String>,
    /// See [`Entry::branch`].
    pub branch: Option<Vec<String>>,
    /// See [`Entry::adr`].
    pub adr: Option<Vec<String>>,
    /// See [`Entry::hours`].
    pub hours: Option<f64>,
    /// See [`Entry::due`].
    pub due: Option<Datetime>,
    /// See [`Entry::source`].
    pub source: Option<String>,
    /// See [`Entry::done_when`].
    pub done_when: Option<String>,
    /// See [`Entry::evidence`].
    pub evidence: Option<String>,
    /// See [`Entry::note`].
    pub note: Option<String>,
    /// See [`Entry::tags`].
    pub tags: Option<Vec<String>>,
}

impl Fields {
    /// Writes what is set into `entry`. An empty text or an empty list takes the field out.
    fn write(self, entry: &mut Entry) -> Result<(), Refusal> {
        let text = |to: &mut Option<String>, from: Option<String>| {
            if let Some(from) = from {
                *to = (!from.trim().is_empty()).then_some(from);
            }
        };
        if let Some(title) = self.title {
            entry.title = title;
        }
        if let Some(kind) = self.kind {
            entry.kind =
                format::kind(&kind).map_err(|why| Refusal::new(why, "Use one of the two."))?;
        }
        if let Some(serves) = self.serves {
            entry.serves = serves;
        }
        if let Some(needs) = self.needs {
            entry.needs = needs;
        }
        if let Some(branch) = self.branch {
            entry.branch = branch;
        }
        if let Some(adr) = self.adr {
            entry.adr = adr;
        }
        if let Some(tags) = self.tags {
            entry.tags = tags;
        }
        if self.hours.is_some() {
            entry.hours = self.hours;
        }
        if self.due.is_some() {
            entry.due = self.due;
        }
        text(&mut entry.owner, self.owner);
        text(&mut entry.source, self.source);
        text(&mut entry.done_when, self.done_when);
        text(&mut entry.evidence, self.evidence);
        text(&mut entry.note, self.note);
        Ok(())
    }
}

/// How an entry is started.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartAs {
    /// The branch its work is on; without one it takes no place.
    pub branch: Option<String>,
    /// Who does it.
    pub owner: Option<String>,
    /// Why it may pass the limit.
    pub urgent: Option<String>,
}

/// What a review cleared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clearance {
    /// The commit.
    pub head: String,
    /// The review's file or link.
    pub review: String,
}

/// One landing the project recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landing {
    /// The branch that is on main now.
    pub branch: String,
    /// The commit on main.
    pub commit: String,
    /// The run that proved it.
    pub run: Option<String>,
    /// When it ended, in seconds since the Unix epoch.
    pub at: i64,
}

impl Roadmap {
    /// Adds an entry at the end, into the inbox or as wanted work, and returns its number.
    ///
    /// # Errors
    ///
    /// No title, or a kind that does not exist.
    pub fn add(&mut self, fields: Fields, state: State, now: &Now) -> Result<u32, Refusal> {
        if blank(fields.title.as_ref()) {
            return Err(Refusal::new(
                "An entry needs a title",
                "Say in one line what it is.",
            ));
        }
        let id = self.next_id();
        let mut entry = Entry::new(id, "", state, now.today);
        entry.moved = Some(now.at);
        fields.write(&mut entry)?;
        self.open_mut().push(entry);
        Ok(id)
    }

    /// Changes fields of an entry and says which ones changed.
    ///
    /// # Errors
    ///
    /// No such entry, an unknown kind, or a branch that would take a place that is not free.
    pub fn edit(&mut self, id: u32, fields: Fields, limits: &Limits) -> Result<String, Refusal> {
        let before = self.wanted(id)?.clone();
        let mut after = before.clone();
        fields.write(&mut after)?;
        if limits.of(before.state).is_some() && !counts(&before) && counts(&after) {
            self.place(before.state, limits, Some(id))?;
        }
        let changed = before.differs(&after);
        *self.wanted_mut(id)? = after;
        Ok(if changed.is_empty() {
            format!("{id} was already like that")
        } else {
            format!("{id} changed: {}", changed.join(", "))
        })
    }

    /// Moves an open entry before or after another one in the order of work.
    ///
    /// # Errors
    ///
    /// One of the two is not an open entry.
    pub fn reorder(&mut self, id: u32, after: bool, other: u32) -> Result<String, Refusal> {
        for one in [id, other] {
            if self.wanted(one)?.state.finished() {
                return Err(Refusal::new(
                    format!("{one} is finished and has no place in the order"),
                    "Name two open entries.",
                ));
            }
        }
        if id != other {
            let open = self.open_mut();
            let entry = open
                .iter()
                .position(|e| e.id == id)
                .map(|at| open.remove(at));
            let at = open.iter().position(|e| e.id == other);
            if let (Some(entry), Some(at)) = (entry, at) {
                open.insert(at + usize::from(after), entry);
            }
        }
        let side = if after { "after" } else { "before" };
        Ok(format!("{id} stands {side} {other}"))
    }

    /// Starts an entry. From review or landing it is a return, which no limit refuses.
    ///
    /// # Errors
    ///
    /// A finished entry, one that needs open work, a second urgent one, or no free place in building.
    pub fn start(
        &mut self,
        id: u32,
        how: StartAs,
        limits: &Limits,
        now: &Now,
    ) -> Result<String, Refusal> {
        let before = self.wanted(id)?.clone();
        if before.state.finished() {
            return Err(Refusal::new(
                format!("{id} is {}", before.state.word()),
                "Add a new entry for the new work.",
            ));
        }
        let mut entry = before.clone();
        if let Some(branch) = how.branch.filter(|b| !before.branch.contains(b)) {
            entry.branch.push(branch);
        }
        if how.owner.is_some() {
            entry.owner = how.owner;
        }
        if !blank(how.urgent.as_ref()) {
            if let Some(other) = self
                .open()
                .iter()
                .find(|e| e.id != id && e.urgent.is_some() && e.state.active())
            {
                return Err(Refusal::new(
                    format!(
                        "{} is urgent already, and there is one urgent entry in all",
                        other.id
                    ),
                    format!("Finish {} first.", other.id),
                ));
            }
            entry.urgent = how.urgent;
        }
        let returns = matches!(before.state, State::Review | State::Landing);
        if !returns {
            let open = self.waits_for(&before);
            if before.state != State::Building && !open.is_empty() {
                let open: Vec<String> = open.iter().map(u32::to_string).collect();
                return Err(Refusal::new(
                    format!("{id} needs {}, which is not finished", open.join(", ")),
                    "Finish that first, or correct `needs`.",
                ));
            }
            let held = before.state == State::Building && counts(&before);
            if !held && counts(&entry) {
                self.place(State::Building, limits, Some(id))?;
            }
        }
        entry.ready = false;
        entry.cleared = None;
        if before.state != State::Building {
            entry.state = State::Building;
            entry.moved = Some(now.at);
        }
        entry.started.get_or_insert(now.at);
        *self.wanted_mut(id)? = entry;
        Ok(match before.state {
            State::Building => format!("{id} is in building"),
            from => format!("{id} went from {} to building", from.word()),
        })
    }

    /// Takes back what a start wrote when its worktree or branch then could not be made. What others wrote meanwhile stays.
    pub fn put_back(&mut self, before: Entry) -> String {
        let id = before.id;
        match self.wanted_mut(id) {
            Ok(entry) if entry.state != State::Building => {
                format!("{id} is in {} by now and stays there", entry.state.word())
            }
            Ok(entry) => {
                entry.state = before.state;
                entry.owner = before.owner;
                entry.branch = before.branch;
                entry.ready = before.ready;
                entry.cleared = before.cleared;
                entry.urgent = before.urgent;
                entry.started = before.started;
                entry.moved = before.moved;
                match entry.state.finished() {
                    true => format!("{id} was made for this alone and is {}", entry.state.word()),
                    false => format!("{id} went back to where it was"),
                }
            }
            Err(no) => no.why,
        }
    }

    /// Whether work on `branch` may begin as far as the limit goes. A branch of an entry that is active already goes on.
    ///
    /// # Errors
    ///
    /// The place in building is taken by others.
    pub fn may_build(&self, branch: &str, limits: &Limits) -> Result<(), Refusal> {
        let goes_on = self
            .open()
            .iter()
            .any(|e| e.state.active() && e.branch.iter().any(|b| b == branch));
        if goes_on {
            return Ok(());
        }
        self.may_begin(limits)
    }

    /// Whether something new may be built. An urgent entry takes no place, so the place beside it is free.
    pub fn may_begin(&self, limits: &Limits) -> Result<(), Refusal> {
        self.place(State::Building, limits, None)
    }

    /// The refusal when `state` has no free place for `id` (`None`: for something new).
    fn place(&self, state: State, limits: &Limits, id: Option<u32>) -> Result<(), Refusal> {
        let holding: Vec<&Entry> = self
            .holding(state)
            .into_iter()
            .filter(|e| Some(e.id) != id)
            .collect();
        match (limits.of(state), holding.first()) {
            (Some(limit), Some(first)) if holding.len() >= limit => Err(Refusal::new(
                format!(
                    "{} is taken: {} of {limit} ({})",
                    state.word(),
                    holding.len(),
                    named(&holding)
                ),
                format!(
                    "Finish {} first, or put it back with {}, or start this one as urgent with the reason.",
                    numbers(&holding),
                    to_next(first.id)
                ),
            )),
            _ => Ok(()),
        }
    }

    /// Hands an entry back: into review, or marked ready while review is taken.
    ///
    /// # Errors
    ///
    /// An entry that is not being worked on.
    pub fn hand_back(&mut self, id: u32, limits: &Limits, now: &Now) -> Result<String, Refusal> {
        let entry = self.wanted(id)?;
        match entry.state {
            State::Building => {}
            State::Review | State::Landing => {
                return Ok(format!("{id} is in {}", entry.state.word()));
            }
            other => {
                return Err(Refusal::new(
                    format!(
                        "{id} is in {}, so there is no work to hand back",
                        other.word()
                    ),
                    "Start it first.",
                ));
            }
        }
        if counts(entry) && self.place(State::Review, limits, Some(id)).is_err() {
            let by = numbers(&self.holding(State::Review));
            self.wanted_mut(id)?.ready = true;
            return Ok(format!(
                "{id} is ready for review and waits: {by} is in review"
            ));
        }
        self.wanted_mut(id)?.go_to(State::Review, now);
        Ok(format!("{id} is in review"))
    }

    /// Gives a free place in review to the first entry that waits for it, as often as there is one.
    fn next_reviews(&mut self, limits: &Limits, now: &Now) -> Vec<String> {
        let mut said = Vec::new();
        while limits.review > self.holding(State::Review).len()
            && let Some(entry) = self.open_mut().iter_mut().find(|e| e.ready)
        {
            entry.go_to(State::Review, now);
            said.push(format!("{} was ready and is in review now", entry.id));
        }
        said
    }

    /// Records the commit a review cleared; the entry waits for its landing now.
    ///
    /// # Errors
    ///
    /// Something that is no commit, or an entry that is not in review.
    pub fn cleared(&mut self, id: u32, what: Clearance, now: &Now) -> Result<String, Refusal> {
        if !is_commit(&what.head) {
            return Err(Refusal::new(
                format!("`{}` is no commit", what.head),
                "Give 7 to 64 hex digits.",
            ));
        }
        if what.review.trim().is_empty() {
            return Err(Refusal::new(
                "A clearance needs its review",
                "Name the file.",
            ));
        }
        let entry = self.wanted_mut(id)?;
        if !matches!(entry.state, State::Review | State::Landing) {
            return Err(Refusal::new(
                format!(
                    "{id} is in {}{}, not in review",
                    entry.state.word(),
                    if entry.ready {
                        " and waits for the review place"
                    } else {
                        ""
                    }
                ),
                "Only work in review can be cleared.",
            ));
        }
        entry.go_to(State::Landing, now);
        let said = format!("{id} is cleared at {}", what.head);
        entry.cleared = Some(Cleared {
            head: what.head,
            review: what.review,
            at: now.at,
        });
        Ok(said)
    }

    /// Takes an entry back from review or landing, or takes "ready" back. Never refused for a limit.
    ///
    /// # Errors
    ///
    /// An entry nobody handed back.
    pub fn back(&mut self, id: u32, now: &Now) -> Result<String, Refusal> {
        let entry = self.wanted_mut(id)?;
        match entry.state {
            State::Building => entry.ready = false,
            State::Review | State::Landing => entry.go_to(State::Building, now),
            other => {
                return Err(Refusal::new(
                    format!(
                        "{id} is in {}, so it cannot go back to building",
                        other.word()
                    ),
                    "Start it.",
                ));
            }
        }
        Ok(format!("{id} is back in building"))
    }

    /// Closes an entry with what proves it.
    ///
    /// # Errors
    ///
    /// No proof, or no such entry.
    pub fn done(&mut self, id: u32, evidence: &str, now: &Now) -> Result<String, Refusal> {
        if evidence.trim().is_empty() {
            return Err(Refusal::new(
                "Nothing proves that it is finished",
                "Name the commit, the run or the file.",
            ));
        }
        let entry = self.wanted_mut(id)?;
        entry.go_to(State::Done, now);
        entry.prove(evidence);
        Ok(format!("{id} is done"))
    }

    /// Puts an entry into a state that needs nothing more: inbox, next, parked or dropped. One that is there already is said to be
    /// wanted there still: its time begins anew.
    ///
    /// # Errors
    ///
    /// Another state: each has its own command.
    pub fn put(&mut self, id: u32, state: State, now: &Now) -> Result<String, Refusal> {
        let command = match state {
            State::Inbox | State::Next | State::Parked | State::Dropped => {
                let entry = self.wanted_mut(id)?;
                entry.go_to(state, now);
                entry.moved = Some(now.at);
                entry.urgent = None;
                return Ok(format!("{id} is in {}", state.word()));
            }
            State::Building => "start",
            State::Review => "hand-back",
            State::Landing => "cleared",
            State::Done => "done",
        };
        Err(Refusal::new(
            format!("An entry does not get into {} this way", state.word()),
            format!("Use the command `{command}`."),
        ))
    }

    /// Writes a question down for `me` and returns its number. `waiting` are the entries that cannot go on without its answer. `new` says
    /// why what was found about it does not answer it.
    ///
    /// # Errors
    ///
    /// No question, or a waiting entry that does not exist or is finished.
    pub fn ask(
        &mut self,
        question: &str,
        me: Option<&str>,
        new: Option<&str>,
        waiting: &[u32],
        now: &Now,
    ) -> Result<u32, Refusal> {
        for id in waiting {
            let entry = self.wanted(*id)?;
            if entry.state.finished() {
                return Err(Refusal::new(
                    format!("{id} is {} and waits for nothing", entry.state.word()),
                    "Name the open entry that needs the answer.",
                ));
            }
        }
        let fields = Fields {
            title: Some(question.into()),
            owner: me.map(String::from),
            note: new.map(String::from),
            ..Fields::default()
        };
        let id = self.add(fields, State::Next, now)?;
        self.wanted_mut(id)?.kind = Kind::Question;
        for waits in waiting {
            self.wanted_mut(*waits)?.needs.push(id);
        }
        Ok(id)
    }

    /// Closes the question `id` with the decision `by` that answers it.
    ///
    /// # Errors
    ///
    /// `id` is no open question, or `by` is no decision or a dropped one.
    pub fn answered(&mut self, id: u32, by: u32, now: &Now) -> Result<String, Refusal> {
        let question = self.wanted(id)?;
        if question.kind != Kind::Question || question.state.finished() {
            let what = match question.kind {
                Kind::Question => question.state.word(),
                other => other.word(),
            };
            return Err(Refusal::new(
                format!("{id} is no open question, it is {what}"),
                "Look at the overview for the question.",
            ));
        }
        if self.wanted(by)?.kind != Kind::Decision {
            return Err(Refusal::new(
                format!("{by} is no decision"),
                "Write the answer down first: `roadmap add \"<what was decided>\" --kind decision --source \"<whose words, when>\"`.",
            ));
        }
        if self.wanted(by)?.state == State::Dropped {
            return Err(Refusal::new(
                format!("{by} was dropped, so it answers nothing"),
                "Name the decision that holds now, or take this one back first.",
            ));
        }
        let entry = self.wanted_mut(id)?;
        entry.go_to(State::Done, now);
        entry.prove(&format!("answered by {by}"));
        Ok(format!("{id} is answered by {by}"))
    }

    /// Takes the branches that landed since work on their entry began out of it and writes the landing into its evidence. Work whose last
    /// branch landed is done; anything else is left for a person to judge. A clearance was for one commit, so an entry with another
    /// branch waits for review again. `landings` in any order.
    pub fn landed(&mut self, landings: &[Landing], now: &Now) -> Vec<String> {
        let mut said = Vec::new();
        for entry in self.open_mut() {
            if !entry.state.active() || entry.branch.is_empty() {
                continue;
            }
            let began = entry.started.as_ref().unwrap_or(&entry.added);
            let began = seconds(began, now.offset).unwrap_or(i64::MIN);
            let mut landed = Vec::new();
            let known = entry.evidence.clone().unwrap_or_default();
            entry.branch.retain(|branch| {
                let newest = landings
                    .iter()
                    .filter(|l| l.branch == *branch && l.at >= began)
                    .max_by_key(|l| l.at)
                    .map(proof)
                    // A branch that is used again after its landing needs a landing of its own.
                    .filter(|proof| !known.contains(proof));
                let open = newest.is_none();
                landed.extend(newest);
                open
            });
            if landed.is_empty() {
                continue;
            }
            let landed = landed.join("; ");
            let id = entry.id;
            entry.prove(&landed);
            entry.unremark();
            said.push(if !entry.branch.is_empty() {
                if entry.state == State::Landing {
                    entry.go_to(State::Building, now);
                    entry.ready = true;
                }
                let open = entry.branch.join(", ");
                format!(
                    "{id}: {landed}; still open: {open}: after its review {}",
                    to_clear(id)
                )
            } else if entry.kind == Kind::Work {
                entry.go_to(State::Done, now);
                format!("{id} is done: {landed}")
            } else {
                entry.go_to(State::Landing, now);
                format!("{id}: {landed}; judge it: {}", Stand::Judge.command(id))
            });
        }
        said
    }

    /// Writes into the entry of `branch` why its landing ended without it on main. Says nothing for a branch without an entry,
    /// and names the entries when several could be meant.
    pub fn not_landed(&mut self, branch: &str, why: &str) -> Option<String> {
        let why = format!("{branch} did not land: {why}");
        let entry = match self.by_branch(branch) {
            Ok(None) => return None,
            Ok(Some(id)) => self.wanted_mut(id),
            Err(several) => Err(several),
        };
        let entry = match entry {
            Ok(entry) => entry,
            Err(no_one) => return Some(format!("{why}. No entry says so: {no_one}")),
        };
        let id = entry.id;
        entry.remark(&why).then(|| format!("{id}: {why}"))
    }

    /// What follows from a change by itself: finished entries go to their file, and a free place in review is given on.
    pub fn settle(&mut self, limits: &Limits, now: &Now) -> Vec<String> {
        self.sort_out();
        self.next_reviews(limits, now)
    }
}

/// The line of a note that a landing writes; a newer one replaces it.
const REMARK: &str = "[last landing] ";

impl Entry {
    /// Moves the entry; what only the old state means goes.
    fn go_to(&mut self, state: State, now: &Now) {
        if self.state != state {
            self.state = state;
            self.moved = Some(now.at);
        }
        self.ready = false;
        if !matches!(state, State::Landing | State::Done) {
            self.cleared = None;
        }
    }

    /// Adds what proves its work to what is there already.
    fn prove(&mut self, proof: &str) {
        self.evidence = Some(match self.evidence.take() {
            Some(old) if old.contains(proof) => old,
            Some(old) if !old.trim().is_empty() => format!("{old}; {proof}"),
            _ => proof.into(),
        });
    }

    /// Takes the note's landing line out: what it said is over.
    fn unremark(&mut self) {
        let Some(note) = self.note.take() else { return };
        let lines: Vec<&str> = note.lines().filter(|l| !l.starts_with(REMARK)).collect();
        self.note = (!lines.is_empty()).then(|| lines.join("\n"));
    }

    /// Puts `text` on the note's landing line, cut to what the note has room for. Whether that changed the note.
    fn remark(&mut self, text: &str) -> bool {
        let old = self.note.clone().unwrap_or_default();
        let mut lines: Vec<String> = old
            .lines()
            .filter(|l| !l.starts_with(REMARK))
            .map(String::from)
            .collect();
        let used: usize = lines.iter().map(|l| l.chars().count() + 1).sum();
        let room = NOTE_MAX.saturating_sub(used + REMARK.len());
        if room > 0 {
            let text: String = text
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .take(room)
                .collect();
            lines.push(format!("{REMARK}{}", text.trim_end()));
        }
        let new = lines.join("\n");
        let changed = new != old;
        self.note = (!new.is_empty()).then_some(new);
        changed
    }
}

fn proof(landing: &Landing) -> String {
    let run = landing
        .run
        .as_ref()
        .map_or(String::new(), |r| format!(", run {r}"));
    format!("{} landed as {}{run}", landing.branch, landing.commit)
}

/// The branch and the commit of each landing in `evidence`, as [`proof`] writes them.
pub(crate) fn landed_as(evidence: &str) -> impl Iterator<Item = (&str, &str)> {
    evidence.split("; ").filter_map(|part| {
        let (branch, rest) = part.trim().split_once(" landed as ")?;
        let commit = rest.split(", ").next()?.trim();
        let is_branch = !branch.is_empty() && !branch.contains(char::is_whitespace);
        (is_branch && is_commit(commit)).then_some((branch, commit))
    })
}

fn named(entries: &[&Entry]) -> String {
    let each: Vec<String> = entries
        .iter()
        .map(|e| format!("{} {}", e.id, e.title))
        .collect();
    each.join("; ")
}

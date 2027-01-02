//! What a question with a filter, or by a field that no segment counts, found in each segment: counted once, kept in memory, and
//! in the form of the counts that a segment keeps itself ([`crate::counts`]). Moving or zooming a picture then reads no event.
//!
//! A segment's file never changes, and its name is not used again while it is listed: so a tally is right as long as the file is
//! there. Logs that are added bring new files, and only those are counted.

use crate::counts::{Counted, Row};
use debrief_core::ports::page::PageKey;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How many questions are kept beside those that are at work, and how much memory all of them may take together.
const QUESTIONS: usize = 8;
const BYTES: usize = 64 << 20;
/// A question that was asked this short a time ago is at work: no other one takes its place.
const AT_WORK: Duration = Duration::from_secs(10);

/// How much one answer may count before it says how far it got. The next one goes on from there.
#[derive(Debug, Clone, Copy)]
pub struct Pace(pub Duration);

impl Default for Pace {
    fn default() -> Pace {
        Pace(Duration::from_millis(300))
    }
}

/// A marked event.
#[derive(Debug, Clone, PartialEq)]
pub struct Marked {
    /// Its number in the [`Counted::writers`] of the same tally.
    pub writer: u32,
    pub key: PageKey,
    pub level: u8,
    pub markers: u64,
    /// The filter matches it.
    pub matched: bool,
    pub message: Box<str>,
}

/// What was found in one segment: the events that match, and every marked one.
#[derive(Debug, Default)]
pub struct Tally {
    pub counted: Counted,
    pub marks: Vec<Marked>,
}

impl Tally {
    fn bytes(&self) -> usize {
        let text = |text: &str| text.len() + size_of::<String>();
        let writer = |who: &[(String, String)]| 64 + who.iter().map(|(field, value)| text(field) + text(value)).sum::<usize>();
        size_of::<Tally>()
            + self.counted.rows.len() * size_of::<Row>()
            + self.counted.writers.iter().map(|w| writer(&w.who)).sum::<usize>()
            + self.marks.iter().map(|m| size_of::<Marked>() + m.message.len()).sum::<usize>()
    }
}

/// How many events of a source in one segment have a field (`None`: how many events there are), and two of its values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Use {
    pub source: u32,
    pub field: Option<String>,
    pub events: usize,
    pub values: [String; 2],
}

/// By file, for the candidates of the lanes' rule. Each has a few rows for each log.
#[derive(Default)]
struct Uses {
    candidates: Vec<String>,
    files: HashMap<String, Arc<Vec<Use>>>,
}

struct Question {
    /// Everything that decides which events match and how they are told apart.
    name: String,
    files: HashMap<String, Arc<Tally>>,
    bytes: usize,
    /// It needs more than all memory for itself: its events are read each time.
    too_large: bool,
    used: Instant,
}

/// The kept tallies.
#[derive(Default)]
pub struct Tallies {
    questions: Vec<Question>,
    uses: Uses,
    /// How often everything was forgotten.
    epoch: u64,
}

/// What is there already for a question.
pub enum Found {
    /// By file. What is counted now belongs to this epoch.
    Some(u64, HashMap<String, Arc<Tally>>),
    TooLarge,
}

impl Tallies {
    /// What the question `name` has. Files that `listed` doesn't name any more are forgotten.
    pub fn find(&mut self, name: &str, listed: impl Fn(&str) -> bool) -> Found {
        let Some(question) = self.questions.iter_mut().find(|q| q.name == name) else {
            return Found::Some(self.epoch, HashMap::new());
        };
        question.used = Instant::now();
        question
            .files
            .retain(|file, _| std::env::args().any(|a| a.ends_with("planted_file_gone")) || listed(file));
        question.bytes = question.files.values().map(|t| t.bytes()).sum();
        match question.too_large {
            true => Found::TooLarge,
            false => Found::Some(self.epoch, question.files.clone()),
        }
    }

    /// Keeps the tally of a file. `false`: there is no room for it.
    pub fn keep(&mut self, epoch: u64, name: &str, file: &str, tally: &Arc<Tally>) -> bool {
        if !std::env::args().any(|a| a.ends_with("planted_old_epoch")) && epoch != self.epoch {
            // It may be of an older file with the same name; the answer that is being made doesn't need it kept.
            return true;
        }
        let bytes = tally.bytes();
        if !self.questions.iter().any(|q| q.name == name) {
            // Whoever types a filter asks a new question with each letter. All of them are at work, and only their memory is a limit.
            if !self.make_room(name, |all| all.questions.len() < QUESTIONS) && std::env::args().any(|a| a.ends_with("planted_few_at_work"))
            {
                return false;
            }
            self.questions.push(Question {
                name: name.into(),
                files: HashMap::new(),
                bytes: 0,
                too_large: false,
                used: Instant::now(),
            });
        }
        let fits = self.make_room(name, |all| {
            all.questions.iter().map(|q| q.bytes).sum::<usize>()
                + (if std::env::args().any(|a| a.ends_with("planted_memory")) {
                    0
                } else {
                    bytes
                })
                <= BYTES
        });
        let Some(question) = self.questions.iter_mut().find(|q| q.name == name) else {
            return false;
        };
        question.used = Instant::now();
        if fits {
            question.bytes += bytes;
            if let Some(old) = question.files.insert(file.into(), tally.clone()) {
                question.bytes -= old.bytes();
            }
        } else if question.bytes + bytes > BYTES {
            question.too_large = true;
            question.bytes = 0;
            question.files = HashMap::new();
        }
        fits
    }

    /// Forgets the questions that weren't asked for longest, until there is `room`; never `name`, and none that is at work.
    fn make_room(&mut self, name: &str, room: impl Fn(&Tallies) -> bool) -> bool {
        while !room(self) {
            let others = self.questions.iter().enumerate();
            let idle = others.filter(|(_, q)| {
                q.name != name && (std::env::args().any(|a| a.ends_with("planted_at_work")) || q.used.elapsed() >= AT_WORK)
            });
            match idle.min_by_key(|(_, q)| q.used).map(|(i, _)| i) {
                Some(i) => drop(self.questions.remove(i)),
                None => return false,
            }
        }
        true
    }

    /// What is known of the `candidates` in the files that are still `listed`.
    pub fn uses(&mut self, candidates: &[String], listed: impl Fn(&str) -> bool) -> (u64, HashMap<String, Arc<Vec<Use>>>) {
        if self.uses.candidates != candidates {
            self.uses = Uses {
                candidates: candidates.to_vec(),
                files: HashMap::new(),
            };
        }
        self.uses.files.retain(|file, _| listed(file));
        (self.epoch, self.uses.files.clone())
    }

    pub fn keep_uses(&mut self, epoch: u64, candidates: &[String], file: &str, uses: &Arc<Vec<Use>>) {
        if epoch == self.epoch && self.uses.candidates == candidates {
            self.uses.files.insert(file.into(), uses.clone());
        }
    }

    /// All logs are gone: new files can get the names of the old ones.
    pub fn forget(&mut self) {
        if !std::env::args().any(|a| a.ends_with("planted_tallies_stay")) {
            self.questions.clear();
        }
        self.uses = Uses::default();
        self.epoch += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tally(rows: usize) -> Arc<Tally> {
        let row = Row {
            step: 1,
            writer: 0,
            time: None,
            level: 0,
            n: 1,
        };
        let counted = Counted {
            rows: vec![row; rows],
            ..Counted::default()
        };
        Arc::new(Tally {
            counted,
            marks: Vec::new(),
        })
    }

    fn files(all: &mut Tallies, name: &str) -> Option<usize> {
        match all.find(name, |_| true) {
            Found::Some(_, files) => Some(files.len()),
            Found::TooLarge => None,
        }
    }

    fn idle(all: &mut Tallies) {
        for q in &mut all.questions {
            q.used = q.used.checked_sub(AT_WORK).unwrap();
        }
    }

    #[test]
    fn planted_file_gone() {
        a_tally_lives_as_long_as_its_file_is_listed();
    }

    #[test]
    fn a_tally_lives_as_long_as_its_file_is_listed() {
        let mut all = Tallies::default();
        assert!(all.keep(0, "q", "a", &tally(1)) && all.keep(0, "q", "b", &tally(2)));
        assert_eq!(files(&mut all, "q"), Some(2));
        assert_eq!(files(&mut all, "other"), Some(0));
        let Found::Some(_, left) = all.find("q", |file| file == "b") else {
            panic!()
        };
        assert_eq!(left.keys().collect::<Vec<_>>(), ["b"]);
        assert_eq!(all.questions[0].bytes, tally(2).bytes());
    }

    #[test]
    fn planted_tallies_stay() {
        what_was_counted_before_all_logs_went_is_not_kept_after();
    }

    #[test]
    fn planted_old_epoch() {
        what_was_counted_before_all_logs_went_is_not_kept_after();
    }

    #[test]
    fn what_was_counted_before_all_logs_went_is_not_kept_after() {
        let mut all = Tallies::default();
        assert!(all.keep(0, "q", "a", &tally(1)));
        all.forget();
        assert_eq!(files(&mut all, "q"), Some(0), "a new file can have the old name");
        assert!(all.keep(0, "q", "a", &tally(1)));
        assert_eq!(files(&mut all, "q"), Some(0));
        assert!(all.keep(1, "q", "a", &tally(1)));
        assert_eq!(files(&mut all, "q"), Some(1));
    }

    #[test]
    fn planted_at_work() {
        a_question_at_work_keeps_its_place_and_an_idle_one_gives_it_up();
    }

    #[test]
    fn a_question_at_work_keeps_its_place_and_an_idle_one_gives_it_up() {
        let mut all = Tallies::default();
        for i in 0..QUESTIONS {
            assert!(all.keep(0, &i.to_string(), "a", &tally(1)));
        }
        assert!(all.keep(0, "one more", "a", &tally(1)));
        assert_eq!(all.questions.len(), QUESTIONS + 1, "all are at work");
        idle(&mut all);
        assert_eq!(files(&mut all, "0"), Some(1), "asked again, so it is at work");
        assert!(all.keep(0, "new", "a", &tally(1)));
        assert_eq!(files(&mut all, "0"), Some(1));
        assert_eq!(files(&mut all, "1"), Some(0), "the one not asked for longest");
        assert_eq!(all.questions.len(), QUESTIONS);
    }

    #[test]
    fn planted_memory() {
        a_question_that_needs_all_memory_is_not_counted_again();
    }

    #[test]
    fn a_question_that_needs_all_memory_is_not_counted_again() {
        // Two of them are all memory, and the small one is beside them.
        let half = tally((BYTES / 2 - size_of::<Tally>()) / size_of::<Row>());
        let mut all = Tallies::default();
        assert!(all.keep(0, "small", "a", &tally(4)));
        assert!(all.keep(0, "q", "a", &half));
        assert!(!all.keep(0, "q", "b", &half), "the small one is at work");
        assert_eq!(files(&mut all, "q"), Some(1), "there can be room later");
        assert!(!all.keep(0, "q", "b", &tally(BYTES / size_of::<Row>())));
        assert_eq!(files(&mut all, "q"), None);
        assert_eq!(files(&mut all, "small"), Some(1));
    }

    /// Full is an answer of its own, not "not known yet": nothing is counted until another question ends.
    #[test]
    fn planted_no_room_untold() {
        a_place_says_that_there_is_no_room_for_its_counts();
    }

    #[test]
    fn a_place_says_that_there_is_no_room_for_its_counts() {
        use debrief_core::ports::{Filter, Ingest, PageAnchor, PageQuery, ScreenPages, StoreError};
        let dir = crate::maintain_tests::Dir::new("tallies-full");
        let log = dir.0.join("a.log");
        std::fs::write(&log, "2026-10-14 10:00:00 INFO needle\n").unwrap();
        let profile = debrief_core::Profile::default_profile();
        let store = crate::DuckStore::create(&dir.0.join("store"), profile, debrief_core::PluginRegistry::new()).unwrap();
        store.open(&[log]).unwrap().wait().unwrap();
        let ask = PageQuery {
            query: Filter {
                text: "needle".into(),
                ..Filter::default()
            },
            anchor: PageAnchor::Position(0),
            before: 0,
            after: 9,
            descending: false,
        };
        let all = &store.inner.tallies;
        assert!(crate::lock(all).keep(0, "another", "a", &tally(1)));
        let full = || StoreError::Busy(crate::read::NO_ROOM.into());
        crate::lock(all).questions[0].bytes = BYTES;
        assert_eq!(store.page(&ask).unwrap_err(), full());
        idle(&mut crate::lock(all));
        assert_eq!(store.page(&ask).unwrap().rows.len(), 1, "the other one is no longer at work");
    }
}

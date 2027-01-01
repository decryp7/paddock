// ci-runs-reader: names the tests that have failed for good in a job that still runs; it gives no pass/fail verdict
//! What a job that still runs has shown so far (roadmap 2002, second part).
//!
//! A job goes on with its other tests after one has failed both tries, up to 1 min 41 s in run 15152. Whoever waits is told at once, in one line,
//! and can begin with the repair. It decides nothing: half a log can't show that the machine was sound, so the ended job says what it is.

use super::client::{Client, TimedJob};
use crate::nextest_log::failed_for_good;
use std::collections::{BTreeMap, BTreeSet};

/// So many of the last bytes are asked for once more. They show whether the answer goes on where the last one ended.
const AGAIN: usize = 64;

/// How far the log of one job was read.
#[derive(Debug, Default)]
struct Log {
    /// How many bytes of it are read.
    read: u64,
    /// The last of them, at most [`AGAIN`].
    end: Vec<u8>,
    /// The line that had no end yet.
    line: Vec<u8>,
    /// The tests that were named.
    named: BTreeSet<String>,
}

impl Log {
    /// Where the next question begins.
    fn from(&self) -> u64 {
        self.read - self.end.len() as u64
    }

    /// Takes the answer to a question that began at [`Log::from`]: the rest of the log, or all of it from a server that gives no part. Gives the
    /// tests that have failed for good and were not named before.
    fn take(&mut self, answer: &[u8]) -> Vec<String> {
        // conformance: dropped-error — a log longer than the memory has no such place, and then it is read from its beginning
        let whole = usize::try_from(self.from()).ok().and_then(|from| answer.get(from..));
        let goes_on = |text: &&[u8]| text.starts_with(&self.end);
        let fresh = match whole.filter(goes_on).filter(|_| self.from() > 0).or(Some(answer).filter(goes_on)) {
            Some(text) => &text[self.end.len()..],
            // Another log than before: from its beginning. What was named stays named.
            None => {
                *self = Log {
                    named: std::mem::take(&mut self.named),
                    ..Log::default()
                };
                answer
            }
        };
        self.read += fresh.len() as u64;
        self.end.extend_from_slice(fresh);
        self.end.drain(..self.end.len().saturating_sub(AGAIN));
        self.line.extend_from_slice(fresh);
        let lines = self.line.iter().rposition(|b| *b == b'\n').map_or(0, |at| at + 1);
        let text: Vec<u8> = self.line.drain(..lines).collect();
        String::from_utf8_lossy(&text)
            .lines()
            .filter_map(|line| failed_for_good(&crate::log_text::plain(line)))
            .filter(|test| self.named.insert(test.clone()) || true)
            .collect()
    }
}

/// Reads the logs of the jobs that run, each time only what is new.
#[derive(Debug, Default)]
pub struct SoFar(BTreeMap<u64, Log>);

impl SoFar {
    /// One line for each of `jobs` that still runs and has shown a new test that failed for good. A log that can't be read is asked for again at
    /// the next look: nothing depends on it.
    pub fn look(&mut self, client: &mut Client<'_>, jobs: &[TimedJob]) -> Vec<String> {
        let runs = |j: &&TimedJob| j.status == "in_progress";
        self.0.retain(|id, _| jobs.iter().filter(runs).any(|j| j.id == *id));
        let mut notes = Vec::new();
        for job in jobs.iter().filter(runs) {
            let log = self.0.entry(job.id).or_default();
            // per-item: the server has no list of logs, and only what is new of each is sent
            // conformance: dropped-error — nothing depends on this log yet, and the next look asks for it again
            let Ok(Some(answer)) = client.log_from(job.id, log.from()) else {
                continue;
            };
            let tests = log.take(&answer);
            if !tests.is_empty() {
                notes.push(format!(
                    "job {:?} still runs, and these tests in it have failed for good: {}",
                    job.name,
                    tests.join(", ")
                ));
            }
        }
        notes
    }
}

#[cfg(test)]
#[path = "so_far/tests.rs"]
mod tests;

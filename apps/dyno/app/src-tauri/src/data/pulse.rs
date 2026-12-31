//! Decides when what the agent sends counts as old. The age of the last message counts, not whether the connection is open.

use crate::dto::{AgentState, AgentStatus};
use crate::health::agent_problem;
use dyno_core::disk::volume::{freshness_of, Freshness};
use dyno_core::time::Timestamp;
use std::time::{Duration, Instant};

const NOTHING_YET: &str = "The Dyno agent is connected, but nothing has come from it yet.";
const NOTHING_NEW: &str = "The Dyno agent is connected, but it sends nothing new.";

/// What is known of the agent, and since when nothing came. It gets the time as an argument and tells each trouble once.
#[derive(Debug)]
pub(crate) struct Pulse {
    /// When the last message came, or when the waiting for one began.
    since: Instant,
    /// How often a message is meant to come. The agent says so with each one, because it slows down on battery and under load.
    interval: Duration,
    /// Whether a message came on this connection.
    heard: bool,
    /// The moment of the newest reading. It is only compared for being the same: a clock can be set back.
    newest: Option<Timestamp>,
    /// The pages show the newest reading and no trouble.
    current: bool,
    status: Option<AgentStatus>,
    /// What the pages were told last, until something comes.
    told: Option<String>,
    /// The person asked for a new connection. What belongs to making it is no news.
    trying: bool,
    /// The agent ran once.
    ran: bool,
}

impl Pulse {
    pub(crate) fn new(now: Instant, interval: Duration) -> Self {
        Self {
            since: now,
            interval,
            heard: false,
            newest: None,
            current: false,
            status: None,
            told: None,
            trying: false,
            ran: false,
        }
    }

    /// Why nothing current is there, as the pages were told. `None`: something is there or on its way.
    pub(crate) fn trouble(&self) -> Option<&str> {
        self.told.as_deref()
    }

    /// Why nobody answers now, whether or not somebody watches the readings. `None`: the agent runs, or starts for the first time.
    pub(crate) fn away(&self) -> Option<String> {
        let away = match self.status.as_ref()?.state {
            AgentState::Running => false,
            AgentState::Starting => self.ran,
            AgentState::Restarting | AgentState::Failed => true,
        };
        (away || self.is_down()).then(|| self.why())
    }

    /// A page begins to watch, and none did before: the agent sent nothing until now, and that is no silence.
    pub(crate) fn begins(&mut self, now: Instant, interval: Duration) {
        self.waits(now);
        self.interval = self.interval.max(interval);
        if !self.is_down() {
            self.told = None;
        }
    }

    /// The reading of the moment `at` came. `false`: it is the one from before the trouble, and nothing new. The agent sends its newest
    /// reading again on each new connection and whenever a page asks for more detail.
    pub(crate) fn came(&mut self, at: Timestamp, now: Instant, interval: Duration) -> bool {
        if self.newest.replace(at) == Some(at) {
            return self.current;
        }
        (self.since, self.interval, self.heard) = (now, interval, true);
        (self.told, self.trying, self.current) = (None, false, true);
        true
    }

    /// The person wants another try.
    pub(crate) fn tries_again(&mut self, now: Instant) {
        self.waits(now);
        (self.told, self.trying, self.current) = (None, true, false);
    }

    /// How the agent stands now. `Some`: the pages have to be told this trouble.
    pub(crate) fn stands(&mut self, status: AgentStatus, now: Instant) -> Option<&str> {
        let (before, after) = (self.status.replace(status), self.status.as_ref()?);
        if before.as_ref() == Some(after) {
            return None;
        }
        match after.state {
            AgentState::Running => {
                (self.heard, self.told, self.ran) = (false, None, true);
                self.waits(now);
                None
            }
            AgentState::Starting => None,
            // The link says so also when it only makes the connection that the person asked for.
            AgentState::Restarting if self.trying => None,
            AgentState::Restarting | AgentState::Failed => self.tell(),
        }
    }

    /// Looks at the time. `Some`: too much of it has passed, and the pages have to be told why, once.
    pub(crate) fn looks(&mut self, now: Instant) -> Option<&str> {
        let age = now.saturating_duration_since(self.since);
        if self.told.is_some() || freshness_of(age, self.interval) != Freshness::Stale {
            return None;
        }
        self.tell()
    }

    fn waits(&mut self, now: Instant) {
        self.since = now;
    }

    fn is_down(&self) -> bool {
        self.status.as_ref().is_some_and(|s| agent_problem(s).is_some())
    }

    fn tell(&mut self) -> Option<&str> {
        (self.trying, self.current) = (false, false);
        self.told = Some(self.why());
        self.told.as_deref()
    }

    fn why(&self) -> String {
        let silent = || if self.heard { NOTHING_NEW } else { NOTHING_YET }.to_string();
        let Some(status) = &self.status else { return silent() };
        match (agent_problem(status), status.state) {
            (Some(cause), _) => match cause.hint {
                Some(hint) => format!("{} {hint}", cause.message),
                None => cause.message,
            },
            (None, AgentState::Running) => silent(),
            (None, _) => match &status.message {
                Some(message) => message.clone(),
                None => "The Dyno agent is still starting.".into(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EACH: Duration = Duration::from_millis(1000);

    fn status(state: AgentState) -> AgentStatus {
        AgentStatus::new(state, None)
    }

    fn told(what: Option<&str>) -> Option<String> {
        what.map(str::to_string)
    }

    #[test]
    fn a_silence_is_told_once_after_five_intervals_and_ends_with_a_message() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut pulse = Pulse::new(start, EACH);
        pulse.stands(status(AgentState::Running), start);
        assert_eq!(pulse.looks(at(5_000)), None);
        assert_eq!(told(pulse.looks(at(5_001))).as_deref(), Some(NOTHING_YET));
        assert_eq!(pulse.looks(at(6_000)), None, "not again each second");
        pulse.came(Timestamp(1), at(7_000), EACH);
        assert_eq!(pulse.trouble(), None);
        assert_eq!(pulse.looks(at(12_000)), None);
        assert_eq!(told(pulse.looks(at(12_001))).as_deref(), Some(NOTHING_NEW));
        assert_eq!(pulse.trouble(), Some(NOTHING_NEW), "a page that opens now is told at once");
    }

    #[test]
    fn a_slower_agent_is_not_taken_for_a_silent_one() {
        let start = Instant::now();
        let mut pulse = Pulse::new(start, EACH);
        pulse.came(Timestamp(1), start, EACH * 10);
        assert_eq!(pulse.looks(start + EACH * 50), None);
        assert!(pulse.looks(start + EACH * 51).is_some());
    }

    #[test]
    fn a_page_that_opens_later_begins_a_time_of_its_own() {
        let start = Instant::now();
        let mut pulse = Pulse::new(start, EACH);
        pulse.stands(status(AgentState::Running), start);
        pulse.came(Timestamp(1), start, EACH);
        assert!(pulse.looks(start + EACH * 9).is_some());
        // Nobody watched for an hour, and the agent sent nothing, as it should.
        let hour = start + Duration::from_secs(3_600);
        pulse.begins(hour, EACH * 2);
        assert_eq!(pulse.trouble(), None);
        assert_eq!(pulse.looks(hour + EACH * 10), None, "the interval of the settings");
        assert!(pulse.looks(hour + EACH * 11).is_some());
    }

    #[test]
    fn an_agent_that_is_down_is_told_at_once_and_again_only_when_it_changes() {
        let start = Instant::now();
        let mut pulse = Pulse::new(start, EACH);
        assert_eq!(pulse.stands(status(AgentState::Starting), start), None, "it is on its way");
        let lost = told(pulse.stands(status(AgentState::Restarting), start)).unwrap();
        assert!(lost.contains("lost the connection"), "{lost}");
        assert_eq!(pulse.stands(status(AgentState::Restarting), start), None);
        let failed = told(pulse.stands(status(AgentState::Failed), start)).unwrap();
        assert!(failed.contains("not running"), "{failed}");
        pulse.begins(start, EACH);
        assert_eq!(pulse.trouble(), Some(&*failed), "for a page that opens now too");
        assert_eq!(pulse.stands(status(AgentState::Running), start), None);
        assert_eq!(pulse.trouble(), None);
    }

    #[test]
    fn another_try_is_quiet_until_something_comes_or_its_time_is_over() {
        let start = Instant::now();
        let mut pulse = Pulse::new(start, EACH);
        pulse.stands(status(AgentState::Running), start);
        assert!(pulse.looks(start + EACH * 6).is_some());
        let then = start + EACH * 7;
        pulse.tries_again(then);
        // The old connection is closed for it.
        assert_eq!(pulse.stands(status(AgentState::Restarting), then), None);
        assert_eq!(pulse.looks(then + EACH * 5), None);
        let why = told(pulse.looks(then + EACH * 6)).unwrap();
        assert!(why.contains("lost the connection"), "{why}");
        // One that can't be made at all is told at once.
        pulse.tries_again(then);
        assert!(pulse.stands(status(AgentState::Failed), then).is_some());
    }

    #[test]
    fn a_long_start_says_what_it_waits_for() {
        let start = Instant::now();
        let mut pulse = Pulse::new(start, EACH);
        pulse.stands(
            AgentStatus::new(AgentState::Starting, Some("Waiting for the service.".into())),
            start,
        );
        assert_eq!(told(pulse.looks(start + EACH * 6)).as_deref(), Some("Waiting for the service."));
    }
}

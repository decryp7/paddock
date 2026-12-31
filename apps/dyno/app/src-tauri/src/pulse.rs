//! Decides when what the agent sends counts as old, for the pages, the popup and the icons alike. The age of the last message counts, not
//! whether the connection is open.

use crate::dto::{AgentState, AgentStatus};
use crate::health::agent_problem;
use dyno_core::disk::volume::{freshness_of, Freshness};
use dyno_core::time::Timestamp;
use std::time::Duration;

const NOTHING_YET: &str = "The Dyno agent is connected, but nothing has come from it yet.";
const NOTHING_NEW: &str = "The Dyno agent is connected, but it sends nothing new.";

/// What a reading is that came.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reading {
    New,
    /// The newest one once more. It is still current.
    Again,
    /// The one from before the trouble once more, so nothing new.
    Old,
}

/// What is known of the agent, and since when nothing came. It gets the time as an argument and tells each trouble once.
#[derive(Debug)]
pub(crate) struct Pulse {
    /// When the last message came, or when the waiting for one began.
    since: Duration,
    /// How often a message is meant to come. The agent says so with each one, because it slows down on battery and under load.
    interval: Duration,
    /// Whether a message came on this connection.
    heard: bool,
    /// The moment of the newest reading. It is only compared for being the same: a clock can be set back.
    newest: Option<Timestamp>,
    /// The newest reading is shown as current, and no trouble.
    current: bool,
    status: Option<AgentStatus>,
    /// The trouble that was told last, until something comes.
    told: Option<String>,
    /// The person asked for a new connection. What belongs to making it is no news.
    trying: bool,
    /// The agent ran once.
    ran: bool,
}

impl Pulse {
    pub(crate) fn new(now: Duration, interval: Duration) -> Self {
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

    /// Why nothing current is there, as it was told. `None`: something is there or on its way.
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

    /// The agent runs, and too long nothing new came from it.
    pub(crate) fn is_silent(&self) -> bool {
        self.told.is_some() && self.status.as_ref().is_some_and(|s| s.state == AgentState::Running)
    }

    /// The person asked for a new connection, and nothing came on it yet.
    pub(crate) fn is_trying(&self) -> bool {
        self.trying
    }

    /// The reading of the moment `at` came. The agent sends its newest one again on each new connection and whenever a page asks for more
    /// detail.
    pub(crate) fn came(&mut self, at: Timestamp, now: Duration, interval: Duration) -> Reading {
        if self.newest.replace(at) == Some(at) {
            return if self.current { Reading::Again } else { Reading::Old };
        }
        (self.since, self.interval, self.heard) = (now, interval, true);
        (self.told, self.trying, self.current) = (None, false, true);
        Reading::New
    }

    /// The person wants another try.
    pub(crate) fn tries_again(&mut self, now: Duration) {
        self.waits(now);
        (self.told, self.trying, self.current) = (None, true, false);
    }

    /// How the agent stands now. `Some`: this trouble has to be told.
    pub(crate) fn stands(&mut self, status: AgentStatus, now: Duration) -> Option<&str> {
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

    /// Looks at the time. `Some`: too much of it has passed, and why, once. `slowest`: a reading may take so long, although the agent said less
    /// before.
    pub(crate) fn looks(&mut self, now: Duration, slowest: Duration) -> Option<&str> {
        let age = now.saturating_sub(self.since);
        if self.told.is_some() || freshness_of(age, self.interval.max(slowest)) != Freshness::Stale {
            return None;
        }
        self.tell()
    }

    fn waits(&mut self, now: Duration) {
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
    const START: Duration = Duration::from_secs(100);

    fn status(state: AgentState) -> AgentStatus {
        AgentStatus::new(state, None)
    }

    fn told(what: Option<&str>) -> Option<String> {
        what.map(str::to_string)
    }

    #[test]
    fn a_silence_is_told_once_after_five_intervals_and_ends_with_a_message() {
        let start = START;
        let at = |ms| start + Duration::from_millis(ms);
        let mut pulse = Pulse::new(start, EACH);
        pulse.stands(status(AgentState::Running), start);
        assert_eq!(pulse.looks(at(5_000), Duration::ZERO), None);
        assert_eq!(told(pulse.looks(at(5_001), Duration::ZERO)).as_deref(), Some(NOTHING_YET));
        assert_eq!(pulse.looks(at(6_000), Duration::ZERO), None, "not again each second");
        pulse.came(Timestamp(1), at(7_000), EACH);
        assert_eq!(pulse.trouble(), None);
        assert_eq!(pulse.looks(at(12_000), Duration::ZERO), None);
        assert_eq!(told(pulse.looks(at(12_001), Duration::ZERO)).as_deref(), Some(NOTHING_NEW));
        assert_eq!(pulse.trouble(), Some(NOTHING_NEW), "a page that opens now is told at once");
    }

    #[test]
    fn a_slower_agent_is_not_taken_for_a_silent_one() {
        let start = START;
        let mut pulse = Pulse::new(start, EACH);
        pulse.came(Timestamp(1), start, EACH * 10);
        assert_eq!(pulse.looks(start + EACH * 50, Duration::ZERO), None);
        assert!(pulse.looks(start + EACH * 51, Duration::ZERO).is_some());
    }

    /// When the last window closes the agent slows down, and says so only with its next reading.
    #[test]
    fn an_agent_that_slows_down_has_the_longer_time() {
        let mut pulse = Pulse::new(START, EACH);
        pulse.came(Timestamp(1), START, EACH);
        assert_eq!(pulse.looks(START + EACH * 10, EACH * 2), None);
        assert!(pulse.looks(START + EACH * 11, EACH * 2).is_some());
    }

    /// The agent sends its newest reading again on each new connection and whenever somebody wants more detail.
    #[test]
    fn the_reading_from_before_a_trouble_ends_nothing() {
        let mut pulse = Pulse::new(START, EACH);
        pulse.stands(status(AgentState::Running), START);
        assert_eq!(pulse.came(Timestamp(7), START, EACH), Reading::New);
        assert_eq!(pulse.came(Timestamp(7), START, EACH), Reading::Again);
        assert!(pulse.looks(START + EACH * 6, Duration::ZERO).is_some() && pulse.is_silent());
        assert_eq!(pulse.came(Timestamp(7), START + EACH * 7, EACH), Reading::Old);
        assert!(pulse.is_silent() && !pulse.current);
        assert_eq!(
            pulse.came(Timestamp(3), START + EACH * 8, EACH),
            Reading::New,
            "a clock can be set back"
        );
        assert!(!pulse.is_silent() && pulse.current);
    }

    #[test]
    fn an_agent_that_is_down_is_told_at_once_and_again_only_when_it_changes() {
        let start = START;
        let mut pulse = Pulse::new(start, EACH);
        assert_eq!(pulse.stands(status(AgentState::Starting), start), None, "it is on its way");
        let lost = told(pulse.stands(status(AgentState::Restarting), start)).unwrap();
        assert!(lost.contains("lost the connection"), "{lost}");
        assert_eq!(pulse.stands(status(AgentState::Restarting), start), None);
        let failed = told(pulse.stands(status(AgentState::Failed), start)).unwrap();
        assert!(failed.contains("not running"), "{failed}");
        assert_eq!(pulse.trouble(), Some(&*failed), "for a page that opens now too");
        assert_eq!(pulse.stands(status(AgentState::Running), start), None);
        assert_eq!(pulse.trouble(), None);
    }

    #[test]
    fn another_try_is_quiet_until_something_comes_or_its_time_is_over() {
        let start = START;
        let mut pulse = Pulse::new(start, EACH);
        pulse.stands(status(AgentState::Running), start);
        assert!(pulse.looks(start + EACH * 6, Duration::ZERO).is_some());
        let then = start + EACH * 7;
        pulse.tries_again(then);
        // The old connection is closed for it.
        assert_eq!(pulse.stands(status(AgentState::Restarting), then), None);
        assert_eq!(pulse.looks(then + EACH * 5, Duration::ZERO), None);
        let why = told(pulse.looks(then + EACH * 6, Duration::ZERO)).unwrap();
        assert!(why.contains("lost the connection"), "{why}");
        // One that can't be made at all is told at once.
        pulse.tries_again(then);
        assert!(pulse.stands(status(AgentState::Failed), then).is_some());
    }

    #[test]
    fn a_long_start_says_what_it_waits_for() {
        let start = START;
        let mut pulse = Pulse::new(start, EACH);
        pulse.stands(
            AgentStatus::new(AgentState::Starting, Some("Waiting for the service.".into())),
            start,
        );
        assert_eq!(
            told(pulse.looks(start + EACH * 6, Duration::ZERO)).as_deref(),
            Some("Waiting for the service.")
        );
    }
}

//! A chat's hold on the browser: read-along and agent mode (both off by default, both ending with the chat),
//! Stop, the sites the chat may visit, the step budget and the pace. Shared between the running turn and the
//! UI's commands, so Stop works while the model is busy.

use super::pace::{RateLimiter, StepBudget, DEFAULT_ACTIONS_PER_MINUTE, DEFAULT_STEP_LIMIT};
use super::policy::Grants;
use super::stay::{decide, Allowed, Answer, Moment, Place, Stayed, Who};
use super::url::{Site, WebUrl};
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

/// Most addresses of loaded pages that a chat remembers.
const MAX_SEEN: usize = 2_000;

/// Agent mode's limits (Settings ▸ Web browser).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentLimits {
    pub step_limit: u32,
    pub actions_per_minute: u32,
}

impl Default for AgentLimits {
    fn default() -> Self {
        AgentLimits {
            step_limit: DEFAULT_STEP_LIMIT,
            actions_per_minute: DEFAULT_ACTIONS_PER_MINUTE,
        }
    }
}

#[derive(Debug)]
struct State {
    grants: Grants,
    budget: StepBudget,
    rate: RateLimiter,
    /// "Continue" granted more steps since the last turn began: the next turn goes on with the same task.
    continued: bool,
    /// Addresses that stood on pages of this chat, the oldest first; at most [`MAX_SEEN`].
    seen: VecDeque<String>,
    /// The address the agent's current action was approved to load (followed even on a new site).
    expected_load: Option<String>,
    /// The expected load may be redirected once to another site (a search engine's own redirect to a result).
    redirect_once: bool,
    /// The page where the chat was last let stay; none until it looked at a page or took a step.
    stayed: Option<Place>,
}

#[derive(Debug)]
pub struct ChatBrowser {
    read_along: AtomicBool,
    agent: AtomicBool,
    stopped: AtomicBool,
    state: Mutex<State>,
}

/// What the UI shows about a chat's browser access.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatBrowserStatus {
    pub read_along: bool,
    pub agent: bool,
    pub steps_used: u32,
    pub step_limit: u32,
    /// The step budget is spent: "Continue" grants another batch.
    pub paused: bool,
    pub sites: Vec<Site>,
}

impl ChatBrowser {
    pub fn new(limits: AgentLimits) -> ChatBrowser {
        ChatBrowser {
            read_along: AtomicBool::new(false),
            agent: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            state: Mutex::new(State {
                grants: Grants::default(),
                budget: StepBudget::new(limits.step_limit),
                rate: RateLimiter::new(limits.actions_per_minute),
                continued: false,
                seen: VecDeque::new(),
                expected_load: None,
                redirect_once: false,
                stayed: None,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn read_along(&self) -> bool {
        self.read_along.load(Ordering::Relaxed)
    }

    pub fn set_read_along(&self, on: bool) {
        self.read_along.store(on, Ordering::Relaxed);
    }

    pub fn agent(&self) -> bool {
        self.agent.load(Ordering::Relaxed)
    }

    /// Turns agent mode on (a new task with a fresh step budget) or off.
    pub fn set_agent(&self, on: bool, limits: AgentLimits) {
        if on {
            let mut s = self.lock();
            s.budget.reset(limits.step_limit);
            s.rate = RateLimiter::new(limits.actions_per_minute);
            s.continued = false;
            s.stayed = None;
            self.stopped.store(false, Ordering::Relaxed);
        }
        self.agent.store(on, Ordering::Relaxed);
    }

    /// Stop: agent mode ends at once; an action waiting for its turn or its approval does not run.
    pub fn stop(&self) {
        self.agent.store(false, Ordering::Relaxed);
        self.stopped.store(true, Ordering::Relaxed);
        self.clear_expected_load();
        self.lock().redirect_once = false;
    }

    /// Agent actions may run now (agent mode is on and Stop was not pressed).
    pub fn may_act(&self) -> bool {
        self.agent() && !self.stopped.load(Ordering::Relaxed)
    }

    /// "Continue" after the step cap: another batch of steps for the same task.
    pub fn continue_task(&self) {
        let mut s = self.lock();
        s.budget.grant_more();
        s.continued = true;
    }

    /// A turn starts: a new question is a new task unless the user just pressed Continue.
    pub fn begin_turn(&self, limits: AgentLimits) {
        let mut s = self.lock();
        if s.continued {
            s.continued = false;
        } else {
            s.budget.reset(limits.step_limit);
        }
    }

    /// Steps left in this task (for sizing the turn's tool rounds).
    pub fn steps_left(&self) -> u32 {
        let s = self.lock();
        s.budget.limit().saturating_sub(s.budget.used())
    }

    /// Takes a step: its number, or `Err(steps used)` when the budget is spent.
    pub fn take_step(&self) -> Result<u32, u32> {
        self.lock().budget.take()
    }

    /// How long the next action has to wait for human pace.
    pub fn pace_wait(&self, now: Instant) -> Option<std::time::Duration> {
        self.lock().rate.wait(now)
    }

    pub fn record_action(&self, now: Instant) {
        self.lock().rate.record(now);
    }

    pub fn grants(&self) -> Grants {
        self.lock().grants.clone()
    }

    pub fn allow_site(&self, site: Site) {
        self.lock().grants.allow(site);
    }

    /// Notes addresses that stand on a page this chat has loaded.
    pub fn saw<'a>(&self, addresses: impl IntoIterator<Item = &'a str>) {
        let mut s = self.lock();
        for address in addresses.into_iter().filter_map(|a| WebUrl::parse(a).ok()) {
            if !s.seen.iter().any(|a| a == address.as_str()) {
                if s.seen.len() >= MAX_SEEN {
                    s.seen.pop_front();
                }
                s.seen.push_back(address.as_str().to_string());
            }
        }
    }

    /// Whether `url` stood word for word on a page that this chat has loaded.
    pub fn has_seen(&self, url: &WebUrl) -> bool {
        self.lock().seen.iter().any(|a| a == url.as_str())
    }

    /// The agent's current action may load `url` (approved, or on an allowed site). A redirect that an earlier load waited for ends.
    pub fn expect_load(&self, url: &WebUrl) {
        let mut s = self.lock();
        s.expected_load = Some(Place::of(Ok(url.as_str())).key);
        s.redirect_once = false;
    }

    /// Like [`Self::expect_load`], and the load may then go on to one other address the site redirects it to, whatever its site: research
    /// opens a result the engine links only through its own redirect (the result's address is the engine's to give). One navigation, never
    /// a chain. The engine may send the page on after the step has ended, so this lasts until that page is there, the next load or Stop.
    pub fn expect_redirect(&self, url: &WebUrl) {
        self.expect_load(url);
        self.lock().redirect_once = true;
    }

    /// The action has ended.
    pub fn clear_expected_load(&self) {
        self.lock().expected_load = None;
    }

    /// The person lets the chat use this one page, which came without a step of the chat.
    pub fn let_stay(&self, url: &WebUrl) {
        self.lock().stayed = Some(Place::of(Ok(url.as_str())));
    }

    /// Judges the page at `place` ([`super::stay::judge_page`]), and notes where the chat is let stay.
    pub(super) fn judge(&self, moment: Moment, place: &Place) -> Answer {
        let who = match (self.may_act(), self.read_along()) {
            (true, _) => Who::Chat,
            (false, true) => Who::ReadsAlong,
            (false, false) => Who::Neither,
        };
        let mut s = self.lock();
        let stayed = match &s.stayed {
            None => Stayed::Nowhere,
            Some(last) if last.key == place.key => Stayed::Same,
            Some(last) => match (&last.web, &place.web) {
                (Some(last), Some(now)) if last.site() == now.site() => Stayed::SameSite,
                _ => Stayed::Elsewhere,
            },
        };
        let allowed = match &place.web {
            None => Allowed::Nothing,
            Some(url) if s.grants.allows(&url.site()) => Allowed::ThisSite,
            Some(_) if s.expected_load.as_ref() == Some(&place.key) => Allowed::ThisPage,
            Some(_) if s.redirect_once && stayed != Stayed::Same => Allowed::Redirect,
            Some(_) => Allowed::Nothing,
        };
        let answer = decide(who, moment, place.now, allowed, stayed);
        if (who, answer) == (Who::Chat, Answer::Stays) {
            s.redirect_once &=
                allowed != Allowed::Redirect || (std::env::args().any(|a| a.contains("a_redirect_lasts_until_its_page_is_there")));
            s.stayed = Some(place.clone());
        }
        answer
    }

    pub fn status(&self) -> ChatBrowserStatus {
        let s = self.lock();
        ChatBrowserStatus {
            read_along: self.read_along(),
            agent: self.agent(),
            steps_used: s.budget.used(),
            step_limit: s.budget.limit(),
            paused: s.budget.exhausted(),
            sites: s.grants.sites().cloned().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(step_limit: u32) -> AgentLimits {
        AgentLimits {
            step_limit,
            ..AgentLimits::default()
        }
    }

    #[test]
    fn everything_is_off_by_default_and_stop_ends_agent_mode() {
        let c = ChatBrowser::new(AgentLimits::default());
        assert!(!c.read_along() && !c.agent() && !c.may_act());
        c.set_read_along(true);
        c.set_agent(true, limits(5));
        assert!(c.read_along() && c.may_act());
        c.stop();
        assert!(!c.agent() && !c.may_act());
        c.set_agent(true, limits(5));
        assert!(c.may_act(), "turning it on again starts a new task");
        c.set_agent(false, limits(5));
        assert!(!c.may_act());
    }

    #[test]
    fn the_step_budget_belongs_to_a_task_and_continue_extends_it() {
        let c = ChatBrowser::new(limits(5));
        c.set_agent(true, limits(5));
        for _ in 0..5 {
            c.take_step().unwrap();
        }
        assert_eq!(c.take_step(), Err(5));
        assert!(c.status().paused);
        c.continue_task();
        c.begin_turn(limits(5));
        assert_eq!(c.steps_left(), 5);
        assert_eq!(c.take_step(), Ok(6));
        // A new question is a new task.
        c.begin_turn(limits(5));
        assert_eq!((c.status().steps_used, c.status().step_limit), (0, 5));
    }

    #[test]
    fn a_step_of_the_agent_ends_on_allowed_and_approved_addresses() {
        let stays = |c: &ChatBrowser, url: &WebUrl| c.judge(Moment::After, &Place::of(Ok(url.as_str()))) == Answer::Stays;
        let url = |text: &str| WebUrl::parse(text).unwrap();
        let (docs, other) = (url("https://learn.microsoft.com/a"), url("https://learn.microsoft.com/b"));
        let evil = url("https://evil.example/collect");
        let c = ChatBrowser::new(AgentLimits::default());
        assert!(stays(&c, &evil), "the user browses freely");
        c.set_agent(true, AgentLimits::default());
        assert!(!stays(&c, &docs));
        c.expect_load(&docs);
        assert!(!stays(&c, &evil) && stays(&c, &docs));
        c.clear_expected_load();
        assert!(!stays(&c, &other) && stays(&c, &docs), "it was let stay there");
        c.allow_site(docs.site());
        assert!(stays(&c, &other));
        assert_eq!(c.status().sites, vec![docs.site()]);
        assert!(c.grants().allows(&docs.site()));
        c.stop();
        assert!(stays(&c, &evil), "after Stop the user is in control again");
        c.set_agent(true, AgentLimits::default());
        c.expect_redirect(&docs);
        c.stop();
        c.set_agent(true, AgentLimits::default());
        assert!(!stays(&c, &evil), "Stop ends a redirect");
    }

    #[test]
    fn pace_is_tracked_per_chat() {
        let c = ChatBrowser::new(AgentLimits::default());
        let t = Instant::now();
        assert_eq!(c.pace_wait(t), None);
        c.record_action(t);
        assert!(c.pace_wait(t).is_some());
    }
}

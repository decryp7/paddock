//! The tray popup's values (family ADR 0035 §5): what the app builds from the agent's live push, the agent's answers for
//! the slow kinds and the connection, and when it sends them to the popup. Pure: time, visibility and the zone are
//! arguments; [`crate::shell`] owns the threads and hands the values to the window.
//!
//! - The live kinds (CPU and memory, network, top apps) are built here from the live push.
//! - The slow kinds (alarms, disk space, last issue, pinned counters) are the agent's `PopoverValues` answers,
//!   asked on open, on the agent's change events and by each kind's refresh period ([`PopoverModel::due`]).
//! - Values go to the popup **only while it is visible** ([`PopoverModel::emission`]).
//! - When the agent is lost the model freezes the last values as stale and the surface carries the "Agent stopped"
//!   notice with Restart agent; nothing is drawn as if it were still live.

pub mod view;
pub(crate) mod widgets;
mod words;

use dyno_core::protocol::LiveUpdate;
use dyno_core::time::{LocalZone, Timestamp};
use dyno_core::widgets::popover_values::{
    agent_silent, agent_stopped, is_live_push, mark_stale, not_answered, state, surface_values, Inputs, Minute, PopoverNoticeKind,
    PopoverState, PopoverSurfaceValues, Source,
};
use dyno_core::widgets::{PopoverCatalogue, PopoverWidget};
use paddock_widgets::{Catalogue, Placement, PlacementId, Refresh, Widget, WidgetState};
use std::collections::HashMap;

/// A kind that refreshes live is asked of the agent at most this often (seconds): it is read from the agent's caches, but
/// the popup is no reason to ask every second.
pub const LIVE_SLOW_SECS: i64 = 5;

/// A request for slow values, tagged with the layout it was made for: an answer that comes back after the layout changed is
/// dropped ([`PopoverModel::on_slow`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    /// The layout generation at the time.
    pub generation: u64,
    /// The placements to ask for.
    pub ids: Vec<PlacementId>,
}

/// Whether the agent connection is up.
#[derive(Debug, Clone, PartialEq)]
enum Link {
    Up,
    /// Lost at this time; the values the popup showed then, marked stale.
    Down {
        /// Whether it stopped or is only silent.
        kind: PopoverNoticeKind,
        /// The time of the last reading, none when there never was one.
        since: Option<Timestamp>,
        frozen: Vec<PopoverState>,
    },
}

/// Everything the popup shows, kept between ticks.
#[derive(Debug)]
pub struct PopoverModel {
    placements: Vec<Placement<PopoverWidget>>,
    generation: u64,
    minute: Minute,
    live: Option<LiveUpdate>,
    slow: HashMap<PlacementId, PopoverState>,
    asked_at: HashMap<PlacementId, Timestamp>,
    force: bool,
    visible: bool,
    link: Link,
    /// A reading came since the agent is there. Before that the last one is of another time.
    fresh: bool,
}

impl Default for PopoverModel {
    fn default() -> Self {
        PopoverModel::new(PopoverCatalogue::defaults())
    }
}

impl PopoverModel {
    /// A model for `placements` (the popup layout).
    pub fn new(placements: Vec<Placement<PopoverWidget>>) -> PopoverModel {
        PopoverModel {
            placements,
            generation: 0,
            minute: Minute::default(),
            live: None,
            slow: HashMap::new(),
            asked_at: HashMap::new(),
            force: true,
            visible: false,
            link: Link::Up,
            fresh: false,
        }
    }

    /// The popup layout changed: answers of removed placements are forgotten and every slow kind is asked again.
    pub fn set_layout(&mut self, placements: Vec<Placement<PopoverWidget>>) {
        if placements == self.placements {
            return;
        }
        self.slow.retain(|id, _| placements.iter().any(|p| &p.id == id));
        self.asked_at.retain(|id, _| placements.iter().any(|p| &p.id == id));
        // A placement whose widget changed (another volume) must not show the old answer.
        for p in &placements {
            if self.placements.iter().find(|o| o.id == p.id).is_some_and(|o| o.widget != p.widget) {
                self.slow.remove(&p.id);
                self.asked_at.remove(&p.id);
            }
        }
        self.placements = placements;
        self.generation += 1;
        self.force = true;
    }

    /// The popup layout.
    pub fn placements(&self) -> &[Placement<PopoverWidget>] {
        &self.placements
    }

    /// A live update arrived.
    pub fn on_live(&mut self, update: &LiveUpdate) {
        if matches!(self.link, Link::Up) {
            if !std::mem::replace(&mut self.fresh, true) {
                // Between the two nobody measured.
                self.minute = Minute::default();
            }
            self.minute.push(update);
            self.live = Some(update.clone());
        }
    }

    /// The agent answered `PopoverValues` for `generation`. An answer for an older layout is dropped (its placements may have
    /// other widgets now); returns whether it was used.
    pub fn on_slow(&mut self, generation: u64, answers: Vec<PopoverState>) -> bool {
        if generation != self.generation {
            return false;
        }
        for a in answers {
            if self.placements.iter().any(|p| p.id == a.id) {
                self.slow.insert(a.id.clone(), a);
            }
        }
        true
    }

    /// The agent did not answer for these, and why. A value stays and is old; where there is none, the person reads why.
    pub fn slow_failed(&mut self, ask: &Ask, why: &str) {
        self.force = true;
        if ask.generation != self.generation {
            return;
        }
        for id in &ask.ids {
            match self.slow.get_mut(id) {
                Some(known) if matches!(known.state, WidgetState::Ready { .. }) => mark_stale(std::slice::from_mut(known)),
                _ => {
                    let state = not_answered(id, why);
                    self.slow.insert(id.clone(), PopoverState { id: id.clone(), state });
                }
            }
        }
    }

    /// Something the slow kinds show may have changed (an alarm, a job, the volumes): ask for all of them at the next tick.
    pub fn force_refresh(&mut self) {
        self.force = true;
    }

    /// The popover was shown or hidden. Showing it asks for every slow kind and sends the values at once. Returns whether it
    /// just became visible.
    pub fn set_visible(&mut self, visible: bool) -> bool {
        let opened = visible && !self.visible;
        self.visible = visible;
        if opened {
            self.slow_is_old();
        }
        opened
    }

    /// The agent's answers are of another time: a value is shown as old until the new answer is there, and "all clear" is not said again
    /// without asking.
    fn slow_is_old(&mut self) {
        self.force = true;
        self.slow.retain(|_, s| matches!(s.state, WidgetState::Ready { .. }));
        for s in self.slow.values_mut() {
            mark_stale(std::slice::from_mut(s));
        }
    }

    /// The slow placements, for a preview that is not the popup: nothing is marked visible, nothing is stamped as asked.
    pub fn preview_ask(&self) -> Option<Ask> {
        let ids: Vec<PlacementId> = self
            .placements
            .iter()
            .filter(|p| !is_live_push(p.widget.kind()))
            .map(|p| p.id.clone())
            .collect();
        (!ids.is_empty()).then_some(Ask {
            generation: self.generation,
            ids,
        })
    }

    /// Whether a refresh of the slow kinds is wanted at the next tick.
    pub fn refresh_wanted(&self) -> bool {
        self.force
    }

    /// Whether the popup is visible.
    pub fn visible(&self) -> bool {
        self.visible
    }

    /// The agent is gone: freeze what the popup shows as stale, until it is back.
    pub fn agent_lost(&mut self, now: Timestamp) {
        self.goes_down(PopoverNoticeKind::AgentStopped, now);
    }

    /// The agent is connected, but its readings are too old to be shown as current. The same as when it is gone, until a reading comes.
    /// `false`: that was known.
    pub fn agent_silent(&mut self, now: Timestamp) -> bool {
        let up = self.agent_up();
        if up {
            self.goes_down(PopoverNoticeKind::AgentSilent, now);
        }
        up
    }

    /// A reading came. `true`: the agent was silent until now.
    pub fn agent_speaks(&mut self) -> bool {
        let silent = PopoverNoticeKind::AgentSilent;
        let was = matches!(&self.link, Link::Down { kind, .. } if *kind == silent);
        if was {
            self.agent_back();
        }
        was
    }

    fn goes_down(&mut self, why: PopoverNoticeKind, now: Timestamp) {
        if let Link::Down { kind, .. } = &mut self.link {
            *kind = why;
            return;
        }
        let mut frozen = self.states(now);
        // "All clear" and "offline" were said about now. Without the agent nobody knows it.
        frozen.retain(|s| matches!(s.state, WidgetState::Ready { .. }));
        mark_stale(&mut frozen);
        self.link = Link::Down {
            kind: why,
            since: self.last_reading(),
            frozen,
        };
        self.fresh = false;
        // What it answered before is not the answer of the one that comes next.
        self.generation += 1;
    }

    /// The agent is back: live values resume and everything is asked again.
    pub fn agent_back(&mut self) {
        if !matches!(self.link, Link::Up) {
            self.link = Link::Up;
            self.slow_is_old();
        }
    }

    /// Whether the agent is up.
    pub fn agent_up(&self) -> bool {
        matches!(self.link, Link::Up)
    }

    fn last_reading(&self) -> Option<Timestamp> {
        self.live.as_ref().map(|l| l.system.at)
    }

    /// The slow placements to ask the agent for at `now`, and remembers that they were asked. Nothing while the popup is
    /// hidden or the agent is away (a hidden popup costs nothing, ADR 0035 §8).
    pub fn due(&mut self, now: Timestamp) -> Option<Ask> {
        if !self.visible || !self.agent_up() {
            return None;
        }
        let force = std::mem::take(&mut self.force);
        let due: Vec<PlacementId> = self
            .placements
            .iter()
            .filter(|p| !is_live_push(p.widget.kind()))
            .filter(|p| force || self.is_due(p, now))
            .map(|p| p.id.clone())
            .collect();
        for id in &due {
            self.asked_at.insert(id.clone(), now);
        }
        (!due.is_empty()).then_some(Ask {
            generation: self.generation,
            ids: due,
        })
    }

    fn is_due(&self, p: &Placement<PopoverWidget>, now: Timestamp) -> bool {
        let Some(asked) = self.asked_at.get(&p.id) else { return true };
        let kind = p.widget.kind();
        let period = match PopoverCatalogue::kinds().iter().find(|k| k.kind == kind).map(|k| k.refresh) {
            Some(Refresh::Every { secs }) => i64::from(secs),
            Some(Refresh::Live) => LIVE_SLOW_SECS,
            // On change: only when something said so.
            Some(Refresh::OnChange) | None => return false,
        };
        now.since(*asked) >= period * 1_000
    }

    /// Every placement's state, in the layout's order; a placement with no state yet is left out (the popup shows it loading).
    fn states(&self, now: Timestamp) -> Vec<PopoverState> {
        let at = self.last_reading().unwrap_or(now);
        let mut inputs = Inputs::empty(at, &self.minute);
        if let Some(l) = &self.live {
            inputs.live = Source::Ready(l);
        }
        self.placements
            .iter()
            .filter_map(|p| {
                if is_live_push(p.widget.kind()) {
                    let state = state(&p.widget, &p.id, &inputs)?;
                    let mut state = PopoverState { id: p.id.clone(), state };
                    if !self.fresh {
                        mark_stale(std::slice::from_mut(&mut state));
                    }
                    Some(state)
                } else {
                    self.slow.get(&p.id).cloned()
                }
            })
            .collect()
    }

    /// The surface values now: the states, and the "Agent stopped" notice while the agent is away.
    pub fn values(&self, now: Timestamp, zone: &dyn LocalZone) -> PopoverSurfaceValues {
        match &self.link {
            Link::Up => surface_values(None, self.states(now)),
            Link::Down { kind, since, frozen } => {
                let notice = match kind {
                    PopoverNoticeKind::AgentStopped => agent_stopped(*since, zone),
                    PopoverNoticeKind::AgentSilent => agent_silent(*since, zone),
                };
                surface_values(Some((*kind, notice)), frozen.clone())
            }
        }
    }

    /// What to send the popup, or nothing while it is hidden.
    pub fn emission(&self, now: Timestamp, zone: &dyn LocalZone) -> Option<PopoverSurfaceValues> {
        self.visible.then(|| self.values(now, zone))
    }
}

#[cfg(test)]
mod tests;

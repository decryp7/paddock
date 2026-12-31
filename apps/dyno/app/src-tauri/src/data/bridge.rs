//! From the threads of the link into the window. What waits here is limited, and nobody ever waits for the window.

use crate::front::{Front, Push};
use crate::link::{AgentLink, AgentRun};
use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use paddock_desktop::notices::NewNotice;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// So much waits in order.
pub(crate) const MOST: usize = 1_000;

/// What didn't fit while the window was busy. Whoever shows one of them reads it again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Missed {
    /// Alerts.
    pub alerts: usize,
    /// Rows of the activity log.
    pub activities: usize,
    /// Changes of alarms.
    pub alarms: usize,
    /// How jobs go.
    pub jobs: usize,
}

/// Something that was told, and which agent was there then.
pub(crate) type Told = (Push, Option<AgentRun>);

/// What waited for the window.
#[derive(Debug, Default)]
pub(crate) struct Waiting {
    /// Each of these is complete, so only the newest of its kind counts.
    pub newest: Vec<Told>,
    /// These are news: each one counts, in its order.
    pub in_order: VecDeque<Told>,
    pub notices: VecDeque<NewNotice>,
    pub missed: Missed,
    /// The window was told and hasn't looked yet.
    called: bool,
}

/// Shows a notification of the system: its title and its text.
pub type Toast = Box<dyn Fn(&str, &str) -> Result<(), String> + Send + Sync>;

/// The windows, as the shell sees them.
pub(crate) struct Bridge {
    waiting: Mutex<Waiting>,
    call: UnboundedSender<()>,
    /// How many pages watch the readings.
    pub watching: AtomicUsize,
    toast: Toast,
    /// Whose news it is. It isn't known before the link is there.
    agent: OnceLock<Arc<AgentLink>>,
}

impl Bridge {
    /// The bridge, and what calls the window when something waits. One call is out at a time.
    pub fn new(toast: Toast) -> (Arc<Self>, UnboundedReceiver<()>) {
        let (call, called) = unbounded();
        let bridge = Self {
            waiting: Mutex::default(),
            call,
            watching: AtomicUsize::new(0),
            toast,
            agent: OnceLock::new(),
        };
        (Arc::new(bridge), called)
    }

    /// From now on the news is that of the agent that `link` leads to.
    pub fn comes_from(&self, link: Arc<AgentLink>) {
        if self.agent.set(link).is_err() {
            log::error!("the windows were given a second link to the agent, and keep the first one");
        }
    }

    pub fn take(&self) -> Waiting {
        std::mem::take(&mut *self.lock())
    }

    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, add: impl FnOnce(&mut Waiting)) {
        let mut waiting = self.lock();
        add(&mut waiting);
        if !std::mem::replace(&mut waiting.called, true) {
            // Nobody listens only when the program ends.
            let _ = self.call.unbounded_send(());
        }
    }
}

/// Whether the newer one takes the place of the older one.
fn replaces(new: &Push, old: &Push) -> bool {
    match (new, old) {
        (Push::WidgetLayout(new), Push::WidgetLayout(old)) => new == old,
        (Push::Job(new), Push::Job(old)) => new.id == old.id,
        (Push::DiskScan(new), Push::DiskScan(old)) => new.scan == old.scan,
        _ => std::mem::discriminant(new) == std::mem::discriminant(old),
    }
}

impl Waiting {
    fn push(&mut self, push: Push, from: Option<AgentRun>) {
        let missed = match push {
            Push::Alert(_) => &mut self.missed.alerts,
            Push::Activity(_) => &mut self.missed.activities,
            Push::Alarm(_) => &mut self.missed.alarms,
            _ => return self.replace(push, from),
        };
        if self.in_order.len() < MOST {
            self.in_order.push_back((push, from));
        } else {
            *missed += 1;
        }
    }

    fn replace(&mut self, push: Push, from: Option<AgentRun>) {
        // It goes to the end: what the agent said last is also heard last.
        self.newest.retain(|(old, _)| !replaces(&push, old));
        if self.newest.len() < MOST {
            self.newest.push((push, from));
        } else {
            // Only jobs are more than a handful.
            self.missed.jobs += 1;
        }
    }
}

impl Front for Bridge {
    fn window_open(&self) -> bool {
        self.watching.load(Ordering::Relaxed) > 0
    }
    fn popover_open(&self) -> bool {
        false
    }
    fn tell(&self, push: Push) {
        // A connection ends before the next one is made, and with it the thread that tells its news.
        let from = self.agent.get().and_then(|link| link.connection()).map(|c| c.agent);
        self.add(|waiting| waiting.push(push, from));
    }
    fn post(&self, notice: NewNotice) {
        self.add(|waiting| {
            if waiting.notices.len() < MOST {
                waiting.notices.push_back(notice);
            } else {
                log::error!(
                    "a message is not shown, because {MOST} others wait for the window: {}",
                    notice.cause
                );
            }
        });
    }
    fn notify(&self, title: &str, body: &str) -> Result<(), String> {
        (self.toast)(title, body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::widgets::DynoSurface;

    fn alert(id: i64) -> Push {
        Push::Alert(Box::new(crate::testrig::alert(&id.to_string())))
    }

    #[test]
    fn the_newest_reading_waits_and_older_ones_do_not() {
        let (bridge, _called) = Bridge::new(Box::new(|_, _| Ok(())));
        for cpu in [10.0, 20.0, 30.0] {
            bridge.tell(Push::Live(Box::new(crate::testrig::live(cpu))));
        }
        // Two surfaces are two things.
        for surface in [DynoSurface::Dashboard, DynoSurface::MenuBar, DynoSurface::Dashboard] {
            bridge.tell(Push::WidgetLayout(surface));
        }
        let waited = bridge.take();
        assert_eq!(waited.newest.len(), 3);
        assert!(matches!(&waited.newest[0], (Push::Live(u), _) if u.overhead.agent_cpu == 30.0));
        assert_eq!(waited.missed, Missed::default());
        assert!(bridge.take().newest.is_empty());
    }

    /// Two scans run at once, and one of them ends: the news of the other one must not take that away.
    #[test]
    fn the_end_of_one_disk_scan_is_not_replaced_by_another_scan() {
        use dyno_core::disk::scan::{DiskScanStatus, DiskTarget, ScanPhase, ScanProgress, ScanState};
        let news = |scan, state| {
            Push::DiskScan(Box::new(DiskScanStatus {
                scan,
                seq: 1,
                name: "x".into(),
                target: DiskTarget::Folder { path: "/x".into() },
                volume: None,
                state,
                phase: ScanPhase::ReadingFolders,
                progress: ScanProgress::default(),
                truncated: false,
                unreadable_first: Vec::new(),
                needs_full_disk_access: false,
                items_per_second: None,
                eta_seconds: None,
                hidden_bytes: None,
                scanned_at: None,
                origin: Default::default(),
                changed_bytes: None,
                replaces: None,
                not_saved: None,
            }))
        };
        let (bridge, _called) = Bridge::new(Box::new(|_, _| Ok(())));
        for (scan, state) in [(1, ScanState::Running), (1, ScanState::Done), (2, ScanState::Running)] {
            bridge.tell(news(scan, state));
        }
        let waited = bridge.take().newest;
        let states = waited.iter().filter_map(|(p, _)| match p {
            Push::DiskScan(s) => Some((s.scan, s.state.clone())),
            _ => None,
        });
        assert_eq!(states.collect::<Vec<_>>(), [(1, ScanState::Done), (2, ScanState::Running)]);
    }

    /// An old reading must not end the trouble that came after it.
    #[test]
    fn what_came_last_is_heard_last() {
        use crate::dto::{AgentState::*, AgentStatus};
        let (bridge, _called) = Bridge::new(Box::new(|_, _| Ok(())));
        bridge.tell(Push::Agent(AgentStatus::new(Running, None)));
        bridge.tell(Push::Live(Box::new(crate::testrig::live(1.0))));
        bridge.tell(Push::Agent(AgentStatus::new(Restarting, None)));
        assert!(matches!(&bridge.take().newest[..], [(Push::Live(_), _), (Push::Agent(a), _)] if a.state == Restarting));
    }

    #[test]
    fn a_full_bridge_counts_what_it_drops() {
        let (bridge, _called) = Bridge::new(Box::new(|_, _| Ok(())));
        for id in 0..(MOST as i64 + 3) {
            bridge.tell(alert(id));
        }
        // A reading comes through all the same.
        bridge.tell(Push::Live(Box::new(crate::testrig::live(1.0))));
        let waited = bridge.take();
        assert_eq!((waited.in_order.len(), waited.missed.alerts, waited.newest.len()), (MOST, 3, 1));
        assert!(matches!(&waited.in_order[0], (Push::Alert(a), _) if a.id == "0"), "in their order");
    }

    #[test]
    fn the_window_is_called_once_until_it_looks() {
        let (bridge, mut called) = Bridge::new(Box::new(|_, _| Ok(())));
        let mut calls = || std::iter::from_fn(|| called.try_recv().ok()).count();
        bridge.tell(alert(1));
        bridge.tell(alert(2));
        assert_eq!(calls(), 1);
        bridge.take();
        bridge.tell(alert(3));
        assert_eq!(calls(), 1);
    }
}

//! The parts of the program that can fail beside its window, such as an agent or the tray: how each stands, why, and what brings it back.
//!
//! `paddock-health` holds that and runs the repairs. Here it is drawn: [`Health`] holds what the program knows, [`List`] shows every part, and
//! [`Status`] stands in the status bar as long as something is wrong. A fault is also a message ([`crate::notices`]), one for each part.

mod view;
mod words;

pub use paddock_health::{Cause, RepairAction, ServiceHealth, ServiceSpec, ServiceState, Snapshot, SpecError};
pub use view::{List, Status};
pub use words::Words;

use crate::notices::{self, Action, NoticeAction};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::text::t;
use gpui::{App, Context, Entity, SharedString, Task};
use jiff::Timestamp;
use paddock_health::notify::health::{HealthNotice, for_change};
use paddock_health::{Change, Clock, RaiseCap, SystemClock, cause_key};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// Who knows how the parts stand: this program, or another one that it talks to.
pub trait Owner: 'static {
    /// Asks how every part stands. The error says why there was no answer.
    fn ask(&self, cx: &mut App) -> Task<Result<Snapshot, SharedString>>;

    /// Begins the repair of a part, and gives how they stand then. The error says why it didn't begin.
    fn repair(&self, service: &str, cx: &mut App) -> Task<Result<Snapshot, SharedString>>;
}

/// The parts that this program watches itself, and their repairs.
impl Owner for Arc<paddock_health::Health> {
    fn ask(&self, _: &mut App) -> Task<Result<Snapshot, SharedString>> {
        Task::ready(Ok(self.snapshot()))
    }

    fn repair(&self, service: &str, _: &mut App) -> Task<Result<Snapshot, SharedString>> {
        Task::ready(paddock_health::Health::repair(self, service).map_err(|e| e.to_string().into()))
    }
}

/// The news of the parts on their way to the window.
pub struct News(UnboundedReceiver<Snapshot>);

/// The parts that this program watches itself: the first answer is told how they stand, from any thread, and is an [`Owner`].
pub fn watched(services: Vec<ServiceSpec>) -> Result<(Arc<paddock_health::Health>, News), SpecError> {
    let (tell, news) = unbounded();
    let sink = Box::new(move |snapshot: &Snapshot, _: &Change| {
        // Nobody listens only when the program ends.
        gpui::if_there(tell.unbounded_send(snapshot.clone()));
    });
    Ok((paddock_health::Health::new(services, sink)?, News(news)))
}

type Go = Rc<dyn Fn(&str, &mut App)>;
type Raise = Rc<dyn Fn(&RaiseCap, &mut App)>;

/// What the program gives for the repairs that are the person's own choice. Without it such a button is not there.
pub struct Program {
    /// Shows the settings at this section.
    pub settings: Option<Go>,
    /// Shows the setting for the memory that a part may use, with the value that is proposed.
    pub raise: Option<Raise>,
    /// Short words for the program's own causes.
    pub words: Option<Words>,
    /// What says when an answer came: [`SystemClock`], or a test's own.
    pub clock: Arc<dyn Clock>,
}

impl Default for Program {
    fn default() -> Self {
        Self {
            settings: None,
            raise: None,
            words: None,
            clock: Arc::new(SystemClock),
        }
    }
}

/// What the program knows of its parts. Make one for all windows and keep it as long as the program runs.
pub struct Health {
    owner: Rc<dyn Owner>,
    program: Program,
    /// The newest answer, and when it came.
    known: Option<(Snapshot, Option<Timestamp>)>,
    /// The parts of the newest answer, also after the owner began anew.
    parts: Vec<String>,
    /// How often the owner began anew: what was asked for before says nothing any more.
    begun: u32,
    /// Why the last question had no answer.
    missing: Option<SharedString>,
    /// The repairs that didn't begin, and why.
    refused: HashMap<String, SharedString>,
    asking: Option<Task<()>>,
    hearing: Option<Task<()>>,
}

impl Health {
    /// Asks `owner` how everything stands.
    pub fn new(owner: impl Owner, program: Program, cx: &mut Context<Self>) -> Self {
        let mut health = Self {
            owner: Rc::new(owner),
            program,
            known: None,
            parts: Vec::new(),
            begun: 0,
            missing: None,
            refused: HashMap::new(),
            asking: None,
            hearing: None,
        };
        health.ask(cx);
        health
    }

    /// Takes in the news of [`watched`] parts as they come.
    pub fn hears(mut self, news: News, cx: &Context<Self>) -> Self {
        self.hearing = Some(cx.spawn(async move |health, cx| {
            let mut news = news.0;
            while let Some(snapshot) = news.next().await {
                if health.update(cx, |health, cx| health.hear(snapshot, cx)).is_err() {
                    break;
                }
            }
        }));
        self
    }

    /// Asks again how everything stands.
    pub fn ask(&mut self, cx: &mut Context<Self>) {
        let answer = self.owner.clone().ask(cx);
        self.asking = Some(cx.spawn(async move |health, cx| {
            let answer = answer.await;
            // The program ends, or somebody dropped it.
            gpui::if_there(health.update(cx, |health, cx| {
                health.asking = None;
                match answer {
                    Ok(snapshot) => health.hear(snapshot, cx),
                    Err(why) => health.missing = Some(why),
                }
                cx.notify();
            }));
        }));
        cx.notify();
    }

    /// The owner began anew, such as an agent that was started again: it counts its news from the start.
    pub fn begin_anew(&mut self, cx: &mut Context<Self>) {
        self.known = None;
        self.begun += 1;
        self.ask(cx);
    }

    /// Takes in how everything stands. An older answer than the one that is known changes nothing.
    pub fn hear(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        let old = self.known.as_ref().map(|(old, _)| old);
        self.missing = None;
        if old.is_some_and(|old| old.revision > snapshot.revision) {
            return cx.notify();
        }
        for service in &snapshot.services {
            let before = old.and_then(|old| old.service(&service.service));
            if before != Some(service) {
                self.refused.remove(&service.service);
                let change = Change {
                    service: service.service.clone(),
                    from: before.map_or(service.state, |before| before.state),
                    to: service.state,
                };
                match for_change(&snapshot, &change) {
                    HealthNotice::Post(notice) => notices::post(*notice, cx),
                    HealthNotice::Resolve(cause) => notices::resolve(&cause, cx),
                    HealthNotice::Nothing => {}
                }
            }
        }
        let parts: Vec<String> = snapshot.services.iter().map(|s| s.service.clone()).collect();
        for gone in self.parts.iter().filter(|part| !parts.contains(part)) {
            notices::resolve(&cause_key(gone), cx);
        }
        self.parts = parts;
        self.known = Some((snapshot, Timestamp::try_from(self.program.clock.wall()).ok()));
        cx.notify();
    }

    /// Does what brings a part back. False when nothing was begun, because nobody knows the part now or the program has no such settings.
    pub fn repair(&mut self, service: &str, cx: &mut Context<Self>) -> bool {
        let Some(part) = self.known.as_ref().and_then(|(known, _)| known.service(service)) else {
            return false;
        };
        if part.repair == Some(RepairAction::OpenSettings) {
            let section = part
                .cause
                .as_ref()
                .and_then(|c| c.settings.as_deref())
                .unwrap_or_default()
                .to_owned();
            let show = self.program.settings.clone();
            if let Some(show) = &show {
                show(&section, cx);
            }
            return show.is_some();
        }
        self.refused.remove(service);
        let run = self.begun;
        let (begun, service) = (self.owner.clone().repair(service, cx), service.to_owned());
        cx.spawn(async move |health, cx| {
            let begun = begun.await;
            // The program ends, or somebody dropped it.
            gpui::if_there(health.update(cx, |health, cx| {
                match begun {
                    _ if health.begun != run => {}
                    Ok(snapshot) => health.hear(snapshot, cx),
                    Err(why) => drop(health.refused.insert(service, why)),
                }
                cx.notify();
            }));
        })
        .detach();
        cx.notify();
        true
    }

    /// Whether the button of a part does something here.
    fn repairs(&self, service: &ServiceHealth) -> Option<RepairAction> {
        service.repair.filter(|action| match (service.state, action) {
            (ServiceState::Ok | ServiceState::Starting | ServiceState::Repairing, _) => false,
            (_, RepairAction::OpenSettings) => self.program.settings.is_some(),
            _ => true,
        })
    }

    fn services(&self) -> &[ServiceHealth] {
        self.known.as_ref().map_or(&[], |(known, _)| &known.services)
    }

    fn faults(&self) -> impl Iterator<Item = &ServiceHealth> + Clone {
        self.services().iter().filter(|s| s.state.is_problem())
    }
}

/// The buttons of the messages about faults, for [`notices::Program::actions`].
pub fn actions(health: &Entity<Health>) -> [Action; 2] {
    let text = |action: &NoticeAction, name: &str| Some(action.args.get(name)?.as_str()?.to_owned());
    let (repairs, shows) = (health.downgrade(), health.downgrade());
    [
        Action::new(NoticeAction::REPAIR_SERVICE, t("health-repair"), move |action, cx| {
            let service = text(action, "service").ok_or_else(|| t("health-old-message"))?;
            // conformance: dropped-error — whoever dropped it repairs nothing any more; the person reads that the message is old
            let begun = repairs.update(cx, |health, cx| health.repair(&service, cx));
            begun.is_ok_and(|begun| begun).then_some(()).ok_or_else(|| t("health-old-message"))
        }),
        Action::new(NoticeAction::OPEN_SETTINGS, t("health-settings"), move |action, cx| {
            let section = text(action, "section").unwrap_or_default();
            let show = shows.read_with(cx, |health, _| health.program.settings.clone());
            // conformance: dropped-error — the page that knew the settings is gone; the person reads that the message is old
            let show = show.ok().flatten().ok_or_else(|| t("health-old-message"))?;
            show(&section, cx);
            Ok(())
        }),
    ]
}

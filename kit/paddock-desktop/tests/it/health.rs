//! How the parts of a program stand, in the page and in the status bar.

use futures::channel::oneshot;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Task, TestAppContext, WeakEntity, Window,
    div, relative,
};
use jiff::tz::TimeZone;
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::health::{self, Cause, Health, List, Owner, RepairAction, ServiceHealth, ServiceSpec, ServiceState, Snapshot, Status};
use paddock_desktop::notices::{self, FakeClock, FakeToaster, SharedOsSettings};
use paddock_desktop::windows;
use paddock_health::RaiseCap;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

struct Main {
    health: Entity<Health>,
    list: Entity<List>,
    status: Entity<Status>,
    messages: Entity<notices::List>,
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let half = || div().h(relative(0.5));
        let content = div()
            .size_full()
            .child(half().child(self.list.clone()))
            .child(half().child(self.messages.clone()));
        Frame::new("Test").status("Ready", self.status.clone()).child(content)
    }
}

type Answer = oneshot::Sender<Result<Snapshot, SharedString>>;

/// Another program that watches the parts and answers when the test says so.
#[derive(Clone, Default)]
struct Agent {
    asked: Rc<RefCell<Vec<Answer>>>,
    repairs: Rc<RefCell<Vec<(String, Answer)>>>,
}

fn answer(cx: &App) -> (Answer, Task<Result<Snapshot, SharedString>>) {
    let (tell, told) = oneshot::channel();
    let told = cx.background_spawn(async move { told.await.unwrap_or_else(|_| Err("The agent went away.".into())) });
    (tell, told)
}

impl Owner for Agent {
    fn ask(&self, cx: &mut App) -> Task<Result<Snapshot, SharedString>> {
        let (tell, told) = answer(cx);
        self.asked.borrow_mut().push(tell);
        told
    }

    fn repair(&self, service: &str, cx: &mut App) -> Task<Result<Snapshot, SharedString>> {
        let (tell, told) = answer(cx);
        self.repairs.borrow_mut().push((service.to_owned(), tell));
        told
    }
}

struct Seen {
    cx: TestAppContext,
    main: WeakEntity<Main>,
    page: Rc<Page>,
    agent: Agent,
    /// What the program was asked to show.
    shown: Rc<RefCell<Vec<String>>>,
}

impl Seen {
    fn new(cx: &TestAppContext) -> Self {
        Self::with(cx, true)
    }

    fn with(cx: &TestAppContext, settings: bool) -> Self {
        let agent = Agent::default();
        let shown = Rc::<RefCell<Vec<String>>>::default();
        let (owner, sections, caps) = (agent.clone(), shown.clone(), shown.clone());
        let mut seen = Self::of(cx, None, move |cx| {
            let program = health::Program {
                settings: settings.then_some(Rc::new(move |section: &str, _: &mut App| sections.borrow_mut().push(section.into())) as _),
                raise: settings.then_some(Rc::new(move |cap: &RaiseCap, _: &mut App| caps.borrow_mut().push(cap.target.clone())) as _),
                words: Some(|code| (code == "agent.paused").then(|| "Paused".into())),
                clock: Arc::new(FakeClock::at_wall_ms(1_798_444_800_000)),
            };
            Health::new(owner, program, cx)
        });
        seen.agent = agent;
        seen.shown = shown;
        seen
    }

    fn of(cx: &TestAppContext, file: Option<PathBuf>, health: impl FnOnce(&mut Context<Health>) -> Health + 'static) -> Self {
        let made = Rc::new(std::cell::Cell::new(None));
        let main = made.clone();
        let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| {
            let health = cx.new(health);
            let program = notices::Program {
                show: Box::new(|_| {}),
                actions: health::actions(&health).into(),
                settings: SharedOsSettings::default(),
                list: None,
                file,
                clock: Arc::new(FakeClock::at_wall_ms(1_798_444_800_000)),
            };
            notices::start(program, Arc::<FakeToaster>::default(), cx);
            drop(windows::show("main", window_options(), cx, move |_, cx| {
                let main = cx.new(|cx| Main {
                    list: cx.new(|cx| List::new(&health, cx).in_zone(TimeZone::UTC)),
                    status: cx.new(|cx| Status::new(&health, cx)),
                    messages: cx.new(|cx| notices::List::new(cx).in_zone(TimeZone::UTC)),
                    health,
                });
                made.set(Some(main.downgrade()));
                main
            }));
        });
        cx.run_until_parked();
        let page = Page::new("main", cx.read(|cx| windows::get("main", cx)).unwrap(), &cx);
        page.resize(900.0, 700.0);
        Self {
            main: main.take().unwrap(),
            cx,
            page: Rc::new(page),
            agent: Agent::default(),
            shown: Rc::default(),
        }
    }

    fn answers(&self, answer: Result<Snapshot, &str>) {
        let tell = self.agent.asked.borrow_mut().remove(0);
        tell.send(answer.map_err(|why| why.to_owned().into())).unwrap();
        self.cx.run_until_parked();
    }

    fn hears(&mut self, snapshot: Snapshot) {
        self.main
            .update(&mut self.cx, |main, cx| {
                main.health.update(cx, |health, cx| health.hear(snapshot, cx))
            })
            .unwrap();
        self.cx.run_until_parked();
    }

    /// How many messages there are.
    fn messages(&self) -> usize {
        (1..=9).filter(|id| self.page.shows(&format!("list-row-{id}"))).count()
    }
}

fn part(service: &str, label: &str, state: ServiceState) -> ServiceHealth {
    let cause = (state != ServiceState::Ok).then(|| {
        Cause::new(format!("{label} stopped unexpectedly."))
            .hint("Start it again.")
            .detail("exit code 9")
    });
    let repair = cause.is_some().then_some(RepairAction::Restart);
    ServiceHealth {
        service: service.into(),
        label: label.into(),
        state,
        cause,
        repair,
    }
}

fn answer_of(revision: u64, services: Vec<ServiceHealth>) -> Snapshot {
    Snapshot { revision, services }
}

fn store(revision: u64, state: ServiceState) -> Snapshot {
    answer_of(
        revision,
        vec![part("agent", "the agent", ServiceState::Ok), part("store", "the log store", state)],
    )
}

#[gpui::test]
fn every_part_stands_there_with_its_state_and_the_next_step(cx: &mut TestAppContext) {
    let seen = Seen::new(cx);
    let page = &seen.page;
    assert!(page.shows("health-waiting"));
    seen.answers(Ok(store(1, ServiceState::Down)));
    assert!(!page.shows("health-waiting"));
    assert!(page.shows("Log store: Stopped. As of 28 Dec 2026, 08:00"));
    assert!(page.shows("health-row-agent") && !page.shows("health-repair-agent"));
    assert!(page.shows("the log store stopped unexpectedly.") && page.shows("Start it again."));
    // What a technician needs comes on request.
    assert!(!page.shows("health-detail-store"));
    page.click("health-details-store");
    assert!(page.shows("health-detail-store"));
    page.click("health-details-store");
    assert!(!page.shows("health-detail-store"));
}

#[gpui::test]
fn no_answer_is_not_good_health(cx: &mut TestAppContext) {
    let mut seen = Seen::new(cx);
    let page = seen.page.clone();
    seen.answers(Err("The agent does not answer."));
    assert!(page.shows("health-missing") && page.shows("health-status") && !page.shows("health-waiting"));
    page.click("health-ask").click_off("health-ask");
    assert_eq!(seen.agent.asked.borrow().len(), 1, "one question at a time");
    seen.answers(Ok(store(4, ServiceState::Ok)));
    assert!(page.shows("Everything works. As of 28 Dec 2026, 08:00"));
    assert!(!page.shows("health-missing") && !page.shows("health-status"));
    // The last answer stays there, and says that it is old.
    page.click("health-ask");
    seen.answers(Err("The agent does not answer."));
    assert!(page.shows("health-missing") && page.shows("health-row-store"));
    // Older news change nothing.
    seen.hears(store(3, ServiceState::Down));
    assert!(!page.shows("health-repair-store"));
    seen.hears(store(5, ServiceState::Down));
    assert!(page.shows("health-repair-store"));
}

#[gpui::test]
fn a_repair_that_does_not_begin_says_why_beside_the_part(cx: &mut TestAppContext) {
    let mut seen = Seen::new(cx);
    seen.answers(Ok(store(1, ServiceState::Down)));
    let page = seen.page.clone();
    page.click("health-repair-store");
    let (service, tell) = seen.agent.repairs.borrow_mut().remove(0);
    assert_eq!(service, "store");
    tell.send(Err("The agent is busy.".into())).unwrap();
    seen.cx.run_until_parked();
    assert!(page.shows("The repair did not begin: The agent is busy."));
    // It stays while nothing about the part changes.
    seen.hears(store(1, ServiceState::Down));
    assert!(page.shows("The repair did not begin: The agent is busy."));
    page.click("health-repair-store");
    assert!(!page.shows("The repair did not begin: The agent is busy."));
    let (_, tell) = seen.agent.repairs.borrow_mut().remove(0);
    tell.send(Ok(store(2, ServiceState::Repairing))).unwrap();
    seen.cx.run_until_parked();
    assert!(page.shows("Log store: Being repaired. As of 28 Dec 2026, 08:00"));
    assert!(!page.shows("health-repair-store"));
}

#[gpui::test]
fn a_fault_is_one_message_until_the_part_works(cx: &mut TestAppContext) {
    let mut seen = Seen::new(cx);
    seen.answers(Ok(store(1, ServiceState::Ok)));
    assert_eq!(seen.messages(), 0);
    for (revision, state) in [(2, ServiceState::Down), (3, ServiceState::Repairing), (4, ServiceState::Down)] {
        seen.hears(store(revision, state));
        assert_eq!(seen.messages(), 1);
    }
    // The message repairs it as the page does.
    seen.page.click("Repair");
    assert_eq!(seen.agent.repairs.borrow().len(), 1);
    seen.hears(store(5, ServiceState::Ok));
    assert_eq!(seen.messages(), 0);
}

#[gpui::test]
fn the_status_bar_shows_only_what_is_wrong(cx: &mut TestAppContext) {
    let mut seen = Seen::new(cx);
    let page = seen.page.clone();
    seen.answers(Ok(store(1, ServiceState::Ok)));
    assert!(!page.shows("health-status"));
    let paused = ServiceHealth {
        cause: Some(Cause::new("You paused it.").code("agent.paused")),
        ..part("agent", "the agent", ServiceState::Degraded)
    };
    seen.hears(answer_of(2, vec![paused.clone()]));
    assert!(page.shows("Agent: Paused"));
    seen.hears(answer_of(3, vec![paused, part("store", "the log store", ServiceState::Down)]));
    page.click("2 parts need you");
    assert!(page.shows("health-status-panel"));
    // Once everything works it goes, and the next fault doesn't open it by itself.
    seen.hears(store(4, ServiceState::Ok));
    assert!(!page.shows("health-status") && !page.shows("health-status-panel"));
    seen.hears(store(5, ServiceState::Down));
    assert!(page.shows("health-status") && !page.shows("health-status-panel"));
}

#[gpui::test]
fn what_the_person_decides_opens_in_the_settings(cx: &mut TestAppContext) {
    let limited = |repair| ServiceHealth {
        cause: Some(Cause::new("It has no memory left.").settings("memory").raise_cap("store", 512)),
        repair: Some(repair),
        ..part("store", "the log store", ServiceState::Degraded)
    };
    let seen = Seen::new(cx);
    seen.answers(Ok(answer_of(1, vec![limited(RepairAction::OpenSettings)])));
    seen.page.click("health-repair-store").click("health-raise-store");
    assert_eq!(*seen.shown.borrow(), ["memory", "store"]);
    assert!(seen.agent.repairs.borrow().is_empty());
}

#[gpui::test]
fn a_button_that_leads_nowhere_is_not_there(cx: &mut TestAppContext) {
    let seen = Seen::with(cx, false);
    let limited = ServiceHealth {
        cause: Some(Cause::new("It has no memory left.").settings("memory").raise_cap("store", 512)),
        repair: Some(RepairAction::OpenSettings),
        ..part("store", "the log store", ServiceState::Degraded)
    };
    seen.answers(Ok(answer_of(1, vec![limited])));
    assert!(seen.page.shows("health-row-store"));
    assert!(!seen.page.shows("health-repair-store") && !seen.page.shows("health-raise-store"));
}

#[gpui::test]
fn an_agent_that_began_anew_counts_from_the_start(cx: &mut TestAppContext) {
    let mut seen = Seen::new(cx);
    seen.answers(Ok(store(9, ServiceState::Down)));
    seen.main
        .update(&mut seen.cx, |main, cx| main.health.update(cx, Health::begin_anew))
        .unwrap();
    seen.answers(Ok(store(1, ServiceState::Ok)));
    assert!(seen.page.shows("Everything works. As of 28 Dec 2026, 08:00"));
    assert_eq!(seen.messages(), 0, "the message of the old fault is settled");
}

#[gpui::test]
fn the_parts_of_this_program_tell_their_news_themselves(cx: &mut TestAppContext) {
    let (parts, news) = health::watched(vec![ServiceSpec::new("store", "the log store")]).unwrap();
    let owner = parts.clone();
    let seen = Seen::of(cx, None, move |cx| {
        Health::new(owner, health::Program::default(), cx).hears(news, cx)
    });
    assert!(seen.page.shows("health-row-store") && !seen.page.shows("health-status"));
    parts.down("store", Cause::new("It stopped."), Some(RepairAction::Restart));
    seen.cx.run_until_parked();
    assert!(seen.page.shows("Log store: Stopped"));
    // Nobody declared how to repair it.
    seen.page.click("health-repair-store");
    assert!(seen.page.shows("The repair did not begin: nothing repairs the log store from here"));
}

#[gpui::test]
fn a_part_that_is_no_more_leaves_no_message(cx: &mut TestAppContext) {
    let mut seen = Seen::new(cx);
    seen.answers(Ok(store(1, ServiceState::Down)));
    assert_eq!(seen.messages(), 1);
    seen.hears(answer_of(2, vec![part("agent", "the agent", ServiceState::Ok)]));
    assert!(!seen.page.shows("health-row-store"));
    assert_eq!(seen.messages(), 0, "a message with Repair for a part that is not there");
}

#[gpui::test]
fn repair_in_a_message_while_nothing_is_known_says_so(cx: &mut TestAppContext) {
    let mut seen = Seen::new(cx);
    seen.answers(Ok(store(1, ServiceState::Down)));
    seen.main
        .update(&mut seen.cx, |main, cx| main.health.update(cx, Health::begin_anew))
        .unwrap();
    seen.answers(Err("The agent does not answer."));
    seen.page.click("Repair");
    let begun = seen.agent.repairs.borrow().len();
    assert!(
        begun == 1 || seen.page.shows("This message is too old. Look at the program's health instead."),
        "Repair does nothing and says nothing"
    );
}

#[gpui::test]
fn escape_after_a_repair_by_keyboard(cx: &mut TestAppContext) {
    let mut seen = Seen::new(cx);
    seen.answers(Ok(store(1, ServiceState::Down)));
    let page = seen.page.clone();
    page.click("health-status").press("tab enter");
    let (_, tell) = seen.agent.repairs.borrow_mut().remove(0);
    tell.send(Ok(store(2, ServiceState::Repairing))).unwrap();
    seen.cx.run_until_parked();
    assert!(page.shows("health-status-panel"), "precondition");
    page.press("escape");
    assert!(!page.shows("health-status-panel"), "Esc does nothing");
    seen.hears(store(3, ServiceState::Ok));
}

#[gpui::test]
fn a_late_answer_of_the_old_agent_counts_for_nothing(cx: &mut TestAppContext) {
    let mut seen = Seen::new(cx);
    seen.answers(Ok(store(8, ServiceState::Down)));
    seen.page.click("health-repair-store");
    seen.main
        .update(&mut seen.cx, |main, cx| main.health.update(cx, Health::begin_anew))
        .unwrap();
    let (_, tell) = seen.agent.repairs.borrow_mut().remove(0);
    tell.send(Ok(store(9, ServiceState::Repairing))).unwrap();
    seen.cx.run_until_parked();
    seen.answers(Ok(store(1, ServiceState::Ok)));
    assert!(
        seen.page.shows("Everything works. As of 28 Dec 2026, 08:00"),
        "the new agent is not heard"
    );
}

/// The list keeps the messages of an earlier run. That a part was broken then is over when it works. What this run has no such part for stays.
#[gpui::test]
fn a_part_that_works_takes_the_message_of_an_earlier_run_away(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let seen = |cx: &TestAppContext| {
        let agent = Agent::default();
        let owner = agent.clone();
        let file = Some(folder.path().join("messages.json"));
        let seen = Seen::of(cx, file, move |cx| Health::new(owner, health::Program::default(), cx));
        Seen { agent, ..seen }
    };
    let broken = |name: &str| part(name, name, ServiceState::Down);
    let first = seen(cx);
    first.answers(Ok(answer_of(1, vec![broken("agent"), broken("scan"), broken("plugin")])));
    assert_eq!(first.messages(), 3);
    first.cx.quit();
    first.cx.run_until_parked();
    let next = seen(cx);
    assert_eq!(next.messages(), 3);
    next.answers(Ok(answer_of(1, vec![part("agent", "agent", ServiceState::Ok), broken("scan")])));
    assert_eq!(next.messages(), 2, "the plugin's and that of the search");
    assert!(next.page.shows("plugin stopped unexpectedly.") && next.page.shows("scan stopped unexpectedly."));
}

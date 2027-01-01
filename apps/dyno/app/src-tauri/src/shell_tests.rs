//! What the shell does with what the agent tells it and with what the person chooses, each seen from outside: the windows are a
//! [`FakeFront`], the tray writes down what it was asked to draw, the agent is a script or runs in this process.

use crate::dto::{AgentState, AgentStatus};
use crate::front::fake::FakeFront;
use crate::front::Push;
use crate::health::Hub;
use crate::link::AgentLink;
use crate::link::{LiveVotes, Sink};
use crate::service_ops::ServiceOps;
use crate::shell::*;
use crate::testrig::{alert, connected_to, note, noted, FakeLogin, Log, Scripted};
use crate::tray_model::{Frame, Glyph, ItemSpec};
use dyno_core::alarms::{Alarm, AlarmChange, AlarmState, ChangeKind};
use dyno_core::health::Severity;
use dyno_core::power::idle::{IdleAction, IdleView};
use dyno_core::power::PowerView;
use dyno_core::protocol::{LiveDetail, LiveUpdate, LostEvents, Reply, Request};
use dyno_core::settings::Settings;
use dyno_core::time::Timestamp;
use dyno_core::widgets::popover_values::{Navigate, Page, PopoverNoticeKind};
use dyno_core::widgets::{DynoSurface, JsonOnLink, Metric, ReadingQuery, Thresholds};
use dyno_core::wol::WolView;
use paddock_health::notify::os::OsLevel;
use paddock_jobs::FakeClock;
use paddock_testkit::wait::wait_until;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A tray that writes down what it was asked.
#[derive(Default)]
struct Pixels(Log);

impl TrayPixels for Pixels {
    fn sync_items(&self, specs: &[ItemSpec], _: &[(String, Frame)]) {
        note(&self.0, format!("sync {}", specs.len()));
    }
    fn paint(&self, item: &str, frame: &Frame) {
        note(&self.0, format!("paint {item}: {}", frame.tooltip));
    }
    fn show_disconnected(&self, frames: &[(String, Frame)]) {
        note(&self.0, format!("away {}", frames.len()));
    }
    fn set_power_menu(&self, menu: Option<&crate::power_menu::Menu>) {
        let shown = match menu {
            None => "none",
            Some(m) if m.entries.is_empty() => "countdown only",
            Some(_) => "keep awake",
        };
        note(&self.0, format!("power menu: {shown}"));
    }
    fn set_wol_menu(&self, menu: Option<&crate::wol_menu::Menu>) {
        note(&self.0, format!("wake menu: {}", menu.is_some()));
    }
    fn set_keeps_measuring(&self, keeps: bool) {
        note(&self.0, format!("keeps measuring: {keeps}"));
    }
}

/// A shell with everything around it from the test.
pub(crate) struct Stage {
    pub(crate) shell: Arc<Shell>,
    pub(crate) front: Arc<FakeFront>,
    pub(crate) drawn: Log,
    pub(crate) jobs: Arc<paddock_jobs::JobRegistry>,
    pub(crate) ops: Arc<ServiceOps>,
    pub(crate) login: FakeLogin,
    pub(crate) clock: Arc<FakeClock>,
    pub(crate) hub: Hub,
    pub(crate) tmp: paddock_testkit::PrivateTemp,
}

pub(crate) fn stage() -> Stage {
    stage_with(|login| login)
}

fn stage_with(login: impl FnOnce(FakeLogin) -> FakeLogin) -> Stage {
    struct Quiet;
    impl paddock_jobs::EventSink for Quiet {
        fn emit(&self, _: &paddock_jobs::JobSnapshot) {}
    }
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let login = login(FakeLogin::new(tmp.path()));
    let clock = Arc::new(FakeClock::new());
    let jobs = Arc::new(paddock_jobs::JobRegistry::with_clock(Arc::new(Quiet), clock.clone(), 0));
    let (front, pixels) = (Arc::new(FakeFront::default()), Arc::new(Pixels::default()));
    let (ops, hub) = (Arc::new(ServiceOps::default()), Hub::default());
    let shell = Shell::new(Parts {
        front: front.clone(),
        pixels: pixels.clone(),
        hub: hub.clone(),
        jobs: jobs.clone(),
        ops: ops.clone(),
        login: Arc::new(login.clone()),
        items: initial_items(&Settings::default().menu_bar.layout().placements),
        clock: clock.clone(),
    });
    Stage {
        shell,
        front,
        drawn: pixels.0.clone(),
        jobs,
        ops,
        login,
        clock,
        hub,
        tmp,
    }
}

impl Stage {
    /// The shell asks `answer` from now on.
    pub(crate) fn asks(&self, answer: impl Fn(&Request) -> Option<Reply> + Send + Sync + 'static) -> Arc<Scripted> {
        let agent = Scripted::new(answer);
        self.shell.use_agent(agent.clone());
        agent
    }
    /// What the tray was asked since the last call.
    fn drew(&self) -> Vec<String> {
        std::mem::take(&mut *self.drawn.lock().unwrap())
    }
    /// Has the settings `wanted` for start at login, over a link that is not used.
    fn saves(&self, launch_at_login: bool) -> Result<(), String> {
        self.saves_over(&crate::testrig::idle_link(self.tmp.path()), launch_at_login)
    }
    /// The same over `link`, which hears of the change.
    fn saves_over(&self, link: &Arc<AgentLink>, launch_at_login: bool) -> Result<(), String> {
        self.shell.settings_changed(
            &Settings {
                launch_at_login,
                ..Settings::default()
            },
            link,
        )
    }
}

fn update(cpu: f32) -> LiveUpdate {
    // Each is of a moment of its own, as real ones are.
    static AT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1_000);
    let mut system = dyno_platform::fake::quiet_sample(Timestamp(AT.fetch_add(1, Ordering::Relaxed)));
    system.cpu.total = cpu;
    LiveUpdate {
        system,
        pressure: dyno_core::metrics::MemoryPressure::Normal,
        top_cpu: vec![],
        top_memory: vec![],
        overhead: Default::default(),
        processes: None,
        groups: None,
        other_users: None,
        via: Default::default(),
    }
}

fn alarm(notify: bool, state: AlarmState) -> AlarmChange {
    AlarmChange {
        kind: ChangeKind::Raised,
        alarm: Alarm {
            id: 7,
            rule: "cpu".into(),
            key: "cpu:total".into(),
            severity: Severity::Critical,
            state,
            title: "CPU is busy".into(),
            detail: "95% for 5 minutes".into(),
            first_seen: Timestamp(1),
            last_seen: Timestamp(1),
            repeat_count: 1,
            times_begun: 1,
            current_value: Some(95.0),
            metric: Some(Metric::CpuTotal),
            notes: vec![],
            acknowledged_at: None,
            cleared_at: None,
            shelved: None,
            muted: false,
            chattering: false,
            expires_at: None,
            not_known_since: None,
            shelved_at: None,
        },
        notify,
        at: Timestamp(1),
        ticket: 0,
    }
}

fn countdown() -> PowerView {
    PowerView {
        idle: IdleView::Countdown {
            action: IdleAction::Sleep,
            deadline: Timestamp(i64::MAX / 2),
            cause: dyno_core::power::idle::Cause::Idle,
        },
        ..PowerView::default()
    }
}

// ------------------------------------------------------------------------------------------------------- the menu bar

/// Records the menu bar's wishes for live detail instead of asking an agent.
#[derive(Default)]
struct Votes(Mutex<Vec<(String, Option<LiveDetail>)>>);

impl LiveVotes for Votes {
    fn vote(self: Arc<Self>, voter: &str, detail: Option<LiveDetail>) {
        self.0.lock().unwrap().push((voter.to_string(), detail));
    }
}

/// With no window open the link asks for the tray level; an item that shows one app needs the top lists at the user's pace, so the
/// menu bar votes for the summary while it has such an item, and withdraws the vote after.
#[test]
fn a_menu_bar_item_that_shows_one_app_votes_for_the_summary() {
    let s = stage();
    let votes = Arc::new(Votes::default());
    s.shell.use_votes(votes.clone());
    s.shell
        .set_items(vec![ItemSpec::new("p", Metric::Process("chrome".into()), Glyph::Number)]);
    s.shell.set_items(vec![ItemSpec::new("c", Metric::CpuTotal, Glyph::Number)]);
    let voter = MENU_BAR_VOTER.to_string();
    assert_eq!(
        *votes.0.lock().unwrap(),
        vec![(voter.clone(), Some(LiveDetail::Summary)), (voter, None)]
    );
    assert_eq!(s.drew(), ["sync 1", "sync 1"]);
}

#[test]
fn a_reading_is_painted_and_the_windows_get_it_only_when_one_is_open() {
    let s = stage();
    s.shell.live(update(11.0));
    assert!(s.drew().iter().any(|d| d.starts_with("paint ")));
    assert!(s.front.take().is_empty(), "nobody is there to read it");
    s.front.show_window(true);
    s.shell.live(update(12.0));
    assert!(matches!(&s.front.take()[..], [Push::Live(u)] if u.system.cpu.total == 12.0));
    assert_eq!(s.shell.updates(), 2);
}

/// The icons show that the agent is away only after a while, and not when it came back in between.
#[test]
fn the_icons_show_that_the_agent_is_away_only_when_it_stays_away() {
    let s = stage();
    let away = |s: &Stage| s.drew().iter().any(|d| d.starts_with("away "));
    let is = |state| AgentStatus::new(state, None);
    s.shell.agent(is(AgentState::Restarting));
    wait_until("the wait began", || s.clock.waiters() == 1);
    s.shell.agent(is(AgentState::Running));
    wait_until("the wait ended", || s.clock.waiters() == 0);
    assert!(!away(&s), "it came back");
    s.shell.agent(is(AgentState::Restarting));
    wait_until("the wait began", || s.clock.waiters() == 1);
    s.clock.advance(crate::tray_away::AWAY_DELAY);
    wait_until("the icons say so", || away(&s));
}

#[test]
fn the_state_of_the_agent_reaches_the_windows_and_the_status_bar() {
    let s = stage();
    let health = paddock_health::Health::new(s.hub.services(), Box::new(|_, _| ())).unwrap();
    s.hub.attach_health(health.clone());
    s.shell.agent(AgentStatus::new(AgentState::Failed, Some("no program".into())));
    assert!(health.is_in_outage(crate::health::AGENT));
    let told = s.front.take();
    assert!(told
        .iter()
        .any(|p| matches!(p, Push::Agent(a) if a.message.as_deref() == Some("no program"))));
    // A window that opens later is told again, and only while it is open.
    s.shell.replay_status();
    assert!(s.front.take().is_empty());
    s.front.show_window(true);
    s.shell.replay_status();
    assert!(matches!(&s.front.take()[..], [Push::Agent(a)] if a.state == AgentState::Failed));
    s.shell.app_updated(true);
    assert!(health.is_in_outage(crate::health::UPDATE));
    s.shell.agent(AgentStatus::new(AgentState::Running, None));
    assert!(!health.is_in_outage(crate::health::AGENT));
    s.shell.stalled(Some(crate::link::Stall::OtherAgentHolds));
    assert!(health.is_in_outage(crate::health::AGENT));
}

// ------------------------------------------------------------------------------------------------------- the tray popup

fn values(front: &FakeFront) -> Vec<serde_json::Value> {
    front
        .take()
        .into_iter()
        .filter_map(|p| match p {
            Push::PopoverValues(v) => Some(serde_json::to_value(*v).unwrap()),
            _ => None,
        })
        .collect()
}

/// The popup's values are sent only while the popup is visible.
#[test]
fn the_popups_values_are_sent_only_while_it_is_open() {
    let s = stage();
    s.shell.live(update(11.0));
    assert!(values(&s.front).is_empty());
    s.shell.popover_shown(true);
    s.shell.live(update(77.0));
    let sent = values(&s.front);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].to_string().contains(r#""cpuPercent":77.0"#), "{}", sent[0]);
    s.shell.popover_shown(false);
    s.shell.live(update(12.0));
    assert!(values(&s.front).is_empty());
}

/// What could not be read says so and why, with a way to try again.
#[test]
fn a_slow_widget_that_was_not_answered_says_why() {
    let s = stage();
    s.asks(|_| None);
    s.shell.live(update(5.0));
    s.shell.popover_shown(true);
    wait_until("it is said", || {
        let shown = s.shell.popover_snapshot();
        let state = shown.placements.iter().find(|p| p.id.as_str() == "active-alarms").map(|p| &p.state);
        matches!(
            state,
            Some(paddock_widgets::WidgetState::Error {
                cause: Some(_),
                next: Some(_),
                ..
            })
        )
    });
    assert!(s.shell.popover_refresh_wanted());
}

/// The age of the newest reading counts, not the connection. The agent slows down by itself when the last window closes, and that is no
/// silence.
#[test]
fn readings_that_stop_are_said_once_by_the_icons_and_the_popup() {
    let s = stage();
    let silent = || s.shell.popover_snapshot().notice_kind == Some(PopoverNoticeKind::AgentSilent);
    let away = || s.drew().iter().filter(|d| d.starts_with("away")).count();
    s.shell.agent(AgentStatus::new(AgentState::Running, None));
    let last = update(5.0);
    s.shell.live(last.clone());
    away();
    s.clock.advance(Duration::from_secs(10));
    s.shell.looks();
    assert!(!silent() && away() == 0);
    s.clock.advance(Duration::from_secs(1));
    s.shell.looks();
    s.shell.looks();
    assert!(silent());
    assert_eq!(away(), 1);
    // The person opens the popup, and the agent sends its newest reading once more: that is nothing new.
    s.shell.popover_shown(true);
    s.shell.live(last);
    assert!(silent());
    assert_eq!(s.drew(), Vec::<String>::new(), "the icons stay as they are");
    s.shell.live(update(6.0));
    assert!(s.shell.popover_snapshot().notice.is_none());
}

/// An open popup counts as visible at once and gets what is known; it does not wait for the next tick.
#[test]
fn opening_the_popup_returns_the_values_known_now() {
    let s = stage();
    s.shell.live(update(42.0));
    s.shell.popover_shown(true);
    let v = s.shell.popover_snapshot();
    assert!(v.notice.is_none());
    assert!(v.placements.iter().any(|p| p.id.as_str() == "cpu-memory"), "{v:?}");
}

#[test]
fn a_snapshot_or_a_preview_never_opens_the_popup() {
    let s = stage();
    let agent = s.asks(|_| Some(Reply::PopoverValues(JsonOnLink(vec![]))));
    s.shell.live(update(5.0));
    let _ = s.shell.popover_snapshot();
    assert!(!s.shell.popover_wants_values());
    let v = s.shell.popover_preview();
    assert!(!s.shell.popover_wants_values(), "a preview is not the popup");
    assert!(v.placements.iter().any(|p| p.id.as_str() == "cpu-memory"), "{v:?}");
    assert!(
        matches!(&agent.asked()[..], [Request::PopoverValues { .. }]),
        "the slow widgets are asked for"
    );
    s.shell.popover_shown(true);
    assert!(s.shell.popover_wants_values());
}

/// The slow widgets are asked for on a thread of their own, and the answer is sent as soon as it is there.
#[test]
fn opening_the_popup_asks_for_the_slow_widgets_and_sends_the_answer() {
    let s = stage();
    let agent = s.asks(|_| Some(Reply::PopoverValues(JsonOnLink(vec![]))));
    s.shell.live(update(5.0));
    s.shell.popover_shown(true);
    wait_until("the agent was asked", || !agent.asked().is_empty());
    // conformance: ordered — the shell takes the wish back before it sends the answer
    wait_until("the answer was sent", || !values(&s.front).is_empty());
    assert!(!s.shell.popover_refresh_wanted());
}

/// While the agent is away the popup says so and shows nothing as live; when it is back, everything is asked again.
#[test]
fn the_popup_says_that_the_agent_is_away_until_it_is_back() {
    let s = stage();
    s.shell.live(update(5.0));
    s.shell.popover_shown(true);
    let is = |state| AgentStatus::new(state, None);
    s.shell.agent(is(AgentState::Restarting));
    assert!(s.shell.popover_snapshot().notice.is_some());
    s.shell.agent(is(AgentState::Running));
    assert!(s.shell.popover_snapshot().notice.is_some(), "what it holds is from before");
    s.shell.live(update(6.0));
    assert!(s.shell.popover_snapshot().notice.is_none());
    assert!(s.shell.popover_refresh_wanted());
}

/// A slow agent gets one question at a time; the wish of the second stays.
#[test]
fn the_slow_widgets_are_asked_for_one_question_at_a_time() {
    let s = stage();
    let (go, held) = std::sync::mpsc::channel::<()>();
    let held = Mutex::new(held);
    let begun = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = begun.clone();
    s.asks(move |_| {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // Ends when the test lets it go, or with the test.
        let _ = held.lock().unwrap().recv();
        Some(Reply::PopoverValues(JsonOnLink(vec![])))
    });
    let begun = || begun.load(std::sync::atomic::Ordering::SeqCst);
    s.shell.live(update(5.0));
    s.shell.popover_shown(true);
    wait_until("the agent was asked", || begun() == 1);
    s.shell.popover_changed();
    s.shell.popover_shown(true);
    // conformance: ordered — opening the popup decides this before it returns
    assert!(s.shell.popover_refresh_wanted(), "the wish stays");
    go.send(()).unwrap();
    wait_until("the answer was sent", || !values(&s.front).is_empty());
    assert_eq!(begun(), 1);
}

/// With nobody to ask, or without an answer, the wish stays and the next tick asks again.
#[test]
fn a_question_without_an_answer_is_asked_again() {
    let s = stage();
    s.shell.live(update(5.0));
    s.shell.popover_shown(true);
    assert!(s.shell.popover_refresh_wanted(), "there is no agent yet");
    let agent = s.asks(|_| None);
    s.shell.popover_shown(true);
    wait_until("the wish is back", || s.shell.popover_refresh_wanted());
    assert_eq!(agent.asked().len(), 1, "only a tick asks again");
    // The wish is back a moment before the first question is over, and a tick in between asks nobody. The next one does.
    wait_until("a tick asks again", || {
        s.shell.live(update(6.0));
        agent.asked().len() > 1
    });
}

#[test]
fn a_question_without_an_answer_planted_new_late_tick() {
    let s = stage();
    s.shell.live(update(5.0));
    s.shell.popover_shown(true);
    assert!(s.shell.popover_refresh_wanted(), "there is no agent yet");
    let agent = s.asks(|_| None);
    s.shell.popover_shown(true);
    std::thread::sleep(std::time::Duration::from_secs(4));
    wait_until("the wish is back", || s.shell.popover_refresh_wanted());
    assert_eq!(agent.asked().len(), 1, "only a tick asks again");
    // The wish is back a moment before the first question is over, and a tick in between asks nobody. The next one does.
    wait_until("a tick asks again", || {
        s.shell.live(update(6.0));
        std::thread::sleep(std::time::Duration::from_secs(1));
        agent.asked().len() > 1
    });
}

#[test]
fn a_question_without_an_answer_planted_old_late_tick() {
    let s = stage();
    s.shell.live(update(5.0));
    s.shell.popover_shown(true);
    assert!(s.shell.popover_refresh_wanted(), "there is no agent yet");
    let agent = s.asks(|_| None);
    s.shell.popover_shown(true);
    std::thread::sleep(std::time::Duration::from_secs(4));
    s.shell.live(update(6.0));
    std::thread::sleep(std::time::Duration::from_secs(1));
    wait_until("the agent was asked", || agent.asked().len() == 1);
    wait_until("the wish is back", || s.shell.popover_refresh_wanted());
    s.shell.live(update(7.0));
    wait_until("and it is asked again", || agent.asked().len() == 2);
}

#[test]
fn a_question_without_an_answer_planted_old_slow_end() {
    let s = stage();
    s.shell.live(update(5.0));
    s.shell.popover_shown(true);
    assert!(s.shell.popover_refresh_wanted(), "there is no agent yet");
    let agent = s.asks(|_| None);
    s.shell.popover_shown(true);
    s.shell.live(update(6.0));
    wait_until("the agent was asked", || agent.asked().len() == 1);
    wait_until("the wish is back", || s.shell.popover_refresh_wanted());
    s.shell.live(update(7.0));
    wait_until("and it is asked again", || agent.asked().len() == 2);
}

// ------------------------------------------------------------------------------------------------------- pages and readings

/// A navigation waits for the main window, once: a window that is still being made misses the push and asks when it starts.
#[test]
fn a_navigation_is_told_and_kept_until_the_main_window_takes_it() {
    let s = stage();
    s.shell.navigate(Navigate::Page(Page::Alarms));
    assert!(matches!(s.front.take()[..], [Push::Navigate(Navigate::Page(Page::Alarms))]));
    assert_eq!(s.shell.take_navigation(), Some(Navigate::Page(Page::Alarms)));
    assert_eq!(s.shell.take_navigation(), None);
}

/// The readings of the dashboard and the previews come from the newest live update, with tones from their thresholds.
#[test]
fn readings_follow_the_newest_live_update() {
    let s = stage();
    let q = vec![ReadingQuery {
        metric: Metric::CpuTotal,
        thresholds: Thresholds {
            warning: Some(70.0),
            critical: Some(90.0),
        },
    }];
    let read = || s.shell.metric_readings(&q).remove(0);
    assert_eq!(read().reason.as_deref(), Some("Waiting for the first reading."));
    s.shell.live(update(95.0));
    assert_eq!(
        (read().value, read().tone),
        (Some(95.0), dyno_core::widgets::dashboard::ValueTone::Bad)
    );
    s.shell.live(update(10.0));
    assert_eq!(read().value, Some(10.0));
}

/// An AI client gets a reading only while the agent is connected and the reading is young; its requests go through the same link.
#[test]
fn an_ai_client_never_gets_an_old_reading_as_the_current_one() {
    use crate::mcp::AgentCalls;
    let s = stage();
    Sink::live(s.shell.as_ref(), update(5.0));
    assert!(
        AgentCalls::live(s.shell.as_ref()).is_err() && s.shell.call(Request::WhySlow).is_err(),
        "there is no agent"
    );
    let agent = s.asks(|_| Some(Reply::Ok));
    assert_eq!(AgentCalls::live(s.shell.as_ref()).unwrap().system.cpu.total, 5.0);
    s.clock.advance(std::time::Duration::from_millis(MAX_LIVE_AGE_MS + 1));
    assert!(AgentCalls::live(s.shell.as_ref()).unwrap_err().contains("not shown as current"));
    s.shell.call(Request::WhySlow).unwrap();
    assert_eq!(agent.asked(), [Request::WhySlow]);
    let mut away = Scripted::new(|_| Some(Reply::Ok));
    Arc::get_mut(&mut away).unwrap().connected = false;
    s.shell.use_agent(away.clone());
    assert!(s.shell.call(Request::WhySlow).unwrap_err().contains("not connected"));
    assert!(away.asked().is_empty(), "nobody waits for an agent that is away");
}

// ------------------------------------------------------------------------------------------------------- what the agent pushes

#[test]
fn an_alarm_is_posted_and_the_window_is_told() {
    let s = stage();
    s.shell.alarm(alarm(true, AlarmState::Active));
    {
        let posted = s.front.posted.lock().unwrap();
        assert_eq!(
            (posted[0].title.shown(), posted[0].body.shown()),
            ("CPU is busy", "95% for 5 minutes")
        );
        assert_eq!(posted[0].system, Some(OsLevel::All));
    }
    assert!(s.front.take().iter().any(|p| matches!(p, Push::Alarm(c) if c.alarm.id == 7)));
    // A change that isn't to be announced only reaches the list of the windows.
    s.shell.alarm(alarm(false, AlarmState::Active));
    assert_eq!(s.front.posted.lock().unwrap().len(), 1);
    assert_eq!(s.front.take().len(), 1);
}

/// "Notifications" off keeps the system quiet; the app's own list still has the alarm.
#[test]
fn with_notifications_off_an_alarm_is_only_in_dynos_own_list() {
    let s = stage();
    let link = crate::testrig::idle_link(s.tmp.path());
    let quiet = Settings {
        notifications: false,
        ..Settings::default()
    };
    s.shell.settings_changed(&quiet, &link).unwrap();
    s.shell.alarm(alarm(true, AlarmState::Active));
    let posted = s.front.posted.lock().unwrap();
    assert_eq!(posted.iter().map(|n| n.system).collect::<Vec<_>>(), [Some(OsLevel::Off)]);
}

/// The warning before the computer sleeps comes once, when the countdown begins, and the menu shows how to stop it.
#[test]
fn a_countdown_is_announced_once_and_stands_in_the_menu() {
    let s = stage();
    s.shell.power_changed(countdown());
    s.shell.power_changed(countdown());
    {
        let posted = s.front.posted.lock().unwrap();
        assert!(posted[0].title.shown().starts_with("Dyno is about to") && posted[0].body.shown().contains("choose Cancel"));
        assert_eq!(posted[0].system, None, "no switch holds it back");
    }
    let posted: Vec<_> = s
        .front
        .posted
        .lock()
        .unwrap()
        .iter()
        .map(|n| (n.severity, n.cause.clone()))
        .collect();
    let critical = paddock_health::notify::centre::NoticeSeverity::Critical;
    let cause = format!("dy.power.countdown.{}", i64::MAX / 2);
    assert_eq!(posted, [(critical, cause.clone())]);
    assert!(s.front.over.lock().unwrap().is_empty());
    assert_eq!(s.drew(), ["power menu: countdown only", "power menu: countdown only"]);
    assert_eq!(s.front.take().iter().filter(|p| matches!(p, Push::Power(_))).count(), 2);
    s.shell.power_changed(PowerView::default());
    assert_eq!(
        *s.front.over.lock().unwrap(),
        [cause, format!("dy.power.countdown-may-go-on.{}", i64::MAX / 2)],
        "and its messages go with it"
    );
    assert_eq!(s.drew(), ["power menu: none"]);
}

/// Whoever reads it late must not be told the seconds of its first moment.
#[test]
fn the_message_about_a_countdown_says_when_and_not_how_long() {
    let s = stage();
    let mut view = countdown();
    if let IdleView::Countdown { deadline, .. } = &mut view.idle {
        *deadline = Timestamp(1_760_000_000_000);
    }
    s.shell.power_changed(view);
    let said = s.front.posted.lock().unwrap()[0].body.shown().to_string();
    assert!(said.contains(" at ") && !said.contains("seconds"), "{said}");
    let text = |at| crate::shell::countdown_text("sleep", Timestamp(at), &jiff::tz::TimeZone::UTC);
    assert_eq!(text(1_760_000_000_000), "Dyno will sleep this computer at 08:53:20.");
    assert_eq!(text(i64::MAX), "Dyno will sleep this computer. The time is not known.");
}

/// The person may believe that the computer was shut down. It is said when Dyno opens and when it happens, once, and not days later.
#[test]
fn what_was_planned_and_not_carried_out_is_told_once() {
    use dyno_core::power::timed::{Repeat, TimedAction, TimedEnd, TimedRun, TimedView};
    let now = Timestamp(jiff::Timestamp::now().as_millisecond());
    let run = |ago: i64, end| TimedRun {
        at: now.minus(ago),
        end,
        words: "Nobody could see the warning.".into(),
    };
    let entry = |id: u32, run| TimedAction {
        last_run: Some(run),
        ..TimedAction::new(id, IdleAction::ShutDown, 1410, Repeat::Daily)
    };
    let view = |entries, idle_missed| PowerView {
        timed: TimedView {
            entries,
            idle_missed,
            ..TimedView::default()
        },
        ..PowerView::default()
    };
    let s = stage();
    let titles = || {
        s.front
            .posted
            .lock()
            .unwrap()
            .drain(..)
            .map(|n| n.title.shown().to_string())
            .collect::<Vec<_>>()
    };
    let entries = vec![
        entry(1, run(60_000, TimedEnd::NotShown)),
        entry(2, run(70_000, TimedEnd::Asked)),
        entry(3, run(2 * 24 * 3_600_000, TimedEnd::Missed)),
    ];
    s.shell.power_changed(view(entries.clone(), None));
    assert_eq!(titles(), ["Shut down at 23:30 was not carried out"]);
    s.shell.power_changed(view(entries.clone(), None));
    assert!(titles().is_empty());
    s.shell.power_changed(view(entries, Some(run(1_000, TimedEnd::NotShown))));
    assert_eq!(titles(), ["The idle rule was not carried out"]);
}

/// Two actions can be due at the same time: once the first is stopped, the other one counts. The news that the first is over may be missing.
#[test]
fn another_countdown_has_a_message_of_its_own() {
    let s = stage();
    let ends = |at| {
        let mut view = countdown();
        if let IdleView::Countdown { deadline, .. } = &mut view.idle {
            *deadline = Timestamp(at);
        }
        s.shell.power_changed(view);
    };
    ends(1000);
    ends(2000);
    let posted: Vec<_> = s.front.posted.lock().unwrap().iter().map(|n| n.cause.clone()).collect();
    assert_eq!(posted, ["dy.power.countdown.1000", "dy.power.countdown.2000"]);
    let over = s.front.over.lock().unwrap().clone();
    assert_eq!(over, ["dy.power.countdown.1000", "dy.power.countdown-may-go-on.1000"]);
}

/// The answer can come after the countdown has ended, and then nothing would take the message away again.
#[test]
fn a_countdown_that_is_over_does_not_go_on() {
    let s = stage();
    let said = || {
        s.shell
            .countdown_not_stopped("It gave no answer.")
            .map(|n| n.title.shown().to_string())
    };
    assert_eq!(said(), None);
    s.shell.power_changed(countdown());
    assert_eq!(said().as_deref(), Some("The countdown may go on"));
    s.shell.power_changed(PowerView::default());
    assert_eq!(said(), None);
}

/// Quiet hours and the limits of messages let only critical ones through.
#[test]
fn a_critical_alarm_stays_critical() {
    use dyno_core::health::Severity::{Critical, Info, Warning};
    use paddock_health::notify::centre::NoticeSeverity as Said;
    for (alarm, said) in [(Info, Said::Info), (Warning, Said::Warning), (Critical, Said::Critical)] {
        assert_eq!(crate::shell::notice_severity(alarm), said);
    }
}

fn job() -> paddock_jobs::wire::WireSnapshot {
    paddock_jobs::wire::WireSnapshot {
        id: 3,
        kind: "scan".into(),
        title: "Scan".into(),
        subject: None,
        state: paddock_jobs::wire::WireState::Done,
        seq: 1,
        elapsed_ms: 0,
        eta_ms: None,
        cancellable: true,
        not_cancellable_reason: None,
    }
}

fn row(id: &str) -> dyno_core::activity::ActivityEntry {
    dyno_core::activity::ActivityEntry {
        id: id.into(),
        at: Timestamp(1),
        kind: dyno_core::activity::ActivityKind::System,
        title: String::new(),
        detail: String::new(),
    }
}

fn scan() -> dyno_core::disk::scan::DiskScanStatus {
    use dyno_core::disk::scan::{DiskScanStatus, DiskTarget, ScanPhase, ScanState};
    DiskScanStatus {
        scan: 4,
        seq: 1,
        name: "C:".into(),
        target: DiskTarget::Volume { id: "C:".into() },
        volume: None,
        state: ScanState::Running,
        phase: ScanPhase::ReadingFolders,
        progress: Default::default(),
        truncated: false,
        unreadable_first: vec![],
        needs_full_disk_access: false,
        items_per_second: None,
        eta_seconds: None,
        hidden_bytes: None,
        scanned_at: None,
        origin: Default::default(),
        changed_bytes: None,
        replaces: None,
        not_saved: None,
    }
}

#[test]
fn the_other_pushes_reach_the_windows_and_the_menu() {
    let s = stage();
    s.shell.wol_changed(WolView {
        enabled: true,
        devices: vec![],
        can_send: dyno_core::power::Capability::Known,
    });
    assert!(s.drew()[0].starts_with("wake menu"));
    s.shell.wakes_changed(dyno_core::power::schedule::WakesView {
        rows: vec![],
        route: dyno_core::power::schedule::WakeRouteState::HelperReady,
    });
    s.shell.disk_volumes(dyno_core::process::ListOrReason::capped(vec![]));
    s.shell.alert(alert("a"));
    s.shell.activity(row("b"));
    s.shell.job(job());
    s.shell.disk_scan(scan());
    let told = s.front.take();
    assert!(
        matches!(&told[..], [Push::Wol(_), Push::Wakes(_), Push::DiskVolumes(_), Push::Alert(_), Push::Activity(b), Push::Job(j), Push::DiskScan(d)]
            if b.id == "b" && j.id == paddock_jobs::JobId(3) && d.scan == 4),
        "{told:?}"
    );
    s.shell.set_keeps_measuring(true);
    assert_eq!(s.drew().last().unwrap(), "keeps measuring: true");
}

/// The agent gave up events that this app was too slow to take: the lists that lost something are read again, oldest first.
#[test]
fn lost_events_are_read_again() {
    let s = stage();
    let agent = s.asks(move |r| match r {
        Request::Activity { .. } => Some(Reply::Activities(vec![row("new"), row("old")])),
        _ => None,
    });
    s.shell.events_lost(LostEvents {
        activity: 2,
        alerts: 0,
        alarms: 0,
    });
    wait_until("both rows came", || s.front.told.lock().unwrap().len() == 2);
    let ids: Vec<String> = s
        .front
        .take()
        .into_iter()
        .map(|p| match p {
            Push::Activity(e) => e.id,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(ids, ["old", "new"]);
    assert_eq!(agent.asked().len(), 1, "the alerts lost nothing");
}

/// The lists that lost something are read again.
#[test]
fn lost_alerts_are_read_again() {
    let s = stage();
    let agent = s.asks(|_| Some(Reply::Alerts(vec![alert("new"), alert("old")])));
    s.shell.events_lost(LostEvents {
        activity: 0,
        alerts: 2,
        alarms: 9,
    });
    // conformance: ordered — the two that came are what is looked at
    wait_until("both alerts came", || s.front.told.lock().unwrap().len() == 2);
    assert!(matches!(&s.front.take()[..], [Push::Alert(a), Push::Alert(b)] if a.id == "old" && b.id == "new"));
    assert!(agent.asked().contains(&Request::Alerts { limit: 100 }));
}

/// An alarm, a job and a disk that came or went may change what the slow widgets show: they are asked for again.
#[test]
fn what_the_slow_widgets_show_is_asked_for_again_after_a_push() {
    type Told = fn(&Shell, paddock_jobs::wire::WireSnapshot);
    let pushes: [(&str, Told); 3] = [
        ("an alarm", |s, _| s.alarm(alarm(false, AlarmState::Active))),
        ("a job", |s, job| s.job(job)),
        ("the disks", |s, _| s.disk_volumes(dyno_core::process::ListOrReason::capped(vec![]))),
    ];
    for (what, push) in pushes {
        let s = stage();
        s.asks(|_| Some(Reply::PopoverValues(JsonOnLink(vec![]))));
        s.shell.live(update(5.0));
        s.shell.popover_shown(true);
        // conformance: ordered — the shell takes the wish back before it sends the answer
        wait_until("the first answer is there", || {
            s.front.told.lock().unwrap().iter().any(|p| matches!(p, Push::PopoverValues(_)))
        });
        assert!(!s.shell.popover_refresh_wanted());
        push(&s.shell, job());
        assert!(s.shell.popover_refresh_wanted(), "after {what}");
    }
}

/// A rule of the user's own for a busy CPU.
fn has_a_rule(s: &Stage) {
    use dyno_core::alarms::custom::{CustomAlertRule, CustomMetric, CustomOp};
    let ruled = Settings {
        custom_alerts: vec![CustomAlertRule {
            id: "busy".into(),
            name: "Busy".into(),
            metric: CustomMetric::CpuTotal,
            op: CustomOp::Above,
            limit: 40.0,
            for_secs: 0,
            severity: Severity::Warning,
            enabled: true,
        }],
        ..Settings::default()
    };
    s.shell.settings_changed(&ruled, &crate::testrig::idle_link(s.tmp.path())).unwrap();
}

/// An icon says "(alarm)" while an alarm of the user's own rule for its metric holds, and not for a rule that raised none.
#[test]
fn an_icon_follows_the_users_rules_and_their_alarms() {
    let s = stage();
    has_a_rule(&s);
    s.shell.live(update(50.0));
    let drawn = s.drew();
    assert!(
        drawn.iter().any(|d| d.starts_with("paint ")) && !drawn.iter().any(|d| d.contains("(alarm)")),
        "{drawn:?}"
    );
    s.shell.alarm(alarm(false, AlarmState::Active));
    // The tray draws at most twice a second, so the next pictures may take a moment.
    wait_until("the icon says alarm", || {
        s.shell.live(update(50.0));
        s.drew().iter().any(|d| d.starts_with("paint ") && d.contains("(alarm)"))
    });
}

/// Until `list` is the answer, the list of the alarms can't be read.
fn alerts_from_the_list(news: impl Fn(&Stage)) {
    let s = stage();
    has_a_rule(&s);
    let ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let is_ready = ready.clone();
    let agent = s.asks(move |asked| match asked {
        Request::Alarms { filter } => {
            assert_eq!(filter.states, [AlarmState::Active, AlarmState::Acknowledged]);
            let is_ready = is_ready.load(std::sync::atomic::Ordering::SeqCst);
            Some(Reply::AlarmList(dyno_core::alarms::AlarmList {
                alarms: is_ready.then(|| alarm(false, AlarmState::Active).alarm).into_iter().collect(),
                not_read: (!is_ready).then(|| "The store is locked.".into()).into_iter().collect(),
                tries_again: !is_ready,
            }))
        }
        _ => Some(Reply::Ok),
    });
    news(&s);
    wait_until("the list was asked for", || {
        agent.asked().iter().any(|r| matches!(r, Request::Alarms { .. }))
    });
    assert!(!s.drew().iter().any(|d| d.contains("(alarm)")), "it is not known yet");
    ready.store(true, std::sync::atomic::Ordering::SeqCst);
    // One that failed is tried again with the next reading.
    wait_until("the icon says alarm", || {
        s.shell.live(update(5.0));
        s.drew().iter().any(|d| d.starts_with("paint ") && d.contains("(alarm)"))
    });
    let asked = agent.asked().len();
    s.shell.live(update(5.0));
    assert_eq!(agent.asked().len(), asked, "it is asked for once");
}

/// News tells only what changes. What began while nobody listened is in the list.
#[test]
fn lost_alarm_news_is_read_again() {
    alerts_from_the_list(|s| {
        s.shell.events_lost(LostEvents {
            activity: 0,
            alerts: 0,
            alarms: 3,
        });
    });
}

/// 846: a saved alarm that is damaged stays so. The others are known, so a mark goes when its alarm is over, and nobody asks for ever.
#[test]
fn a_damaged_alarm_neither_keeps_a_mark_nor_has_the_list_asked_for_again() {
    let s = stage();
    has_a_rule(&s);
    let agent = s.asks(|asked| match asked {
        Request::Alarms { .. } => Some(Reply::AlarmList(dyno_core::alarms::AlarmList {
            alarms: vec![],
            not_read: vec!["One saved alarm is damaged.".into()],
            tries_again: false,
        })),
        _ => Some(Reply::Ok),
    });
    s.shell.alarm(alarm(false, AlarmState::Active));
    assert_eq!(s.shell.alarmed().len(), 1);
    // That it is over was among the news that got lost.
    s.shell.events_lost(LostEvents {
        activity: 0,
        alerts: 0,
        alarms: 1,
    });
    wait_until("the mark is gone", || s.shell.alarmed().is_empty());
    assert!(!s.shell.asks_for_alarms_again(), "written before the mark goes");
    for _ in 0..3 {
        s.shell.live(update(5.0));
    }
    let lists = agent.asked().iter().filter(|r| matches!(r, Request::Alarms { .. })).count();
    assert_eq!(lists, 1);
}

/// 851: the thread that reads the list says whether it has to be read again. It may have ended before whoever started it goes on.
#[test]
fn what_a_fast_reading_of_the_alarms_says_is_not_written_over() {
    use crate::background::in_test::{with, Start};
    let s = stage();
    let agent = s.asks(|asked| match asked {
        Request::Alarms { .. } => Some(Reply::AlarmList(dyno_core::alarms::AlarmList {
            alarms: vec![],
            not_read: vec!["The store is locked.".into()],
            tries_again: true,
        })),
        _ => Some(Reply::Ok),
    });
    s.shell.alarm(alarm(false, AlarmState::Active));
    let lists = || agent.asked().iter().filter(|r| matches!(r, Request::Alarms { .. })).count();
    let lost = LostEvents {
        activity: 0,
        alerts: 0,
        alarms: 1,
    };
    with(Start::Never, || s.shell.events_lost(lost));
    assert!(lists() == 0 && s.shell.asks_for_alarms_again(), "the thread didn't start");
    with(Start::Never, || s.shell.live(update(5.0)));
    assert!(lists() == 0 && s.shell.asks_for_alarms_again(), "nor did the next one");
    for n in 1..3 {
        with(Start::EndsFirst, || s.shell.live(update(5.0)));
        assert_eq!(lists(), n);
        assert!(s.shell.asks_for_alarms_again(), "the agent tries again, so another answer can come");
        assert_eq!(s.shell.alarmed().len(), 1, "what was known stays while nothing can be read");
    }
}

/// The same with the real agent, whose answer the made-up one above only repeats.
#[gpui::test]
fn the_icons_mark_the_alarms_of_the_real_list(cx: &mut gpui::TestAppContext) {
    use dyno_core::alarms::feed::{from_threshold, Condition, Observation};
    let stage = crate::app::tests::Stage::new(cx);
    let shell = stage.shell();
    assert_eq!(shell.alarmed(), []);
    // At its next sample the agent would end the alarm again, because no rule of the settings has this name.
    let held = stage.agent.fake.hold_samples();
    assert!(held.wait_parked(paddock_testkit::HANG_GUARD), "the agent waits for the sensors");
    {
        let shared = stage.agent.shared();
        let mut core = dyno_agent::agent::lock(&shared.core);
        let core = &mut *core;
        let memory = Observation {
            title: "Memory is over its limit".into(),
            metric: Some(Metric::Memory),
            ..from_threshold("memory", Condition::Holds)
        };
        // Nobody is told of it.
        assert_eq!(core.alarms.observe(&core.store, memory, dyno_agent::agent::now()).len(), 1);
    }
    shell.events_lost(LostEvents {
        activity: 0,
        alerts: 0,
        alarms: 1,
    });
    stage.until("the icon marks it", || shell.alarmed() == [Metric::Memory]);
    let said = "alarms that hold, read from the agent: 1; the icons mark Memory";
    assert!(crate::logging::testlog::lines().iter().any(|line| line.contains(said)));
    // The agent ends it now, and that is newer than the list.
    drop(held);
    stage.until("the mark is gone", || shell.alarmed().is_empty());
}

/// "Keep awake" is in the tray menu while its setting is on.
#[test]
fn the_menu_has_keep_awake_while_its_setting_is_on() {
    let s = stage();
    s.shell.power_changed(PowerView::default());
    assert_eq!(s.drew(), ["power menu: none"]);
    let mut on = Settings::default();
    (on.power.keep_awake.enabled, on.power.keep_awake.tray_item) = (true, true);
    let link = crate::testrig::idle_link(s.tmp.path());
    s.shell.settings_changed(&on, &link).unwrap();
    assert_eq!(s.drew().last().unwrap(), "power menu: keep awake");
    on.power.keep_awake.tray_item = false;
    s.shell.settings_changed(&on, &link).unwrap();
    assert_eq!(s.drew().last().unwrap(), "power menu: none");
}

/// A saved layout and an edited one both change what the popup shows.
#[test]
fn the_popup_follows_its_layout() {
    use dyno_core::widgets::{edit_layout, SurfaceEdit};
    let shows = |s: &Stage| s.shell.popover_snapshot().placements.iter().any(|p| p.id.as_str() == "cpu-memory");
    let mut without = Settings::default();
    let remove = paddock_widgets::Edit::Remove {
        id: paddock_widgets::PlacementId::new("cpu-memory").unwrap(),
    };
    let view = edit_layout(&mut without, SurfaceEdit::Popover(remove), None).unwrap();
    let s = stage();
    s.shell.live(update(5.0));
    assert!(shows(&s));
    let link = crate::testrig::idle_link(s.tmp.path());
    s.shell.settings_changed(&without, &link).unwrap();
    assert!(!shows(&s), "the settings");
    let s = stage();
    s.asks(move |_| Some(Reply::WidgetLayout(Box::new(view.clone()))));
    s.shell.live(update(5.0));
    s.shell.widget_layout_changed(DynoSurface::Popover);
    wait_until("the popup follows the edit", || !shows(&s));
}

/// An edited layout is told to the windows, and the shell reads what it draws itself.
#[test]
fn an_edited_layout_of_the_menu_bar_is_read_and_drawn() {
    use dyno_core::widgets::{edit_layout, SurfaceEdit};
    let mut settings = Settings::default();
    let remove = paddock_widgets::Edit::Remove {
        id: paddock_widgets::PlacementId::new("number-2").unwrap(),
    };
    let view = edit_layout(&mut settings, SurfaceEdit::MenuBar(remove), None).unwrap();
    // Saved settings that hold another layout.
    let s = stage();
    let link = crate::testrig::idle_link(s.tmp.path());
    s.shell.settings_changed(&settings, &link).unwrap();
    assert!(s.drew().contains(&"sync 3".to_string()));
    // An edit.
    let s = stage();
    let agent = s.asks(move |_| Some(Reply::WidgetLayout(Box::new(view.clone()))));
    s.shell.widget_layout_changed(DynoSurface::MenuBar);
    // conformance: ordered — the windows are told before the layout is read
    wait_until("the icons follow", || noted(&s.drawn).contains(&"sync 3".to_string()));
    assert!(matches!(s.front.take()[..], [Push::WidgetLayout(DynoSurface::MenuBar)]));
    s.shell.widget_layout_changed(DynoSurface::Dashboard);
    assert!(matches!(s.front.take()[..], [Push::WidgetLayout(DynoSurface::Dashboard)]));
    assert_eq!(agent.asked().len(), 1, "the shell draws nothing of the dashboard");
}

// ------------------------------------------------------------------------------------------------------- the tray menu

#[test]
fn an_entry_of_the_tray_menu_reaches_the_agent() {
    use crate::tray_menu::{chosen, Act};
    let s = stage();
    // Nobody to ask: nothing happens, and the app goes on.
    assert_eq!(chosen("dy.awake.stop", &s.shell), None);
    let agent = s.asks(|_| Some(Reply::Ok));
    for id in [
        crate::power_menu::STOP,
        crate::power_menu::CANCEL_IDLE,
        crate::power_menu::SNOOZE_IDLE,
    ] {
        assert_eq!(chosen(id, &s.shell), None);
    }
    chosen(&format!("{}5", crate::wol_menu::PREFIX), &s.shell);
    wait_until("all four were asked", || agent.asked().len() == 4);
    for want in [
        Request::PowerStopKeepAwake,
        Request::PowerIdleCancel,
        Request::PowerIdleSnooze { minutes: 30 },
        Request::WolWake { id: 5, test: false },
    ] {
        assert!(agent.asked().contains(&want), "{want:?}");
    }
    chosen(crate::wol_menu::MANAGE, &s.shell);
    assert!(matches!(s.front.take()[..], [Push::Navigate(Navigate::Page(Page::Power))]));
    assert_eq!(chosen(crate::quit::QUIT_STOP_ID, &s.shell), Some(Act::QuitAndStop));
    assert_eq!(agent.asked().len(), 4);
}

/// The menu closes at the click. What did not work has to say so somewhere, also when the agent's answer takes a while.
#[test]
fn what_the_tray_menu_could_not_do_is_said() {
    for (entry, title) in [
        (crate::power_menu::CANCEL_IDLE, "The countdown may go on"),
        (crate::power_menu::SNOOZE_IDLE, "The countdown may go on"),
        (crate::power_menu::STOP, "Keep awake was not turned off"),
    ] {
        let s = stage();
        s.shell.power_changed(countdown());
        let before = s.front.posted.lock().unwrap().len();
        let (answers, waits) = std::sync::mpsc::channel::<()>();
        let waits = Mutex::new(waits);
        // The answer comes only after the click is over.
        s.asks(move |_| waits.lock().unwrap().recv().ok().and(None));
        s.shell.power_menu_chosen(entry);
        answers.send(()).unwrap();
        let new = || s.front.posted.lock().unwrap()[before..].to_vec();
        wait_until("it is said", || !new().is_empty());
        let titles: Vec<_> = new().iter().map(|n| n.title.shown().to_string()).collect();
        assert_eq!(titles, [title], "{entry}");
    }
}

/// "Keep the display on" is only a choice for the next start: the menu is drawn again and the agent isn't asked.
#[test]
fn the_display_tick_changes_the_menu_and_the_next_request() {
    use dyno_core::power::awake::{AwakeScope, AwakeSpec};
    let s = stage();
    let agent = s.asks(|_| Some(Reply::Ok));
    s.shell.power_menu_chosen(crate::power_menu::DISPLAY);
    assert_eq!(s.drew(), ["power menu: none"]);
    s.shell.power_menu_chosen("dy.awake.busy.cpu");
    wait_until("the agent was asked", || agent.asked().len() == 1);
    assert!(
        matches!(
            agent.asked()[0],
            Request::PowerKeepAwake {
                spec: AwakeSpec {
                    scope: AwakeScope::SystemAndDisplay,
                    ..
                }
            }
        ),
        "{:?}",
        agent.asked()
    );
}

// ------------------------------------------------------------------------------------------------------- start at login

/// The first settings register the service once; the same settings again change nothing.
#[test]
fn the_first_settings_run_the_first_registration_once() {
    let s = stage();
    crate::testrig::at_login(&s.tmp.path().join("data"));
    s.saves(true).unwrap();
    let log = noted(&s.login.log);
    assert_eq!(log.iter().filter(|l| l.contains("install")).count(), 1, "{log:?}");
    s.saves(true).unwrap();
    assert_eq!(noted(&s.login.log), log);
}

/// With the switch off, a login item that an interrupted change left behind goes at the start (Windows has its own repair).
#[cfg(not(windows))]
#[test]
fn a_login_item_that_outlived_the_switch_goes() {
    let s = stage();
    s.saves(false).unwrap();
    assert!(
        noted(&s.login.log).contains(&"app item false".to_string()),
        "{:?}",
        noted(&s.login.log)
    );
}

/// A changed switch is a job in the Jobs view, and the save returns before it is done.
#[test]
fn a_changed_switch_is_a_job_and_ends_as_one() {
    let s = stage();
    s.saves(true).unwrap();
    s.saves(false).unwrap();
    wait_until("the service was removed", || {
        noted(&s.login.log).contains(&"service uninstall".to_string())
    });
    wait_until("the job ended", || s.jobs.snapshots().iter().all(|j| j.state.is_terminal()));
    let ids: Vec<u64> = s.jobs.snapshots().iter().map(|j| j.id.0).collect();
    assert_eq!(ids, [APP_JOB_ID_BASE], "never the id of one of the agent's jobs");
    // The value held: the same save again starts no second job.
    s.saves(false).unwrap();
    assert_eq!(s.jobs.snapshots().len(), 1);
}

/// A change that failed puts the old value back, so the same save tries it again.
#[test]
fn a_switch_that_failed_can_be_saved_again() {
    let s = stage();
    s.saves(true).unwrap();
    *s.login.fails.lock().unwrap() = Some("launchd said no".into());
    s.saves(false).unwrap();
    wait_until("the first try ended", || {
        s.jobs
            .snapshots()
            .iter()
            .any(|j| matches!(j.state, paddock_jobs::JobState::Failed { .. }))
    });
    s.saves(false).unwrap();
    wait_until("the second try ran", || s.jobs.snapshots().len() == 2);
}

/// Cancel in the Jobs view ends the registration that hangs, and Quit does too.
#[test]
fn a_switch_that_hangs_ends_with_cancel_and_with_quit() {
    for quit in [false, true] {
        // Without a marker there is no first run, which would wait too.
        let s = stage_with(|login| FakeLogin {
            waits: true,
            marker: None,
            ..login
        });
        s.saves(false).unwrap();
        s.saves(true).unwrap();
        wait_until("the registration hangs", || {
            noted(&s.login.log).contains(&"service install".to_string())
        });
        if quit {
            s.ops.quit();
        } else {
            let id = s.jobs.snapshots()[0].id;
            s.jobs.cancel(id);
        }
        wait_until("the job ended", || s.jobs.snapshots().iter().all(|j| j.state.is_terminal()));
    }
}

/// What was asked is recorded before the change is done, so the opposite switch in between is not taken for "nothing changed".
#[test]
fn a_switch_turned_back_while_the_first_change_hangs_is_done_next() {
    let s = stage_with(|login| FakeLogin {
        waits: true,
        marker: None,
        ..login
    });
    s.saves(false).unwrap();
    s.saves(true).unwrap();
    wait_until("the registration hangs", || {
        noted(&s.login.log).contains(&"service install".to_string())
    });
    s.saves(false).unwrap();
    s.jobs.cancel(s.jobs.snapshots()[0].id);
    wait_until("the service was removed", || {
        noted(&s.login.log).contains(&"service uninstall".to_string())
    });
}

/// Turned on: the link is asked to look again, and hands its own agent over to the service that now runs one.
#[test]
fn a_switch_turned_on_hands_the_agent_over_to_the_service() {
    // Without a marker there is no first run, which would ask for a look of its own.
    let s = stage_with(|login| FakeLogin { marker: None, ..login });
    let rig = crate::testrig::connected();
    rig.link.set_service_probe(crate::login::LoginSystem::probe(&s.login));
    // The look that belongs to the connection is over (the newest look wins), so only the switch can bring the next one.
    rig.link.refresh_service();
    let now = || rig.link.transitions().current();
    // conformance: ordered — the link started this agent before it was connected, and no service was found that could take over
    wait_until("the link knows that there is no service", || now().changes_answered == 1);
    assert!(rig.link.started_by_this_app());
    s.saves_over(&rig.link, false).unwrap();
    *s.login.state.lock().unwrap() = Ok(crate::link::ServiceState {
        installed: true,
        supervises: true,
        pending: false,
    });
    s.saves_over(&rig.link, true).unwrap();
    wait_until("the link's own agent makes room", || !rig.link.started_by_this_app());
}

/// The link hears that a service is installed now, even when the system does not answer its own look: Quit then leaves the agent running.
#[test]
fn a_switch_turned_on_makes_quit_leave_the_agent_running() {
    let (s, rig) = (stage(), crate::testrig::connected());
    rig.link.set_service_probe(Arc::new(|| Err(crate::link::ServiceNotKnown)));
    s.saves_over(&rig.link, false).unwrap();
    *s.login.state.lock().unwrap() = Ok(crate::link::ServiceState {
        installed: true,
        ..Default::default()
    });
    s.saves_over(&rig.link, true).unwrap();
    // conformance: ordered — the job tells the link before it ends
    wait_until("the job ended", || {
        let jobs = s.jobs.snapshots();
        !jobs.is_empty() && jobs.iter().all(|j| j.state.is_terminal())
    });
    assert!(!rig.link.quit(), "the agent was stopped");
}

/// After Quit has begun a switch is refused, the person is told, and nothing was registered.
#[test]
fn a_switch_after_quit_is_refused() {
    let s = stage();
    s.saves(true).unwrap();
    let before = noted(&s.login.log);
    s.ops.quit();
    assert!(s.saves(false).is_err());
    assert_eq!(noted(&s.login.log), before);
}

// ------------------------------------------------------------------------------------------------------- the connection

/// At each connection the shell reads what it draws itself: the power state, the computers to wake and the settings.
#[test]
fn a_new_connection_reads_what_the_shell_draws() {
    let s = stage();
    let rig = connected_to(s.shell.clone());
    wait_until("the settings were read", || !noted(&s.login.log).is_empty());
    let drawn = s.drew();
    assert!(drawn.iter().any(|d| d.starts_with("power menu")), "{drawn:?}");
    assert!(drawn.iter().any(|d| d.starts_with("wake menu")), "{drawn:?}");
    let told = s.front.take();
    assert!(told.iter().any(|p| matches!(p, Push::Power(_))) && told.iter().any(|p| matches!(p, Push::Wol(_))));
    assert!(
        s.shell.call_agent(Request::Settings).is_ok(),
        "the shell asks this link from now on"
    );
    // The votes go to the link too: an item that shows an app raises what the link asks for.
    s.shell
        .set_items(vec![ItemSpec::new("p", Metric::Process("busy".into()), Glyph::Number)]);
    assert_eq!(rig.link.wanted_detail(), LiveDetail::Summary);
}

/// An AppImage may lie in another place at each start, or have the next version's name.
#[test]
fn at_the_start_the_login_entry_follows_an_appimage_that_was_moved() {
    for (in_appimage, on, follows) in [(true, true, true), (true, false, false), (false, true, false)] {
        let s = stage_with(|login| FakeLogin { in_appimage, ..login });
        s.saves(on).unwrap();
        let did = |what: &str| crate::testrig::noted(&s.login.log).iter().any(|l| l == what);
        assert_eq!(did("app item follow"), follows, "in an AppImage: {in_appimage}, on: {on}");
    }
}

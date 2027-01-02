//! The shell's glue between the agent link and the OS: what the agent pushes reaches the windows ([`Front`]) and the tray's pixels, and
//! saved settings drive the tray style and the start-at-login registrations.

use crate::background;
use crate::dto::AgentStatus;
use crate::front::{Front, Push};
use crate::health::Hub;
use crate::link::{ask_for, Agent, AgentLink, LiveVotes, Sink};
use crate::logging;
use crate::login::{self, LoginSystem};
use crate::pages::saved::change_with;
use crate::popover::{Ask, PopoverModel};
use crate::pulse::{Pulse, Reading};
use crate::tray_model::TipState;
use crate::tray_model::{items_from_settings, parse_items, Throttle, TrayItems};
use dyno_core::activity::ActivityEntry;
use dyno_core::alarms::AlarmState;
use dyno_core::alerts::Alert;
use dyno_core::protocol::{LiveDetail, LiveUpdate, Reply, Request};
use dyno_core::settings::Settings;
use dyno_core::time::Timestamp;
use dyno_core::widgets::popover_values::{Page, PopoverState, PopoverSurfaceValues};
use dyno_core::widgets::{DynoSurface, MenuBarItem, SurfaceView};
use dyno_core::widgets::{MetricReading, ReadingQuery};
use paddock_widgets::Placement;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Wall-clock milliseconds since the epoch (the edge of the app: pure code gets the time as an argument).
fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// The icons are redrawn at most this often (and only when their picture changed).
const TRAY_INTERVAL: Duration = Duration::from_millis(500);
/// The menu bar's own voice in the link's live-detail votes (beside the windows').
pub const MENU_BAR_VOTER: &str = "menu-bar";
/// The popup's: it shows the busiest apps, which come slowly while nobody looks.
const POPUP_VOTER: &str = "popup";
/// One line in the log per this many live updates (the log shows that data flows, without filling up).
const LOG_EVERY: u64 = 60;

/// How serious the message about an alarm is. A critical one passes quiet hours, so it stays critical.
pub(crate) fn notice_severity(alarm: dyno_core::health::Severity) -> paddock_health::notify::centre::NoticeSeverity {
    use dyno_core::health::Severity;
    use paddock_health::notify::centre::NoticeSeverity;
    match alarm {
        Severity::Info => NoticeSeverity::Info,
        Severity::Warning => NoticeSeverity::Warning,
        Severity::Critical => NoticeSeverity::Critical,
    }
}

/// The metrics with an alarm, for the log. The names of programs and counters are the user's own, so they stay out.
fn marked(metrics: &[dyno_core::widgets::Metric]) -> String {
    use dyno_core::widgets::Metric;
    let names = metrics.iter().map(|m| match m {
        Metric::Process(_) => "a program".to_owned(),
        Metric::PerfCounter(_) => "a counter".to_owned(),
        m => format!("{m:?}"),
    });
    let names: Vec<String> = names.collect();
    if names.is_empty() {
        "nothing".into()
    } else {
        names.join(", ")
    }
}

/// The notice an alarm becomes in the shell's centre: its severity, title and detail, keyed by the alarm's condition so a
/// repeat updates the message instead of adding another.
pub fn alarm_notice(alarm: &dyno_core::alarms::Alarm) -> paddock_health::notify::centre::NewNotice {
    use paddock_health::notify::centre::{NewNotice, NoticeScope};
    let mut notice = NewNotice::new(
        format!("dy.alarm.{}", alarm.key),
        crate::pages::messages::ALARMS,
        notice_severity(alarm.severity),
        alarm.title.clone(),
        NoticeScope::App,
    );
    notice.body = alarm.detail.clone().into();
    notice
}

/// The kinds of the messages about a countdown. Each says what is about to happen, so none outlives the program.
pub(crate) const COUNTDOWNS: [&str; 2] = ["dy.power.countdown", "dy.power.countdown-may-go-on"];

/// What the message about the countdown that ends then is known by. Each has a cause of its own, because the system shows only one message
/// for each cause in half a minute, and two can begin sooner after each other.
fn countdown_cause(deadline: Timestamp) -> String {
    format!("{}.{}", COUNTDOWNS[0], deadline.millis())
}

/// What the message is known by that this countdown may go on.
fn may_go_on_cause(deadline: Timestamp) -> String {
    format!("{}.{}", COUNTDOWNS[1], deadline.millis())
}

/// When the countdown that runs is over. `None`: none runs.
fn countdown_end(view: &dyno_core::power::PowerView) -> Option<Timestamp> {
    match view.idle {
        dyno_core::power::idle::IdleView::Countdown { deadline, .. } => Some(deadline),
        _ => None,
    }
}

/// The kind of its button, which stops the countdown.
pub(crate) const STOP_COUNTDOWN: &str = "dy.power.stop-countdown";

/// A message about the countdown to sleep or shut down. It is critical, so neither quiet hours nor other messages hold it back.
fn countdown_notice(cause: String, title: &str, text: String) -> paddock_health::notify::centre::NewNotice {
    use paddock_health::notify::centre::{NewNotice, NoticeAction, NoticeScope, NoticeSeverity};
    NewNotice::new(
        cause,
        crate::pages::messages::POWER,
        NoticeSeverity::Critical,
        title,
        NoticeScope::App,
    )
    .body(text)
    .primary(NoticeAction::new(STOP_COUNTDOWN))
}

/// So long after it, a planned action that was not carried out is still told.
const TOLD_FOR_MS: i64 = 24 * dyno_core::time::HOUR;

/// What was planned and not carried out, as far as `before` didn't say it already: the person may believe that the computer is off.
fn not_carried_out(
    before: Option<&dyno_core::power::PowerView>,
    view: &dyno_core::power::PowerView,
    now: Timestamp,
) -> Vec<paddock_health::notify::centre::NewNotice> {
    use paddock_health::notify::centre::{NewNotice, NoticeScope, NoticeSeverity};
    let runs = |view: &dyno_core::power::PowerView| {
        let timed = view.timed.entries.iter().filter_map(|e| Some((e.title(), e.last_run.clone()?)));
        let idle = view.timed.idle_missed.clone().map(|run| ("The idle rule".to_owned(), run));
        timed.chain(idle).collect::<Vec<_>>()
    };
    let known = before.map(runs).unwrap_or_default();
    let new = runs(view).into_iter().filter(|run| !known.contains(run));
    new.filter(|(_, run)| run.end.is_news() && now.since(run.at) < TOLD_FOR_MS)
        .map(|(title, run)| {
            let cause = format!("dy.power.not-done.{}", run.at.millis());
            let title = format!("{title} was not carried out");
            NewNotice::new(
                cause,
                crate::pages::messages::POWER,
                NoticeSeverity::Warning,
                title,
                NoticeScope::App,
            )
            .body(run.words)
        })
        .collect()
}

/// When it happens, as a time of day: the message stays as it is while the seconds run, and may be read much later.
pub(crate) fn countdown_text(verb: &str, deadline: Timestamp, zone: &jiff::tz::TimeZone) -> String {
    match crate::power_menu::clock_time(deadline, zone) {
        Some(at) => format!("Dyno will {verb} this computer at {at}."),
        None => format!("Dyno will {verb} this computer. The time is not known."),
    }
}

/// Said when the person wanted to stop the countdown and no answer says that it worked, with the reason `why`.
fn may_still_count(deadline: Timestamp, why: &str) -> paddock_health::notify::centre::NewNotice {
    let text = format!("It is not known whether it was stopped. {why}");
    countdown_notice(may_go_on_cause(deadline), "The countdown may go on", text)
}

/// What the message is known by that an entry of the tray menu did not work. There is one, because the last click is what counts.
const MENU_CAUSE: &str = "dy.tray-menu.failed";

/// The person chose this in the tray menu, and nothing happened.
fn menu_failed(title: &str, why: &str) -> paddock_health::notify::centre::NewNotice {
    use paddock_health::notify::centre::{NewNotice, NoticeScope, NoticeSeverity};
    NewNotice::new(
        MENU_CAUSE,
        crate::pages::messages::ICON_MENU,
        NoticeSeverity::Error,
        title,
        NoticeScope::App,
    )
    .body(why.to_string())
}

const NOT_CONNECTED: &str = "Dyno is not connected to its agent. Try again in a moment.";

/// The tray items in the agent's saved settings file: the layout the person made. A missing, unreadable or damaged file gives the
/// defaults, so a start never waits for the agent and a custom layout never flashes the default items first.
pub fn saved_items(settings_file: &std::path::Path) -> Vec<crate::tray_model::ItemSpec> {
    let (settings, _) = dyno_agent::files::load(settings_file, dyno_core::settings::parse);
    initial_items(&settings.unwrap_or_default().menu_bar.layout().placements)
}

/// The tray items: the menu bar layout the agent keeps, or the comma-separated `DYNO_TRAY_ITEMS` (development and
/// measurements).
pub fn initial_items(placements: &[Placement<MenuBarItem>]) -> Vec<crate::tray_model::ItemSpec> {
    let from_env = std::env::var("DYNO_TRAY_ITEMS").map(|t| parse_items(&t)).unwrap_or_default();
    if from_env.is_empty() {
        items_from_settings(placements)
    } else {
        from_env
    }
}

/// What the shell draws in the tray ([`crate::tray_edge::Edge`]). Every function may be called from any thread; whoever draws brings the work to the thread the system asks for.
pub trait TrayPixels: Send + Sync {
    /// The tray items changed. `initial` is what each new icon shows until its first reading.
    fn sync_items(&self, specs: &[crate::tray_model::ItemSpec], initial: &[(String, crate::tray_model::Frame)]);
    /// Draws one item's frame.
    fn paint(&self, item: &str, frame: &crate::tray_model::Frame);
    /// Shows that the agent is not connected.
    fn show_disconnected(&self, frames: &[(String, crate::tray_model::Frame)]);
    /// The tray menu's Keep awake entries follow `menu` (`None`: the menu has none).
    fn set_power_menu(&self, menu: Option<&crate::power_menu::Menu>);
    /// The tray menu's Wake submenu follows `menu` (`None`: the menu has none).
    fn set_wol_menu(&self, menu: Option<&crate::wol_menu::Menu>);
    /// The tray menus' Quit says whether the agent keeps measuring after it.
    fn set_keeps_measuring(&self, keeps: bool);
}

/// The first id of the app's own jobs (the Start-at-login switch). The agent's jobs, which the Jobs view lists with them,
/// count from 1, so the two never share an id.
pub(crate) const APP_JOB_ID_BASE: u64 = 0x4c4f_4749_4e00;

/// The shell's state shared by the link, the commands and the tray.
pub struct Shell {
    front: Arc<dyn Front>,
    pixels: Arc<dyn TrayPixels>,
    /// The app's own jobs (the Start-at-login switch).
    jobs: Arc<paddock_jobs::JobRegistry>,
    /// The service operations that Quit stops.
    ops: Arc<crate::service_ops::ServiceOps>,
    /// Start at login, as this system does it.
    login: Arc<dyn LoginSystem>,
    tray: Mutex<TrayItems>,
    throttle: Mutex<Throttle>,
    /// Updates received since the shell started.
    updates: AtomicU64,
    /// `launchAtLogin` as last applied (None until the agent has told us).
    launch_at_login: Arc<Mutex<Option<bool>>>,
    #[cfg(test)]
    knows_the_agent: AtomicBool,
    /// Applies the Start-at-login switch off the calling thread.
    login_switch: login::SwitchWorker,
    /// The last agent status, replayed to windows that opened after it was pushed.
    status: Mutex<Option<AgentStatus>>,
    /// `notifications` as last read from the settings (desktop notifications for new alarms).
    notifications: std::sync::atomic::AtomicBool,
    /// How often the settings want a reading, in milliseconds.
    sampling_ms: std::sync::atomic::AtomicU32,
    /// The service health of the agent link (the status bar chip).
    hub: Hub,
    /// The tray popup's values (family ADR 0035 §5).
    popover: Mutex<PopoverModel>,
    /// The agent, for the requests the shell itself makes (layouts, popup values, the tray menu).
    agent: Mutex<Option<Arc<dyn Agent>>>,
    /// Where the menu bar's live-detail wish goes (the link once connected).
    votes: Mutex<Option<Arc<dyn LiveVotes>>>,
    /// A `PopoverValues` request is out (one at a time).
    asking: AtomicBool,
    /// This shell, for the threads that answer later.
    me: Weak<Shell>,
    /// The newest live update, whatever the connection (the dashboard's and the previews' readings).
    last_live: Mutex<Option<LiveUpdate>>,
    /// When `last_live` arrived, on `clock` (milliseconds); `u64::MAX` before the first.
    last_live_at: std::sync::atomic::AtomicU64,
    /// The one place that judges whether what the agent sends is current, on `clock`.
    pulse: Mutex<Pulse>,
    /// A test holds the agent back: none of its readings comes, and its news of an alarm, a job or the drives makes no wish for the popup.
    #[cfg(test)]
    pub(crate) shut: Mutex<bool>,
    /// The injected clock (the tray's away delay and how old a reading served to an MCP client may be).
    clock: Arc<dyn paddock_jobs::Clock>,
    /// A page that the main window was asked to open and has not taken yet (a window that is still being
    /// created misses the event, so it asks for this when it starts).
    navigation: Mutex<Option<Page>>,
    /// Connection to first live update, for the login-start log.
    first_data: crate::first_data::FirstData,
    /// The open alarms that name a metric, by alarm id: a tray item whose metric an alarm rule covers shows its alert exactly
    /// while one of these is open.
    open_alarms: Mutex<crate::tray_look::OpenAlarms>,
    /// The delay before the tray items show the agent is away (on the injected clock).
    away: crate::tray_away::AwayTimer,
    /// The agent's last power view (the tray's Keep awake entries follow it).
    power: Arc<Mutex<Option<dyno_core::power::PowerView>>>,
    /// `power.keepAwake.trayItem` and `.display` as last read from the settings.
    power_tray: AtomicBool,
    power_display: AtomicBool,
    power_keep: Mutex<dyno_core::power::settings::KeepAwakeSettings>,
    /// The programs that the tray menu offers to stay awake for.
    programs: Mutex<crate::power_menu::Programs>,
    /// The list of the alarms is being read; a second reading waits.
    reads_alarms: Mutex<()>,
    /// It could not be read, so it is not known which alarms hold. The next reading of the agent tries it again.
    alarms_due: AtomicBool,
    /// Why open alarms were missing in the last list. Empty: none was.
    alarms_missing: Mutex<String>,
    /// Whether the agent goes on after a plain Quit. `None`: not known yet.
    keeps_measuring: Mutex<Option<bool>>,
}

/// The oldest live update an MCP client may be given: three times the slowest pace the agent keeps with no window open (the
/// unwatched process interval, which the live update carries), so a stopped agent is never read as the current state.
pub const MAX_LIVE_AGE_MS: u64 = 3 * dyno_core::sampling::UNWATCHED_PROCESS_MS as u64;

/// What a reading tool gets: the newest live update when the agent is connected and the update is recent enough (`age_ms` is how
/// long ago it arrived, `None` before the first), else the words for the client. Pure, so the age bound is tested directly.
pub fn fresh_live(connected: bool, last: Option<LiveUpdate>, age_ms: Option<u64>) -> Result<LiveUpdate, String> {
    if !connected {
        return Err("Dyno is not connected to its agent, so it has no current readings; try again in a moment.".into());
    }
    match (last, age_ms) {
        (Some(update), Some(age)) if age <= MAX_LIVE_AGE_MS => Ok(update),
        (Some(_), Some(age)) => Err(format!(
            "Dyno's newest readings are {} seconds old, so they are not shown as current; try again in a moment.",
            age / 1000
        )),
        _ => Err("Dyno has not received readings from its agent yet; try again in a moment.".into()),
    }
}

/// What the shell works with.
pub struct Parts {
    /// The windows.
    pub front: Arc<dyn Front>,
    /// Draws the tray.
    pub pixels: Arc<dyn TrayPixels>,
    /// Where the agent link's state is shown (the status bar chip).
    pub hub: Hub,
    /// The app's own jobs, which the Jobs view lists with the agent's.
    pub jobs: Arc<paddock_jobs::JobRegistry>,
    /// The service operations that Quit stops.
    pub ops: Arc<crate::service_ops::ServiceOps>,
    /// Start at login, as this system does it.
    pub login: Arc<dyn LoginSystem>,
    /// What the tray shows from the first moment ([`saved_items`]).
    pub items: Vec<crate::tray_model::ItemSpec>,
    /// The time.
    pub clock: Arc<dyn paddock_jobs::Clock>,
}

impl Shell {
    /// The shell over its parts.
    pub fn new(parts: Parts) -> Arc<Shell> {
        let Parts {
            front,
            pixels,
            hub,
            jobs,
            ops,
            login,
            items,
            clock,
        } = parts;
        jobs.start_ids_at(APP_JOB_ID_BASE);
        let usual = Duration::from_millis(Settings::default().sampling.interval_ms.into());
        let pulse = Pulse::new(clock.monotonic(), usual);
        Arc::new_cyclic(|me| Shell {
            front,
            pixels,
            jobs,
            ops,
            login,
            tray: Mutex::new(TrayItems::new(items, crate::tray_model::Env::native())),
            open_alarms: Mutex::new(Default::default()),
            away: crate::tray_away::AwayTimer::new(clock.clone()),
            clock,
            last_live_at: std::sync::atomic::AtomicU64::new(u64::MAX),
            #[cfg(test)]
            shut: Mutex::default(),
            pulse: Mutex::new(pulse),
            throttle: Mutex::new(Throttle::new(TRAY_INTERVAL)),
            updates: AtomicU64::new(0),
            launch_at_login: Arc::new(Mutex::new(None)),
            #[cfg(test)]
            knows_the_agent: AtomicBool::new(false),
            login_switch: login::SwitchWorker::default(),
            status: Mutex::new(None),
            notifications: std::sync::atomic::AtomicBool::new(true),
            sampling_ms: std::sync::atomic::AtomicU32::new(Settings::default().sampling.interval_ms),
            hub,
            popover: Mutex::new(PopoverModel::default()),
            agent: Mutex::new(None),
            votes: Mutex::new(None),
            asking: AtomicBool::new(false),
            me: me.clone(),
            last_live: Mutex::new(None),
            navigation: Mutex::new(None),
            first_data: crate::first_data::FirstData::default(),
            power: Arc::default(),
            power_tray: AtomicBool::new(false),
            power_display: AtomicBool::new(false),
            power_keep: Mutex::new(Default::default()),
            programs: Mutex::default(),
            reads_alarms: Mutex::default(),
            alarms_due: AtomicBool::new(false),
            alarms_missing: Mutex::default(),
            keeps_measuring: Mutex::new(None),
        })
    }

    /// Whom the shell asks from now on (the link at connect; a scripted agent in tests).
    pub fn use_agent(&self, agent: Arc<dyn Agent>) {
        *lock(&self.agent) = Some(agent);
    }

    /// Where the menu bar's live-detail wish goes from now on (the link at connect; a fake in tests).
    pub fn use_votes(&self, votes: Arc<dyn LiveVotes>) {
        *lock(&self.votes) = Some(votes);
    }

    /// Makes the icons of the saved items, with the pictures for "nothing is known yet"; the first live update replaces them. The start
    /// calls this once: later the icons follow only a change ([`Shell::set_items`]), and at a normal start nothing has changed.
    pub fn make_first_icons(&self) {
        self.sync_icons(&mut lock(&self.tray));
    }

    /// Whoever changes what the tray shows holds `tray` until it is handed over, so an older state never comes after a newer one.
    fn sync_icons(&self, tray: &mut TrayItems) {
        let initial = tray.unavailable_frames(crate::tray_edge::dark_taskbar(), &TipState::AgentAway);
        self.pixels.sync_items(tray.specs(), &initial);
    }

    /// The tray items changed (settings, or the development override): the icons follow.
    pub fn set_items(&self, specs: Vec<crate::tray_model::ItemSpec>) {
        // With no window open the link asks for the tray level (no process table at the user's pace); an item that shows
        // one app needs the top lists at that pace, so the menu bar asks for the summary while it has one.
        if let Some(votes) = lock(&self.votes).clone() {
            let wish = crate::tray_model::shows_apps(&specs).then_some(LiveDetail::Summary);
            votes.vote(MENU_BAR_VOTER, wish);
        }
        let mut tray = lock(&self.tray);
        if tray.set_specs(specs) {
            self.sync_icons(&mut tray);
        }
    }

    /// Draws the tray menu's Keep awake entries from the last power view (none when the setting is off).
    fn draw_power_menu(&self) {
        let show_keep_awake = self.power_tray.load(Ordering::Relaxed);
        let display = self.power_display.load(Ordering::Relaxed);
        // Held until it is handed over: an older menu never comes after a newer one.
        let power = lock(&self.power);
        let menu = power.as_ref().and_then(|v| {
            let mut m = crate::power_menu::menu(v, lock(&self.programs).shown(), display, &jiff::tz::TimeZone::system());
            if show_keep_awake {
                return Some(m);
            }
            // The Keep awake submenu is off, but a countdown to sleep or shut down always shows its line and Cancel (safety).
            m.entries.clear();
            m.header = None;
            m.countdown_header.is_some().then_some(m)
        });
        self.pixels.set_power_menu(menu.as_ref());
    }

    /// The tray menu follows which programs are the busiest, see [`crate::power_menu::Programs`].
    fn renew_programs(&self, update: &LiveUpdate) {
        if !self.power_tray.load(Ordering::Relaxed) {
            return;
        }
        let counting = lock(&self.power).as_ref().is_some_and(|v| countdown_end(v).is_some());
        let changed = lock(&self.programs).renew(&update.top_cpu, now_millis(), counting);
        if changed {
            self.draw_power_menu();
        }
    }

    /// Asks the agent for what was chosen in the tray menu. The person sees nothing of an answer, so a failure is a message: `failed` makes it
    /// from the reason, or none when it no longer matters.
    fn ask_from_the_menu(
        &self,
        what: String,
        request: Request,
        failed: impl FnOnce(&Shell, &str) -> Option<paddock_health::notify::centre::NewNotice> + Send + 'static,
    ) {
        let asked = what.clone();
        let say = move |me: &Shell, why: &str| {
            logging::warn(&format!("from the tray menu: {asked} failed: {why}"));
            if let Some(notice) = failed(me, why) {
                me.front.post(notice);
            }
        };
        let (Some(link), Some(me)) = (lock(&self.agent).clone(), self.me.upgrade()) else {
            return say(self, NOT_CONNECTED);
        };
        logging::info(&format!("from the tray menu: {what}"));
        let asks = Arc::new(Mutex::new(Some(say)));
        let left = asks.clone();
        // thread: the answer is a message, which goes through the bridge.
        let started = background::run("dyno-tray-menu", move || {
            let answer = link.call(request);
            let Some(say) = lock(&asks).take() else { return };
            match answer {
                Ok(_) => me.front.over(MENU_CAUSE.into()),
                Err(e) => say(&me, &e.message),
            }
        });
        if started {
            return;
        }
        let unsaid = lock(&left).take();
        if let Some(say) = unsaid {
            say(self, "The computer has no room for one more thread.");
        }
    }

    /// Asks the agent for an MCP tool: its answer, or the words to give the client.
    pub fn call_agent(&self, request: Request) -> Result<Reply, String> {
        let Some(link) = lock(&self.agent).clone().filter(|l| l.connected()) else {
            return Err("Dyno is not connected to its agent; try again in a moment.".into());
        };
        // Inside the MCP server's own call limit, so a slow agent ends this call before the server abandons it.
        link.call_within(request, crate::mcp::AGENT_CALL_LIMIT).map_err(|e| e.message)
    }

    /// The newest live update the agent pushed, for an MCP reading tool (the same values the window and the tray draw), or the
    /// words for the client when the agent is not connected or has sent none yet.
    pub fn newest_live(&self) -> Result<LiveUpdate, String> {
        let connected = lock(&self.agent).as_ref().is_some_and(|l| l.connected());
        let at = self.last_live_at.load(Ordering::SeqCst);
        let age_ms = (at != u64::MAX).then(|| self.clock.now_ms().saturating_sub(at));
        fresh_live(connected, lock(&self.last_live).clone(), age_ms)
    }

    /// A Wake entry of the tray menu was chosen: wake the computer (a job the agent runs) or open the Power page.
    pub fn wol_menu_chosen(&self, id: &str) {
        let Some(action) = crate::wol_menu::action_of(id) else {
            return;
        };
        let device = match action {
            crate::wol_menu::Action::Manage => {
                self.navigate(Page::Power);
                return;
            }
            crate::wol_menu::Action::Wake(device) => device,
        };
        let request = Request::WolWake { id: device, test: false };
        self.ask_from_the_menu(format!("wake device {device}"), request, |_, why| {
            Some(menu_failed("The computer was not woken", why))
        });
    }

    /// Whether the agent keeps measuring after a plain Quit changed: the tray menus' Quit says so.
    pub fn set_keeps_measuring(&self, keeps: bool) {
        *lock(&self.keeps_measuring) = Some(keeps);
        self.pixels.set_keeps_measuring(keeps);
    }

    /// Whether the agent goes on measuring after a plain Quit. `None`: not known yet.
    pub fn keeps_measuring(&self) -> Option<bool> {
        *lock(&self.keeps_measuring)
    }

    /// A Keep awake entry of the tray menu was chosen: ask the agent (it answers with the new view, which is pushed back).
    pub fn power_menu_chosen(&self, id: &str) {
        let keep = lock(&self.power_keep).clone();
        let Some(action) = crate::power_menu::action_of(id, self.power_display.load(Ordering::Relaxed), &keep) else {
            return;
        };
        if action == crate::power_menu::Action::ToggleDisplay {
            self.power_display.fetch_xor(true, Ordering::Relaxed);
            self.draw_power_menu();
            return;
        }
        use crate::power_menu::Action;
        let title = match action {
            Action::Start(_) => "The computer is not kept awake",
            Action::Stop => "Keep awake was not turned off",
            // What happens to the countdown is another question than whether the click worked.
            Action::CancelIdle | Action::SnoozeIdle | Action::ToggleDisplay => "",
        };
        let request = match action {
            Action::Start(spec) => Request::PowerKeepAwake { spec },
            Action::Stop => Request::PowerStopKeepAwake,
            Action::ToggleDisplay => return,
            Action::CancelIdle => Request::PowerIdleCancel,
            Action::SnoozeIdle => Request::PowerIdleSnooze { minutes: 30 },
        };
        self.ask_from_the_menu(id.to_string(), request, move |me, why| {
            if title.is_empty() {
                let snoozed = || menu_failed("The snoozed action was not cancelled", why);
                me.countdown_not_stopped(why).or_else(|| me.has_snoozed().then(snoozed))
            } else {
                Some(menu_failed(title, why))
            }
        });
    }

    /// How many live updates arrived (for the log and tests).
    pub fn updates(&self) -> u64 {
        self.updates.load(Ordering::SeqCst)
    }

    /// Somebody saved the settings: every page that shows one hears it.
    pub(crate) fn settings_saved(&self, settings: &Settings) {
        self.front.tell(Push::Settings(Box::new(settings.clone())));
    }

    /// The agent's settings are known (at connect, and after every save): the tray follows them, and a changed
    /// `launchAtLogin` registers or removes the login items. The first sight only records the value: Dyno never
    /// registers itself unasked.
    pub fn settings_changed(&self, settings: &Settings, link: &Arc<AgentLink>) -> Result<(), String> {
        self.set_items(initial_items(&settings.menu_bar.layout().placements));
        self.tray
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_policy(crate::tray_look::AlertPolicy::from_settings(settings));
        lock(&self.popover).set_layout(settings.popover.layout().placements.clone());
        self.notifications.store(settings.notifications, Ordering::Relaxed);
        self.sampling_ms.store(settings.sampling.interval_ms, Ordering::Relaxed);
        self.power_tray.store(
            settings.power.keep_awake.tray_item && settings.power.keep_awake.enabled,
            Ordering::Relaxed,
        );
        self.power_display.store(settings.power.keep_awake.display, Ordering::Relaxed);
        *lock(&self.power_keep) = settings.power.keep_awake.clone();
        self.draw_power_menu();
        let previous = *self.launch_at_login.lock().unwrap_or_else(|e| e.into_inner());
        let wanted = settings.launch_at_login;
        match previous {
            None => {
                *self.launch_at_login.lock().unwrap_or_else(|e| e.into_inner()) = Some(wanted);
                // Windows, once per start: a switch that is on while nothing is registered puts itself right.
                #[cfg(windows)]
                if let Err(e) = login::ensure_app_entry(wanted, self.login.autostart().as_mut()) {
                    log::warn!(target: "dyno", Error = e.as_str(); "Start at login is on but the app's logon entry could not be written. Turn Start at login off and on in Settings.")
                }
                // The app's own login item does not outlive a switch that is off (an interrupted change, or an earlier build).
                #[cfg(not(windows))]
                if let Err(e) = login::remove_stale_app_item(wanted, self.login.autostart().as_mut()) {
                    log::warn!(target: "dyno", Error = e.as_str(); "Start at login is off but the app's own login item could not be removed. Turn Start at login on and off in Settings.")
                }
                // The AppImage may have another place or name now.
                if wanted && self.login.in_appimage() {
                    if let Err(e) = self.login.autostart().follow() {
                        log::warn!(target: "dyno", Error = e.as_str(); "Start at login is on, and whether its entry names this AppImage is not known. Turn Start at login off and on in Settings.")
                    }
                }
                // Where the settings say "start at login", the first run registers it once. The start already tried it before the
                // agent started; this is the same function, once per process, so a failed try is not repeated here.
                login::run_first_run(self.login.as_ref(), &self.ops, link, true);
                Ok(())
            }
            Some(p) if p == wanted => Ok(()),
            Some(_) => self.change_login(wanted, previous, link),
        }
    }

    /// Changes start at login with the system, on a thread of its own.
    fn change_login(&self, wanted: bool, previous: Option<bool>, link: &Arc<AgentLink>) -> Result<(), String> {
        // The save returns at once; one worker applies it and reports as a job (ER-17). What was asked is recorded first
        // (a second save sees it, and it decides what a quit does), then the agent is handed over to the service just
        // registered, or taken back from the one just removed; a change that fails or is cancelled puts the old value back,
        // and a death in between is put right at the next start (`wanted`).
        let (login, link, value) = (self.login.clone(), link.clone(), self.launch_at_login.clone());
        *lock(&value) = Some(wanted);
        // The Jobs view lists this job with the agent's, and its Cancel stops it.
        let jobs = self.jobs.clone();
        let register = move || jobs.register("start-at-login", "Start Dyno at login", None);
        let on_done = value.clone();
        let started = self.login_switch.start(&self.ops, register, move |cancel| {
            let mut service = login.service(cancel.clone());
            let mut plain = login.autostart();
            let result = login::apply_switch_change(
                wanted,
                login.location(),
                service.as_mut(),
                plain.as_mut(),
                cancel,
                &on_done,
                previous,
            );
            login::tell_link(&link, service.as_mut());
            link.refresh_service();
            result
        });
        login::undo_if_refused(started, &value, wanted, previous)
    }

    /// The message that the countdown may go on, although the person wanted to stop it. `None`: the last that the agent said is that none runs.
    pub(crate) fn countdown_not_stopped(&self, why: &str) -> Option<paddock_health::notify::centre::NewNotice> {
        countdown_end(lock(&self.power).as_ref()?).map(|deadline| may_still_count(deadline, why))
    }

    /// Whether the agent said last that a planned action is snoozed.
    fn has_snoozed(&self) -> bool {
        lock(&self.power).as_ref().is_some_and(|view| view.timed.snoozed.is_some())
    }

    /// Whether the agent's first answers were heard: power, Wake-on-LAN, settings, and what follows from them at a start.
    #[cfg(test)]
    pub(crate) fn knows_the_agent(&self) -> bool {
        self.knows_the_agent.load(Ordering::SeqCst)
    }

    /// Start at login as the person's switch wants it, with its end. Blocking: it asks the agent and waits for the system.
    ///
    /// # Errors
    /// Why it was not changed.
    pub fn switch_login(&self, on: bool, commands: &crate::commands::Commands, link: &Arc<AgentLink>) -> Result<(), String> {
        let ended = self.login_switch.outcome();
        // Saved first: the service's own manager reads there whether it is wanted.
        let wants = |settings: &mut Settings| {
            settings.launch_at_login = on;
            Ok(())
        };
        change_with(commands, wants).map_err(|e| e.message)?;
        if !self.login_switch.busy() {
            if let Ok(ended) = ended.try_recv() {
                return ended;
            }
            // The settings had it already, and the system says something else: the person switched it off there.
            self.change_login(on, Some(on), link)?;
        }
        ended
            .recv()
            .map_err(|_| "Whether start at login was changed is not known. Look again in a moment.".to_string())?
    }

    /// Pushes the current agent status again. A window that opens later (the tray dropdown, a reopened main window)
    /// never saw the push that announced it, so a slow beat repeats it while any window is open.
    pub fn replay_status(&self) {
        if !self.front.window_open() {
            return;
        }
        let status = self.status.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(s) = status {
            self.front.tell(Push::Agent(s));
        }
    }

    /// The popup's values now, for a popup that asks for its first paint.
    pub fn popover_snapshot(&self) -> PopoverSurfaceValues {
        lock(&self.popover).values(Timestamp(now_millis()), &dyno_platform::zone::SystemZone)
    }

    /// The popup opened or closed. When it opens, its slow widgets are asked for at once; after it closed nothing is asked and sent any more.
    pub fn popover_shown(&self, open: bool) {
        if let Some(votes) = lock(&self.votes).clone() {
            votes.vote(POPUP_VOTER, open.then_some(LiveDetail::Summary));
        }
        let ask = {
            let mut m = lock(&self.popover);
            m.set_visible(open);
            m.due(Timestamp(now_millis()))
        };
        if let Some(ask) = ask {
            self.ask_slow(ask);
        }
    }

    /// Whether nothing is asked for the popup, and nothing is wanted.
    #[cfg(test)]
    pub(crate) fn popover_is_quiet(&self) -> bool {
        !self.asking.load(Ordering::SeqCst) && !self.popover_refresh_wanted()
    }

    /// The popup's widgets, in the person's order.
    pub fn popover_placements(&self) -> Vec<paddock_widgets::Placement<dyno_core::widgets::PopoverWidget>> {
        lock(&self.popover).placements().to_vec()
    }

    /// Whether the popup's model wants values (it was opened or seen visible). A preview's snapshot never sets this.
    pub fn popover_wants_values(&self) -> bool {
        lock(&self.popover).visible()
    }

    /// The Settings preview's values: the slow widgets are asked of the agent now and the answer is kept, but the popup is
    /// never marked visible and nothing is broadcast. Blocking (it waits for the agent): never call it on the thread that draws the windows.
    pub fn popover_preview(&self) -> PopoverSurfaceValues {
        let ask = lock(&self.popover).preview_ask();
        let link = lock(&self.agent).clone();
        if let (Some(ask), Some(link)) = (ask, link) {
            match popover_values(&*link, ask.ids) {
                Ok(values) => {
                    lock(&self.popover).on_slow(ask.generation, values);
                }
                Err(e) => logging::warn(&format!("could not read the popup preview: {}", e.message)),
            }
        }
        self.popover_snapshot()
    }

    /// Whether the slow kinds are due to be asked again at the next tick.
    pub fn popover_refresh_wanted(&self) -> bool {
        lock(&self.popover).refresh_wanted()
    }

    /// Reads metrics from the newest live update, for the dashboard and the previews.
    pub fn metric_readings(&self, queries: &[ReadingQuery]) -> Vec<MetricReading> {
        dyno_core::widgets::read_all(queries, lock(&self.last_live).as_ref())
    }

    /// Asks the main window to open a page. It is kept until the window takes it
    /// ([`Shell::take_navigation`]), because a window that is being made does not see it; no other window is told.
    pub fn navigate(&self, to: Page) {
        *lock(&self.navigation) = Some(to);
        self.front.tell(Push::Navigate(to));
    }

    /// How often the settings want a reading. Before the agent has told them, it is the usual.
    pub fn sampling_interval(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.sampling_ms.load(Ordering::Relaxed).into())
    }

    /// How often readings like this one are meant to come. An agent that doesn't say it leaves what the settings want.
    pub fn comes_each(&self, update: &LiveUpdate) -> std::time::Duration {
        let each = std::time::Duration::from_millis(update.overhead.sampling_interval_ms.into());
        if each.is_zero() {
            self.sampling_interval()
        } else {
            each
        }
    }

    /// Why nothing current is there, for whoever shows readings. `None`: something is there or on its way.
    pub(crate) fn trouble(&self) -> Option<String> {
        lock(&self.pulse).trouble().map(str::to_owned)
    }

    /// Why nobody answers now. `None`: the agent runs, or starts for the first time.
    pub(crate) fn away_because(&self) -> Option<String> {
        lock(&self.pulse).away()
    }

    /// The person wants another try. A new connection is made for it.
    pub(crate) fn tries_again(&self) {
        lock(&self.pulse).tries_again(self.clock.monotonic());
    }

    /// Looks whether readings still come, with every window closed as well.
    pub fn looks(&self) {
        // Held to the end: a reading that comes meanwhile is drawn after this.
        let mut tray = lock(&self.tray);
        // The agent slows down when the last window closes or the person chose a longer time, and says so only with its next reading.
        let mut slowest = self.sampling_interval();
        if !self.front.window_open() {
            slowest = slowest.max(Duration::from_millis(dyno_core::sampling::UNWATCHED_SYSTEM_MS.into()));
        }
        let silent = {
            let mut pulse = lock(&self.pulse);
            let Some(why) = pulse.looks(self.clock.monotonic(), slowest).map(str::to_owned) else {
                return;
            };
            logging::warn(&format!("nothing current comes from the agent: {why}"));
            pulse.is_silent()
        };
        let now = Timestamp(now_millis());
        if silent {
            lock(&self.popover).agent_silent(now);
            let frames = tray.unavailable_frames(crate::tray_edge::dark_taskbar(), &TipState::AgentSilent);
            self.pixels.show_disconnected(&frames);
        } else {
            lock(&self.popover).agent_lost(now);
        }
        self.emit_popover(now);
    }

    /// A reading of the agent.
    pub(crate) fn reads(&self, update: LiveUpdate) {
        let came = lock(&self.pulse).came(update.system.at, self.clock.monotonic(), self.comes_each(&update));
        if came == Reading::Old {
            logging::debug("the agent sent the reading from before the trouble again");
            return;
        }
        let n = self.updates.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(ms) = self.first_data.first_update(Instant::now()) {
            logging::info(&format!("first data {ms} ms after the connection"));
        }
        if n == 1 || n.is_multiple_of(LOG_EVERY) {
            logging::info(&format!(
                "live update #{n}: cpu {:.0}%, memory {:.0}%, {} top apps, {} processes",
                update.system.cpu.total,
                update.system.memory_percent(),
                update.top_cpu.len(),
                update.processes.as_ref().map_or(0, Vec::len)
            ));
        }
        // Taken for each one, so that whoever holds it to say that nothing comes has ended.
        let mut tray = lock(&self.tray);
        if self.throttle.lock().unwrap_or_else(|e| e.into_inner()).allow(Instant::now()) {
            // The taskbar's scale may have changed: every item is drawn again at the new size.
            #[cfg(not(target_os = "macos"))]
            if tray.set_px(crate::tray_edge::icon_px()) {
                logging::info("tray: the icon size changed, drawing every item again");
            }
            for (id, frame) in tray.frames(&update, crate::tray_edge::dark_taskbar()) {
                self.pixels.paint(&id, &frame);
            }
        }
        drop(tray);
        self.renew_programs(&update);
        if self.alarms_due.swap(false, Ordering::SeqCst) {
            // Without a link nothing is lost: the next connection reads them.
            if let (Some(link), Some(me)) = (lock(&self.agent).clone(), self.me.upgrade()) {
                // Only what doesn't start is written here. The thread may have ended by now, and said itself that it has to come again.
                // thread: it is for the tray.
                if !background::run("dyno-alarms", move || me.read_alarms(&*link)) {
                    self.alarms_due.store(true, Ordering::SeqCst);
                }
            }
        }
        *lock(&self.last_live) = Some(update.clone());
        if came == Reading::New {
            self.last_live_at.store(self.clock.now_ms(), Ordering::SeqCst);
        }
        if lock(&self.popover).agent_back() {
            logging::info("the agent sends readings again");
        }
        self.popover_tick(&update);
        // With no window open nobody reads a (large) update.
        if self.front.window_open() {
            self.front.tell(Push::Live(Box::new(update)));
        }
    }

    /// The navigation waiting for the main window, once.
    pub fn take_navigation(&self) -> Option<Page> {
        lock(&self.navigation).take()
    }

    /// Something the popup's slow widgets show may have changed: they are asked for again on the next tick.
    pub fn popover_changed(&self) {
        lock(&self.popover).force_refresh();
    }

    /// News of the agent about something that the popup's slow widgets show. The log names the first that came since they were asked for.
    fn popover_hears_of(&self, what: &str) {
        // Held until the wish is there, so none comes after a test shut it.
        #[cfg(test)]
        let is_shut = lock(&self.shut);
        #[cfg(test)]
        if *is_shut {
            logging::info(&format!("held back by the test: news of {what} for the popup"));
            return;
        }
        if !self.popover_refresh_wanted() {
            logging::debug(&format!("the popup is asked for again: news of {what}"));
        }
        self.popover_changed();
    }

    /// Sends the popup its values, only while it is visible.
    fn emit_popover(&self, now: Timestamp) {
        let values = lock(&self.popover).emission(now, &dyno_platform::zone::SystemZone);
        if let Some(values) = values {
            self.front.tell(Push::PopoverValues(Box::new(values)));
        }
    }

    /// The live tick of the popup: remember the sample, ask the agent for the slow kinds that are due and send the values.
    fn popover_tick(&self, update: &LiveUpdate) {
        let now = update.system.at;
        let ask = {
            let mut m = lock(&self.popover);
            m.on_live(update);
            m.due(now)
        };
        if let Some(ask) = ask {
            self.ask_slow(ask);
        }
        self.emit_popover(now);
    }

    /// Asks the agent for the slow kinds on a thread of its own (a request must never block the link's reader), then
    /// applies and sends the answer. One request at a time: when one is out, the next tick asks again.
    fn ask_slow(&self, ask: Ask) {
        let (Some(link), Some(me)) = (lock(&self.agent).clone(), self.me.upgrade()) else {
            // Nobody to ask yet: keep the wish, so the on-change kinds are asked once there is a link.
            lock(&self.popover).force_refresh();
            return;
        };
        if self.asking.swap(true, Ordering::SeqCst) {
            lock(&self.popover).force_refresh();
            return;
        }
        // thread: what it brings goes through the bridge.
        let started = background::run("dyno-popover", move || {
            let answer = popover_values(&*link, ask.ids.clone());
            match answer {
                Ok(values) => me.popover_answered(ask.generation, values),
                Err(e) => me.popover_failed(&ask, &e.message),
            }
            me.asking.store(false, Ordering::SeqCst);
        });
        if !started {
            self.asking.store(false, Ordering::SeqCst);
        }
    }

    fn popover_answered(&self, generation: u64, values: Vec<PopoverState>) {
        if lock(&self.popover).on_slow(generation, values) {
            self.emit_popover(Timestamp(now_millis()));
        }
    }

    fn popover_failed(&self, ask: &Ask, why: &str) {
        logging::warn(&format!("could not read the popup values: {why}"));
        lock(&self.popover).slow_failed(ask, why);
        self.emit_popover(Timestamp(now_millis()));
    }

    /// A surface's layout changed in the agent (an edit from any window): the app reads what it draws itself (the menu bar
    /// items, the popup's layout) and tells the windows to read the rest.
    fn layout_changed(&self, surface: DynoSurface) {
        self.front.tell(Push::WidgetLayout(surface));
        if surface == DynoSurface::Dashboard {
            return;
        }
        let Some(link) = lock(&self.agent).clone() else { return };
        let Some(me) = self.me.upgrade() else { return };
        // thread: it is for the popup, and goes through the bridge.
        background::run("dyno-layout", move || {
            let view = ask_for(&*link, Request::WidgetLayout { surface }, |reply| match reply {
                Reply::WidgetLayout(view) => Some(*view),
                _ => None,
            });
            match view {
                Ok(view) => me.layout_read(view),
                Err(e) => logging::warn(&format!("could not read the {surface:?} layout: {}", e.message)),
            }
        });
    }

    fn layout_read(&self, view: SurfaceView) {
        match view {
            SurfaceView::MenuBar(v) => self.set_items(initial_items(&v.layout.placements)),
            SurfaceView::Popover(v) => {
                lock(&self.popover).set_layout(v.layout.placements);
                self.emit_popover(Timestamp(now_millis()));
            }
            SurfaceView::Dashboard(_) => {}
        }
    }

    /// Reads which alarms hold now, for the icons that they mark. News only tells what changes, and one that began before is not in it.
    fn read_alarms(&self, link: &dyn Agent) {
        let _one = lock(&self.reads_alarms);
        lock(&self.open_alarms).begins();
        let filter = dyno_core::alarms::AlarmFilter {
            states: vec![AlarmState::Active, AlarmState::Acknowledged],
            include_shelved: true,
            limit: 500,
            ..Default::default()
        };
        let list = ask_for(link, Request::Alarms { filter }, |reply| match reply {
            Reply::AlarmList(list) => Some(list),
            _ => None,
        });
        // `why`: what is missing, and whether another answer can come.
        let (read, why, again) = match list {
            // Nothing could be read yet: what was known stays.
            Ok(list) if list.tries_again && list.alarms.is_empty() => (None, list.not_read.join(" "), true),
            Ok(list) => (Some(list.alarms), list.not_read.join(" "), list.tries_again),
            Err(e) => (None, e.message, true),
        };
        self.alarms_due.store(again, Ordering::SeqCst);
        // Asked again at each reading, and said once.
        let before = std::mem::replace(&mut *lock(&self.alarms_missing), why.clone());
        let news = !again || before != why;
        if !why.is_empty() && before != why {
            logging::warn(&format!("not every open alarm could be read: {why}"));
        }
        let mut open = lock(&self.open_alarms);
        let metrics = open.ends(read.as_deref());
        if news {
            let held = read.map_or("not known".to_owned(), |alarms| alarms.len().to_string());
            logging::info(&format!(
                "alarms that hold, read from the agent: {held}; the icons mark {}",
                marked(&metrics)
            ));
        }
        lock(&self.tray).set_alarmed(metrics);
    }

    /// What the icons mark now.
    #[cfg(test)]
    pub(crate) fn alarmed(&self) -> Vec<dyno_core::widgets::Metric> {
        lock(&self.open_alarms).metrics()
    }

    #[cfg(test)]
    pub(crate) fn asks_for_alarms_again(&self) -> bool {
        self.alarms_due.load(Ordering::SeqCst)
    }

    /// The agent is not running: after [`crate::tray_away::AWAY_DELAY`], if it is still away, every item shows its unavailable frame.
    fn agent_away(&self) {
        let me = self.me.clone();
        self.away.lost(move || {
            let Some(shell) = me.upgrade() else { return };
            let mut tray = lock(&shell.tray);
            let frames = tray.unavailable_frames(crate::tray_edge::dark_taskbar(), &TipState::AgentAway);
            logging::info(&format!(
                "tray: the agent is still away after {} s, showing {} item(s) as unavailable",
                crate::tray_away::AWAY_DELAY.as_secs(),
                frames.len()
            ));
            shell.pixels.show_disconnected(&frames);
        });
    }
}

/// What the agent has for these widgets of the popup.
fn popover_values(link: &dyn Agent, placements: Vec<paddock_widgets::PlacementId>) -> Result<Vec<PopoverState>, crate::dto::CommandError> {
    ask_for(link, Request::PopoverValues { placements }, |reply| match reply {
        Reply::PopoverValues(values) => Some(values.0),
        _ => None,
    })
}

impl Sink for Shell {
    fn live(&self, update: LiveUpdate) {
        // Held while the reading goes through, so nothing comes after a test shut it.
        #[cfg(test)]
        let is_shut = lock(&self.shut);
        #[cfg(test)]
        if *is_shut {
            return;
        }
        self.reads(update);
    }

    fn alert(&self, alert: Alert) {
        self.front.tell(Push::Alert(Box::new(alert)));
    }

    fn activity(&self, entry: ActivityEntry) {
        self.front.tell(Push::Activity(Box::new(entry)));
    }

    fn alarm(&self, change: dyno_core::alarms::AlarmChange) {
        {
            // The tray items whose metric an alarm rule covers show their alert while the condition of an alarm for it holds now (an alarm
            // that cleared and was not acknowledged stays in the list, not on the tray).
            let mut open = lock(&self.open_alarms);
            let before = open.metrics();
            let metrics = open.update(&change.alarm);
            if metrics != before {
                logging::info(&format!("alarm {} changed; the icons mark {}", change.alarm.id, marked(&metrics)));
            }
            lock(&self.tray).set_alarmed(metrics);
        }
        if change.notify {
            // One message per alarm, updated in place while it repeats. The kit decides whether the system shows it too.
            use paddock_health::notify::os::OsLevel;
            let on = self.notifications.load(Ordering::Relaxed);
            let level = if on { OsLevel::All } else { OsLevel::Off };
            self.front.post(alarm_notice(&change.alarm).system(level));
        }
        self.popover_hears_of("an alarm");
        self.front.tell(Push::Alarm(Box::new(change)));
    }

    fn events_lost(&self, lost: dyno_core::protocol::LostEvents) {
        logging::warn(&format!(
            "the agent gave up events this window was too slow to take: {} activity rows, {} alerts, {} alarm changes; reading them again",
            lost.activity, lost.alerts, lost.alarms
        ));
        let (activity, alerts, alarms) = (lost.activity > 0, lost.alerts > 0, lost.alarms > 0);
        let (Some(link), Some(me)) = (lock(&self.agent).clone(), self.me.upgrade()) else {
            return;
        };
        let front = self.front.clone();
        // On its own thread: this runs on the link's push thread, which a request would wait on.
        // thread: what it brings goes through the bridge.
        let started = background::run("dyno-events-resync", move || {
            if alarms {
                me.read_alarms(&*link);
            }
            // Both lists are merged by id on the page, so showing a row again changes nothing.
            if activity {
                let rows = ask_for(&*link, Request::Activity { limit: 100 }, |reply| match reply {
                    Reply::Activities(rows) => Some(rows),
                    _ => None,
                });
                match rows {
                    Ok(rows) => rows.into_iter().rev().for_each(|row| front.tell(Push::Activity(Box::new(row)))),
                    Err(e) => logging::warn(&format!("could not read the activity log again: {}", e.message)),
                }
            }
            if alerts {
                let alerts = ask_for(&*link, Request::Alerts { limit: 100 }, |reply| match reply {
                    Reply::Alerts(alerts) => Some(alerts),
                    _ => None,
                });
                match alerts {
                    Ok(alerts) => alerts.into_iter().rev().for_each(|alert| front.tell(Push::Alert(Box::new(alert)))),
                    Err(e) => logging::warn(&format!("could not read the alerts again: {}", e.message)),
                }
            }
        });
        if !started && alarms {
            self.alarms_due.store(true, Ordering::SeqCst);
        }
    }

    fn wakes_changed(&self, view: dyno_core::power::schedule::WakesView) {
        self.front.tell(Push::Wakes(Box::new(view)));
    }

    fn wol_changed(&self, view: dyno_core::wol::WolView) {
        self.pixels.set_wol_menu(crate::wol_menu::menu(&view).as_ref());
        self.front.tell(Push::Wol(Box::new(view)));
    }

    fn power_changed(&self, view: dyno_core::power::PowerView) {
        // First of all: whoever says something about the countdown looks here, and `over` takes away what was said before.
        let before = lock(&self.power).replace(view.clone());
        let (counted, counts) = (before.as_ref().and_then(countdown_end), countdown_end(&view));
        // Another one can follow at once, and the news between the two can be missing.
        let is_new = counted != counts;
        if let (true, Some(deadline)) = (is_new, counted) {
            self.front.over(countdown_cause(deadline));
            self.front.over(may_go_on_cause(deadline));
        }
        if let (true, dyno_core::power::idle::IdleView::Countdown { action, deadline, .. }) = (is_new, &view.idle) {
            // The warning before anything happens: what, how long, and where to cancel.
            let verb = action.verb();
            let what = countdown_text(verb, *deadline, &jiff::tz::TimeZone::system());
            // The system may show it without the button.
            let body = format!("{what} Open Dyno's menu and choose Cancel {verb} to stop it.");
            let title = format!("Dyno is about to {verb}");
            self.front.post(countdown_notice(countdown_cause(*deadline), &title, body));
        }
        for notice in not_carried_out(before.as_ref(), &view, Timestamp(now_millis())) {
            self.front.post(notice);
        }
        self.draw_power_menu();
        self.front.tell(Push::Power(Box::new(view)));
    }

    fn disk_scan(&self, status: dyno_core::disk::scan::DiskScanStatus) {
        self.front.tell(Push::DiskScan(Box::new(status)));
    }

    fn job(&self, status: paddock_jobs::wire::WireSnapshot) {
        self.popover_hears_of("a job");
        // The shell's job event: its Jobs view, status item and notices read `paddock://jobs`.
        self.front.tell(Push::Job(Box::new(paddock_jobs::JobSnapshot::from(status))));
    }

    fn disk_volumes(&self, volumes: dyno_core::process::ListOrReason<dyno_core::disk::volume::Volume>) {
        self.popover_hears_of("the drives");
        self.front.tell(Push::DiskVolumes(volumes));
    }

    fn agent(&self, status: AgentStatus) {
        logging::info(&format!(
            "agent: {:?}{}",
            status.state,
            status.message.as_deref().map(|m| format!(" ({m})")).unwrap_or_default()
        ));
        *self.status.lock().unwrap_or_else(|e| e.into_inner()) = Some(status.clone());
        self.hub.report(&status);
        let is_trying = {
            let mut pulse = lock(&self.pulse);
            pulse.stands(status.clone(), self.clock.monotonic());
            pulse.is_trying()
        };
        if matches!(status.state, crate::dto::AgentState::Running) {
            // The popup is back with the first new reading. What it holds until then is from before.
            self.away.back();
        } else {
            self.agent_away();
            // The new connection that the person asked for ends the old one. That is no news.
            if !is_trying {
                lock(&self.popover).agent_lost(Timestamp(now_millis()));
            }
        }
        self.emit_popover(Timestamp(now_millis()));
        self.front.tell(Push::Agent(status));
    }

    fn stalled(&self, stall: Option<crate::link::Stall>) {
        self.hub.report_stall(stall);
    }

    fn app_updated(&self, updated: bool) {
        self.hub.report_updated(updated);
    }

    fn widget_layout_changed(&self, surface: DynoSurface) {
        self.layout_changed(surface);
    }

    fn connection_made(&self) {
        self.first_data.connected(Instant::now());
    }

    fn connected(&self, link: &Arc<AgentLink>) {
        self.use_agent(link.clone());
        self.use_votes(link.clone());
        let power = ask_for(&**link, Request::PowerState, |reply| match reply {
            Reply::Power(view) => Some(*view),
            _ => None,
        });
        match power {
            Ok(view) => self.power_changed(view),
            Err(e) => logging::warn(&format!("could not read the power state: {}", e.message)),
        }
        let wol = ask_for(&**link, Request::WolDevices, |reply| match reply {
            Reply::Wol(view) => Some(*view),
            _ => None,
        });
        match wol {
            Ok(view) => self.wol_changed(view),
            Err(e) => logging::warn(&format!("could not read the Wake-on-LAN list: {}", e.message)),
        }
        // Read what the shell itself needs: the tray's metrics and style, and whether launching at login is on.
        let settings = ask_for(&**link, Request::Settings, |reply| match reply {
            Reply::Settings(settings) => Some(settings),
            _ => None,
        });
        match settings {
            Ok(s) => {
                if let Err(e) = self.settings_changed(&s, link) {
                    logging::warn(&format!("the settings were read, but start at login could not follow them: {e}"));
                }
            }
            Err(e) => logging::warn(&format!("could not read the settings: {}", e.message)),
        }
        self.read_alarms(&**link);
        #[cfg(test)]
        self.knows_the_agent.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod fresh_live_tests {
    use super::*;

    fn update() -> LiveUpdate {
        let mut system = dyno_platform::fake::quiet_sample(dyno_core::time::Timestamp(1));
        system.cpu.total = 7.0;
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

    #[test]
    fn readings_are_current_only_while_the_agent_is_connected_and_the_update_is_recent() {
        assert!(fresh_live(true, Some(update()), Some(0)).is_ok());
        assert!(fresh_live(true, Some(update()), Some(MAX_LIVE_AGE_MS)).is_ok());
        let old = fresh_live(true, Some(update()), Some(MAX_LIVE_AGE_MS + 1_000)).unwrap_err();
        assert!(old.contains("not shown as current"), "{old}");
        let gone = fresh_live(false, Some(update()), Some(0)).unwrap_err();
        assert!(
            gone.contains("not connected"),
            "an agent that crashed leaves old values behind: {gone}"
        );
        assert!(fresh_live(true, None, None).unwrap_err().contains("not received"));
    }
}

#[cfg(test)]
mod saved_items_tests {
    use super::*;
    use dyno_core::widgets::{edit_layout, SurfaceEdit};
    use paddock_widgets::{Edit, PlacementId};

    fn write(dir: &std::path::Path, text: &str) -> std::path::PathBuf {
        let path = dir.join("settings.json");
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn a_saved_custom_layout_is_what_the_tray_starts_with() {
        let mut s = Settings::default();
        edit_layout(
            &mut s,
            SurfaceEdit::MenuBar(Edit::Remove {
                id: PlacementId::new("number-2").unwrap(),
            }),
            None,
        )
        .unwrap();
        let dir = paddock_testkit::private_tempdir().unwrap();
        let path = write(dir.path(), &serde_json::to_string(&s).unwrap());
        let items = saved_items(&path);
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["number", "number-3", "number-4"], "not the four default items");
    }

    #[test]
    fn no_file_or_a_damaged_one_gives_the_defaults() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let defaults = initial_items(&Settings::default().menu_bar.layout().placements);
        assert_eq!(saved_items(&dir.path().join("missing.json")), defaults);
        let path = write(dir.path(), "{ not json");
        assert_eq!(saved_items(&path), defaults);
    }
}

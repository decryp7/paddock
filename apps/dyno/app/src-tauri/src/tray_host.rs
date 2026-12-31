//! Whether the desktop shows Dyno's tray icons, and what the app does when that changes (ER-27: every look is in the log).
//!
//! The decision is `dyno_core::tray_host` (pure). This module is the thin edge: [`HostSource`] reads the StatusNotifier host from
//! the session bus (Linux only; elsewhere the icons are always shown), [`watch`] looks again every [`POLL_EVERY`] so an extension
//! turned on later, or a watcher that starts late at login, is noticed, and [`HostEffects`] is what a change does: tell the UI
//! and the health chip, tell the shell whether a tray exists (a hidden start opens the window, closing the last window quits,
//! when none does) and make the icons again once a host appears.

use crate::front::{Front, Push};
use crate::health::Hub;
use dyno_core::tray_host::{availability, describe, HostChange, HostProbe, HostTracker, TrayAvailability, NO_HOST_ADVICE, NO_HOST_SUMMARY};
use std::sync::Arc;
use std::time::Duration;

/// How often the host is looked at when no signal says it changed: a safety net only (a lost signal, a bus that restarted), never the
/// way a change is noticed. Where signals cannot be subscribed it is the only way, which is why it is slow (Dyno users reported idle CPU).
pub const SLOW_POLL: Duration = Duration::from_secs(60);
/// How long a start waits for a host that is not there yet before it decides the window must open: a panel or extension that
/// starts a few seconds after the app at login should not make a window pop up.
pub const START_GRACE: Duration = Duration::from_secs(3);
/// How long one D-Bus call may take before the host counts as unreadable.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(3);

/// Why a wait for a change ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Woke {
    /// A signal says the host may have changed.
    Signal,
    /// The time was up with no signal (or signals cannot be had): look anyway.
    TimedOut,
    /// Stop watching.
    Stop,
}

/// Reads the StatusNotifier host. A fake in the tests.
pub trait HostSource {
    /// One look. Never panics; an unreadable bus is [`HostProbe::CantTell`].
    fn probe(&self) -> HostProbe;
    /// Blocks until a signal says the host may have changed, or `max` has passed. A source with no signals just waits `max`.
    fn wait_for_change(&self, max: Duration) -> Woke;
}

/// What a change of the host does.
pub trait HostEffects {
    /// Records the availability for the UI (command and `dyno://tray` event) and the health chip.
    fn publish(&mut self, now: &TrayAvailability);
    /// Tells the shell whether a tray exists.
    fn shell_tray_available(&mut self, available: bool);
    /// Checks the icons now (the host that was missing registered): any the host did not show are added again.
    fn check_icons(&mut self);
    /// Writes a line to the log.
    fn log(&mut self, line: &str);
}

/// The first look of a start: waits up to `grace` (in steps of `step`, through `wait`, which says whether to go on) for a host that
/// is not there yet, and returns the last probe.
pub fn probe_at_start(source: &dyn HostSource, grace: Duration, step: Duration, mut wait: impl FnMut(Duration) -> bool) -> HostProbe {
    let mut waited = Duration::ZERO;
    loop {
        let probe = source.probe();
        if availability(&probe).is_shown() || waited >= grace || !wait(step) {
            return probe;
        }
        waited += step;
    }
}

/// Takes one look: records it, and applies what changed. `elapsed` is how long the watch has run (for the log).
pub fn step(tracker: &mut HostTracker, probe: &HostProbe, elapsed: Duration, effects: &mut impl HostEffects) {
    let now = availability(probe);
    match tracker.observe(now.clone()) {
        HostChange::Same => {}
        HostChange::First(_) => {
            effects.log(&format!("tray host: {}", describe(probe)));
            effects.publish(&now);
            effects.shell_tray_available(now.is_shown());
        }
        HostChange::Appeared => {
            effects.log(&format!(
                "tray host: appeared {} s after the start ({}); checking the tray icons",
                elapsed.as_secs(),
                describe(probe)
            ));
            effects.shell_tray_available(true);
            effects.publish(&now);
            effects.check_icons();
        }
        HostChange::Vanished => {
            effects.log(&format!("tray host: gone after {} s ({})", elapsed.as_secs(), describe(probe)));
            effects.shell_tray_available(false);
            effects.publish(&now);
        }
    }
}

/// Looks again whenever the source says the host may have changed (a signal), and every [`SLOW_POLL`] as a safety net, until it
/// says stop. `elapsed` is the time since the start (for the log). `tracker` already holds the start's look.
pub fn watch(source: &dyn HostSource, tracker: &mut HostTracker, effects: &mut impl HostEffects, mut elapsed: impl FnMut() -> Duration) {
    loop {
        match source.wait_for_change(SLOW_POLL) {
            Woke::Stop => return,
            Woke::Signal | Woke::TimedOut => step(tracker, &source.probe(), elapsed(), effects),
        }
    }
}

/// The health chip's words for a missing host, from the engine's text.
pub fn health_words() -> (&'static str, &'static str) {
    (NO_HOST_SUMMARY, NO_HOST_ADVICE)
}

/// Whether the desktop shows the icons, as last seen. Clones share it.
#[derive(Clone)]
pub struct TrayHostState(Arc<std::sync::Mutex<TrayAvailability>>);

impl Default for TrayHostState {
    /// Shown until a look says otherwise (every other desktop, and the time before the first look).
    fn default() -> Self {
        TrayHostState(Arc::new(std::sync::Mutex::new(TrayAvailability::Shown)))
    }
}

impl TrayHostState {
    /// The availability now.
    pub fn get(&self) -> TrayAvailability {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    fn set(&self, now: &TrayAvailability) {
        *self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = now.clone();
    }

    /// Why no icon is shown now, if so ([`crate::tray::IconOps::shown`]): without a host the desktop draws none, whatever the add said.
    pub fn hides_icons(&self) -> Option<crate::tray::Shown> {
        (!self.get().is_shown()).then(|| crate::tray::Shown::No("the desktop has no StatusNotifier host".to_string()))
    }
}

/// [`HostEffects`] for the running app.
pub struct AppEffects {
    /// What a window that asks later is told.
    pub state: TrayHostState,
    /// The windows that are open now.
    pub front: Arc<dyn Front>,
    /// The row on the status bar.
    pub hub: Hub,
    /// Tells the window layer whether there is a tray: with none a hidden start opens the window, and closing the last window quits.
    pub tray_available: Box<dyn FnMut(bool) + Send>,
    /// Brings a command to the icons ([`crate::tray::handle`]).
    pub to_icons: crate::tray::ToIcons,
}

impl HostEffects for AppEffects {
    fn publish(&mut self, now: &TrayAvailability) {
        // The state first: a window that is told may ask at once.
        self.state.set(now);
        self.front.tell(Push::Tray(now.clone()));
        self.hub.report_tray(now);
    }

    fn shell_tray_available(&mut self, available: bool) {
        (self.tray_available)(available);
    }

    fn check_icons(&mut self) {
        if let Err(e) = (self.to_icons)(crate::tray::host_appeared()) {
            self.log(&format!("tray host: the icons could not be checked ({e})"));
        }
    }

    fn log(&mut self, line: &str) {
        crate::logging::info(line);
    }
}

/// Looks at the host (waiting [`START_GRACE`] for one that is late), publishes it and goes on watching on a thread of its own, woken by
/// signals. Call it once the icons are made. The answer: whether the desktop shows them now.
///
/// Only Linux has a host to wait for ([`DbusSource::session`]). Elsewhere the system's own tray always shows the icons, and nobody calls
/// this.
pub fn start(source: impl HostSource + Send + 'static, mut effects: impl HostEffects + Send + 'static) -> bool {
    let began = std::time::Instant::now();
    let first = probe_at_start(&source, START_GRACE, Duration::from_millis(500), |d| {
        std::thread::sleep(d);
        true
    });
    let mut tracker = HostTracker::new();
    step(&mut tracker, &first, Duration::ZERO, &mut effects);
    // The watch lives as long as the process.
    if !crate::background::run("tray-host-watch", move || {
        watch(&source, &mut tracker, &mut effects, || began.elapsed())
    }) {
        crate::logging::warn("tray host: a host that appears later is not noticed");
    }
    availability(&first).is_shown()
}

#[cfg(target_os = "linux")]
pub use dbus::DbusSource;

#[cfg(target_os = "linux")]
mod dbus {
    //! The session bus: `org.kde.StatusNotifierWatcher` and its `IsStatusNotifierHostRegistered` property, and the signals that say
    //! either changed: `NameOwnerChanged` for the watcher's name, and the watcher's own `StatusNotifierHostRegistered` and
    //! `StatusNotifierHostUnregistered`.
    use super::{HostSource, Woke, CALL_TIMEOUT};
    use crate::logging;
    use dyno_core::tray_host::HostProbe;
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
    use std::sync::Mutex;
    use std::time::Duration;
    use zbus::blocking::{fdo, Connection, MessageIterator};
    use zbus::names::{BusName, InterfaceName};
    use zbus::{message::Type, MatchRule};

    /// The well-known name of the watcher.
    pub const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    const PATH: &str = "/StatusNotifierWatcher";
    const PROPERTY: &str = "IsStatusNotifierHostRegistered";

    /// Reads the host from a session bus: the user's, or the one `address` names (the tests' private bus).
    pub struct DbusSource {
        address: Option<String>,
        conn: Mutex<Option<Connection>>,
        /// Ticks from the signal readers; none while no subscription exists (then the wait is a plain slow poll).
        signals: Mutex<Option<Receiver<()>>>,
    }

    impl DbusSource {
        /// The user's session bus.
        pub fn session() -> Self {
            Self::new(None)
        }

        /// The bus at `address`.
        pub fn at(address: &str) -> Self {
            Self::new(Some(address.to_string()))
        }

        fn new(address: Option<String>) -> Self {
            let source = DbusSource {
                address,
                conn: Mutex::new(None),
                signals: Mutex::new(None),
            };
            // Subscribed now, so nothing between the first look and the first wait is missed.
            source.ensure_subscribed();
            source
        }

        fn connect(&self) -> zbus::Result<Connection> {
            let builder = match &self.address {
                Some(a) => zbus::blocking::connection::Builder::address(a.as_str())?,
                None => zbus::blocking::connection::Builder::session()?,
            };
            builder.method_timeout(CALL_TIMEOUT).build()
        }

        fn rules() -> zbus::Result<[MatchRule<'static>; 2]> {
            Ok([
                MatchRule::builder()
                    .msg_type(Type::Signal)
                    .interface("org.freedesktop.DBus")?
                    .member("NameOwnerChanged")?
                    .add_arg(WATCHER)?
                    .build(),
                MatchRule::builder().msg_type(Type::Signal).interface(WATCHER)?.build(),
            ])
        }

        /// Starts the signal readers when there are none. A failure is logged once per attempt and leaves the slow poll.
        fn ensure_subscribed(&self) {
            let mut slot = self.signals.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if slot.is_some() {
                return;
            }
            match self.subscribe() {
                Ok(rx) => {
                    logging::info("tray host: subscribed to the StatusNotifierWatcher signals");
                    *slot = Some(rx);
                }
                Err(e) => logging::info(&format!(
                    "tray host: the signals could not be subscribed ({e}); looking every {} s instead",
                    super::SLOW_POLL.as_secs()
                )),
            }
        }

        fn subscribe(&self) -> zbus::Result<Receiver<()>> {
            let conn = self.connect()?;
            let (tx, rx) = mpsc::channel();
            for rule in Self::rules()? {
                let messages = MessageIterator::for_match_rule(rule, &conn, None)?;
                let tx = tx.clone();
                std::thread::Builder::new()
                    .name("tray-host-signal".into())
                    .spawn(move || {
                        // Ends with the bus (the iterator ends) or when nobody listens any more.
                        for message in messages {
                            if message.is_err() || tx.send(()).is_err() {
                                break;
                            }
                        }
                    })
                    .map_err(|e| zbus::Error::Failure(format!("the reader thread could not start: {e}")))?;
            }
            Ok(rx)
        }

        fn read(&self, conn: &Connection) -> zbus::Result<HostProbe> {
            let bus = fdo::DBusProxy::new(conn)?;
            let name = BusName::try_from(WATCHER)?;
            if !bus.name_has_owner(name)? {
                return Ok(HostProbe::WatcherAbsent);
            }
            let props = fdo::PropertiesProxy::builder(conn).destination(WATCHER)?.path(PATH)?.build()?;
            let value = props.get(InterfaceName::try_from(WATCHER)?, PROPERTY)?;
            let registered = bool::try_from(value).map_err(|e| zbus::Error::Failure(format!("{PROPERTY} is not a boolean: {e}")))?;
            Ok(if registered {
                HostProbe::Present
            } else {
                HostProbe::NoHostRegistered
            })
        }
    }

    impl HostSource for DbusSource {
        fn probe(&self) -> HostProbe {
            let mut slot = self.conn.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if slot.is_none() {
                match self.connect() {
                    Ok(c) => *slot = Some(c),
                    Err(e) => return HostProbe::CantTell(format!("no session bus: {e}")),
                }
            }
            let Some(conn) = slot.as_ref() else {
                return HostProbe::CantTell("no session bus".to_string());
            };
            match self.read(conn) {
                Ok(p) => p,
                Err(e) => {
                    // The bus may have restarted: connect again on the next look.
                    *slot = None;
                    HostProbe::CantTell(format!("the StatusNotifier host could not be read: {e}"))
                }
            }
        }

        fn wait_for_change(&self, max: Duration) -> Woke {
            self.ensure_subscribed();
            let mut slot = self.signals.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(rx) = slot.as_ref() else {
                drop(slot);
                std::thread::sleep(max);
                return Woke::TimedOut;
            };
            match rx.recv_timeout(max) {
                Ok(()) => {
                    // A change usually sends a few signals together: one look covers them.
                    while rx.try_recv().is_ok() {}
                    Woke::Signal
                }
                Err(RecvTimeoutError::Timeout) => Woke::TimedOut,
                Err(RecvTimeoutError::Disconnected) => {
                    // Both readers ended (the bus went away): subscribe again on the next wait.
                    *slot = None;
                    // now: a line of the log, which has its own time.
                    logging::info("tray host: the signal readers ended (the session bus went away?); looking now and subscribing again");
                    Woke::TimedOut
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    /// Answers the scripted probes in order, the last one for ever, and wakes a scripted number of times before it says stop.
    struct Script {
        probes: RefCell<VecDeque<HostProbe>>,
        wakes: RefCell<usize>,
        /// The longest wait asked for.
        longest: RefCell<Duration>,
    }

    impl Script {
        fn new(probes: &[HostProbe]) -> Self {
            Script {
                probes: RefCell::new(probes.iter().cloned().collect()),
                wakes: RefCell::new(0),
                longest: RefCell::new(Duration::ZERO),
            }
        }

        fn waking(self, times: usize) -> Self {
            *self.wakes.borrow_mut() = times;
            self
        }
    }

    impl HostSource for Script {
        fn probe(&self) -> HostProbe {
            let mut q = self.probes.borrow_mut();
            if q.len() > 1 {
                q.pop_front().unwrap()
            } else {
                q.front().cloned().unwrap()
            }
        }

        fn wait_for_change(&self, max: Duration) -> Woke {
            let mut longest = self.longest.borrow_mut();
            *longest = (*longest).max(max);
            let mut wakes = self.wakes.borrow_mut();
            if *wakes == 0 {
                Woke::Stop
            } else {
                *wakes -= 1;
                Woke::Signal
            }
        }
    }

    #[derive(Default)]
    struct Spy {
        published: Vec<TrayAvailability>,
        shell: Vec<bool>,
        checked: usize,
        log: Vec<String>,
    }

    impl HostEffects for Spy {
        fn publish(&mut self, now: &TrayAvailability) {
            self.published.push(now.clone());
        }
        fn shell_tray_available(&mut self, available: bool) {
            self.shell.push(available);
        }
        fn check_icons(&mut self) {
            self.checked += 1;
        }
        fn log(&mut self, line: &str) {
            self.log.push(line.to_string());
        }
    }

    use HostProbe::{NoHostRegistered, Present, WatcherAbsent};

    #[test]
    fn an_absent_watcher_is_published_as_no_host_and_the_shell_is_told_there_is_no_tray() {
        let mut t = HostTracker::new();
        let mut spy = Spy::default();
        step(&mut t, &WatcherAbsent, Duration::ZERO, &mut spy);
        assert_eq!(spy.published, vec![TrayAvailability::no_host()]);
        assert_eq!(spy.shell, vec![false]);
        assert_eq!(spy.checked, 0);
        assert!(spy.log[0].contains("nothing owns org.kde.StatusNotifierWatcher"), "{:?}", spy.log);
    }

    #[test]
    fn a_present_host_is_shown_and_nothing_is_rebuilt_at_the_start() {
        let mut t = HostTracker::new();
        let mut spy = Spy::default();
        step(&mut t, &Present, Duration::ZERO, &mut spy);
        assert_eq!(spy.published, vec![TrayAvailability::Shown]);
        assert_eq!(spy.shell, vec![true]);
        assert_eq!(spy.checked, 0);
    }

    #[test]
    fn a_host_that_appears_later_makes_the_icons_again_once_and_is_logged_with_when() {
        let source = Script::new(&[WatcherAbsent, WatcherAbsent, NoHostRegistered, Present, Present, Present]).waking(4);
        let mut t = HostTracker::new();
        let mut spy = Spy::default();
        step(&mut t, &source.probe(), Duration::ZERO, &mut spy);
        let mut clock = Duration::ZERO;
        watch(&source, &mut t, &mut spy, || {
            clock += Duration::from_secs(2);
            clock
        });
        assert_eq!(spy.checked, 1, "checked once, not on every look");
        assert_eq!(spy.shell, vec![false, true]);
        assert_eq!(spy.published, vec![TrayAvailability::no_host(), TrayAvailability::Shown]);
        let appeared = spy.log.iter().find(|l| l.contains("appeared")).expect("the appearance is logged");
        assert!(appeared.contains("6 s after the start"), "{appeared}");
    }

    #[test]
    fn a_host_that_goes_away_is_published_and_the_shell_loses_its_tray() {
        let source = Script::new(&[Present, WatcherAbsent]).waking(1);
        let mut t = HostTracker::new();
        let mut spy = Spy::default();
        step(&mut t, &source.probe(), Duration::ZERO, &mut spy);
        watch(&source, &mut t, &mut spy, || Duration::from_secs(5));
        assert_eq!(spy.shell, vec![true, false]);
        assert_eq!(spy.published.last(), Some(&TrayAvailability::no_host()));
        assert_eq!(spy.checked, 0);
        assert!(spy.log.iter().any(|l| l.contains("gone")));
    }

    #[test]
    fn the_watch_never_waits_less_than_the_slow_poll_so_it_costs_no_idle_cpu() {
        let source = Script::new(&[Present]).waking(3);
        let mut t = HostTracker::new();
        let mut spy = Spy::default();
        watch(&source, &mut t, &mut spy, || Duration::ZERO);
        assert_eq!(*source.longest.borrow(), SLOW_POLL);
        assert!(SLOW_POLL >= Duration::from_secs(60));
    }

    #[test]
    fn the_start_waits_the_grace_for_a_late_host_and_stops_as_soon_as_it_is_there() {
        let source = Script::new(&[WatcherAbsent, NoHostRegistered, Present]);
        let mut slept = Vec::new();
        let probe = probe_at_start(&source, START_GRACE, Duration::from_secs(1), |d| {
            slept.push(d);
            true
        });
        assert_eq!(probe, Present);
        assert_eq!(slept.len(), 2);
    }

    #[test]
    fn the_start_gives_up_after_the_grace_with_the_last_look() {
        let source = Script::new(&[WatcherAbsent]);
        let mut slept = Duration::ZERO;
        let probe = probe_at_start(&source, START_GRACE, Duration::from_secs(1), |d| {
            slept += d;
            true
        });
        assert_eq!(probe, WatcherAbsent);
        assert_eq!(slept, START_GRACE);
    }

    #[test]
    fn an_unreadable_bus_raises_no_alarm_and_keeps_the_tray() {
        let mut t = HostTracker::new();
        let mut spy = Spy::default();
        step(
            &mut t,
            &HostProbe::CantTell("no session bus: refused".into()),
            Duration::ZERO,
            &mut spy,
        );
        assert_eq!(spy.published, vec![TrayAvailability::Shown]);
        assert_eq!(spy.shell, vec![true]);
        assert!(spy.log[0].contains("refused"));
    }

    /// The app's effects over a window that is told, the status bar and the icons' commands.
    fn app_effects(answer: Result<(), String>) -> (AppEffects, Arc<crate::front::fake::FakeFront>, Arc<std::sync::Mutex<Vec<String>>>) {
        let front = Arc::new(crate::front::fake::FakeFront::default());
        let did = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (tray, icons) = (did.clone(), did.clone());
        let effects = AppEffects {
            state: TrayHostState::default(),
            front: front.clone(),
            hub: Hub::default(),
            tray_available: Box::new(move |there| tray.lock().unwrap().push(format!("tray {there}"))),
            to_icons: Box::new(move |command| {
                icons.lock().unwrap().push(format!("{command:?}"));
                answer.clone()
            }),
        };
        (effects, front, did)
    }

    /// Without a host the window is told, the status bar has a row, the icons count as not shown and the window layer has no tray.
    /// When a host appears, all of that is taken back and the icons are looked at again.
    #[test]
    fn the_app_follows_the_host() {
        let (mut effects, front, did) = app_effects(Err("the main thread is gone".into()));
        let health = paddock_health::Health::new(effects.hub.services(), Box::new(|_, _| ())).unwrap();
        effects.hub.attach_health(health.clone());
        let (state, mut t) = (effects.state.clone(), HostTracker::new());
        assert!(state.hides_icons().is_none(), "before the first look the icons count as shown");
        step(&mut t, &WatcherAbsent, Duration::ZERO, &mut effects);
        assert!(matches!(&front.take()[..], [Push::Tray(now)] if !now.is_shown()));
        assert!(health.is_in_outage(crate::health::TRAY));
        assert!(matches!(state.hides_icons(), Some(crate::tray::Shown::No(_))));
        assert_eq!(std::mem::take(&mut *did.lock().unwrap()), ["tray false"]);
        step(&mut t, &Present, Duration::from_secs(9), &mut effects);
        assert!(matches!(&front.take()[..], [Push::Tray(now)] if now.is_shown()));
        assert!(!health.is_in_outage(crate::health::TRAY));
        assert!(state.hides_icons().is_none());
        let did = did.lock().unwrap().clone();
        assert!(
            did.contains(&"tray true".to_string()) && did.contains(&format!("{:?}", crate::tray::host_appeared())),
            "{did:?}"
        );
    }

    /// The start says at once whether there is a tray, and a host that appears later is noticed by the watch.
    #[test]
    fn the_start_goes_on_watching_for_a_host() {
        let (effects, _front, did) = app_effects(Ok(()));
        let source = Script::new(&[HostProbe::CantTell("refused".into()), WatcherAbsent, Present]).waking(2);
        start(source, effects);
        paddock_testkit::wait::wait_until("the watch saw the host", || did.lock().unwrap().len() == 4);
        assert_eq!(did.lock().unwrap()[..3], ["tray true", "tray false", "tray true"]);
        let (effects, _front, _) = app_effects(Ok(()));
        assert!(start(Script::new(&[Present]), effects));
    }

    #[test]
    fn the_health_words_are_the_engines() {
        let (head, advice) = health_words();
        assert!(head.starts_with("Your desktop"));
        assert!(advice.contains("gnome-shell-extension-appindicator"));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod bus_tests {
    //! The adapter against a real private session bus (`dbus-daemon`) with a fake watcher, so the property read is proven, not
    //! assumed. A missing `dbus-daemon` fails the test with the install step.
    use super::dbus::{DbusSource, WATCHER};
    use super::{HostProbe, HostSource, Woke};
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;
    use zbus::object_server::SignalEmitter;

    struct Bus {
        child: Child,
        address: String,
    }

    impl Bus {
        fn start() -> Bus {
            let mut child = dyno_platform::process::command("dbus-daemon")
                .args(["--session", "--nofork", "--print-address"])
                .stdout(Stdio::piped())
                .spawn()
                .expect("dbus-daemon is needed for this test (apt install dbus-daemon)");
            let out = child.stdout.take().expect("piped");
            let mut address = String::new();
            BufReader::new(out).read_line(&mut address).expect("the bus prints its address");
            Bus {
                child,
                address: address.trim().to_string(),
            }
        }
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    struct Watcher {
        registered: Arc<AtomicBool>,
    }

    #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
    impl Watcher {
        #[zbus(property)]
        fn is_status_notifier_host_registered(&self) -> bool {
            self.registered.load(Ordering::SeqCst)
        }

        #[zbus(signal)]
        async fn status_notifier_host_registered(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    }

    fn own_watcher(address: &str, registered: &Arc<AtomicBool>) -> zbus::blocking::Connection {
        zbus::blocking::connection::Builder::address(address)
            .expect("address")
            .name(WATCHER)
            .expect("name")
            .serve_at(
                "/StatusNotifierWatcher",
                Watcher {
                    registered: registered.clone(),
                },
            )
            .expect("serve")
            .build()
            .expect("the fake watcher connects")
    }

    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn the_adapter_reads_absent_unregistered_and_present_from_a_real_bus() {
        let bus = Bus::start();
        let source = DbusSource::at(&bus.address);
        assert_eq!(source.probe(), HostProbe::WatcherAbsent);
        let registered = Arc::new(AtomicBool::new(false));
        let watcher = own_watcher(&bus.address, &registered);
        assert_eq!(source.probe(), HostProbe::NoHostRegistered);
        drop(watcher);
        registered.store(true, Ordering::SeqCst);
        let _present = own_watcher(&bus.address, &registered);
        assert_eq!(source.probe(), HostProbe::Present);
    }

    #[test]
    fn the_watcher_appearing_on_the_bus_wakes_the_wait_by_signal_not_by_timeout() {
        let bus = Bus::start();
        let source = DbusSource::at(&bus.address);
        assert_eq!(source.probe(), HostProbe::WatcherAbsent);
        let registered = Arc::new(AtomicBool::new(false));
        let _watcher = own_watcher(&bus.address, &registered);
        assert_eq!(source.wait_for_change(LONG), Woke::Signal);
        assert_eq!(source.probe(), HostProbe::NoHostRegistered);
    }

    #[test]
    fn a_host_registering_with_a_watcher_that_is_already_there_wakes_the_wait() {
        let bus = Bus::start();
        let registered = Arc::new(AtomicBool::new(false));
        let watcher = own_watcher(&bus.address, &registered);
        let source = DbusSource::at(&bus.address);
        assert_eq!(source.probe(), HostProbe::NoHostRegistered);
        registered.store(true, Ordering::SeqCst);
        let emitter = SignalEmitter::new(watcher.inner(), "/StatusNotifierWatcher").expect("emitter");
        zbus::block_on(Watcher::status_notifier_host_registered(&emitter)).expect("the signal is sent");
        assert_eq!(source.wait_for_change(LONG), Woke::Signal);
        assert_eq!(source.probe(), HostProbe::Present);
    }

    #[test]
    fn the_watcher_leaving_the_bus_wakes_the_wait() {
        let bus = Bus::start();
        let registered = Arc::new(AtomicBool::new(true));
        let watcher = own_watcher(&bus.address, &registered);
        let source = DbusSource::at(&bus.address);
        assert_eq!(source.probe(), HostProbe::Present);
        drop(watcher);
        assert_eq!(source.wait_for_change(LONG), Woke::Signal);
        assert_eq!(source.probe(), HostProbe::WatcherAbsent);
    }

    #[test]
    fn a_quiet_bus_times_out_instead_of_waking() {
        let bus = Bus::start();
        let source = DbusSource::at(&bus.address);
        assert_eq!(source.wait_for_change(Duration::from_millis(300)), Woke::TimedOut);
    }

    #[test]
    fn a_bus_that_is_not_there_is_cant_tell_with_the_reason_and_the_wait_falls_back_to_the_timeout() {
        let source = DbusSource::at("unix:path=/nonexistent/dyno-test-bus");
        match source.probe() {
            HostProbe::CantTell(why) => assert!(why.contains("no session bus"), "{why}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(source.wait_for_change(Duration::from_millis(100)), Woke::TimedOut);
    }
}

//! Pushed events from the service: one subscription thread forwards them to the UI (`pitcrew://event`), keeps the
//! tray current and shows native notifications. It reconnects with backoff, and the UI and tray say when the
//! service is unavailable. No polling.

use crate::commands::SharedClient;
use crate::dto::{BackendEvent, ConnectionState, StatusReply};
use crate::service_client::{subscribe, ClientError, ServiceClient};
use pitcrew_core::names::RunnerName;
use pitcrew_core::notify::Notification;
use pitcrew_core::protocol::{Request, Response, RunnerSnapshot, ServiceEvent};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tauri_plugin_notification::NotificationExt;

/// The Tauri event the UI listens to.
pub const EVENT: &str = "pitcrew://event";
/// Asks the UI to show a page (payload: a route such as `/logs/build-pc`).
pub const NAVIGATE: &str = "pitcrew://navigate";

/// The latest status and connection, for commands and the tray.
#[derive(Default)]
pub struct Latest {
    status: Mutex<Option<StatusReply>>,
    connection: Mutex<Option<ConnectionState>>,
}

impl Latest {
    /// The last status pushed.
    pub fn status(&self) -> Option<StatusReply> {
        self.status.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// The connection now.
    pub fn connection(&self) -> ConnectionState {
        self.connection
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .unwrap_or(ConnectionState::Connecting)
    }

    fn set_status(&self, s: StatusReply) {
        *self.status.lock().unwrap_or_else(|p| p.into_inner()) = Some(s);
    }

    fn set_connection(&self, c: ConnectionState) {
        *self.connection.lock().unwrap_or_else(|p| p.into_inner()) = Some(c);
    }
}

/// The page a tray action opens, if it opens one: the runner's logs, processes or configuration.
pub fn page_route(action: &str, runner: &str) -> Option<String> {
    match action {
        "logs" => Some(format!("/logs/{runner}")),
        "processes" => Some(format!("/runners/{runner}/processes")),
        "config" => Some(format!("/runners/{runner}/config")),
        _ => None,
    }
}

/// The last page the shell asked the window to open, until a window takes it (one created by that same action only
/// starts listening after it was asked).
#[derive(Default)]
pub struct PendingNav(Mutex<Option<String>>);

impl PendingNav {
    /// Remembers `route`.
    pub fn set(&self, route: String) {
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = Some(route);
    }

    /// The remembered route, once.
    pub fn take(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).take()
    }
}

/// What an entry of the tray's menu asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayWork {
    /// Show this page of the window.
    Page(String),
    /// Ask the service.
    Ask(Box<Request>),
}

/// The work behind the tray's `action` for `runner`; `None` for a name or an action that is none.
pub fn tray_work(action: &str, runner: &str) -> Option<TrayWork> {
    let name = RunnerName::parse(runner).ok()?;
    if let Some(route) = page_route(action, name.as_str()) {
        return Some(TrayWork::Page(route));
    }
    Some(TrayWork::Ask(Box::new(match action {
        "start" => Request::Start { runner: name },
        "stop" => Request::Stop { runner: name },
        "restart" => Request::Restart { runner: name },
        "drain" => Request::Drain { runner: name },
        "resume" => Request::Resume { runner: name },
        "applyUpdate" => Request::ApplyUpdate { runner: name },
        "clean" => Request::CleanDisk { runner: name },
        _ => return None,
    })))
}

/// Asks the service and returns why it did not work, in words for a notification.
pub fn problem_of(client: &dyn ServiceClient, request: Request) -> Option<String> {
    match client.request(request) {
        Ok(Response::Error(e)) => Some(e.message),
        Err(e) => Some(e.to_string()),
        Ok(_) => None,
    }
}

/// Runs a request of the tray off the caller's thread; `failed` gets the reason when it did not work.
pub fn run_tray_request(client: SharedClient, request: Request, failed: impl FnOnce(String) + Send + 'static) {
    std::thread::spawn(move || {
        if let Some(message) = problem_of(client.as_ref(), request) {
            failed(message);
        }
    });
}

/// Where the feed shows what the service pushes: the window, the tray and the system's notifications.
pub trait Shell: Send {
    /// Tray icon, tooltip and menu for these runners.
    fn tray(&self, runners: &[RunnerSnapshot], connected: bool);
    /// An event for the window.
    fn event(&self, event: BackendEvent);
    /// A notification of the system.
    fn notify(&self, title: &str, body: &str);
    /// The user's own channels (webhook, ntfy, mail).
    fn channels(&self, n: &Notification);
}

/// The first wait after a connection ended, and the longest: it doubles in between.
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(15);

/// The subscription to the service, kept up: it hands each push to the [`Shell`], says when the service can't be reached, and connects
/// again after a growing wait.
pub struct Feed<S> {
    latest: Arc<Latest>,
    shell: S,
    wait: Duration,
    menu: String,
}

impl<S: Shell> Feed<S> {
    /// A feed that keeps `latest` current and shows on `shell`.
    pub fn new(latest: Arc<Latest>, shell: S) -> Self {
        Feed {
            latest,
            shell,
            wait: FIRST_WAIT,
            menu: String::new(),
        }
    }

    /// One connection from its start to its end over `subscribe` ([`crate::service_client::subscribe`] in the app). Returns how long to
    /// wait before the next one.
    pub fn connect_once(&mut self, subscribe: impl FnOnce(OnConnected<'_>, OnPush<'_>) -> Result<(), ClientError>) -> Duration {
        connection(&self.latest, &self.shell, ConnectionState::Connecting);
        let (latest, shell, menu) = (&self.latest, &self.shell, &mut self.menu);
        let result = subscribe(
            &mut |v| connection(latest, shell, ConnectionState::Connected { service_version: v }),
            &mut |r| {
                if let Response::Event { event } = r {
                    show(latest, shell, menu, event);
                }
                true
            },
        );
        self.menu.clear();
        match result {
            Err(ClientError::Mismatch(message)) => connection(&self.latest, &self.shell, ConnectionState::Mismatch { message }),
            Err(e) => connection(&self.latest, &self.shell, ConnectionState::Unavailable { message: e.to_string() }),
            Ok(()) => {}
        }
        let wait = self.wait;
        self.wait = (wait * 2).min(LONGEST_WAIT);
        if matches!(self.latest.connection(), ConnectionState::Connected { .. }) {
            self.wait = FIRST_WAIT;
        }
        wait
    }
}

/// Gets the service's version once the subscription stands.
pub type OnConnected<'a> = &'a mut dyn FnMut(String);
/// Gets each push; `false` ends the subscription.
pub type OnPush<'a> = &'a mut dyn FnMut(Response) -> bool;

/// A new state of the connection is kept and shown; the same one again is not.
fn connection(latest: &Latest, shell: &impl Shell, c: ConnectionState) {
    if latest.connection() == c {
        return;
    }
    latest.set_connection(c.clone());
    let connected = matches!(c, ConnectionState::Connected { .. });
    let runners = latest.status().map(|s| s.runners).unwrap_or_default();
    shell.tray(if connected { &runners } else { &[] }, connected);
    shell.event(BackendEvent::Connection { connection: c });
}

fn show(latest: &Latest, shell: &impl Shell, menu: &mut String, event: ServiceEvent) {
    match event {
        ServiceEvent::Status { runners, service } => {
            let status = StatusReply { runners, service };
            let key = menu_key(&status);
            if key != *menu {
                *menu = key;
                shell.tray(&status.runners, true);
            }
            latest.set_status(status.clone());
            shell.event(BackendEvent::Status { status });
        }
        ServiceEvent::Notification { notification } => {
            shell.notify(&notification.title, &notification.body);
            shell.channels(&notification);
            shell.event(BackendEvent::Notification { notification });
        }
    }
}

/// A key of what the tray menu shows, so it is rebuilt only when that changes (rebuilding closes an open menu).
fn menu_key(s: &StatusReply) -> String {
    s.runners
        .iter()
        .map(|r| {
            format!(
                "{}|{:?}|{:?}|{}|{}|{:?}",
                r.name,
                r.status,
                r.current_job.as_ref().map(|j| (&j.info.repository, &j.info.job)),
                r.update_target.is_some(),
                r.running_since.is_some(),
                r.disk.map(|d| d.low)
            )
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Starts the subscription on a thread of its own; it runs until the program ends.
pub fn start(latest: Arc<Latest>, shell: impl Shell + 'static) -> std::io::Result<()> {
    let mut feed = Feed::new(latest, shell);
    std::thread::Builder::new()
        .name("pitcrew-events".into())
        .spawn(move || loop {
            let wait = feed.connect_once(|connected, push| subscribe(connected, push));
            std::thread::sleep(wait);
        })
        .map(|_| ())
}

/// The [`Shell`] of the web window.
pub struct TauriShell<R: Runtime>(pub AppHandle<R>);

impl<R: Runtime> Shell for TauriShell<R> {
    fn tray(&self, runners: &[RunnerSnapshot], connected: bool) {
        crate::tray::update(&self.0, runners, connected);
    }

    fn event(&self, event: BackendEvent) {
        let _ = self.0.emit(EVENT, event);
    }

    fn notify(&self, title: &str, body: &str) {
        let _ = self.0.notification().builder().title(title).body(body).show();
    }

    fn channels(&self, n: &Notification) {
        if let Ok(dir) = self.0.path().app_data_dir() {
            crate::channels::dispatch_in_background(dir, n);
        }
    }
}

/// Runs a tray action; the window is told which page to show, a failure becomes a notification.
pub fn run_tray_action<R: Runtime>(app: &AppHandle<R>, action: &str, runner: &str) {
    match tray_work(action, runner) {
        Some(TrayWork::Page(route)) => {
            // Kept until the window asks: a window the tray just created may not listen yet.
            app.state::<PendingNav>().set(route.clone());
            let _ = app.emit(NAVIGATE, route);
        }
        Some(TrayWork::Ask(request)) => {
            let shell = TauriShell(app.clone());
            run_tray_request(app.state::<SharedClient>().inner().clone(), *request, move |message| {
                shell.notify("Pitcrew", &message);
            });
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_latest_status_survives_a_poisoned_lock() {
        let l = Latest::default();
        assert_eq!(l.connection(), ConnectionState::Connecting);
        let l = std::sync::Arc::new(l);
        let l2 = l.clone();
        let _ = std::thread::spawn(move || {
            let _g = l2.connection.lock().unwrap();
            panic!("poison it");
        })
        .join();
        l.set_connection(ConnectionState::Unavailable { message: "x".into() });
        assert!(matches!(l.connection(), ConnectionState::Unavailable { .. }));
        assert!(l.status().is_none());
    }
}

#[cfg(test)]
mod nav_tests {
    use super::*;

    #[test]
    fn tray_pages_have_routes_and_a_pending_route_is_taken_once() {
        assert_eq!(page_route("logs", "mac").as_deref(), Some("/logs/mac"));
        assert_eq!(page_route("processes", "mac").as_deref(), Some("/runners/mac/processes"));
        assert_eq!(page_route("config", "mac").as_deref(), Some("/runners/mac/config"));
        assert_eq!(page_route("clean", "mac"), None);
        let p = PendingNav::default();
        p.set("/logs/mac".into());
        assert_eq!(p.take().as_deref(), Some("/logs/mac"));
        assert_eq!(p.take(), None);
    }
}

#[cfg(test)]
mod feed_tests {
    use super::*;
    use crate::test_data::{info, runner, Fake};
    use pitcrew_core::health::RunnerStatus;
    use pitcrew_core::protocol::{ErrorCode, ServiceError};

    /// Writes down what it is shown.
    #[derive(Clone, Default)]
    struct Seen(Arc<Mutex<Vec<String>>>);

    impl Seen {
        fn add(&self, line: String) {
            self.0.lock().unwrap().push(line);
        }
        fn take(&self) -> Vec<String> {
            std::mem::take(&mut self.0.lock().unwrap())
        }
    }

    impl Shell for Seen {
        fn tray(&self, runners: &[RunnerSnapshot], connected: bool) {
            self.add(format!("tray {} {connected}", runners.len()));
        }
        fn event(&self, event: BackendEvent) {
            self.add(match event {
                BackendEvent::Status { status } => format!("status {}", status.runners.len()),
                BackendEvent::Notification { notification } => format!("event {}", notification.title),
                BackendEvent::Connection { connection } => format!("{connection:?}").chars().take_while(|c| c.is_alphanumeric()).collect(),
            });
        }
        fn notify(&self, title: &str, body: &str) {
            self.add(format!("notify {title}: {body}"));
        }
        fn channels(&self, n: &Notification) {
            self.add(format!("channels {}", n.title));
        }
    }

    fn feed() -> (Feed<Seen>, Seen, Arc<Latest>) {
        let (seen, latest) = (Seen::default(), Arc::<Latest>::default());
        (Feed::new(latest.clone(), seen.clone()), seen, latest)
    }

    fn status(status: RunnerStatus) -> Response {
        let mut r = runner("a");
        r.status = status;
        Response::Event {
            event: ServiceEvent::Status {
                runners: vec![r],
                service: info(),
            },
        }
    }

    fn gone() -> Result<(), ClientError> {
        Err(ClientError::Unavailable("gone".into()))
    }

    #[test]
    fn the_menu_is_rebuilt_only_when_it_changes_and_again_after_a_break() {
        let (mut feed, seen, latest) = feed();
        feed.connect_once(|connected, push| {
            connected("1.0".into());
            for s in [RunnerStatus::Idle, RunnerStatus::Idle, RunnerStatus::Busy] {
                assert!(push(status(s)), "a push never ends the subscription");
            }
            gone()
        });
        // Connecting is the state at the start, so it is no news.
        let lines = [
            "tray 0 true",
            "Connected",
            "tray 1 true",
            "status 1",
            "status 1",
            "tray 1 true",
            "status 1",
        ];
        assert_eq!(seen.take(), [&lines[..], &["tray 0 false", "Unavailable"]].concat());
        assert_eq!(latest.status().unwrap().runners[0].status, RunnerStatus::Busy);

        feed.connect_once(|connected, push| {
            connected("1.0".into());
            push(status(RunnerStatus::Busy));
            gone()
        });
        assert_eq!(
            seen.take(),
            [
                "tray 0 false",
                "Connecting",
                "tray 1 true",
                "Connected",
                "tray 1 true",
                "status 1",
                "tray 0 false",
                "Unavailable"
            ],
            "after a break the known runners come back at once, and the menu is built again"
        );
    }

    #[test]
    fn a_notification_reaches_the_system_the_channels_and_the_window() {
        let (mut feed, seen, _) = feed();
        let notification: Notification = serde_json::from_value(serde_json::json!({
            "kind": "diskLow", "severity": "warning", "runner": "a", "title": "Low", "body": "5 GB", "at": 1
        }))
        .unwrap();
        feed.connect_once(|_, push| {
            push(Response::Event {
                event: ServiceEvent::Notification { notification },
            });
            push(Response::Ok);
            Err(ClientError::Mismatch("newer".into()))
        });
        assert_eq!(
            seen.take(),
            ["notify Low: 5 GB", "channels Low", "event Low", "tray 0 false", "Mismatch"]
        );
    }

    #[test]
    fn the_wait_doubles_up_to_fifteen_seconds() {
        let (mut feed, seen, _) = feed();
        let waits: Vec<u64> = (0..6).map(|_| feed.connect_once(|_, _| gone()).as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 8, 15, 15]);
        assert_eq!(seen.take().iter().filter(|l| *l == "Unavailable").count(), 6);
    }

    #[test]
    fn the_trays_work_is_a_page_or_a_request_and_its_failure_has_words() {
        assert_eq!(tray_work("logs", "a"), Some(TrayWork::Page("/logs/a".into())));
        for action in ["start", "stop", "restart", "drain", "resume", "applyUpdate", "clean"] {
            assert!(matches!(tray_work(action, "a"), Some(TrayWork::Ask(_))), "{action}");
        }
        assert_eq!(tray_work("format", "a"), None);
        assert_eq!(tray_work("logs", "../a"), None);

        let Some(TrayWork::Ask(stop)) = tray_work("stop", "a") else {
            panic!()
        };
        let ok = Fake::new(|_| Ok(Response::Ok));
        assert_eq!(problem_of(&ok, (*stop).clone()), None);
        let busy = Fake::new(|_| Ok(Response::Error(ServiceError::new(ErrorCode::Busy, "later"))));
        assert_eq!(problem_of(&busy, (*stop).clone()).as_deref(), Some("later"));
        let (tx, rx) = std::sync::mpsc::channel();
        run_tray_request(Arc::new(Fake::unavailable()), *stop, move |m| tx.send(m).unwrap());
        assert!(rx.recv().unwrap().starts_with("The Pitcrew service is not running"));
    }
}

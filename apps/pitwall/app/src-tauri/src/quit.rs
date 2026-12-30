//! Quitting Pitwall (ADR 0021). The service keeps serving unless the user chose otherwise: the setting "When you quit
//! Pitwall" is keep serving (default), stop serving, or ask each time. Stopping serving asks the server to unload every
//! model, end every engine process (gracefully, then killed) and pause until Pitwall is opened again or serving is
//! resumed; the service itself stays registered. What a quit needs from the windows
//! is behind [`QuitWindow`].

use crate::commands::forward;
use crate::server_client::ServerClient;
use pitwall_core::config::OnQuit;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};

/// What quitting does about serving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitChoice {
    /// Leave the service serving.
    KeepServing,
    /// Stop serving first.
    StopServing,
}

/// What to do when the user quits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// Quit now, doing this about serving.
    Quit(QuitChoice),
    /// Ask the user first.
    Ask,
}

/// The decision for a setting.
pub fn plan(on_quit: OnQuit) -> Plan {
    match on_quit {
        OnQuit::KeepServing => Plan::Quit(QuitChoice::KeepServing),
        OnQuit::StopServing => Plan::Quit(QuitChoice::StopServing),
        OnQuit::Ask => Plan::Ask,
    }
}

/// The setting in the server's `settings` answer; anything unreadable is the default (keep serving).
pub fn on_quit_of(settings: &Value) -> OnQuit {
    settings
        .pointer("/general/onQuit")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

/// The settings with "remember my choice" applied.
pub fn remember(mut settings: Value, choice: QuitChoice) -> Value {
    let value = match choice {
        QuitChoice::KeepServing => OnQuit::KeepServing,
        QuitChoice::StopServing => OnQuit::StopServing,
    };
    if let Some(general) = settings.get_mut("general").and_then(Value::as_object_mut) {
        general.insert("onQuit".into(), json!(value));
    }
    settings
}

/// Reads the setting (an unreachable server reads as the default, so quitting always works).
pub async fn read_plan(client: &dyn ServerClient) -> Plan {
    match forward(client, "settings", Value::Null).await {
        Ok(s) => plan(on_quit_of(&s)),
        Err(_) => Plan::Quit(QuitChoice::KeepServing),
    }
}

/// Carries out a choice on the server: optionally remembers it, and stops serving when asked. Failures never keep the
/// app from quitting (an unreachable server has nothing to stop); they are returned for the log.
pub async fn apply(client: &dyn ServerClient, choice: QuitChoice, remember_choice: bool) -> Vec<String> {
    let mut problems = vec![];
    if remember_choice {
        match forward(client, "settings", Value::Null).await {
            Ok(s) => {
                if let Err(e) = forward(client, "save_settings", json!({ "settings": remember(s, choice) })).await {
                    problems.push(format!("could not remember the choice: {}", e.message));
                }
            }
            Err(e) => problems.push(format!("could not remember the choice: {}", e.message)),
        }
    }
    if choice == QuitChoice::StopServing {
        if let Err(e) = forward(client, "stop_serving", Value::Null).await {
            problems.push(format!("could not stop serving: {}", e.message));
        }
    }
    problems
}

/// Whether the window should show the dialog as soon as it can (the quit was asked while no window was open).
#[derive(Default)]
pub struct PendingAsk(AtomicBool);

impl PendingAsk {
    /// Records that the dialog is wanted.
    pub fn set(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    /// Takes the request (once).
    pub fn take(&self) -> bool {
        self.0.swap(false, Ordering::SeqCst)
    }
}

/// What a quit needs from the windows.
pub trait QuitWindow: Send + Sync {
    /// Ends the process when the quit hasn't finished after [`crate::EXIT_STALL_LIMIT`].
    fn arm_watchdog(&self);
    /// Shows the main window; the reason when it can't be shown.
    fn show(&self) -> Result<(), String>;
    /// Tells the open window to ask what happens to serving.
    fn ask(&self);
    /// Closes the windows and ends the app.
    fn quit(&self);
}

/// Quits: arms the watchdog first (an engine that never stops would otherwise hang the quit in [`apply`]; the engines belong to the
/// service, which keeps running, so nothing is lost), applies the choice about serving, then ends the app.
pub async fn quit_now(window: &dyn QuitWindow, client: &dyn ServerClient, choice: QuitChoice, remember_choice: bool) {
    window.arm_watchdog();
    for p in apply(client, choice, remember_choice).await {
        eprintln!("Pitwall: {p}");
    }
    window.quit();
}

/// The user asked to quit with `forced` (the "Quit and stop serving" items) or by the setting (`None`).
pub async fn request(window: &dyn QuitWindow, pending: &PendingAsk, client: &dyn ServerClient, forced: Option<QuitChoice>) {
    let plan = match forced {
        Some(c) => Plan::Quit(c),
        None => read_plan(client).await,
    };
    match plan {
        Plan::Quit(choice) => quit_now(window, client, choice, false).await,
        Plan::Ask => {
            // The dialog lives in the window: open (or focus) it, and tell it, now and when it loads. A cancelled question
            // never arms the watchdog, so nothing is left half-quitting.
            if let Err(e) = window.show() {
                eprintln!("Pitwall: the window could not be shown to ask about quitting ({e})");
            }
            pending.set();
            window.ask();
        }
    }
}

/// After Pitwall was quit with "stop serving", opening it again resumes serving. Called when the app starts.
pub async fn resume_if_stopped(client: &dyn ServerClient) {
    if let Ok(o) = forward(client, "overview", Value::Null).await {
        if o.pointer("/server/serving").and_then(Value::as_str) == Some("stopped") {
            let _ = forward(client, "set_serving", json!({ "paused": false })).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server_client::fake::{FakeServer, Reply};
    use pitwall_core::mgmt::{CommandError, ErrorCode};

    #[test]
    fn the_setting_decides_and_defaults_to_keep_serving() {
        assert_eq!(plan(OnQuit::KeepServing), Plan::Quit(QuitChoice::KeepServing));
        assert_eq!(plan(OnQuit::StopServing), Plan::Quit(QuitChoice::StopServing));
        assert_eq!(plan(OnQuit::Ask), Plan::Ask);
        assert_eq!(on_quit_of(&json!({"general": {"onQuit": "stopServing"}})), OnQuit::StopServing);
        assert_eq!(on_quit_of(&json!({"general": {"onQuit": "ask"}})), OnQuit::Ask);
        for missing in [
            json!({}),
            json!({"general": {}}),
            json!({"general": {"onQuit": "explode"}}),
            json!(null),
        ] {
            assert_eq!(on_quit_of(&missing), OnQuit::KeepServing, "{missing}");
        }
    }

    #[test]
    fn remembering_changes_only_the_quit_setting() {
        let s = json!({"general": {"theme": "dark", "onQuit": "ask"}, "server": {"port": 1}});
        let r = remember(s, QuitChoice::StopServing);
        assert_eq!(
            r,
            json!({"general": {"theme": "dark", "onQuit": "stopServing"}, "server": {"port": 1}})
        );
        assert_eq!(remember(json!({}), QuitChoice::KeepServing), json!({}));
    }

    #[tokio::test]
    async fn stopping_asks_the_server_and_remembering_saves_the_setting() {
        let f = FakeServer::new();
        f.reply("settings", Reply::Ok(json!({"general": {"onQuit": "ask"}})));
        assert!(apply(&f, QuitChoice::StopServing, true).await.is_empty());
        let calls = f.calls();
        let names: Vec<&str> = calls.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(names, ["settings", "save_settings", "stop_serving"], "remember first, then stop");
        assert_eq!(calls[1].1["settings"]["general"]["onQuit"], "stopServing");

        let f = FakeServer::new();
        assert!(apply(&f, QuitChoice::KeepServing, false).await.is_empty());
        assert!(f.calls().is_empty(), "keeping serving touches nothing");
    }

    #[tokio::test]
    async fn an_unreachable_server_never_keeps_the_app_from_quitting() {
        let down = CommandError::new(ErrorCode::ServerUnavailable, "not running");
        let f = FakeServer::new();
        f.reply("settings", Reply::Err(down.clone()))
            .reply("stop_serving", Reply::Err(down));
        assert_eq!(read_plan(&f).await, Plan::Quit(QuitChoice::KeepServing));
        let problems = apply(&f, QuitChoice::StopServing, true).await;
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems.iter().all(|p| p.contains("not running")));
    }

    #[tokio::test]
    async fn opening_pitwall_resumes_only_a_stopped_server() {
        let f = FakeServer::new();
        f.reply("overview", Reply::Ok(json!({"server": {"serving": "stopped"}})));
        resume_if_stopped(&f).await;
        assert_eq!(f.calls().last().unwrap(), &("set_serving".to_string(), json!({"paused": false})));

        let f = FakeServer::new();
        f.reply("overview", Reply::Ok(json!({"server": {"serving": "paused"}})));
        resume_if_stopped(&f).await;
        assert_eq!(f.calls().len(), 1, "a pause the user chose stays");
    }

    /// Notes each step with the number of calls the server had got by then.
    struct Steps<'a> {
        server: &'a FakeServer,
        shown: Result<(), String>,
        seen: std::sync::Mutex<Vec<(&'static str, usize)>>,
    }

    impl<'a> Steps<'a> {
        fn new(server: &'a FakeServer) -> Steps<'a> {
            Steps {
                server,
                shown: Ok(()),
                seen: Default::default(),
            }
        }
        fn note(&self, step: &'static str) {
            self.seen.lock().unwrap().push((step, self.server.calls().len()));
        }
        fn seen(&self) -> Vec<(&'static str, usize)> {
            self.seen.lock().unwrap().clone()
        }
    }

    impl QuitWindow for Steps<'_> {
        fn arm_watchdog(&self) {
            self.note("watchdog");
        }
        fn show(&self) -> Result<(), String> {
            self.note("show");
            self.shown.clone()
        }
        fn ask(&self) {
            self.note("ask");
        }
        fn quit(&self) {
            self.note("quit");
        }
    }

    /// The watchdog comes before the server is asked to stop: a stop that never ends must not keep the app open.
    #[tokio::test]
    async fn quitting_arms_the_watchdog_stops_serving_and_then_ends() {
        let server = FakeServer::new();
        server.reply("settings", Reply::Ok(json!({"general": {"onQuit": "stopServing"}})));
        let (window, pending) = (Steps::new(&server), PendingAsk::default());
        request(&window, &pending, &server, None).await;
        assert_eq!(window.seen(), [("watchdog", 1), ("quit", 2)]);
        assert_eq!(server.calls()[1].0, "stop_serving");
        assert!(!pending.take());
    }

    #[tokio::test]
    async fn ask_each_time_shows_the_window_and_does_not_quit() {
        let server = FakeServer::new();
        server.reply("settings", Reply::Ok(json!({"general": {"onQuit": "ask"}})));
        let mut window = Steps::new(&server);
        window.shown = Err("no display".into());
        let pending = PendingAsk::default();
        request(&window, &pending, &server, None).await;
        assert_eq!(window.seen(), [("show", 1), ("ask", 1)], "no watchdog, no quit");
        assert_eq!(server.calls().len(), 1, "serving goes on");
        assert!(pending.take(), "the question waits for a window, also when none could be shown");
    }

    /// "Quit Pitwall and stop serving" does what it says, whatever the setting is; a server that is gone never stops it.
    #[tokio::test]
    async fn quit_and_stop_serving_reads_no_setting_and_quits_without_a_server_too() {
        let server = FakeServer::new();
        let down = CommandError::new(ErrorCode::ServerUnavailable, "not running");
        server.reply("stop_serving", Reply::Err(down));
        let (window, pending) = (Steps::new(&server), PendingAsk::default());
        request(&window, &pending, &server, Some(QuitChoice::StopServing)).await;
        let asked: Vec<String> = server.calls().into_iter().map(|(method, _)| method).collect();
        assert_eq!(asked, ["stop_serving"]);
        assert_eq!(window.seen(), [("watchdog", 0), ("quit", 1)], "the window did not come back");
    }

    #[test]
    fn the_ask_request_is_taken_once() {
        let p = PendingAsk::default();
        assert!(!p.take());
        p.set();
        assert!(p.take());
        assert!(!p.take());
    }
}

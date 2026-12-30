//! What the live feed changes in the app: the tray's facts, the tray popup's widgets and the open windows. The task that keeps the
//! connection is [`crate::live`]; what is drawn is behind [`Screen`].

use crate::commands::SharedClient;
use crate::live::{self, LiveSink};
use crate::popup::{self, PopoverPush, SharedPopup};
use crate::SharedModel;
use paddock_widgets::Edit;
use pitwall_core::mgmt::{CommandError, LiveUpdate, Overview};
use pitwall_core::widgets::{PopoverView, PopoverWidget};
use serde_json::Value;
use std::sync::Arc;
use tokio::runtime::Handle;

/// What the app draws from the feed.
pub trait Screen: Send + Sync {
    /// Passes an update on to the open windows as the server sent it, a kind that this build doesn't know included.
    fn live(&self, raw: &Value);
    /// Draws the tray icon and its menu again.
    fn tray(&self);
    /// Tells the windows what the popup's widgets show now.
    fn popup(&self, push: PopoverPush);
}

/// Where the live feed goes.
pub struct Feed {
    /// The facts the tray is drawn from.
    pub model: SharedModel,
    /// The popup's layout and facts.
    pub popup: SharedPopup,
    /// The server, for what the feed doesn't carry.
    pub client: SharedClient,
    /// What is drawn.
    pub screen: Arc<dyn Screen>,
    /// Where those reads run.
    pub runtime: Handle,
}

/// Tells the windows what changed in the popup since the last time, if anything.
pub fn publish(popup: &popup::PopupState, screen: &dyn Screen) {
    if let Some(push) = popup.changed(popup::now_ms()) {
        screen.popup(push);
    }
}

/// One edit of the popup's layout; every window hears the result.
pub fn edit_popup(popup: &popup::PopupState, screen: &dyn Screen, edit: Edit<PopoverWidget>) -> Result<PopoverView, CommandError> {
    let view = popup.edit(edit)?;
    publish(popup, screen);
    Ok(view)
}

impl Feed {
    fn with_model(&self, change: impl FnOnce(&mut crate::tray_model::TrayModel)) {
        change(&mut self.model.lock().unwrap_or_else(|p| p.into_inner()));
        self.screen.tray();
    }

    /// Reads what the feed does not carry, in the background, then tells the windows.
    fn read_extras(&self) {
        let (popup, client, screen) = (self.popup.clone(), self.client.clone(), self.screen.clone());
        self.runtime.spawn(async move {
            popup::read_extras(&popup, client.as_ref()).await;
            publish(&popup, screen.as_ref());
        });
    }
}

impl LiveSink for Feed {
    fn seed(&mut self, overview: &Overview) {
        self.with_model(|m| m.seed(overview));
        popup::seed(&self.popup, overview);
        publish(&self.popup, self.screen.as_ref());
        self.read_extras();
    }

    fn update(&mut self, raw: &Value, parsed: Option<&LiveUpdate>) {
        self.screen.live(raw);
        let Some(u) = parsed else { return };
        self.with_model(|m| m.apply(u));
        self.popup.with_facts(|f| f.apply(u, popup::now_ms()));
        publish(&self.popup, self.screen.as_ref());
        if popup::touches_updates(u) {
            let (popup, client, screen) = (self.popup.clone(), self.client.clone(), self.screen.clone());
            self.runtime.spawn(async move {
                popup::refresh_updates(&popup, client.as_ref()).await;
                publish(&popup, screen.as_ref());
            });
        }
    }

    fn disconnected(&mut self) {
        self.with_model(|m| m.set_connected(false));
        self.popup.with_facts(|f| f.set_disconnected(popup::now_ms()));
        publish(&self.popup, self.screen.as_ref());
    }
}

/// Starts the work behind the windows: the live feed always, reconnecting on its own; and, when `installed`, serving again after a
/// "stop serving" quit and (macOS) the repair of a service registration that launchd refuses. A copy that isn't installed never
/// touches the service.
pub fn start(mut feed: Feed, installed: bool) {
    let (client, runtime) = (feed.client.clone(), feed.runtime.clone());
    runtime.spawn(async move { live::run(feed.client.clone(), &mut feed).await });
    if !installed {
        return;
    }
    let resumed = client.clone();
    runtime.spawn(async move { crate::quit::resume_if_stopped(resumed.as_ref()).await });
    #[cfg(target_os = "macos")]
    watch_registration(client, runtime);
}

/// After an update launchd may refuse the registered service (a rebuilt app has a new code identity on macOS): it is registered again
/// in the background, so the server comes back without the user's help. No test starts this: it would change this Mac's services.
#[cfg(target_os = "macos")]
fn watch_registration(client: SharedClient, runtime: Handle) {
    std::thread::spawn(move || {
        let _runtime = runtime.enter();
        // Never cancelled: the thread ends with the app.
        let cancel = std::sync::atomic::AtomicBool::new(false);
        // The service may only fail later (it restarts itself onto a new binary when idle), so the shared manager's start check runs
        // again at the schedule's pace; the waits are back-off, taken from the real clock here.
        crate::repair_schedule::run(
            &mut std::thread::sleep,
            &mut || match crate::service_install::on_start(&client, &cancel) {
                Ok(started) => started,
                Err(e) => {
                    eprintln!("Pitwall: checking the service registration failed: {}", e.message);
                    None
                }
            },
        );
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::server_client::fake::{FakeServer, Reply};
    use crate::tray_model::{TrayModel, TrayState};
    use popup::tests::{
        overview,
        reads::{notice, status},
    };
    use serde_json::json;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Drawn {
        live: Mutex<Vec<Value>>,
        trays: Mutex<usize>,
        popups: Mutex<Vec<PopoverPush>>,
    }

    impl Screen for Drawn {
        fn live(&self, raw: &Value) {
            self.live.lock().unwrap().push(raw.clone());
        }
        fn tray(&self) {
            *self.trays.lock().unwrap() += 1;
        }
        fn popup(&self, push: PopoverPush) {
            self.popups.lock().unwrap().push(push);
        }
    }

    impl Drawn {
        fn trays(&self) -> usize {
            *self.trays.lock().unwrap()
        }
        /// What the popup was told last. How often it is told also depends on the real clock (a widget says how long ago).
        fn popup(&self) -> PopoverPush {
            self.popups.lock().unwrap().last().expect("the popup was told something").clone()
        }
    }

    fn feed() -> (Feed, Arc<Drawn>, Arc<FakeServer>) {
        let (screen, server) = (Arc::new(Drawn::default()), Arc::new(FakeServer::new()));
        let feed = Feed {
            model: Arc::new(Mutex::new(TrayModel::new())),
            popup: Arc::new(popup::PopupState::load(None)),
            client: server.clone(),
            screen: screen.clone(),
            runtime: Handle::current(),
        };
        (feed, screen, server)
    }

    fn state(feed: &Feed) -> TrayState {
        feed.model.lock().unwrap().view().state
    }

    /// Waits until `done`, looking once a second for ten minutes of Tokio's paused clock, which moves only when nothing else can run.
    pub(crate) async fn until(what: &str, done: impl Fn() -> bool) {
        let mut second = tokio::time::interval(std::time::Duration::from_secs(1));
        for _ in 0..600 {
            if done() {
                return;
            }
            second.tick().await;
        }
        panic!("not seen: {what}");
    }

    fn asked(server: &FakeServer, method: &str) -> bool {
        server.calls().iter().any(|(m, _)| m == method)
    }

    fn add(feed: &Feed, widget: PopoverWidget) {
        let edit = Edit::Add {
            widget,
            span: None,
            at: None,
        };
        feed.popup.edit(edit).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_snapshot_reaches_the_tray_and_the_popup_and_reads_what_the_feed_lacks() {
        let (mut feed, screen, server) = feed();
        add(&feed, PopoverWidget::Downloads);
        server.reply("downloads", Reply::Ok(json!([])));
        assert_eq!(state(&feed), TrayState::Unavailable);
        feed.seed(&overview());
        assert_eq!(state(&feed), TrayState::Idle);
        assert_eq!(screen.trays(), 1);
        let unread = screen.popup().values.placements;
        for method in ["downloads", "events", "update_notices"] {
            until(method, || asked(&server, method)).await;
        }
        until("the popup hears what was read", || screen.popup().values.placements != unread).await;
    }

    #[tokio::test]
    async fn an_update_of_an_unknown_kind_still_reaches_the_windows() {
        let (mut feed, screen, _) = feed();
        feed.update(&json!({"kind": "somethingNew"}), None);
        assert_eq!(screen.live.lock().unwrap().as_slice(), [json!({"kind": "somethingNew"})]);
        assert_eq!(screen.trays(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn an_update_redraws_the_tray_and_a_model_update_reads_the_notices_again() {
        let (mut feed, screen, server) = feed();
        add(&feed, PopoverWidget::Updates);
        server.reply("update_notices", Reply::Ok(json!([])));
        server.reply("update_check_status", Reply::Ok(status(Some(1))));
        feed.seed(&overview());
        until("the first reading", || {
            asked(&server, "events") && asked(&server, "update_check_status")
        })
        .await;
        let calls = server.calls().len();
        let raw = json!({"kind": "event", "event": {"id": 1, "at": 0, "kind": "modelUpdate", "severity": "info", "message": "m",
                         "modelId": null, "appId": null, "reason": null}});
        let parsed: LiveUpdate = serde_json::from_value(raw.clone()).unwrap();
        server.reply("update_notices", Reply::Ok(json!([notice()])));
        feed.update(&raw, Some(&parsed));
        assert_eq!((screen.live.lock().unwrap().len(), screen.trays()), (1, 2));
        until("the notice in the popup", || {
            let shown = serde_json::to_string(&screen.popup().values).unwrap();
            shown.contains("A better quantisation of m is available.")
        })
        .await;
        let again: Vec<String> = server.calls().into_iter().skip(calls).map(|(m, _)| m).collect();
        assert_eq!(again, ["update_notices", "update_check_status"], "only the notices are read again");
    }

    #[tokio::test(start_paused = true)]
    async fn a_lost_connection_shows_in_the_tray_and_the_popup() {
        let (mut feed, screen, _) = feed();
        feed.seed(&overview());
        let before = screen.popup().header.status;
        feed.disconnected();
        assert_eq!(state(&feed), TrayState::Unavailable);
        assert_eq!(screen.trays(), 2);
        assert_ne!(screen.popup().header.status, before, "the popup's pill says so too");
    }

    #[tokio::test]
    async fn the_windows_hear_an_edit_of_the_popup_and_a_refused_one_changes_nothing() {
        let (feed, screen, _) = feed();
        publish(&feed.popup, screen.as_ref());
        let add = || Edit::Add {
            widget: PopoverWidget::Downloads,
            span: None,
            at: None,
        };
        let view = edit_popup(&feed.popup, screen.as_ref(), add()).unwrap();
        assert_eq!(screen.popup().view, view);
        assert!(edit_popup(&feed.popup, screen.as_ref(), add()).is_err(), "it is there already");
        assert_eq!(screen.popup().view, view);
    }

    fn stopped() -> Reply {
        Reply::Ok(json!({"server": {"serving": "stopped"}}))
    }

    /// The feed runs and asks again on its own; serving again is only for the installed app to order.
    #[tokio::test(start_paused = true)]
    async fn a_copy_that_is_not_installed_only_starts_the_feed() {
        let (feed, screen, server) = feed();
        server.reply("overview", stopped());
        start(feed, false);
        until("the feed asks again", || server.calls().len() > 1 && screen.trays() > 1).await;
        assert!(!asked(&server, "set_serving"));
    }

    /// Not on macOS: there the same call registers this machine's real service again.
    #[cfg(not(target_os = "macos"))]
    #[tokio::test(start_paused = true)]
    async fn the_installed_app_serves_again_after_a_stop_serving_quit() {
        let (feed, _, server) = feed();
        server.reply("overview", stopped());
        start(feed, true);
        until("serving again", || asked(&server, "set_serving")).await;
    }
}

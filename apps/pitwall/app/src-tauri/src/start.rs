//! What Pitwall keeps while it runs, and what starts with it. Nothing here draws: the windows and the tray hand in a
//! [`Screen`] and hear about every change.

use crate::chat_host::apps::ConnectedApp;
use crate::chat_host::commands::{self as chat_host, ChatState};
use crate::commands::{SharedClient, Streams};
use crate::feed::{self, Feed, Screen};
use crate::jobs::Jobs;
use crate::popup::{PopupState, SharedPopup};
use crate::quit::PendingAsk;
use crate::tray_model::TrayModel;
use crate::{app_state, chat_switch, credentials, server_client, SharedModel};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::runtime::Handle;

/// Where the app runs: installed (the user's folders, the OS credential store) or in a test (nothing outside `dir`, no OS credential
/// store, no service repair, no chat).
#[derive(Clone)]
pub enum Place {
    /// The installed app.
    Installed,
    /// A test: the app's data folder is `dir`.
    Test {
        /// The only folder the test touches.
        dir: PathBuf,
        /// A stand-in for the Pitwall server; none: the real client, which never leaves the loopback port in `dir`'s
        /// discovery file (not the well-known one, where an installed Pitwall may listen, ER-14).
        server: Option<SharedClient>,
    },
}

/// The state of the running app. The engines and the models are the server's; nothing here holds a copy of them.
pub struct App {
    /// The server.
    pub client: SharedClient,
    /// The facts the tray is drawn from.
    pub model: SharedModel,
    /// The tray popup's layout and facts.
    pub popup: SharedPopup,
    /// The playground streams that are running.
    pub streams: Arc<Streams>,
    /// The long operations.
    pub jobs: Arc<Jobs>,
    /// Whether the main window has to ask about quitting as soon as it is there.
    pub pending: PendingAsk,
    installed: bool,
}

impl App {
    /// The state for `place`; nothing runs yet ([`App::start`]). A test's client never falls back to the well-known port (a Pitwall
    /// installed on the machine may be using it, ER-14), or is the server that the test gives.
    pub fn new(place: Place) -> App {
        let (data_dir, installed, server) = match place {
            Place::Installed => (app_state::data_dir().unwrap_or_default(), true, None),
            Place::Test { dir, server } => (dir, false, server),
        };
        // The server's admin.key is the key's only store (ADR 0057 WP-4): the app keeps no copy.
        let keys = Arc::new(credentials::StoredAdminKey::new(data_dir.join("admin.key")));
        let client: SharedClient = match server {
            Some(server) => server,
            None => {
                let client = server_client::LoopbackClient::new(data_dir.clone(), keys);
                Arc::new(if installed { client } else { client.discovery_port_only() })
            }
        };
        App {
            client,
            model: Arc::new(Mutex::new(TrayModel::new())),
            popup: Arc::new(PopupState::load(Some(data_dir).filter(|d| !d.as_os_str().is_empty()))),
            streams: Arc::default(),
            jobs: Arc::default(),
            pending: PendingAsk::default(),
            installed,
        }
    }

    /// Starts the work behind the windows: the live feed ([`feed::start`]) and, only in the installed app of a build that has it, the
    /// chat (a test composes nothing that reaches the user's folders or other apps, ER-14). Call it before the first window or tray
    /// exists, on a `runtime` with several threads: a chat may keep one busy. `apps_changed` hears each change of the connected apps.
    pub fn start(
        &self,
        screen: Arc<dyn Screen>,
        runtime: Handle,
        apps_changed: impl Fn(&[ConnectedApp]) + Send + Sync + 'static,
    ) -> Option<Arc<ChatState>> {
        let feed = Feed {
            model: self.model.clone(),
            popup: self.popup.clone(),
            client: self.client.clone(),
            screen,
            runtime: runtime.clone(),
        };
        feed::start(feed, self.installed);
        paddock_diag::perf::startup_phase("app-setup");
        if !(chat_switch::CHAT_ENABLED && self.installed) {
            return None;
        }
        let chat = compose_chat(self.client.clone(), app_state::data_dir(), runtime)?;
        chat_host::start(&chat, apps_changed);
        Some(Arc::new(chat))
    }
}

/// The chat over `dir`; a chat that cannot be built is logged with its cause and the app works without it.
fn compose_chat(client: SharedClient, dir: Option<PathBuf>, runtime: Handle) -> Option<ChatState> {
    let Some(dir) = dir else {
        log::warn!(target: "pitwall_chat", "the chat is off: Pitwall's data folder is unknown; next step: set PITWALL_HOME");
        return None;
    };
    match chat_host::compose(client, &dir, runtime) {
        Ok(chat) => Some(chat),
        Err(e) => {
            log::warn!(target: "pitwall_chat", "the chat is off: {e}; next step: check that {} is writable", dir.display());
            None
        }
    }
}

/// The last step of a quit: saves the Performance section's ring once more (a record since the last save would be lost otherwise).
pub fn flush_on_exit() {
    if let Err(e) = paddock_diag::perf::flush() {
        log::warn!("the performance ring could not be saved at exit: {:?}", e.kind());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::popup::PopoverPush;
    use crate::server_client::fake::{FakeServer, Reply};
    use paddock_widgets::Edit;
    use pitwall_core::widgets::PopoverWidget;
    use serde_json::{json, Value};

    #[derive(Default)]
    struct Trays(Mutex<usize>);
    impl Screen for Trays {
        fn live(&self, _: &Value) {}
        fn tray(&self) {
            *self.0.lock().unwrap() += 1;
        }
        fn popup(&self, _: PopoverPush) {}
    }

    fn test_app(dir: &std::path::Path, server: Option<SharedClient>) -> App {
        App::new(Place::Test {
            dir: dir.to_path_buf(),
            server,
        })
    }

    /// The feed runs over the app's own model and server. Outside the installed app there is no chat, and a server that was stopped
    /// stays stopped.
    #[tokio::test(start_paused = true)]
    async fn the_start_feeds_the_tray_and_leaves_the_rest_to_the_installed_app() {
        let dir = tempfile::tempdir().unwrap();
        let server = Arc::new(FakeServer::new());
        server.reply("overview", Reply::Ok(json!({ "server": { "serving": "stopped" } })));
        let app = test_app(dir.path(), Some(server.clone()));
        let trays = Arc::new(Trays::default());
        assert!(app.start(trays.clone(), Handle::current(), |_| ()).is_none(), "no chat");
        let asked = |method: &str| server.calls().iter().filter(|(m, _)| m == method).count();
        crate::feed::tests::until("the server is asked again", || asked("overview") > 1).await;
        assert!(*trays.0.lock().unwrap() > 0, "the tray is drawn again");
        assert_eq!(asked("set_serving"), 0);
    }

    #[test]
    fn the_popups_layout_is_kept_in_the_data_folder() {
        let dir = tempfile::tempdir().unwrap();
        let add = Edit::Add {
            widget: PopoverWidget::Downloads,
            span: None,
            at: None,
        };
        let edited = test_app(dir.path(), None).popup.edit(add).unwrap().layout.placements;
        let next = test_app(dir.path(), None).popup.view().layout.placements;
        assert_eq!(next, edited, "the next start reads it back");
    }

    /// The test's client asks only the port in its own folder's discovery file: without one there is no server.
    #[tokio::test]
    async fn a_test_never_asks_a_pitwall_that_is_installed_here() {
        let dir = tempfile::tempdir().unwrap();
        let app = test_app(dir.path(), None);
        let answer = crate::commands::forward(app.client.as_ref(), "overview", Value::Null).await;
        assert!(answer.is_err());
    }

    #[tokio::test]
    async fn a_chat_without_a_data_folder_is_off() {
        assert!(compose_chat(Arc::new(FakeServer::new()), None, Handle::current()).is_none());
    }
}

//! Start-up and the long-running parts: opening the engine, the scheduler, telling the window and the tray about changes, and the clock's
//! daylight saving. [`start`] runs before any window asks for anything; it never waits for the UI.

use crate::applog;
use crate::notifier::{OpenLocation, OsToast, ShellNotifier};
use crate::state::{resolve_data_dir, AppState, Shared};
use spotter_engine::engine::Change;
use spotter_engine::secrets::SecretStore;
use spotter_engine::{Engine, EngineConfig, Scheduler, Services};
use spotter_render::ChromiumRenderer;
use spotter_sources::http::Http;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

fn local_offset_minutes() -> i32 {
    jiff::tz::TimeZone::system().to_offset(jiff::Timestamp::now()).seconds() / 60
}

/// Tells the clock the machine's current UTC offset and time zone name (schedules follow daylight saving by name).
fn refresh_local_time(clock: &spotter_engine::clock::SystemClock) {
    clock.set_utc_offset_minutes(local_offset_minutes());
    clock.set_local_zone_name(iana_time_zone::get_timezone().ok());
}

/// Where Spotter keeps its things on this machine, and which version it is.
pub struct Place {
    /// The value of [`DATA_DIR_ENV`](crate::state::DATA_DIR_ENV), when it is set.
    pub override_dir: Option<String>,
    /// The platform's data folder for Spotter.
    pub data_dir: PathBuf,
    /// The user's downloads folder, when the system names one.
    pub downloads: Option<PathBuf>,
    /// The app's version.
    pub version: String,
}

/// What the engine reaches the desktop through.
pub struct Desktop {
    /// Shows notifications. Whatever they need (buttons, a handler for clicks) is registered before [`start`]: a system shows
    /// buttons only on a notification that comes after the handler.
    pub toast: Arc<dyn OsToast>,
    /// Opens a release's location.
    pub opener: Arc<dyn OpenLocation>,
    /// The credential store.
    pub secrets: Arc<dyn SecretStore>,
}

/// Opens the engine and starts its background work on `runtime`; returns the shared state. Call it before the first window or tray exists,
/// so that nothing asks for an engine that isn't there. `on_change` is called after every change of the engine.
pub fn start(
    place: Place,
    desktop: Desktop,
    runtime: tokio::runtime::Handle,
    on_change: impl Fn(&Engine) + Send + 'static,
) -> Result<Shared, String> {
    let data_dir = resolve_data_dir(place.override_dir.as_deref(), place.data_dir);
    let default_downloads = place
        .downloads
        .map(|d| d.join("Spotter"))
        .unwrap_or_else(|| data_dir.join("downloads"));
    let http = Http::new(&place.version)?;

    let notifier = ShellNotifier::new(
        runtime.clone(),
        desktop.toast,
        desktop.opener,
        http.clone(),
        default_downloads.clone(),
    );
    let clock = Arc::new(spotter_engine::clock::SystemClock::new());
    refresh_local_time(&clock);
    let mut services = Services::new(desktop.secrets);
    services.clock = clock.clone();
    services.notifier = Arc::new(notifier.clone());
    services.renderer = Some(Arc::new(ChromiumRenderer::new(&data_dir, data_dir.join("cache").join("render"))));
    let engine = Engine::open(EngineConfig::new(&data_dir, &place.version), services).map_err(|e| e.to_string())?;
    notifier.attach(engine.clone());
    for w in engine.warnings() {
        applog::write(&format!("start-up: {w}"));
    }

    let (stop, stopped) = tokio::sync::watch::channel(false);
    let state: Shared = Arc::new(AppState {
        engine: engine.clone(),
        data_dir,
        default_downloads,
        http,
        jobs: Arc::default(),
        stop,
        runtime: runtime.clone(),
    });

    // The scheduler, the push of state and the daylight-saving refresh run for as long as the app does.
    let scheduler = Scheduler::new(engine.clone());
    let run_stop = stopped.clone();
    runtime.spawn(async move { scheduler.run(run_stop).await });

    let rx = engine.subscribe();
    runtime.spawn(async move { forward_changes(on_change, engine, rx).await });

    let mut tick_stop = stopped;
    runtime.spawn(async move {
        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(3600)) => refresh_local_time(&clock),
                _ = tick_stop.changed() => break,
            }
        }
    });
    Ok(state)
}

/// Calls `on_change` for every change of the engine. A receiver that was too slow missed some: one call then stands for all of them.
async fn forward_changes(on_change: impl Fn(&Engine), engine: Engine, mut rx: tokio::sync::broadcast::Receiver<Change>) {
    use tokio::sync::broadcast::error::RecvError;
    while let Ok(_) | Err(RecvError::Lagged(_)) = rx.recv().await {
        on_change(&engine);
    }
}

/// Whether notifications are paused right now.
pub fn notifications_paused(engine: &Engine) -> bool {
    let until = engine.settings().notifications_paused_until;
    until.is_some_and(|ms| ms > now_ms())
}

fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_testkit::wait::wait_until;
    use spotter_engine::clock::{Clock, SystemClock};
    use spotter_engine::secrets::MemorySecrets;

    struct Silent;
    impl OsToast for Silent {
        fn show(&self, _title: &str, _body: &str) {}
    }
    impl OpenLocation for Silent {
        fn open(&self, _location: &str) -> Result<(), String> {
            Ok(())
        }
    }

    fn started(override_dir: Option<String>, data_dir: PathBuf, on_change: impl Fn(&Engine) + Send + 'static) -> Shared {
        started_at(
            Place {
                override_dir,
                data_dir,
                downloads: None,
                version: "0.0.0".into(),
            },
            on_change,
        )
    }

    fn started_at(place: Place, on_change: impl Fn(&Engine) + Send + 'static) -> Shared {
        let desktop = Desktop {
            toast: Arc::new(Silent),
            opener: Arc::new(Silent),
            secrets: Arc::new(MemorySecrets::new()),
        };
        start(place, desktop, tokio::runtime::Handle::current(), on_change).unwrap()
    }

    #[tokio::test]
    async fn a_start_opens_the_engine_in_the_chosen_folder_and_passes_every_change_on() {
        let (own, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (tx, mut changes) = tokio::sync::mpsc::unbounded_channel();
        let chosen = other.path().display().to_string();
        let state = started(Some(chosen), own.path().join("data"), move |engine| {
            let _ = tx.send(engine.settings().notifications_paused_until.is_some());
        });
        assert_eq!(state.data_dir, other.path());
        assert!(
            !own.path().join("data").exists(),
            "the real folder is not touched when another one is chosen"
        );
        assert_eq!(state.default_downloads, other.path().join("downloads"));
        state.engine.pause_notifications(Some(60)).unwrap();
        while !changes.recv().await.expect("the changes end before the pause was reported") {}
        assert!(notifications_paused(&state.engine));
        state.stop();
        assert!(*state.stop.borrow());
    }

    /// Nobody asks for the first check: the scheduler does it. A download by the watch is then in the history. What the user
    /// downloads by hand gets a folder of its own.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_start_checks_by_itself_and_keeps_a_watchs_download_in_the_history() {
        let (data, share, downloads) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        std::fs::write(share.path().join("app-1.2.0.zip"), b"old").unwrap();
        let into = data.path().join("into");
        let id = {
            let services = Services::new(Arc::new(MemorySecrets::new()));
            let engine = Engine::open(EngineConfig::new(data.path(), "0.0.0"), services).unwrap();
            let mut spec = engine.presets()[0].spec.clone();
            spec.name = "App".into();
            spec.source = spotter_core::source::SourceConfig::new("folder", &[("path", share.path().to_str().unwrap())]);
            spec.actions = vec![spotter_core::action::Action::download(into.to_str().unwrap(), false)];
            engine.save_watch(spec, &Default::default()).unwrap().id
        };
        let place = Place {
            override_dir: None,
            data_dir: data.path().into(),
            downloads: Some(downloads.path().into()),
            version: "0.0.0".into(),
        };
        let state = started_at(place, |_| {});
        // The result is there a moment before the check has ended; a check asked for in between is skipped.
        wait_until("the end of the first check", || {
            let watch = state.engine.get_watch(&id).unwrap().summary;
            watch.latest.is_some() && !watch.checking
        });
        std::fs::write(share.path().join("app-1.3.0.zip"), b"new").unwrap();
        let checked = state.engine.check_now(Some(&id)).await.unwrap();
        assert!(!checked[0].skipped, "{checked:?}");
        wait_until("the download in the history", || {
            let events = state.engine.events(20, None).unwrap();
            events.iter().any(|e| e.kind == "download-finished")
        });
        assert_eq!(std::fs::read(into.join("app-1.3.0.zip")).unwrap(), b"new");
        assert_eq!(state.default_downloads, downloads.path().join("Spotter"));
        state.stop();
    }

    #[tokio::test]
    async fn without_another_folder_the_platforms_is_used() {
        let own = tempfile::tempdir().unwrap();
        let state = started(None, own.path().join("data"), |_| {});
        assert!(own.path().join("data").join("spotter.db").exists());
        state.stop();
    }

    #[test]
    fn the_clock_learns_the_machines_offset_and_zone() {
        let clock = SystemClock::new();
        assert_eq!(clock.utc_offset_minutes(), 0, "UTC until the shell says otherwise");
        refresh_local_time(&clock);
        // Whatever zone this machine is in, the offset is a real one and agrees with the helper the shell uses.
        assert_eq!(clock.utc_offset_minutes(), local_offset_minutes());
        assert!((-14 * 60..=14 * 60).contains(&clock.utc_offset_minutes()));
        if let Some(name) = clock.local_zone_name() {
            assert!(!name.is_empty() && name.len() < 64, "{name}");
        }
    }
}

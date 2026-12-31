//! The updater at work without an app: jobs on a registry of their own, an update server in memory, files in temporary folders.

use super::*;
use crate::{
    Channel, InstallScope, Installer, InstallerLock, Installs, Package, Preferences, Product,
    RecordStore, ServiceHooks, Target, UpdateKey, UpdatePhase, UpdaterConfig,
};
use paddock_download::{Config, Downloader, Get, Headers, Response, Transport, TransportError};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Condvar, Mutex};

const MANIFEST: &str = "https://updates.test/latest.json";
const PACKAGE: &str = "https://updates.test/App.tar.gz";

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap()
}

fn text(name: &str) -> String {
    String::from_utf8(fixture(name)).unwrap().trim().to_string()
}

/// `latest.json` announcing 9.9.9 for this system, and the signed package; it counts what was asked for.
#[derive(Default)]
struct Server(AtomicUsize);

impl Transport for Server {
    fn get(&self, g: &Get<'_>) -> Result<Response, TransportError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let package = fixture("update.bin");
        let target = Target::current(None).keys().pop().unwrap();
        let body = match g.url {
            MANIFEST => json!({
                "version": "9.9.9",
                "platforms": { target: { "url": PACKAGE, "signature": text("update.bin.sig"), "size": package.len() } }
            })
            .to_string()
            .into_bytes(),
            _ => package,
        };
        Ok(Response {
            status: 200,
            headers: Headers {
                content_length: Some(body.len().to_string()),
                ..Headers::default()
            },
            body: Box::new(std::io::Cursor::new(body)),
        })
    }
}

struct NoEvents;

impl paddock_jobs::EventSink for NoEvents {
    fn emit(&self, _: &paddock_jobs::JobSnapshot) {}
}

/// Remembers whether it was asked to start the app again, and says `answer`.
struct FakeInstaller {
    calls: Mutex<Vec<bool>>,
    works: bool,
    /// As the installer of Windows does, on every system.
    starts_itself: AtomicBool,
}

impl FakeInstaller {
    fn new(works: bool) -> Arc<FakeInstaller> {
        Arc::new(FakeInstaller {
            calls: Mutex::new(Vec::new()),
            works,
            starts_itself: AtomicBool::new(false),
        })
    }
}

impl Installer for FakeInstaller {
    fn install(&self, _: &Package<'_>, relaunch: bool) -> Result<(), UpdateError> {
        self.calls.lock().unwrap().push(relaunch);
        if self.works {
            Ok(())
        } else {
            Err(UpdateError::InstallFailed {
                detail: "the disk is full".into(),
            })
        }
    }

    fn starts_the_new_version(&self) -> bool {
        self.starts_itself.load(Ordering::SeqCst)
    }
}

struct Rig {
    updates: Arc<Updates>,
    server: Arc<Server>,
    _dir: tempfile::TempDir,
}

fn rig(
    installs: Installs,
    edit: impl FnOnce(&Path, Updater) -> Updater,
    configure: impl FnOnce(&mut UpdaterConfig),
) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    rig_in(dir, installs, edit, configure)
}

fn rig_in(
    dir: tempfile::TempDir,
    installs: Installs,
    edit: impl FnOnce(&Path, Updater) -> Updater,
    configure: impl FnOnce(&mut UpdaterConfig),
) -> Rig {
    let server = Arc::new(Server::default());
    let records = Arc::new(RecordStore::new(Some(dir.path())));
    let key = UpdateKey::resolve([Some(text("key.pub").as_str())]).unwrap();
    let channels = vec![Channel::new("stable", "Stable", MANIFEST)];
    let mut config = UpdaterConfig::new(
        Product::new("Demo").unwrap(),
        "1.0.0",
        key,
        channels,
        dir.path().join("downloads"),
    );
    configure(&mut config);
    let downloader = Downloader::new(server.clone()).with_config(Config {
        disk_reserve: 0,
        ..Config::default()
    });
    let updater = Updater::new(
        config,
        installs,
        Arc::new(downloader),
        records.clone(),
        Box::new(|_| {}),
    );
    let updater = edit(dir.path(), updater);
    let jobs = Arc::new(JobRegistry::new(Arc::new(NoEvents)));
    let about = About::new("Demo", "1.0.0", records);
    Rig {
        updates: Arc::new(Updates::new(updater, about, jobs)),
        server,
        _dir: dir,
    }
}

impl Rig {
    fn phase(&self) -> UpdatePhase {
        self.updates.updater.status().phase
    }
    fn wait(&self, what: &str, reached: impl Fn(&UpdatePhase) -> bool) {
        paddock_testkit::wait_until(what, || reached(&self.phase()));
    }
    fn ready(&self) {
        self.updates.start_check().unwrap();
        self.wait("the update found", |p| {
            matches!(p, UpdatePhase::Available { .. })
        });
        self.updates.start_download().unwrap();
        self.wait("the verified download", |p| {
            matches!(p, UpdatePhase::Ready { .. })
        });
    }
    /// Lets the job end before the call that started it answers.
    fn finish_before_reply(&self, reached: fn(&UpdatePhase) -> bool) {
        let updater = self.updates.updater.clone();
        *self.updates.after_spawn.lock().unwrap() = Some(Arc::new(move || {
            paddock_testkit::wait_until("the job's end", || reached(&updater.status().phase))
        }));
    }
}

fn plain(installs: Installs) -> Rig {
    rig(installs, |_, u| u, |_| {})
}

/// The reply that starts a job is the state it started, even when the job finishes before the reply is built.
#[test]
fn a_check_and_a_download_reply_with_the_state_they_started_when_the_job_already_finished() {
    let r = plain(Installs::With(FakeInstaller::new(true)));
    r.finish_before_reply(|p| matches!(p, UpdatePhase::Available { .. }));
    let checking = r.updates.start_check().unwrap().phase;
    assert!(
        matches!(checking, UpdatePhase::Checking { job: Some(_) }),
        "{checking:?}"
    );
    r.finish_before_reply(|p| matches!(p, UpdatePhase::Ready { .. }));
    let downloading = r.updates.start_download().unwrap().phase;
    assert!(
        matches!(downloading, UpdatePhase::Downloading { job: Some(_), .. }),
        "{downloading:?}"
    );
}

#[test]
fn the_exit_installs_a_verified_update_once_and_says_whether_the_app_starts_again() {
    let installer = FakeInstaller::new(true);
    let r = plain(Installs::With(installer.clone()));
    let thread = background(r.updates.clone(), Duration::from_millis(5)).unwrap();
    assert_eq!(r.updates.at_exit(), ExitAction::Nothing);
    paddock_testkit::wait_until("the background thread ends at the exit", || {
        thread.is_finished()
    });
    r.ready();
    assert_eq!(
        r.updates.at_exit(),
        ExitAction::Nothing,
        "nobody asked for it"
    );
    r.updates.updater.prepare_restart().unwrap();
    assert_eq!(
        r.updates.at_exit(),
        ExitAction::Installed { relaunch: true }
    );
    assert_eq!(*installer.calls.lock().unwrap(), [true]);

    // An installer that starts the new version itself: it must not start twice.
    let installer = FakeInstaller::new(true);
    installer.starts_itself.store(true, Ordering::SeqCst);
    let r = plain(Installs::With(installer.clone()));
    r.ready();
    r.updates.updater.prepare_restart().unwrap();
    assert_eq!(
        r.updates.at_exit(),
        ExitAction::Installed { relaunch: false }
    );
    assert_eq!(*installer.calls.lock().unwrap(), [true]);

    let failing = plain(Installs::With(FakeInstaller::new(false)));
    failing.ready();
    failing.updates.updater.install_on_quit(true).unwrap();
    let (action, lines) = crate::kept_log::lines_of(|| failing.updates.at_exit());
    assert_eq!(action, ExitAction::Failed { relaunch: false });
    assert!(
        lines
            .iter()
            .any(|l| l == "Installing the update failed; it is shown at the next start"),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("update.install failed: ") && l.contains("the disk is full")),
        "the log says why: {lines:?}"
    );
}

/// On Windows an installer starts the new version, and an app that started it too would run twice.
#[test]
fn an_installer_that_says_nothing_is_taken_for_one_of_its_system() {
    struct SaysNothing;
    impl Installer for SaysNothing {
        fn install(&self, _: &Package<'_>, _: bool) -> Result<(), UpdateError> {
            Ok(())
        }
    }
    assert_eq!(SaysNothing.starts_the_new_version(), cfg!(windows));
}

#[test]
fn a_build_that_only_tells_finds_the_update_and_downloads_nothing() {
    let r = plain(Installs::OnlyTells);
    r.updates.start_check().unwrap();
    r.wait("the update found", |p| {
        matches!(p, UpdatePhase::Available { .. })
    });
    let asked = r.server.0.load(Ordering::SeqCst);
    assert!(!r.updates.updater.status().can_install);
    assert!(matches!(
        r.updates.start_download(),
        Err(UpdateError::InstallFailed { .. })
    ));
    assert!(r.updates.updater.prepare_restart().is_err());
    assert_eq!(
        r.server.0.load(Ordering::SeqCst),
        asked,
        "no package was asked for"
    );
}

#[test]
fn a_step_whose_job_cannot_start_is_given_up_and_a_cancel_drops_the_download() {
    let r = plain(Installs::With(FakeInstaller::new(true)));
    r.ready();
    let status = r.updates.cancel().unwrap();
    assert!(
        matches!(status.phase, UpdatePhase::Available { .. }),
        "{:?}",
        status.phase
    );
    // At the app's end the pool takes no more work.
    r.updates.pool.shutdown();
    let phase = r.updates.start_download().unwrap().phase;
    assert!(matches!(phase, UpdatePhase::Available { .. }), "{phase:?}");
    let phase = r.updates.start_check().unwrap().phase;
    assert!(!matches!(phase, UpdatePhase::Checking { .. }), "{phase:?}");
}

struct Hooks(Mutex<Vec<Option<String>>>);

impl ServiceHooks for Hooks {
    fn on_version_change(&self, previous: Option<&str>, _: &str) -> Result<(), String> {
        self.0.lock().unwrap().push(previous.map(str::to_string));
        Err("the service manager did not answer".into())
    }
}

#[test]
fn the_start_up_thread_registers_the_services_and_checks_by_itself_also_when_that_failed() {
    let hooks = Arc::new(Hooks(Mutex::new(Vec::new())));
    let with = hooks.clone();
    let r = rig(
        Installs::OnlyTells,
        |_, u| u.with_service_hooks(with),
        |c| c.auto_check_delay_secs = 0,
    );
    let prefs = Preferences {
        auto_check: true,
        channel: "stable".into(),
    };
    r.updates.updater.set_preferences(prefs).unwrap();
    let thread = background(r.updates.clone(), Duration::from_millis(5)).unwrap();
    r.wait("the automatic check", |p| {
        matches!(p, UpdatePhase::Available { .. })
    });
    r.updates.stop();
    thread.thread().unpark();
    thread.join().unwrap();
    assert_eq!(*hooks.0.lock().unwrap(), [None]);
}

#[test]
fn the_automatic_check_waits_until_the_failed_install_was_read() {
    let dir = tempfile::tempdir().unwrap();
    let error = UpdateError::InstallFailed {
        detail: "the disk is full".into(),
    };
    let ((), kept) = RecordStore::new(Some(dir.path()))
        .update(|r| r.failed_install = Some(crate::record::FailedInstall::of("9.9.9", &error)));
    kept.unwrap();
    let mut r = rig_in(
        dir,
        Installs::With(FakeInstaller::new(true)),
        |_, u| u,
        |c| c.auto_check_delay_secs = 0,
    );
    // It is read when the thread has asked for the third time.
    let (asked, server) = (Arc::new(AtomicUsize::new(0)), r.server.clone());
    let count = asked.clone();
    let updates = Arc::into_inner(r.updates).unwrap().with_unread(move || {
        assert_eq!(server.0.load(Ordering::SeqCst), 0, "nothing is fetched");
        count.fetch_add(1, Ordering::SeqCst) < 2
    });
    r.updates = Arc::new(updates);
    let prefs = Preferences {
        auto_check: true,
        channel: "stable".into(),
    };
    r.updates.updater.set_preferences(prefs).unwrap();
    let thread = background(r.updates.clone(), Duration::from_millis(5)).unwrap();
    r.wait("the automatic check", |p| {
        matches!(p, UpdatePhase::Available { .. })
    });
    r.updates.stop();
    thread.thread().unpark();
    thread.join().unwrap();
    assert_eq!(asked.load(Ordering::SeqCst), 3);
    assert!(!r.updates.waits_for_reader(), "only for a failed install");
    assert_eq!(asked.load(Ordering::SeqCst), 3);
}

#[test]
fn the_wait_log_fires_once_per_bound_and_never_spins() {
    let slice = Duration::from_secs(5);
    // Slices add up; at the bound the counter restarts and the log line is due once.
    let (mut waited, mut logged) = (Duration::ZERO, 0);
    for _ in 0..(INSTALLER_WAIT_BOUND.as_secs() / 5) {
        let (w, log) = advance_wait(waited, slice);
        waited = w;
        logged += usize::from(log);
    }
    assert_eq!((logged, waited), (1, Duration::ZERO));
    // A wait that returns at once still counts a tenth of a slice, so a broken lock cannot spin without the line.
    assert_eq!(
        advance_wait(Duration::ZERO, Duration::ZERO),
        (Duration::from_millis(500), false)
    );
}

/// A lock held by a running installer until `finish`: `wait` blocks on a condition variable for the slice the product gives it, as
/// the real lock blocks on the installer's mutex, so the background loop is paced by the fake and not by a test sleep.
struct SlowLock {
    installing: Mutex<bool>,
    ended: Condvar,
    waits: AtomicUsize,
}

impl SlowLock {
    fn held() -> Arc<Self> {
        Arc::new(SlowLock {
            installing: Mutex::new(true),
            ended: Condvar::new(),
            waits: 0.into(),
        })
    }
    fn finish(&self) {
        *self.installing.lock().unwrap() = false;
        self.ended.notify_all();
    }
}

impl InstallerLock for SlowLock {
    fn installing(&self) -> bool {
        *self.installing.lock().unwrap()
    }
    fn wait(&self, bound: Duration) -> bool {
        self.waits.fetch_add(1, Ordering::SeqCst);
        let held = self.installing.lock().unwrap();
        // The product's slice is long; the fake gives it back after 5 ms at most so a test sees several slices.
        let slice = bound.min(Duration::from_millis(5));
        let (held, _) = self.ended.wait_timeout_while(held, slice, |h| *h).unwrap();
        !*held
    }
}

#[test]
fn a_per_machine_start_keeps_waiting_off_the_thread_until_the_installer_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    // A hand-off record of a newer version, as the old version finds it after the installer's abort.
    std::fs::write(
        dir.path().join("updates.json"),
        r#"{"version":1,"handoff":{"version":"9.9.9"}}"#,
    )
    .unwrap();
    let lock = SlowLock::held();
    let with = lock.clone();
    let r = rig_in(
        dir,
        Installs::OnlyTells,
        |_, u| u.with_installer_lock(with),
        |c| {
            c.scope = InstallScope::PerMachine;
            c.install_dir = Some(PathBuf::from(r"C:\Program Files\Demo"));
            c.administrator = Some(false);
            c.auto_check_delay_secs = 0;
        },
    );
    let updates = r.updates.clone();
    // Automatic checks are on and due: nothing may start while the installer of another user runs.
    updates
        .updater
        .set_preferences(Preferences {
            auto_check: true,
            channel: "stable".into(),
        })
        .unwrap();
    let status = updates.updater.status();
    assert_eq!(status.install.scope, InstallScope::PerMachine);
    assert!(status.install.administrator_notice.is_some());
    assert!(matches!(status.phase, UpdatePhase::InstallerRunning { .. }));
    let handle = background(updates.clone(), Duration::from_millis(5)).unwrap();
    // More than one wait slice passes while the installer runs: the thread does not give up after one bound.
    paddock_testkit::wait_until(
        "three wait slices without a check, and the installer still runs",
        || {
            lock.waits.load(Ordering::SeqCst) >= 3
                && r.server.0.load(Ordering::SeqCst) == 0
                && matches!(
                    updates.updater.status().phase,
                    UpdatePhase::InstallerRunning { .. }
                )
        },
    );
    updates
        .updater
        .set_preferences(Preferences {
            auto_check: false,
            channel: "stable".into(),
        })
        .unwrap();
    lock.finish();
    paddock_testkit::wait_until("the stopped-installer failure", || {
        matches!(updates.updater.status().phase, UpdatePhase::Failed { .. })
    });
    let UpdatePhase::Failed { error, .. } = updates.updater.status().phase else {
        panic!("expected the stopped-installer failure")
    };
    assert!(
        error
            .message()
            .contains("The installer stopped before it finished")
    );
    updates.stop();
    handle.thread().unpark();
    handle.join().unwrap();
}

//! One way to keep the state files of Debrief's own (ADR 0016): `performance.json`, `recent.json`, `notifications.json` and
//! `updates.json` are read and written here. What a person sets is in the program's settings ([`crate::settings`]).
//!
//! - **Versioned**: a document is `{ "version": N, ... }`, kept by the shared [`paddock_env::VersionedFile`]. A file of an older version
//!   is read when its fields still fit (pre-v1: nothing is converted).
//! - **Three answers when a file can't be used**, each with the defaults (or the last good copy) in use and told to the user once
//!   ([`tell_troubles`]): a *damaged* one is kept beside as `<name>.corrupt-<time>`; a *newer* one and one that *can't be read* stay
//!   where they are, and nothing is saved over them in this run.
//! - **Atomic**: written to a temporary file, flushed, then renamed over the old one; the one before stays as `<name>.bak`.
//! - **Cached** ([`Config`]): a document read once and changed in memory, persisted after each change
//!   outside its lock; [`Debounced`] coalesces frequent writes (notifications) on a thread of its own.

use paddock_env::{there, Problem, There, VersionedFile};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

/// Largest configuration file read (a bigger one is not a configuration file).
pub const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// A file that could not be used as it is, for the user: one message per file and run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    pub path: PathBuf,
    /// What happened, what is in use instead and what to do.
    pub message: String,
}

/// What the loads of this run found, by file. One process has one set of files, and the same file is read by several callers.
#[derive(Debug, Default)]
struct Found {
    /// Not told yet.
    untold: BTreeMap<PathBuf, String>,
    /// Files that could not be used and still stand in their place: nothing is saved over them.
    left: BTreeMap<PathBuf, String>,
}

static FOUND: Mutex<Found> = Mutex::new(Found {
    untold: BTreeMap::new(),
    left: BTreeMap::new(),
});

/// Keeps what the load of `path` found, for the saves and for the user.
pub(crate) fn note(path: &Path, problem: Option<&Problem>) {
    let mut found = crate::sync::lock(&FOUND);
    let Some(problem) = problem else {
        found.left.remove(path);
        return;
    };
    log::warn!("{}: {problem}", path.display());
    let stays = !matches!(problem, Problem::Damaged { kept_as: Some(_), .. });
    // A file that stays is read again and again: it is told once.
    let known = stays && found.left.contains_key(path);
    if stays {
        found.left.insert(path.to_path_buf(), problem.to_string());
    } else {
        found.left.remove(path);
    }
    if !known {
        found.untold.insert(path.to_path_buf(), problem.to_string());
    }
}

/// Keeps what another owner of a file says about it, for the user.
pub(crate) fn tell_later(path: &Path, message: &str) {
    crate::sync::lock(&FOUND).untold.insert(path.to_path_buf(), message.to_owned());
}

/// The files below `dir` with a trouble that nobody was told yet; each is given once.
pub(crate) fn take_troubles(dir: &Path) -> Vec<Trouble> {
    let mut found = crate::sync::lock(&FOUND);
    let (mine, others) = std::mem::take(&mut found.untold)
        .into_iter()
        .partition(|(path, _)| path.starts_with(dir));
    found.untold = others;
    let mine: BTreeMap<PathBuf, String> = mine;
    mine.into_iter().map(|(path, message)| Trouble { path, message }).collect()
}

/// Tells the user of each file that could not be used (once).
pub fn tell_troubles(app: &crate::app::App) {
    use crate::notification_centre::centre::{NewNotice, NoticeScope, NoticeSeverity, NoticeSource};
    let Ok(dir) = crate::app_dirs::config(app) else { return };
    for t in take_troubles(&dir) {
        let name = t.path.strip_prefix(&dir).unwrap_or(&t.path).display().to_string();
        let mut notice = NewNotice::new(
            format!("config-file:{name}"),
            NoticeSource::Health,
            NoticeSeverity::Warning,
            format!("Debrief could not use the file {name}"),
            NoticeScope::App,
        );
        notice.body = format!("{} It is in {}.", t.message, t.path.parent().unwrap_or(&dir).display());
        crate::notification_centre::post(app, None, notice, None);
    }
}

/// A folder of configuration files (none: everything lives in memory).
#[derive(Debug, Clone, Default)]
pub struct ConfigStore {
    dir: Option<PathBuf>,
}

impl ConfigStore {
    pub fn new(dir: Option<PathBuf>) -> ConfigStore {
        ConfigStore { dir }
    }

    pub fn path(&self, name: &str) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(name))
    }

    /// Document `name`, or the defaults when it is missing or can't be used. Why it can't is logged and told ([`tell_troubles`]).
    pub fn load<T: Serialize + DeserializeOwned + Default>(&self, name: &str, version: u32) -> T {
        let Some(path) = self.path(name) else { return T::default() };
        let loaded = file::<T>(&path, version).load();
        note(&path, loaded.problem.as_ref());
        loaded.value
    }

    /// Writes document `name` as format `version`, atomically. Without a folder nothing can be kept: that is an error. So is a file
    /// that could not be used and still stands there.
    pub fn save<T: Serialize + DeserializeOwned + Default>(&self, name: &str, version: u32, data: &T) -> std::io::Result<()> {
        let path = self.path(name).ok_or_else(no_folder)?;
        let left = crate::sync::lock(&FOUND).left.get(&path).cloned();
        if let Some(why) = left {
            if !matches!(there(path.symlink_metadata()), There::No) {
                return Err(std::io::Error::other(format!(
                    "{} was not replaced, because Debrief could not use it: {why} Close Debrief, repair or move the file and start \
                     Debrief again.",
                    path.display()
                )));
            }
        }
        file(&path, version).save(data)?;
        note(&path, None);
        Ok(())
    }
}

/// The file at `path` in the format `version`. An older one is read when its fields still fit (pre-v1: nothing is converted).
fn file<T: Serialize + DeserializeOwned + Default>(path: &Path, version: u32) -> VersionedFile<T> {
    (paddock_env::FIRST_VERSION..version).fold(VersionedFile::new(path, version).max_bytes(MAX_FILE_BYTES), |f, from| {
        f.with_migration(from, Ok)
    })
}

fn no_folder() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "Debrief has no folder for its settings on this computer",
    )
}

/// Writes `bytes` to `path` atomically (the shared `paddock_env::write_atomic`: its own temporary name per write, flushed, then
/// renamed); creates the folder.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    Ok(paddock_env::write_atomic(path, bytes, false)?)
}

/// A cached document: read once, changed in memory, persisted after each change (outside its lock).
pub struct Config<T> {
    store: ConfigStore,
    name: &'static str,
    version: u32,
    value: RwLock<T>,
}

impl<T: Clone + Serialize + DeserializeOwned + Default> Config<T> {
    /// Reads document `name` from `store` (defaults when missing or unreadable).
    pub fn open(store: ConfigStore, name: &'static str, version: u32) -> Config<T> {
        let value = RwLock::new(store.load(name, version));
        Config {
            store,
            name,
            version,
            value,
        }
    }

    /// The same document with `fix` applied to what was read (bounds, dropped entries); not written.
    pub fn fixed(self, fix: impl FnOnce(T) -> T) -> Config<T> {
        let value = fix(self.value.into_inner().unwrap_or_else(|p| p.into_inner()));
        Config {
            value: RwLock::new(value),
            ..self
        }
    }

    pub fn get(&self) -> T {
        crate::sync::read(&self.value).clone()
    }

    /// Changes the document; when `f` says it changed something, writes it (after the cache lock is released)
    /// and says so.
    pub fn update_if(&self, f: impl FnOnce(&mut T) -> bool) -> std::io::Result<bool> {
        let next = {
            let mut v = crate::sync::write(&self.value);
            if !f(&mut v) {
                return Ok(false);
            }
            v.clone()
        };
        self.store.save(self.name, self.version, &next)?;
        Ok(true)
    }
}

/// What the writer thread hears.
enum Msg<T> {
    Write(T),
    /// Write what is pending now, then answer.
    Flush(mpsc::Sender<()>),
}

/// Writes the latest of many snapshots, at most once per `delay`, on a thread of its own (callers never
/// wait for the disk, and never write under their own locks).
pub struct Debounced<T: Send + 'static> {
    tx: Mutex<Option<mpsc::Sender<Msg<T>>>>,
    writer: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl<T: Send + 'static> Debounced<T> {
    /// `write` runs on the writer thread with the newest snapshot of each burst.
    pub fn new(delay: Duration, write: impl Fn(T) + Send + 'static) -> Arc<Debounced<T>> {
        let (tx, rx) = mpsc::channel::<Msg<T>>();
        let spawned = std::thread::Builder::new().name("debrief-config-writer".into()).spawn(move || {
            let mut pending: Option<T> = None;
            loop {
                let msg = if pending.is_some() {
                    match rx.recv_timeout(delay) {
                        Ok(m) => m,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if let Some(t) = pending.take() {
                                write(t);
                            }
                            continue;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                } else {
                    match rx.recv() {
                        Ok(m) => m,
                        Err(_) => break,
                    }
                };
                match msg {
                    Msg::Write(t) => pending = Some(t),
                    Msg::Flush(ack) => {
                        if let Some(t) = pending.take() {
                            write(t);
                        }
                        let _ = ack.send(());
                    }
                }
            }
            if let Some(t) = pending.take() {
                write(t);
            }
        });
        let writer = match spawned {
            Ok(h) => Some(h),
            Err(e) => {
                log::warn!("the configuration writer could not start: {e}");
                None
            }
        };
        Arc::new(Debounced {
            tx: Mutex::new(Some(tx)),
            writer: Mutex::new(writer),
        })
    }

    /// Queues a snapshot to write.
    pub fn schedule(&self, snapshot: T) {
        if let Some(tx) = crate::sync::lock(&self.tx).as_ref() {
            let _ = tx.send(Msg::Write(snapshot));
        }
    }

    /// Writes what is pending now and waits for it (at most `limit`): before exit, and in tests. `false`: the writer was not
    /// done by then and goes on, or there is none.
    #[must_use]
    pub fn flush(&self, limit: Duration) -> bool {
        let (ack, done) = mpsc::channel();
        let sent = self
            .tx
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .is_some_and(|tx| tx.send(Msg::Flush(ack)).is_ok());
        sent && done.recv_timeout(limit).is_ok()
    }
}

/// The pending snapshot is written before the writer is gone: nothing reaches the disk after its owner was dropped
/// (a later write would recreate a folder its owner already removed).
impl<T: Send + 'static> Drop for Debounced<T> {
    fn drop(&mut self) {
        crate::sync::lock(&self.tx).take();
        if let Some(h) = crate::sync::lock(&self.writer).take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use serde::Deserialize;

    #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
    struct Doc {
        #[serde(default)]
        items: Vec<String>,
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        out.sort();
        out
    }

    #[test]
    fn documents_are_versioned_and_an_older_one_is_read() {
        let t = TempDir::new("config-store");
        let store = ConfigStore::new(Some(t.0.clone()));
        assert_eq!(store.load::<Doc>("a.json", 1), Doc::default());
        let doc = Doc { items: vec!["x".into()] };
        store.save("a.json", 1, &doc).unwrap();
        assert_eq!(store.load::<Doc>("a.json", 1), doc);
        let text = std::fs::read_to_string(t.0.join("a.json")).unwrap();
        assert!(text.contains(r#""version": 1"#), "{text}");
        assert_eq!(names(&t.0), ["a.json"], "no temporary files are left");
        // Without a version, and one version older: both still fit.
        for (name, text) in [("old.json", r#"{"items":["o"]}"#), ("one.json", r#"{"version":1,"items":["o"]}"#)] {
            std::fs::write(t.0.join(name), text).unwrap();
            assert_eq!(store.load::<Doc>(name, 2).items, ["o"], "{name}");
        }
        assert_eq!(take_troubles(&t.0), []);
        // Without a folder nothing is written, and that is said.
        assert!(ConfigStore::new(None).save("a.json", 1, &doc).is_err());
        assert_eq!(ConfigStore::new(None).load::<Doc>("a.json", 1), Doc::default());
        std::fs::create_dir(t.0.join("dir.json")).unwrap();
        assert!(write_atomic(&t.0.join("dir.json"), b"x").is_err(), "a folder is not replaced");
    }

    #[test]
    fn a_file_damaged_twice_leaves_both_copies() {
        let t = TempDir::new("config-damaged");
        let store = ConfigStore::new(Some(t.0.clone()));
        for text in ["{ first", "{ second"] {
            std::fs::write(t.0.join("bad.json"), text).unwrap();
            assert_eq!(store.load::<Doc>("bad.json", 1), Doc::default());
            let told = take_troubles(&t.0);
            assert_eq!(told.len(), 1, "{told:?}");
            assert!(told[0].message.contains("kept as bad.json.corrupt"), "{told:?}");
        }
        let kept: Vec<String> = names(&t.0).iter().map(|n| std::fs::read_to_string(t.0.join(n)).unwrap()).collect();
        assert!(
            kept.len() == 2 && kept.contains(&"{ first".into()) && kept.contains(&"{ second".into()),
            "{kept:?}"
        );
        // The place is free again: the next save goes there.
        let doc = Doc { items: vec!["x".into()] };
        store.save("bad.json", 1, &doc).unwrap();
        assert_eq!(store.load::<Doc>("bad.json", 1), doc);
    }

    #[test]
    fn a_newer_file_is_still_there_after_a_save() {
        let t = TempDir::new("config-newer");
        let store = ConfigStore::new(Some(t.0.clone()));
        let text = r#"{"version":9,"items":["n"]}"#;
        std::fs::write(t.0.join("new.json"), text).unwrap();
        assert_eq!(store.load::<Doc>("new.json", 2), Doc::default());
        let said = store.save("new.json", 2, &Doc::default()).unwrap_err().to_string();
        assert!(said.contains("new.json") && said.contains("newer version"), "{said}");
        assert_eq!(std::fs::read_to_string(t.0.join("new.json")).unwrap(), text);
        assert_eq!(names(&t.0), ["new.json"]);
        // Read again and again, told once.
        store.load::<Doc>("new.json", 2);
        assert_eq!(take_troubles(&t.0).len(), 1);
        store.load::<Doc>("new.json", 2);
        assert_eq!(take_troubles(&t.0), []);
        // Moved away by the user: saving works again.
        std::fs::remove_file(t.0.join("new.json")).unwrap();
        store.save("new.json", 2, &Doc::default()).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_read_stays_and_nothing_is_saved_over_it() {
        let t = TempDir::new("config-unreadable");
        let store = ConfigStore::new(Some(t.0.clone()));
        std::fs::create_dir(t.0.join("dir.json")).unwrap();
        assert_eq!(store.load::<Doc>("dir.json", 1), Doc::default());
        assert!(store.save("dir.json", 1, &Doc::default()).is_err());
        assert_eq!(names(&t.0), ["dir.json"], "nothing was moved or written");
        let told = take_troubles(&t.0);
        assert!(told.len() == 1 && told[0].message.contains("could not be opened"), "{told:?}");
    }

    /// The defaults that stand in for a file nobody could read are not saved over it once it can be read again.
    #[cfg(unix)]
    #[test]
    fn a_file_that_can_be_read_again_is_not_replaced_by_defaults() {
        use std::os::unix::fs::PermissionsExt;
        let t = TempDir::new("config-again");
        let store = ConfigStore::new(Some(t.0.clone()));
        let path = t.0.join("a.json");
        let doc = Doc { items: vec!["x".into()] };
        store.save("a.json", 1, &doc).unwrap();
        let rights = |mode| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        rights(0o000);
        if std::fs::File::open(&path).is_ok() {
            paddock_testkit::not_measured!("this user reads every file", "run the test as a user who is not root");
        }
        assert_eq!(store.load::<Doc>("a.json", 1), Doc::default());
        rights(0o600);
        let said = store.save("a.json", 1, &Doc::default()).unwrap_err().to_string();
        assert!(
            said.contains("could not be opened") && said.contains("start Debrief again"),
            "{said}"
        );
        assert_eq!(store.load::<Doc>("a.json", 1), doc, "read again, it counts again");
        store.save("a.json", 1, &Doc::default()).unwrap();
    }

    #[test]
    fn cached_documents_persist_each_change_and_debounced_writes_coalesce() {
        let t = TempDir::new("config-cached");
        let store = ConfigStore::new(Some(t.0.clone()));
        let config: Config<Doc> = Config::open(store.clone(), "c.json", 1);
        assert_eq!(config.get(), Doc::default());
        assert!(config
            .update_if(|d| {
                d.items.push("a".into());
                true
            })
            .unwrap());
        assert!(!config.update_if(|_| false).unwrap());
        assert_eq!(Config::<Doc>::open(store, "c.json", 1).get().items, ["a"]);

        let written = Arc::new(Mutex::new(Vec::new()));
        let w = written.clone();
        let debounced = Debounced::new(Duration::from_millis(50), move |n: u32| w.lock().unwrap().push(n));
        for n in 1..=5 {
            debounced.schedule(n);
        }
        assert!(debounced.flush(Duration::from_secs(10)));
        assert_eq!(*written.lock().unwrap(), [5], "one write with the newest snapshot");
        debounced.schedule(6);
        paddock_testkit::wait_until("the delayed write", || written.lock().unwrap().len() >= 2);
        assert_eq!(*written.lock().unwrap(), [5, 6], "written after the delay without a flush");
    }

    /// A disk that never answers: whoever ends the program hears that the newest snapshot is not written.
    #[test]
    fn a_flush_says_when_the_writer_is_not_done() {
        let hold = Arc::new(std::sync::Barrier::new(2));
        let disk = hold.clone();
        let debounced = Debounced::new(Duration::ZERO, move |_: u32| {
            disk.wait();
        });
        debounced.schedule(1);
        assert!(!debounced.flush(Duration::from_millis(50)));
        hold.wait();
        assert!(debounced.flush(Duration::from_secs(60)), "nothing waits any more");
    }

    /// Regression: the writer thread wrote what was pending after its owner was dropped, so a folder a test (or the
    /// app) had removed came back (a `debrief-*` folder left in the temp folder).
    #[test]
    fn dropping_the_writer_writes_what_is_pending_before_it_returns() {
        let t = TempDir::new("debounced-drop");
        let file = t.0.join("sub").join("n.json");
        let target = file.clone();
        let debounced = Debounced::new(Duration::from_secs(3600), move |n: u32| {
            write_atomic(&target, n.to_string().as_bytes()).unwrap();
        });
        debounced.schedule(7);
        drop(debounced);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "7",
            "written by the time the drop returned"
        );
        std::fs::remove_dir_all(t.0.join("sub")).unwrap();
        assert!(!t.0.join("sub").exists(), "and nothing writes after it");
    }
}

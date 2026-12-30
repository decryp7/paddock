//! `dev ci dev-tool-store publish`: the runner-local store of `./dev`'s own binary on a Linux CI runner (user decision 109,
//! 2026-11-27; the Mac and Windows hosts keep the tool by its hash in the CI home already).
//!
//! The Actions cache service of the runners timed out in run 9180 (171 s per Rust job for restore, save and "Confirm the save"), and
//! a miss builds `./dev` from source (158 s). The store is a folder of the already-mounted `/sccache` volume,
//! `/sccache/paddock-dev-tools/<hash>/<files of the tool's cache entry>`, so no runner mount changes. It is kept by the one producer,
//! the plan job (ER-51):
//!
//!  - owner: an entry is written by this command only, and the lock names its holder (`.lock.holder`);
//!  - lock: one writer at a time, a kernel file lock (`<store>/.lock`) that goes with the process, so a crashed writer leaves none;
//!  - atomic: an entry is built in a temp folder of the store and renamed into place, so a reader never sees half an entry; a
//!    reader copies the entry into its own `~/.paddock-dev/bin/<hash>` and runs that copy (ADR 0111: never the shared file), and
//!    `./dev self hash` still verifies it for its hash, so a damaged entry costs a rebuild, never a wrong binary;
//!  - size limit: an entry over [`MAX_ENTRY_BYTES`] is refused; the store keeps at most [`MAX_ENTRIES`] entries and [`MAX_BYTES`];
//!  - eviction: after a publish, the least recently used entries beyond those limits go (a reader marks the entry it used with
//!    `touch`), never the entry just written, and only folders named by a hash or this command's own temp names. One whose time or size
//!    cannot be read stays, is named in a warning and is not counted, so the store then holds more than it knows.
//!
//! The reader is `conformance/ci/dev-tool-cache.sh store-restore` (shell, because it runs before any `./dev` exists). Both read the
//! one layout above. Nothing here fails the job: a store that cannot be written is one `::warning::` and the Actions cache stays
//! the fallback.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::safe_remove;
use clap::{Args, Subcommand};
use paddock_ci_config::settings::PADDOCK_DEV_TOOL_STORE;
use paddock_cli::{note, print};
use paddock_env::{There, there};
use paddock_proc::waiting_lock::{LockWait, NamedLock};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Where the store lives when nothing says otherwise: a folder of the runner's `/sccache` volume.
pub const DEFAULT_STORE: &str = "/sccache/paddock-dev-tools";
/// The largest entry accepted (the tool is about 30 MiB).
pub const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;
/// The most entries kept: main's hash outlives a stream of branch hashes.
pub const MAX_ENTRIES: usize = 6;
/// The most bytes kept over all entries.
pub const MAX_BYTES: u64 = 1024 * 1024 * 1024;
/// A temp folder this old belongs to a writer that is gone (no publish lasts a day).
const STALE_TEMP: Duration = Duration::from_secs(24 * 3600);

/// `dev ci dev-tool-store`.
#[derive(Args)]
pub struct StoreArgs {
    #[command(subcommand)]
    command: StoreCommand,
}

/// What the store command can do.
#[derive(Subcommand)]
enum StoreCommand {
    /// Keep the verified tool of this hash in the store (the plan job's step). Never fails the job.
    Publish(PublishArgs),
}

/// `publish`'s arguments.
#[derive(Args)]
struct PublishArgs {
    /// The tool's input hash (40 hex digits): the entry's name.
    #[arg(long)]
    hash: String,
    /// The tool's cache entry in this job's home (`<home>/bin/<hash>`): its files are what is kept.
    #[arg(long)]
    from: PathBuf,
    /// The store folder (default: `PADDOCK_DEV_TOOL_STORE`, else `/sccache/paddock-dev-tools`).
    #[arg(long)]
    store: Option<PathBuf>,
    /// Replace an entry that is there (a reader found it unusable).
    #[arg(long)]
    replace: bool,
    /// The longest to wait for another writer's lock, in seconds. Without it the wait lasts as long as a writer honestly works.
    #[arg(long)]
    lock_wait_secs: Option<u64>,
}

/// What a publish did.
#[derive(Debug, PartialEq, Eq)]
pub enum Published {
    /// Written; the names of the entries it evicted.
    Written(Vec<String>),
    /// The entry was there already (marked as used).
    Present,
    /// There is no store here (its parent volume is not mounted): nothing to keep the tool in.
    NoStore,
}

/// The limits of one store, so a test can use small ones.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Largest single entry.
    pub entry_bytes: u64,
    /// Most entries.
    pub entries: usize,
    /// Most bytes over all entries.
    pub bytes: u64,
    /// Longest wait for the writer lock, when the caller sets one.
    pub lock_wait: Option<Duration>,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            entry_bytes: MAX_ENTRY_BYTES,
            entries: MAX_ENTRIES,
            bytes: MAX_BYTES,
            lock_wait: None,
        }
    }
}

/// Whether `s` names a tool by its input hash (40 lowercase hex digits).
pub fn is_hash(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn size_of(dir: &Path) -> std::io::Result<u64> {
    let mut n = 0;
    for e in fs::read_dir(dir)? {
        let e = e?;
        let m = e.metadata()?;
        n += if m.is_dir() { size_of(&e.path())? } else { m.len() };
    }
    Ok(n)
}

fn touch(dir: &Path) {
    // The eviction order reads this time: a failure costs a rebuild later, never a wrong binary, but it is printed with its cause.
    if let Err(e) = paddock_env::file_time::set_modified(dir, SystemTime::now()) {
        eprintln!(
            "::warning::dev-tool-store: cannot mark {} as used ({e}); it may be evicted early. Next step: check the folder's permissions",
            dir.display()
        );
    }
}

/// Takes the writer lock of the store.
fn writer_lock(store: &Path, at_most: Option<Duration>, owner: &str) -> Result<NamedLock, String> {
    LockWait::new(&store.join(".lock"), owner)
        .at_most(at_most)
        .take(&mut |line| eprintln!("dev-tool-store: {line}"))
        .map_err(|e| e.to_string())
}

/// Removes `target` below `store` through the one deleting path of `tools/` (`safe_remove`, tests/it/safe_remove_lint.rs): strictly
/// under the store, no link on the way. True when it is gone; `say` hears why something stays.
fn rm(store: &Path, target: &Path, say: &mut dyn FnMut(String)) -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match safe_remove::remove_in_mount(store, target, home.as_deref()) {
        Ok(_) => true,
        Err(why) => {
            say(format!("{} stays: {why}. {NEXT}", target.display()));
            false
        }
    }
}

/// What to do about something in the store that the eviction can't read or remove.
const NEXT: &str = "Next step: give the runner's user the right to it, or delete it by hand";

fn copy_entry(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir(to)?;
    for e in fs::read_dir(from)? {
        let e = e?;
        let m = e.metadata()?;
        // Files only: the tool's entry holds the binary (and a temp copy a crashed run left, which starts with a dot and is skipped).
        if m.is_file() && !e.file_name().to_string_lossy().starts_with('.') {
            fs::copy(e.path(), to.join(e.file_name()))?;
        }
    }
    Ok(())
}

/// Keeps the tool of `hash` from the folder `from` in `store` under the lock (the module docs). `owner` is the note the lock carries.
pub fn publish(store: &Path, hash: &str, from: &Path, replace: bool, limits: Limits, owner: &str) -> Result<Published, String> {
    if !is_hash(hash) {
        return Err(format!("{hash:?} is not an input hash (40 lowercase hex digits)"));
    }
    let not_known = |p: &Path, e: std::io::Error| format!("whether {} is there is not known ({e})", p.display());
    let Some(volume) = store.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Ok(Published::NoStore);
    };
    match there(volume.metadata()) {
        There::Yes(m) if m.is_dir() => {}
        There::Yes(_) | There::No => return Ok(Published::NoStore),
        There::NotKnown(e) => return Err(not_known(volume, e)),
    }
    let size = size_of(from).map_err(|e| format!("cannot read the tool entry {}: {e}", from.display()))?;
    if size == 0 {
        return Err(format!("the tool entry {} is empty", from.display()));
    }
    if size > limits.entry_bytes {
        return Err(format!(
            "the tool entry {} is {size} bytes, over the entry limit of {}",
            from.display(),
            limits.entry_bytes
        ));
    }
    fs::create_dir_all(store).map_err(|e| format!("cannot make the store {}: {e}", store.display()))?;
    let _lock = writer_lock(store, limits.lock_wait, owner)?;
    let entry = store.join(hash);
    // The lock is held: what is there now is there until the end.
    let there_is = match there(entry.metadata()) {
        There::Yes(m) => m.is_dir(),
        There::No => false,
        There::NotKnown(e) => return Err(not_known(&entry, e)),
    };
    if there_is && !replace {
        touch(&entry);
        return Ok(Published::Present);
    }
    let mut say = |line: String| eprintln!("::warning::dev-tool-store: {line}");
    let tmp = store.join(format!(".tmp-{hash}-{}", std::process::id()));
    rm(store, &tmp, &mut say);
    copy_entry(from, &tmp).map_err(|e| {
        rm(store, &tmp, &mut say);
        format!("cannot copy the tool into {}: {e}", tmp.display())
    })?;
    let gone = store.join(format!(".gone-{hash}-{}", std::process::id()));
    if there_is {
        // A reader that opened a file of the old entry keeps reading it: the folder is renamed away, deleted after the new one is in.
        fs::rename(&entry, &gone).map_err(|e| format!("cannot move the old entry {} away: {e}", entry.display()))?;
    }
    // conformance: write-atomic — a whole folder is published by renaming its staging copy into place, not a file written in one piece
    fs::rename(&tmp, &entry).map_err(|e| {
        rm(store, &tmp, &mut say);
        format!("cannot put the entry {} in place: {e}", entry.display())
    })?;
    rm(store, &gone, &mut say);
    let reads = Reads {
        when: &|m| m.modified(),
        size: &size_of,
    };
    Ok(Published::Written(evict(store, &entry, limits, &reads, &mut say)))
}

/// How the eviction reads the time of an entry's last use and its size (a test's own ones fail).
struct Reads<'a> {
    when: &'a dyn Fn(&fs::Metadata) -> std::io::Result<SystemTime>,
    size: &'a dyn Fn(&Path) -> std::io::Result<u64>,
}

/// Removes what the limits and the temp rule say, oldest use first, never `keep`; returns the evicted names. What cannot be read is neither
/// old nor small: it stays, `say` names it, and the others go as if it were not there.
fn evict(store: &Path, keep: &Path, limits: Limits, reads: &Reads<'_>, say: &mut dyn FnMut(String)) -> Vec<String> {
    let rd = match fs::read_dir(store) {
        Ok(rd) => rd,
        Err(e) => {
            say(format!(
                "{} cannot be listed ({e}), so its size is not known and nothing in it is evicted. {NEXT}",
                store.display()
            ));
            return Vec::new();
        }
    };
    let mut entries: Vec<(SystemTime, String, u64)> = Vec::new();
    let mut unread = 0usize;
    for e in rd {
        // The time and the size of an entry; no size for a temp folder, `None` for what is not ours.
        let look = |e: &fs::DirEntry| -> std::io::Result<Option<(SystemTime, Option<u64>)>> {
            let name = e.file_name().to_string_lossy().into_owned();
            let temp = name.starts_with(".tmp-")
                || name.starts_with(".gone-")
                || (name.ends_with(safe_remove::GOING) && name.get(..40).is_some_and(is_hash));
            if !temp && !is_hash(&name) {
                return Ok(None);
            }
            let m = e.metadata()?;
            if !m.is_dir() {
                return Ok(None);
            }
            let size = if temp { None } else { Some((reads.size)(&e.path())?) };
            Ok(Some(((reads.when)(&m)?, size)))
        };
        let (path, seen) = match &e {
            Ok(e) => (e.path(), look(e)),
            Err(why) => (store.to_path_buf(), Err(std::io::Error::new(why.kind(), why.to_string()))),
        };
        match there(seen) {
            There::Yes(None) | There::No => {}
            // A temp folder of a writer that is gone (this command is the only writer, under the lock, so none is live).
            There::Yes(Some((when, None))) => {
                if SystemTime::now().duration_since(when).is_ok_and(|age| age >= STALE_TEMP) {
                    rm(store, &path, say);
                }
            }
            There::Yes(Some((when, Some(size)))) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                entries.push((when, name, size));
            }
            There::NotKnown(why) => {
                unread += 1;
                say(format!(
                    "something of {} cannot be read ({why}), so it stays. {NEXT}",
                    path.display()
                ));
            }
        }
    }
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let keep_name = keep.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (mut count, mut bytes) = (0usize, 0u64);
    let mut evicted = Vec::new();
    for (_, name, size) in entries {
        count += 1;
        bytes += size;
        if name != keep_name && (count > limits.entries || bytes > limits.bytes) && rm(store, &store.join(&name), say) {
            count -= 1;
            bytes -= size;
            evicted.push(name);
        }
    }
    if unread > 0 {
        say(format!(
            "{} holds at least {bytes} bytes: {unread} thing(s) in it cannot be read and are not counted, so it may be over its limits of {} entries and {} bytes",
            store.display(),
            limits.entries,
            limits.bytes
        ));
    }
    evicted
}

/// `dev ci dev-tool-store`: a CI step's contract (plain lines, `::warning::` on a problem, exit 0 also when the tool is not kept).
pub fn run(a: &StoreArgs, env: &dyn Fn(&str) -> Option<String>, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    match &a.command {
        StoreCommand::Publish(p) => {
            let store = p
                .store
                .clone()
                .or_else(|| env(PADDOCK_DEV_TOOL_STORE.name).filter(|s| !s.is_empty()).map(PathBuf::from))
                .unwrap_or_else(|| PathBuf::from(DEFAULT_STORE));
            let owner = format!(
                "run {} job {}",
                env("GITHUB_RUN_ID").unwrap_or_default(),
                env("GITHUB_JOB").unwrap_or_default()
            );
            let limits = Limits {
                lock_wait: p.lock_wait_secs.map(Duration::from_secs),
                ..Limits::default()
            };
            let t0 = Instant::now();
            let done = match publish(&store, &p.hash, &p.from, p.replace, limits, &owner) {
                Ok(Published::Written(ev)) => format!(
                    "dev-tool-store: kept {} in {} ({} ms); evicted {}\n",
                    p.hash,
                    store.display(),
                    t0.elapsed().as_millis(),
                    ev.len()
                ),
                Ok(Published::Present) => format!("dev-tool-store: {} is in {} already\n", p.hash, store.display()),
                Ok(Published::NoStore) => format!(
                    "dev-tool-store: not kept: {} has no mounted volume above it (the Actions cache stays the only copy). Not measured.\n",
                    store.display()
                ),
                Err(e) => {
                    note(
                        err,
                        &format!(
                            "::warning::dev-tool-store: the tool is not kept in {}: {e}. Next step: the Actions cache still serves it; check the /sccache volume (space, permissions).",
                            store.display()
                        ),
                    );
                    return 0;
                }
            };
            print(out, err, &done) as i32
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H1: &str = "1111111111111111111111111111111111111111";
    const H2: &str = "2222222222222222222222222222222222222222";
    const H3: &str = "3333333333333333333333333333333333333333";

    fn tool(dir: &Path, bytes: &[u8]) -> PathBuf {
        // A new folder per call (the temp folder of the test goes with it): nothing here deletes.
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let d = dir.join(format!("home-bin-{}", N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("paddock-dev-test"), bytes).unwrap();
        d
    }

    fn lim() -> Limits {
        Limits {
            entry_bytes: 1000,
            entries: 2,
            bytes: 10_000,
            lock_wait: Some(Duration::ZERO),
        }
    }

    #[test]
    fn what_cannot_be_removed_stays_and_is_named_with_its_reason() {
        let d = tempfile::tempdir().unwrap();
        let store = paddock_env::winpath::real(d.path()).unwrap().join("store");
        fs::create_dir(&store).unwrap();
        let mut said = Vec::new();
        assert!(
            !rm(&store, &store, &mut |line| said.push(line)),
            "the store itself is never removed"
        );
        assert!(
            said[0].contains(&format!("{} stays: ", store.display())) && said[0].contains("Next step"),
            "{said:?}"
        );
        assert!(
            rm(&store, &store.join("none"), &mut |line| said.push(line)),
            "what isn't there is gone"
        );
        assert_eq!(said.len(), 1);
    }

    #[test]
    fn a_published_tool_is_in_the_store_by_its_hash_and_a_second_publish_leaves_it() {
        let t = tempfile::tempdir().unwrap();
        let store = t.path().join("sccache").join("paddock-dev-tools");
        fs::create_dir_all(store.parent().unwrap()).unwrap();
        let from = tool(t.path(), b"binary-one");
        assert_eq!(publish(&store, H1, &from, false, lim(), "o").unwrap(), Published::Written(vec![]));
        assert_eq!(fs::read(store.join(H1).join("paddock-dev-test")).unwrap(), b"binary-one");
        // The same hash again: nothing is rewritten (the producer writes once).
        let other = tool(t.path(), b"binary-two");
        assert_eq!(publish(&store, H1, &other, false, lim(), "o").unwrap(), Published::Present);
        assert_eq!(fs::read(store.join(H1).join("paddock-dev-test")).unwrap(), b"binary-one");
        // --replace is how a reader's rejection is repaired.
        assert!(matches!(
            publish(&store, H1, &other, true, lim(), "o").unwrap(),
            Published::Written(_)
        ));
        assert_eq!(fs::read(store.join(H1).join("paddock-dev-test")).unwrap(), b"binary-two");
        // No temp folder is left behind.
        let names: Vec<String> = fs::read_dir(&store)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| n == H1 || n == ".lock"), "{names:?}");
    }

    #[test]
    fn no_volume_above_the_store_is_no_store_and_never_creates_one() {
        let t = tempfile::tempdir().unwrap();
        let store = t.path().join("missing-volume").join("paddock-dev-tools");
        let from = tool(t.path(), b"x");
        assert_eq!(publish(&store, H1, &from, false, lim(), "o").unwrap(), Published::NoStore);
        assert!(!t.path().join("missing-volume").try_exists().unwrap());
    }

    /// A volume that cannot be looked at (a name with a zero byte, for root too) is not a runner without one: the tool is not kept, and the job
    /// says so.
    #[test]
    fn a_store_that_cannot_be_looked_at_is_an_error() {
        let t = tempfile::tempdir().unwrap();
        let from = tool(t.path(), b"x");
        let why = publish(&t.path().join("a\0b/tools"), H1, &from, false, lim(), "o").unwrap_err();
        assert!(why.contains("is there is not known"), "{why}");
    }

    /// An entry that cannot be looked at (a link to itself) is not a missing one: nothing is put in its place.
    #[cfg(unix)]
    #[test]
    fn an_entry_that_cannot_be_looked_at_is_not_replaced() {
        let t = tempfile::tempdir().unwrap();
        let (store, from) = (t.path().join("tools"), tool(t.path(), b"x"));
        fs::create_dir(&store).unwrap();
        std::os::unix::fs::symlink(H1, store.join(H1)).unwrap();
        let why = publish(&store, H1, &from, true, lim(), "o").unwrap_err();
        assert!(why.contains("is there is not known"), "{why}");
        assert!(store.join(H1).symlink_metadata().unwrap().is_symlink());
    }

    #[test]
    fn a_bad_hash_an_empty_entry_and_an_oversized_entry_are_refused() {
        let t = tempfile::tempdir().unwrap();
        let store = t.path().join("tools");
        let from = tool(t.path(), b"x");
        assert!(
            publish(&store, "../escape", &from, false, lim(), "o")
                .unwrap_err()
                .contains("not an input hash")
        );
        assert!(
            publish(&store, &"A".repeat(40), &from, false, lim(), "o").is_err(),
            "upper case is not a hash"
        );
        let empty = t.path().join("empty");
        fs::create_dir(&empty).unwrap();
        assert!(publish(&store, H1, &empty, false, lim(), "o").unwrap_err().contains("empty"));
        let big = tool(t.path(), &[0u8; 2000]);
        assert!(
            publish(&store, H1, &big, false, lim(), "o")
                .unwrap_err()
                .contains("over the entry limit")
        );
        assert!(!store.join(H1).try_exists().unwrap(), "a refused entry leaves nothing");
    }

    #[test]
    fn the_least_recently_used_entry_beyond_the_limit_is_evicted_and_the_new_one_never() {
        let t = tempfile::tempdir().unwrap();
        let store = t.path().join("tools");
        let from = tool(t.path(), b"binary");
        publish(&store, H1, &from, false, lim(), "o").unwrap();
        publish(&store, H2, &from, false, lim(), "o").unwrap();
        // H1 is the older use.
        let old = SystemTime::now() - Duration::from_secs(3600);
        paddock_testkit::file_time::set_folder_time(&store.join(H1), old);
        let Published::Written(ev) = publish(&store, H3, &from, false, lim(), "o").unwrap() else {
            panic!("written")
        };
        assert_eq!(ev, vec![H1.to_string()]);
        assert!(!store.join(H1).try_exists().unwrap() && store.join(H2).try_exists().unwrap() && store.join(H3).try_exists().unwrap());
        // Positive control of the rule: with room for three, nothing goes.
        let roomy = Limits { entries: 3, ..lim() };
        let from2 = tool(t.path(), b"binary");
        publish(&store, H1, &from2, false, roomy, "o").unwrap();
        assert!(store.join(H1).try_exists().unwrap() && store.join(H2).try_exists().unwrap() && store.join(H3).try_exists().unwrap());
    }

    /// What cannot be read is neither the oldest nor of no size: it stays and is named, it does not count, and the readable entry beyond the limit
    /// goes as before. The readers are the test's own, so they fail on every system and for root too.
    #[test]
    fn an_entry_whose_time_or_size_cannot_be_read_stays_and_the_others_go() {
        let t = tempfile::tempdir().unwrap();
        let store = t.path().join("tools");
        let temp = format!(".tmp-{H2}-1");
        let make = |name: &str, hours: u64| {
            fs::create_dir_all(store.join(name)).unwrap();
            fs::write(store.join(name).join("tool"), b"binary").unwrap();
            let when = SystemTime::now() - Duration::from_secs(hours * 3600);
            paddock_testkit::file_time::set_folder_time(&store.join(name), when);
            fs::metadata(store.join(name)).unwrap().modified().unwrap()
        };
        let one = Limits { entries: 1, ..lim() };
        let slow = || std::io::Error::other("the disk is slow");
        // H3 is the one just written, H2 the oldest.
        for what in ["time", "size", "nothing"] {
            make(H3, 0);
            make(H1, 2);
            let (of_h2, of_temp) = (make(H2, 90), make(&temp, 50));
            let reads = Reads {
                when: &|m| match m.modified()? {
                    t if what == "time" && (t == of_h2 || t == of_temp) => Err(slow()),
                    t => Ok(t),
                },
                size: &|p| match what == "size" && p.ends_with(H2) {
                    true => Err(slow()),
                    false => size_of(p),
                },
            };
            let mut said = Vec::new();
            let mut gone = evict(&store, &store.join(H3), one, &reads, &mut |l| said.push(l));
            gone.sort();
            let named = |n: &str| {
                said.iter()
                    .any(|l| l.contains(n) && l.contains("the disk is slow") && l.contains("Next step"))
            };
            assert_eq!((named(H2), named(&temp)), (what != "nothing", what == "time"), "{what}: {said:?}");
            assert_eq!(gone, if what == "nothing" { vec![H1, H2] } else { vec![H1] }, "{what}");
            assert_eq!(store.join(H2).try_exists().unwrap(), what != "nothing", "{what}");
            assert_eq!(store.join(&temp).try_exists().unwrap(), what == "time", "{what}");
            let count = match what {
                "time" => "holds at least 6 bytes: 2 thing(s)",
                "size" => "not counted, so it may be over its limits of 1 entries and",
                _ => "",
            };
            assert!(said.last().map_or(count.is_empty(), |l| l.contains(count)), "{what}: {said:?}");
        }
    }

    /// A store that cannot be listed (a file in its place, on every system) is not an empty one.
    #[test]
    fn a_store_that_cannot_be_listed_is_named() {
        let t = tempfile::tempdir().unwrap();
        let store = t.path().join("tools");
        fs::write(&store, "x").unwrap();
        let reads = Reads {
            when: &|m| m.modified(),
            size: &size_of,
        };
        let mut said = Vec::new();
        assert!(evict(&store, &store.join(H1), lim(), &reads, &mut |l| said.push(l)).is_empty());
        assert!(said.len() == 1 && said[0].contains("cannot be listed"), "{said:?}");
    }

    #[test]
    fn the_byte_limit_evicts_too_but_keeps_the_new_entry_even_when_it_alone_is_over() {
        let t = tempfile::tempdir().unwrap();
        let store = t.path().join("tools");
        let from = tool(t.path(), &[1u8; 600]);
        let tight = Limits {
            bytes: 1000,
            entries: 9,
            ..lim()
        };
        publish(&store, H1, &from, false, tight, "o").unwrap();
        paddock_testkit::file_time::set_folder_time(&store.join(H1), SystemTime::now() - Duration::from_secs(60));
        let Published::Written(ev) = publish(&store, H2, &from, false, tight, "o").unwrap() else {
            panic!("written")
        };
        assert_eq!(ev, vec![H1.to_string()]);
        assert!(store.join(H2).try_exists().unwrap());
    }

    #[test]
    fn only_hash_named_folders_and_the_commands_own_temp_names_are_ever_removed() {
        let t = tempfile::tempdir().unwrap();
        let store = t.path().join("tools");
        let from = tool(t.path(), b"b");
        publish(&store, H1, &from, false, lim(), "o").unwrap();
        fs::create_dir(store.join("someone-elses-folder")).unwrap();
        fs::create_dir(store.join(format!(".tmp-{H2}-1"))).unwrap();
        paddock_testkit::file_time::set_folder_time(
            &store.join(format!(".tmp-{H2}-1")),
            SystemTime::now() - Duration::from_secs(2 * 24 * 3600),
        );
        // What an eviction that was stopped left.
        let rest = store.join(format!("{H3}.going"));
        fs::create_dir(&rest).unwrap();
        paddock_testkit::file_time::set_folder_time(&rest, SystemTime::now() - Duration::from_secs(2 * 24 * 3600));
        fs::create_dir(store.join(format!(".tmp-{H3}-1"))).unwrap();
        publish(&store, H2, &from, false, lim(), "o").unwrap();
        assert!(
            store.join("someone-elses-folder").try_exists().unwrap(),
            "a folder this command did not make stays"
        );
        assert!(
            !store.join(format!(".tmp-{H2}-1")).try_exists().unwrap(),
            "a day-old temp folder goes"
        );
        assert!(!rest.try_exists().unwrap(), "the rest of an eviction goes");
        assert!(
            store.join(format!(".tmp-{H3}-1")).try_exists().unwrap(),
            "a young temp folder stays"
        );
    }

    /// The mark the eviction order reads: a publish of a present entry renews its folder's time, on every OS (on Windows a plain
    /// `File::open` cannot open a folder, so the mark was silently lost).
    #[test]
    fn publishing_a_present_entry_marks_its_folder_as_used_now() {
        let t = tempfile::tempdir().unwrap();
        let store = t.path().join("tools");
        let from = tool(t.path(), b"binary");
        publish(&store, H1, &from, false, lim(), "o").unwrap();
        let old = SystemTime::now() - Duration::from_secs(3600);
        paddock_testkit::file_time::set_folder_time(&store.join(H1), old);
        assert!(matches!(publish(&store, H1, &from, false, lim(), "o").unwrap(), Published::Present));
        let renewed = fs::metadata(store.join(H1)).unwrap().modified().unwrap();
        assert!(
            renewed > old + Duration::from_secs(1800),
            "the folder keeps its old time: {renewed:?}"
        );
    }

    #[test]
    fn a_second_writer_waits_for_the_lock_then_gives_up_with_a_message_and_leaves_the_store_alone() {
        let t = tempfile::tempdir().unwrap();
        let store = t.path().join("tools");
        fs::create_dir_all(&store).unwrap();
        let held = writer_lock(&store, None, "holder").unwrap();
        let from = tool(t.path(), b"b");
        let e = publish(&store, H1, &from, false, lim(), "o").unwrap_err();
        assert!(
            e.contains(".lock is held by") && e.contains("`holder`"),
            "the lock names its holder: {e}"
        );
        assert!(!store.join(H1).try_exists().unwrap());
        drop(held);
        // Positive control: once released, the same publish works.
        assert!(matches!(
            publish(&store, H1, &from, false, lim(), "o").unwrap(),
            Published::Written(_)
        ));
    }

    #[test]
    fn the_command_never_fails_the_job_and_says_why_in_one_warning() {
        let t = tempfile::tempdir().unwrap();
        let a = StoreArgs {
            command: StoreCommand::Publish(PublishArgs {
                hash: "nothash".into(),
                from: t.path().to_path_buf(),
                store: Some(t.path().join("s")),
                replace: false,
                lock_wait_secs: Some(1),
            }),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(run(&a, &|_| None, &mut out, &mut err), 0);
        let err = String::from_utf8(err).unwrap();
        assert!(
            err.starts_with("::warning::dev-tool-store:") && err.contains("Next step:") && err.lines().count() == 1,
            "{err}"
        );
    }
}

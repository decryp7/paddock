//! The tool cache: `<PADDOCK_DEV_HOME or ~/.paddock-dev>/bin/` (and `bin-source/`), where `./dev` keeps paddock-dev
//! (`<hash>/paddock-dev-<host>`) .
//! One mechanism for every cached tool, so a long run never loses the binary it resolved (ER-21; CI run 7773's job-isolation, and
//! on 2026-11-14 six generators of one train-10 `gen check` found heavy gone):
//!  - [`hold`]: a run that starts a cached tool more than once holds its own name for it under `<home>/held/<entry>/` (a copy on
//!    macOS, a hard link elsewhere: `paddock_env::program_file::place`, rule 112), and starts that. No
//!    prune, failed probe or publish by another run can take it away. `./dev`'s prune never removes an entry whose folder under
//!    `held/` holds a file (nor one with a file of more than one link, a flat hold an older paddock-dev made), so the entry stays as well.
//!  - [`touch`]: a cache hit marks its entry as used; the prune keeps an entry used within the last day.
//!  - [`hold_self`]: paddock-dev holds its own binary for the whole run when it runs from the cache, and [`self_exe`] names that
//!    hold, so the tool's own children (the planner, the pre-push gates) never start a path that is gone.
//!
//! The prune lives in `./dev` (it runs before this tool exists); a cached binary that fails its probe is never removed, only
//! replaced by an atomic rename.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::kept_names::{For, Kept};
use crate::look::listing;
use paddock_ci_config::settings::PADDOCK_DEV_HOME;
use paddock_cli::note;
use paddock_env::{There, there};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// The cache folder, for the `purpose` named: `PADDOCK_DEV_HOME`, else `~/.paddock-dev` (what `./dev` uses).
pub fn home(_purpose: For, env: &HashMap<String, String>) -> Result<PathBuf, String> {
    match (env.get(PADDOCK_DEV_HOME.name), env.get("HOME")) {
        (Some(h), _) if !h.is_empty() => Ok(PathBuf::from(h)),
        (_, Some(h)) if !h.is_empty() => Ok(Path::new(h).join(".paddock-dev")),
        _ => Err("neither PADDOCK_DEV_HOME nor HOME is set, so there is no cache folder for the tools".into()),
    }
}

/// `name` with the platform's executable suffix.
pub fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

/// Marks a cache entry `dir` as used now (its modification time), so `./dev`'s prune keeps it for a day. A failure is not fatal (a
/// miss costs a rebuild) but is printed with its cause, since the prune then ages the entry out (ER-27).
pub fn touch(dir: &Path) {
    if let Err(e) = paddock_env::file_time::set_modified(dir, SystemTime::now()) {
        eprintln!(
            "::warning::tool cache: cannot mark {} as used ({e}); the prune may remove it and the tool is built again. Next step: check the folder's permissions",
            dir.display()
        );
    }
}

/// A run's own hold on a cached tool (see the module docs). Removed when dropped.
#[derive(Debug)]
pub struct Held {
    path: PathBuf,
}

impl Held {
    /// The held binary: start this, never the shared cache path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // Our own unique name, made by `hold`: nothing else is removed (ER-14).
        let_go(&self.path);
    }
}

/// Removes a hold of this run, and says so when it stays.
fn let_go(hold: &Path) {
    if let There::NotKnown(e) = there(std::fs::remove_file(hold)) {
        let at = hold.display();
        note(
            &mut std::io::stderr(),
            &format!(
                "::warning::tool cache: {at}, this run's own, cannot be removed ({e}); a later run removes it when this one has ended"
            ),
        );
    }
}

/// Holds the cached binary `bin` of `tool` for this run (see [`Held`]) and says so on stderr. `Err` is the whole explanation.
pub fn hold(tool: &str, bin: &Path, env: &HashMap<String, String>) -> Result<Held, String> {
    let held = link(tool, bin, env)?;
    // ER-27: which binary this run starts, so a later "not found" names the hold, not the shared cache.
    eprintln!("{tool}: this run holds {} as {}", bin.display(), held.path.display());
    Ok(held)
}

/// [`hold`] without the message: paddock-dev's hold of itself happens on every run and would say it every time.
fn link(tool: &str, bin: &Path, env: &HashMap<String, String>) -> Result<Held, String> {
    let home = home(For::Kept(Kept::DevToolCache), env)?;
    let held = home.join("held");
    std::fs::create_dir_all(&held)
        .map_err(|e| format!("cannot hold {tool}: cannot make {}: {e}. Next: make it writable", held.display()))?;
    sweep_holds(&held);
    let dir = held.join(entry_of(&home, bin).unwrap_or_default());
    let nanos = next_stamp(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    let path = dir.join(exe(&format!("{tool}-{}-{nanos:x}.{}", std::process::id(), own_namespace())));
    // A file of its own on macOS, a hard link elsewhere (rule 112): either keeps the binary whatever
    // happens to the cache's name. The entry's folder is made again once if the prune removed it in between (it removes only an
    // empty one).
    let place = || std::fs::create_dir_all(&dir).and_then(|()| place_new(bin, &path));
    place()
        .or_else(|e| {
            if e.kind() == std::io::ErrorKind::NotFound && !matches!(there(bin.metadata()), There::No) {
                place()
            } else {
                Err(e)
            }
        })
        .map_err(|e| {
            format!("cannot hold {tool}: {e}. Next: run the command again (another agent may have replaced the cache at that moment)")
        })?;
    Ok(Held { path })
}

/// The last stamp a hold of this process took ([`next_stamp`]).
static LAST_STAMP: AtomicU64 = AtomicU64::new(0);

/// The stamp of a new hold: `now` (nanoseconds since the Unix epoch), or one past the last stamp this process took when the clock has not
/// moved past it. Unique per hold within the process, so two holds made at once never share a name (train bi: macOS's clock gives
/// microseconds, two slow rows got `throttle-47144-18eff7118eb7bca0` and the first drop removed the second's file). The clock stays in the
/// name because the sweep judges the hold's pid by it (rule 53: the pid's holder must have started by then); a stamp at most a few
/// nanoseconds ahead of the clock keeps that true.
fn next_stamp(now: u128) -> u128 {
    let now = u64::try_from(now).unwrap_or(u64::MAX);
    let mut last = LAST_STAMP.load(Ordering::Relaxed);
    loop {
        let next = now.max(last.saturating_add(1));
        match LAST_STAMP.compare_exchange_weak(last, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return u128::from(next),
            Err(seen) => last = seen,
        }
    }
}

/// Places `bin` at `path` only when nothing has that name (ER-51: a hold never replaces another holder's file). Where programs are
/// hard-linked ([`paddock_env::program_file::place`]) the link itself fails on a taken name. On macOS, where a hold is a copy (a removed
/// hard link of a starting program gets the processes sharing it killed, rule 112), the name is first claimed with a create-new open, which
/// fails when it exists, and the copy is written into that claimed file only.
fn place_new(bin: &Path, path: &Path) -> std::io::Result<()> {
    if paddock_env::program_file::LINKS_PROGRAMS {
        return paddock_env::program_file::place(bin, path).map(|_| ());
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| std::io::Error::new(e.kind(), format!("cannot hold {} as {}: {e}", bin.display(), path.display())))?;
    std::fs::copy(bin, path).map(|_| ()).map_err(|e| {
        // The claimed name is ours alone: remove what the failed copy left.
        let_go(path);
        std::io::Error::new(e.kind(), format!("cannot copy {} to {}: {e}", bin.display(), path.display()))
    })
}

/// The folders of the cache that hold programs: what was built or downloaded (`bin`), what main's store gave to a job that may use nothing
/// else (`bin-main`), what a release built from source (`bin-source`), and the runs' own holds (`held`).
const FOLDERS: [&str; 4] = ["bin", "bin-main", "bin-source", "held"];

/// Whether `root` is one of the cache's folders: its programs or a run's own holds (`held`). A program started from
/// a hold (a detached run its parent started from the parent's own hold, user decision 323) holds itself again, so it does not lose
/// its binary when the parent ends and releases its hold.
fn in_cache_roots(home: &Path, root: &Path) -> bool {
    FOLDERS.iter().any(|b| root == home.join(b))
}

/// The cache entry `bin` sits in (`<home>/bin*/<entry>/<tool>`): the folder under `held/` its holds go in, which `./dev`'s prune
/// reads to keep the entry. `None` for a binary outside the cache: its holds go in `held/` itself.
fn entry_of(home: &Path, bin: &Path) -> Option<std::ffi::OsString> {
    let entry = bin.parent()?;
    let root = entry.parent()?;
    let cached = in_cache_roots(home, root);
    cached.then(|| entry.file_name().map(std::ffi::OsStr::to_os_string)).flatten()
}

/// The namespace id from what was read (pure, so its edges are tested on every platform): the boot id's hex digits followed by the
/// pid namespace's inode, as hex. `0` when either is missing: a hold that cannot say whose pid it names is judged by age only.
fn compose_namespace(boot_id: Option<&str>, pid_ns: Option<u64>) -> String {
    let boot: String = boot_id.unwrap_or_default().chars().filter(char::is_ascii_hexdigit).collect();
    match (boot.is_empty(), pid_ns) {
        (false, Some(ns)) => format!("{boot}{ns:x}"),
        _ => "0".to_string(),
    }
}

/// This boot's id: Linux `/proc/sys/kernel/random/boot_id` (a random UUID per boot), macOS `kern.bootsessionuuid` (read by
/// `sysctlbyname`, no process started). Not the boot time in seconds, which two machines can share. An error elsewhere.
#[cfg(target_os = "linux")]
fn boot_id() -> std::io::Result<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // one sysctlbyname call with a NUL-terminated name and a buffer of the length it is given
fn boot_id() -> std::io::Result<String> {
    let name = c"kern.bootsessionuuid";
    let mut buf = [0u8; 64];
    let mut len = buf.len();
    // SAFETY: `name` is NUL-terminated and lives for ever; `buf` is valid for `len` bytes, which the call updates and never exceeds.
    let rc = unsafe { libc::sysctlbyname(name.as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
    if rc != 0 || len > buf.len() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(String::from_utf8_lossy(&buf[..len]).trim_end_matches('\0').to_string())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn boot_id() -> std::io::Result<String> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// The pid namespace's inode (Linux `/proc/self/ns/pid`); 0 where there are no pid namespaces (macOS). On Linux the first namespace has the same inode on every kernel (`PROC_PID_INIT_INO`, 0xEFFFFFFC,
/// include/linux/proc_ns.h), so the inode only separates containers of one host: [`boot_id`] separates hosts.
fn pid_namespace() -> std::io::Result<u64> {
    #[cfg(target_os = "linux")]
    {
        let link = std::fs::read_link("/proc/self/ns/pid")?;
        let digits: String = link.to_string_lossy().chars().filter(char::is_ascii_digit).collect();
        digits.parse().map_err(std::io::Error::other)
    }
    #[cfg(target_os = "macos")]
    {
        Ok(0)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

/// Who numbers pids here, as hex digits: a pid means the same process only among runs that share the machine's boot and its pid
/// namespace (containers or hosts that share a tools folder differ). `0` when it cannot be read: such a hold is judged by age only,
/// never by a pid that may mean another process.
pub fn own_namespace() -> String {
    // conformance: dropped-error — without one of the two the hold is named `0`, which is judged by its age only
    let (boot, pids) = (boot_id().ok(), pid_namespace().ok());
    compose_namespace(boot.as_deref(), pids)
}

/// What a hold's name says: `<tool>-<pid>-<nanos, hex>[.<namespace, hex>][.exe]`: the run's pid, when it made the hold (ms since
/// the Unix epoch) and the pid namespace it ran in (`None` for a name without one, made before namespaces were named). Never from the
/// file's times: a hard link shares them with the cached binary, which may have been built weeks ago.
fn parse_hold(name: &str) -> Option<(u32, i64, Option<&str>)> {
    let stem = name.strip_suffix(".exe").unwrap_or(name);
    let (stem, namespace) = match stem.rsplit_once('.') {
        Some((rest, ns)) if !ns.is_empty() && ns.bytes().all(|b| b.is_ascii_hexdigit()) => (rest, Some(ns)),
        Some(_) => return None,
        None => (stem, None),
    };
    let mut parts = stem.rsplitn(3, '-');
    let nanos = u128::from_str_radix(parts.next()?, 16).ok()?;
    let pid = parts.next()?.parse::<u32>().ok()?;
    parts.next().filter(|tool| !tool.is_empty())?;
    Some((pid, i64::try_from(nanos / 1_000_000).ok()?, namespace))
}

/// How old a hold of another namespace (or without one) must be before it is removed on its age alone: no run lasts a week.
pub(crate) const FOREIGN_HOLD_MAX_AGE_MS: i64 = 7 * 24 * 3600 * 1000;

/// What [`sweep_holds`] did to a folder of holds.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SweepReport {
    /// Holds removed: the run that made them is confirmed gone (or its pid now names a later process), or a hold of another namespace over a week old.
    pub removed: usize,
    /// Holds kept because their run is still there.
    pub live: usize,
    /// Holds kept because they ran in another pid namespace (or name none) and are under a week old: their pid means nothing here.
    pub foreign: usize,
    /// Holds kept because they could not be checked (a name this module did not make, or a process table that cannot be read) or removed. A
    /// folder of holds that cannot be read counts as one.
    pub unverified: usize,
    /// The first look or removal that failed.
    pub why: Option<String>,
}

impl SweepReport {
    fn failed(&mut self, at: &Path, why: &std::io::Error) {
        self.unverified += 1;
        self.why.get_or_insert_with(|| format!("{}: {why}", at.display()));
    }
}

/// Removes the holds in `dir` whose run no longer exists, by identity: the hold's pid plus the time it was made name a process
/// (`paddock_proc::ProcessId`, rule 53), and a pid that now belongs to a process that started after the hold was made is another
/// process. Only a hold of this pid namespace is judged so: a hold of another namespace (a container that shares the folder) or
/// one that names none says nothing about this process table, so it goes only when over a week old (ER-51: never evict another
/// holder's copy). A hold that cannot be checked stays and is counted: a wrong removal takes the binary from a running tool (ER-33).
pub fn sweep_holds(dir: &Path) -> SweepReport {
    let report = sweep_tree(
        dir,
        &own_namespace(),
        &paddock_proc::ProcessId::recorded_presence,
        // conformance: pid-liveness — the process table alone is the point: the recorded start is what a clock step breaks; a reused pid only keeps a record up to a week
        &|pid| paddock_proc::presence(pid),
        cfg!(target_os = "linux"),
        SystemTime::now(),
    );
    if let Some(why) = &report.why {
        note(
            &mut std::io::stderr(),
            &format!(
                "::warning::tool cache: not every hold in {} could be looked at or removed, so it stays; the first is {why}",
                dir.display()
            ),
        );
    }
    report
}

/// Sweeps `dir` and each entry's folder in it (`held/<entry>/`, see [`hold`]); the folders themselves stay.
fn sweep_tree(
    dir: &Path,
    own: &str,
    presence: &dyn Fn(u32, i64) -> paddock_proc::Presence,
    alive: &dyn Fn(u32) -> paddock_proc::Presence,
    linux: bool,
    now: SystemTime,
) -> SweepReport {
    let mut report = SweepReport::default();
    // per-item: one folder per cached entry that was ever held, a handful
    for entry in sweep_with(&mut report, dir, own, presence, alive, linux, now) {
        sweep_with(&mut report, &entry, own, presence, alive, linux, now);
    }
    report
}

/// Sweeps the holds that stand directly in `dir`, and gives the folders in it.
fn sweep_with(
    report: &mut SweepReport,
    dir: &Path,
    own: &str,
    presence: &dyn Fn(u32, i64) -> paddock_proc::Presence,
    alive: &dyn Fn(u32) -> paddock_proc::Presence,
    linux: bool,
    now: SystemTime,
) -> Vec<PathBuf> {
    let entries = match there(listing(dir)) {
        There::Yes(entries) => entries,
        There::No => Vec::new(),
        There::NotKnown(why) => {
            report.failed(dir, &why);
            Vec::new()
        }
    };
    let mut folders = Vec::new();
    let now_ms = now
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    for e in entries {
        match there(e.file_type()) {
            There::Yes(kind) if kind.is_dir() => {
                folders.push(e.path());
                continue;
            }
            There::Yes(_) => {}
            // Its run has let it go meanwhile.
            There::No => continue,
            There::NotKnown(why) => {
                report.failed(&e.path(), &why);
                continue;
            }
        }
        let file_name = e.file_name().to_string_lossy().into_owned();
        let Some((pid, written_ms, namespace)) = parse_hold(&file_name) else {
            report.unverified += 1;
            continue;
        };
        let verdict = if namespace == Some(own) && own != "0" {
            // ADR 0136 P10: on Linux a recorded start that says gone while the pid still runs may be a clock step (a container's
            // small pids are always alive), so it counts only over a week.
            match presence(pid, written_ms) {
                paddock_proc::Presence::Gone
                    if linux
                        && alive(pid) != paddock_proc::Presence::Gone
                        && now_ms.saturating_sub(written_ms) <= FOREIGN_HOLD_MAX_AGE_MS =>
                {
                    paddock_proc::Presence::Running
                }
                v => v,
            }
        } else if now_ms.saturating_sub(written_ms) > FOREIGN_HOLD_MAX_AGE_MS {
            paddock_proc::Presence::Gone
        } else {
            report.foreign += 1;
            continue;
        };
        match verdict {
            paddock_proc::Presence::Gone => {
                // A name this module made for a run that is gone: nothing else is removed (ER-14).
                match there(std::fs::remove_file(e.path())) {
                    There::Yes(()) => report.removed += 1,
                    // Another sweep was first.
                    There::No => {}
                    There::NotKnown(why) => report.failed(&e.path(), &why),
                }
            }
            paddock_proc::Presence::Running => report.live += 1,
            paddock_proc::Presence::Unknown => report.unverified += 1,
        }
    }
    folders
}

/// `dev self sweep-holds`: [`sweep_holds`] over the tool cache's `held/` folder, for `./dev`'s prune (it runs before it decides what
/// to evict). One line, `swept <removed> <unverified> <foreign>`, that the wrapper reads into its single summary.
pub fn sweep_command() -> Result<paddock_cli::Report, paddock_cli::CliError> {
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let dir = home(For::Kept(Kept::DevToolCache), &env)
        .map_err(paddock_cli::CliError::failure)?
        .join("held");
    let r = sweep_holds(&dir);
    Ok(paddock_cli::Report::new(
        serde_json::json!({"removed": r.removed, "live": r.live, "unverified": r.unverified, "foreign": r.foreign, "why": r.why}),
        format!("swept {} {} {}", r.removed, r.unverified, r.foreign),
    ))
}

static SELF_HOLD: OnceLock<Option<Held>> = OnceLock::new();

/// Holds this program's own binary for the whole run when it runs from the tool cache (`<home>/bin*/`), so a prune or a
/// republish by another run cannot remove the path its children start (see [`self_exe`]). Once per process; best effort: without
/// a hold [`self_exe`] is the program's own path. Returns the hold's path; `main` calls [`release_self`] before it exits.
///
/// Unix only. On Windows a hard link of a running program cannot be removed while it runs, so every run would leave its hold for
/// the sweep of holds whose run is gone; and Windows cannot remove the running program's own cache entry either, so the prune or a republish
/// fails on it and the entry stays for the run anyway.
#[cfg(unix)]
pub fn hold_self(env: &HashMap<String, String>) -> Option<&'static Path> {
    SELF_HOLD
        .get_or_init(|| {
            let me = match std::env::current_exe() {
                Ok(me) => me,
                Err(e) => {
                    eprintln!(
                        "::warning::which file this program is is not known ({e}), so it runs without a hold of its own; if a later step of this run doesn't find its program, run it again"
                    );
                    return None;
                }
            };
            // conformance: dropped-error — neither variable is set, and then `dev` can start no program from the cache
            let home = home(For::Kept(Kept::DevToolCache), env).ok()?;
            let cached = FOLDERS.iter().any(|b| me.starts_with(home.join(b)));
            if !cached {
                return None;
            }
            match link("paddock-dev", &me, env) {
                Ok(held) => Some(held),
                Err(why) => {
                    eprintln!("::warning::{why}");
                    None
                }
            }
        })
        .as_ref()
        .map(Held::path)
}

/// The hold the process `pid` made of paddock-dev ([`hold_self`]), if it has made one: `held/<entry>/paddock-dev-<pid>-*`. `Err`: why that is
/// not known.
pub fn hold_of_pid(env: &HashMap<String, String>, pid: u32) -> Result<Option<PathBuf>, String> {
    let held = home(For::Kept(Kept::DevToolCache), env)?.join("held");
    let list = |dir: &Path| match there(listing(dir)) {
        There::Yes(entries) => Ok(entries),
        There::No => Ok(Vec::new()),
        There::NotKnown(e) => Err(format!("{} cannot be listed ({e})", dir.display())),
    };
    let prefix = format!("paddock-dev-{pid}-");
    // per-item: one folder per cached entry that was ever held, a handful
    for entry in list(&held)? {
        // Older versions put their holds here, beside the folders.
        if !entry
            .file_type()
            .map_err(|e| format!("{} cannot be looked at ({e})", entry.path().display()))?
            .is_dir()
        {
            continue;
        }
        let found = list(&entry.path())?
            .into_iter()
            .find(|f| f.file_name().to_string_lossy().starts_with(&prefix));
        if let Some(found) = found {
            return Ok(Some(found.path()));
        }
    }
    Ok(None)
}

/// Whether this process holds itself ([`hold_self`] made a hold): the parent of a detached run waits for the run's own hold only then.
pub fn holds_self() -> bool {
    matches!(SELF_HOLD.get(), Some(Some(_)))
}

/// Ends this process's own hold ([`hold_self`]): `std::process::exit` runs no destructors.
#[cfg(unix)]
pub fn release_self() {
    if let Some(Some(h)) = SELF_HOLD.get() {
        let_go(h.path());
    }
}

/// The hash of the tool that `origin/main` holds: what [`crate::input_hash::EMBEDDED`] says in a binary built from it. `Err` names the
/// next step.
pub fn main_hash(root: &Path) -> Result<String, String> {
    use crate::input_hash::{Real, compute_at};
    let env = crate::process_env::env_text;
    let vars = crate::process_env::env_pairs();
    compute_at(&Real, &env, &vars, root, "tools/paddock-dev", "origin/main")
        .map(|h| h.hash)
        .map_err(|e| {
            format!(
                "the hash of origin/main's tool could not be computed: {}. Run `git fetch origin`, then `./dev self hash` in a checkout of \
                 origin/main, which also installs the compiler that main pins, then this again",
                e.message.trim_end_matches('.')
            )
        })
}

/// Main's tool and its hash: this binary when it is that build, else the cached one. It builds nothing; `Err` names the next step.
pub fn of_main(root: &Path) -> Result<(PathBuf, String), String> {
    let hash = main_hash(root)?;
    if crate::input_hash::EMBEDDED == Some(hash.as_str()) {
        return self_exe().map(|p| (p, hash)).map_err(|e| e.to_string());
    }
    let envmap: HashMap<String, String> = crate::process_env::vars().collect();
    cached(&home(For::Kept(Kept::DevToolCache), &envmap)?, &hash).map(|p| (p, hash))
}

/// The tool of `hash` in the cache `home`.
fn cached(home: &Path, hash: &str) -> Result<PathBuf, String> {
    let dir = home.join("bin").join(hash);
    let listed: Vec<_> = match there(listing(&dir)) {
        There::Yes(listed) => listed.iter().map(std::fs::DirEntry::path).collect(),
        There::No => Vec::new(),
        There::NotKnown(e) => {
            return Err(format!(
                "whether main's tool {hash} is built here is not known: {}: {e}",
                dir.display()
            ));
        }
    };
    let is_tool = |p: &PathBuf| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("paddock-dev-"));
    // One that cannot be looked at stays the found one: running it says why.
    let found = listed
        .into_iter()
        .filter(is_tool)
        .find(|p| !matches!(there(p.metadata()), There::No));
    found.ok_or_else(|| {
        format!(
            "main's tool {hash} is not built here ({} has no paddock-dev binary): run `./dev self hash` once in a checkout of origin/main, \
             which builds it, then run this again",
            dir.display()
        )
    })
}

/// This program, to start again as a child: its own hold when it has one ([`hold_self`]), else its own path ([`self_exe_of`]).
/// The one way paddock-dev names itself as a child's program.
///
/// # Errors
///
/// When the path is unknown, or this process is a test program (see [`self_exe_of`]).
pub fn self_exe() -> std::io::Result<PathBuf> {
    match SELF_HOLD.get() {
        Some(Some(h)) => Ok(h.path().to_path_buf()),
        _ => self_exe_of(&std::env::current_exe()?),
    }
}

/// `exe` as the program to start again, unless it is a test program: one in cargo's test layout (`<profile>/deps/`,
/// `<profile>/build/<package>/<hash>/out/`, [`paddock_env::cargo_layout`]). A unit or integration test runs this crate's code inside
/// the test harness, and a harness started with `gates check` takes the words as test-name filters and runs every matching test
/// again inside the test that started it: train 14's push-gate row `gates-register` did that (a 0.4 s test took 14 to 17 s on the
/// Mac and timed out at 60 s on the Windows runner, runs 8245 and 8248, while its nested runs slowed every test beside it). A
/// test names the real binary instead (`CARGO_BIN_EXE_paddock-dev`, or a stand-in).
///
/// # Errors
///
/// When `exe` is a test program.
pub fn self_exe_of(exe: &Path) -> std::io::Result<PathBuf> {
    if paddock_env::cargo_layout::profile_dir_of_exe(exe).is_some() {
        return Err(std::io::Error::other(format!(
            "{} is a test program (cargo's test layout), not paddock-dev: started again it would run its tests; next step: a test \
             names the real binary (CARGO_BIN_EXE_paddock-dev) or a stand-in",
            exe.display()
        )));
    }
    Ok(exe.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn fake_tool(home: &Path, entry: &str, name: &str) -> PathBuf {
        let dir = home.join("bin").join(entry);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join(exe(name));
        // One file with its script at its end: `hold` links it under another name, and it still answers.
        let program = paddock_testkit::StandIn::new(&dir, name).stdout("held").files().unwrap();
        paddock_testkit::exe::write_program(&bin, program.bundled()).unwrap();
        bin
    }

    fn env_for(home: &Path) -> HashMap<String, String> {
        HashMap::from([("PADDOCK_DEV_HOME".to_string(), home.display().to_string())])
    }

    #[test]
    fn a_hash_of_main_that_is_not_known_names_the_next_step() {
        let d = tempfile::tempdir().unwrap();
        let why = main_hash(d.path()).unwrap_err();
        assert!(
            why.contains("could not be computed: git show") && why.contains("Run `git fetch origin`"),
            "{why}"
        );
    }

    #[test]
    fn a_held_tool_survives_another_run_removing_or_replacing_the_cache_and_the_run_completes() {
        for tool in ["a-tool", "paddock-dev"] {
            let home = tempfile::tempdir().unwrap();
            let env = env_for(home.path());
            let cached = fake_tool(home.path(), &format!("{tool}-abc"), tool);
            let held = hold(tool, &cached, &env).unwrap();
            assert_ne!(held.path(), cached, "the run uses its own name, not the shared cache's");
            assert!(
                !held.path().starts_with(home.path().join("bin")),
                "outside the folder `./dev` prunes"
            );
            assert_eq!(
                held.path().parent(),
                Some(home.path().join("held").join(format!("{tool}-abc")).as_path()),
                "{tool}: `./dev`'s prune sees the entry is held (its folder under held/ is not empty)"
            );
            // Another agent's `./dev` prunes the entry (or a failed probe removes the binary) mid-run: the cached name is gone.
            std::fs::remove_file(&cached).unwrap();
            assert!(
                paddock_testkit::path::is_file(held.path()),
                "{tool}: the held binary is still there for the later steps"
            );
            #[cfg(unix)]
            {
                let out = paddock_proc::command(held.path()).output().unwrap();
                assert_eq!(
                    String::from_utf8_lossy(&out.stdout).trim(),
                    "held",
                    "{tool}: the run's next start completes"
                );
            }
            let path = held.path().to_path_buf();
            drop(held);
            assert!(!path.try_exists().unwrap(), "{tool}: the hold is removed when the run ends");
            assert!(paddock_testkit::path::is_dir(home.path().join("held")));
        }
    }

    /// Train bi: two slow rows held throttle at the same moment and got one name (`throttle-47144-18eff7118eb7bca0`, macOS's clock
    /// gives microseconds); the first row's drop removed the file the second still started, and every later slow row was NOT MEASURED
    /// ("throttle ... is not installed"). Holds made in one process at once get names of their own, and dropping one leaves every other
    /// usable (ER-51).
    #[test]
    fn holds_made_at_once_in_one_process_get_their_own_names_and_a_drop_leaves_the_others() {
        let home = tempfile::tempdir().unwrap();
        let env = env_for(home.path());
        let cached = fake_tool(home.path(), "a-tool-abc", "a-tool");
        let n = 16;
        let start = std::sync::Barrier::new(n);
        let holds: Vec<Held> = std::thread::scope(|s| {
            let started: Vec<_> = (0..n)
                .map(|_| {
                    s.spawn(|| {
                        start.wait();
                        link("a-tool", &cached, &env)
                    })
                })
                .collect();
            started.into_iter().map(|h| h.join().unwrap().unwrap()).collect()
        });
        let mut paths: Vec<PathBuf> = holds.iter().map(|h| h.path().to_path_buf()).collect();
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), n, "every hold has a name of its own: {paths:?}");
        let mut holds = holds;
        let gone = holds.remove(0);
        let gone_path = gone.path().to_path_buf();
        drop(gone);
        assert!(!gone_path.try_exists().unwrap(), "the dropped hold is removed");
        for h in &holds {
            assert!(
                paddock_testkit::path::is_file(h.path()),
                "{} is still there after another hold's drop",
                h.path().display()
            );
        }
    }

    /// The stamp of a hold is unique within the process even when the clock does not move (the clock stays in the name: the sweep
    /// judges the hold's pid by it, rule 53).
    #[test]
    fn two_stamps_at_the_same_clock_reading_differ_and_never_go_back() {
        let a = next_stamp(1_000);
        let b = next_stamp(1_000);
        let c = next_stamp(500);
        assert!(a < b && b < c, "{a} {b} {c}");
        assert!(a >= 1_000);
    }

    /// A name that is taken is never replaced: placing a hold on a path that exists fails and leaves the file as it was.
    #[test]
    fn a_hold_never_replaces_a_file_that_has_its_name() {
        let home = tempfile::tempdir().unwrap();
        let bin = fake_tool(home.path(), "a-tool-abc", "a-tool");
        let taken = home.path().join("taken");
        std::fs::write(&taken, b"another holder's copy").unwrap();
        let e = place_new(&bin, &taken).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists, "{e}");
        assert_eq!(std::fs::read(&taken).unwrap(), b"another holder's copy");
        // Positive control: a free name is placed, with the program's bytes.
        let free = home.path().join("free");
        place_new(&bin, &free).unwrap();
        assert!(paddock_testkit::path::is_file(&free));
        assert_eq!(std::fs::read(&free).unwrap(), std::fs::read(&bin).unwrap());
    }

    #[test]
    fn a_fresh_hold_of_a_binary_built_weeks_ago_survives_another_runs_sweep() {
        let home = tempfile::tempdir().unwrap();
        let env = env_for(home.path());
        let cached = fake_tool(home.path(), "a-tool-abc", "a-tool");
        // Built a month ago: a hard link shares the file's times, so the hold's file looks a month old too.
        let month = SystemTime::now() - Duration::from_secs(30 * 24 * 3600);
        std::fs::File::options()
            .write(true)
            .open(&cached)
            .unwrap()
            .set_modified(month)
            .unwrap();
        let first = hold("a-tool", &cached, &env).unwrap();
        // Another run starts and holds the same binary; its sweep must not take the first run's hold away.
        let second = hold("a-tool", &cached, &env).unwrap();
        assert!(
            paddock_testkit::path::is_file(first.path()),
            "a hold made a moment ago is not stale, whatever the binary's age"
        );
        drop(second);
        drop(first);
    }

    /// Rule 112: on macOS a hold is a file of its own, since a removed hard link of a program that starts
    /// gets the processes sharing its file killed there (lessons.md, "A removed hard link of a program gets its siblings killed on
    /// macOS"). It sits in `held/<entry>/`, which `./dev`'s prune reads to keep the entry (a copy adds no link to count); the folder
    /// stays when the hold ends.
    #[test]
    fn a_hold_sits_in_its_entrys_folder_and_on_macos_shares_no_file_with_the_cache() {
        let home = tempfile::tempdir().unwrap();
        let env = env_for(home.path());
        let cached = fake_tool(home.path(), "a-tool-abc", "a-tool");
        let held = hold("a-tool", &cached, &env).unwrap();
        let folder = home.path().join("held/a-tool-abc");
        assert_eq!(held.path().parent(), Some(folder.as_path()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let (c, h) = (std::fs::metadata(&cached).unwrap(), std::fs::metadata(held.path()).unwrap());
            if cfg!(target_os = "macos") {
                assert_ne!(
                    c.ino(),
                    h.ino(),
                    "on macOS the hold is a copy, never a hard link of the cached binary"
                );
                assert_eq!(c.nlink(), 1);
            } else {
                assert_eq!(c.ino(), h.ino(), "elsewhere a hard link: free");
            }
        }
        drop(held);
        assert!(
            paddock_testkit::path::is_dir(&folder),
            "the entry's folder stays for the next hold; the prune removes it with the entry"
        );
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
    }

    /// The sweep reads the holds in every entry's folder as well as the old flat ones, and never counts a folder as a hold.
    #[test]
    fn the_sweep_reads_each_entrys_folder_and_counts_no_folder_as_a_hold() {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("a-tool-abc");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::create_dir_all(dir.path().join("0123456789abcdef0123456789abcdef01234567")).unwrap();
        let ns = Some(OWN);
        let dead_in_entry = hold_name("a-tool", dead_pid(), Duration::from_secs(60), ns);
        let live_in_entry = hold_name("a-tool", std::process::id(), Duration::ZERO, ns);
        let dead_flat = hold_name("paddock-dev", dead_pid(), Duration::from_secs(60), ns);
        touch_all(&entry, &[&dead_in_entry, &live_in_entry]);
        touch_all(dir.path(), &[&dead_flat]);
        let r = sweep_tree(
            dir.path(),
            OWN,
            &paddock_proc::ProcessId::recorded_presence,
            // conformance: pid-liveness — the process table alone is the point: the recorded start is what a clock step breaks; a reused pid only keeps a record up to a week
            &|pid| paddock_proc::presence(pid),
            cfg!(target_os = "linux"),
            SystemTime::now(),
        );
        assert_eq!(
            r,
            SweepReport {
                removed: 2,
                live: 1,
                foreign: 0,
                unverified: 0,
                why: None
            },
            "{r:?}"
        );
        assert!(!entry.join(&dead_in_entry).try_exists().unwrap() && !dir.path().join(&dead_flat).try_exists().unwrap());
        assert!(entry.join(&live_in_entry).try_exists().unwrap() && paddock_testkit::path::is_dir(&entry));
    }

    /// A hold named as `hold` names it (`<tool>-<pid>-<nanos, hex>.<namespace, hex>`, the namespace left out for the old name), made
    /// `ago` before now.
    fn hold_name(tool: &str, pid: u32, ago: Duration, namespace: Option<&str>) -> String {
        let t = (SystemTime::now() - ago).duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let ns = namespace.map(|n| format!(".{n}")).unwrap_or_default();
        exe(&format!("{tool}-{pid}-{t:x}{ns}"))
    }

    /// The namespace id the sweep tests run as: injected, so they test the rule on every OS (where no id can be read, the real one is
    /// `0`, and every hold is foreign).
    const OWN: &str = "a1b2c3d4e5f6";

    fn sweep_as_own(dir: &Path) -> SweepReport {
        sweep_tree(
            dir,
            OWN,
            &paddock_proc::ProcessId::recorded_presence,
            // conformance: pid-liveness — the process table alone is the point: the recorded start is what a clock step breaks; a reused pid only keeps a record up to a week
            &|pid| paddock_proc::presence(pid),
            cfg!(target_os = "linux"),
            SystemTime::now(),
        )
    }

    const DAY: Duration = Duration::from_secs(24 * 3600);

    /// The pid of a process that has run and been reaped: nothing holds it now.
    fn dead_pid() -> u32 {
        let mut c = paddock_testkit::TestCommand::new("sh").args(["-c", "exit 0"]).spawn().unwrap();
        let pid = c.id();
        c.wait().unwrap();
        pid
    }

    /// A cache hit marks its entry folder as used now, on every OS (on Windows a plain `File::open` cannot open a folder).
    #[test]
    fn touch_renews_a_folders_time() {
        let dir = tempfile::tempdir().unwrap();
        let old = SystemTime::now() - Duration::from_secs(3 * 24 * 3600);
        paddock_testkit::file_time::set_folder_time(dir.path(), old);
        touch(dir.path());
        let renewed = std::fs::metadata(dir.path()).unwrap().modified().unwrap();
        assert!(
            renewed > old + Duration::from_secs(24 * 3600),
            "the folder keeps its old time: {renewed:?}"
        );
    }

    fn touch_all(dir: &Path, names: &[&String]) {
        for n in names {
            std::fs::write(dir.join(n), "").unwrap();
        }
    }

    /// A hold of this namespace whose run is gone is swept at once, whatever its age; a hold of a run that is there (this test's own
    /// process) stays; names that cannot be read as a hold stay and are counted (ER-33).
    #[test]
    fn the_sweep_removes_a_hold_of_a_dead_run_keeps_a_live_one_and_counts_what_it_cannot_verify() {
        let dir = tempfile::tempdir().unwrap();
        let ns = Some(OWN);
        let dead = hold_name("paddock-dev", dead_pid(), Duration::from_secs(60), ns);
        // Made after this process started, as a hold is.
        let live = hold_name("a-tool", std::process::id(), Duration::ZERO, ns);
        // The pid of this process, but a hold made before this process started: the pid was handed on, so that run is gone.
        let handed_on = hold_name("a-tool", std::process::id(), 40 * 365 * DAY, ns);
        let garbled = [
            "notes.txt",
            "x-1-zz",
            "paddock-dev-abc-1f",
            "-1-1f",
            "heavy-1",
            "paddock-dev-1-1f.xyz",
            exe("paddock-dev-x-y").as_str(),
        ]
        .map(String::from);
        touch_all(dir.path(), &[&dead, &live, &handed_on]);
        touch_all(dir.path(), &garbled.iter().collect::<Vec<_>>());
        let r = sweep_as_own(dir.path());
        assert_eq!(
            r,
            SweepReport {
                removed: 2,
                live: 1,
                foreign: 0,
                unverified: garbled.len(),
                why: None
            },
            "{r:?}"
        );
        assert!(!dir.path().join(&dead).try_exists().unwrap(), "the hold of a dead run goes");
        assert!(
            !dir.path().join(&handed_on).try_exists().unwrap(),
            "a pid that now names a later process is not the run that held"
        );
        assert!(
            dir.path().join(&live).try_exists().unwrap(),
            "the hold of a run that is there stays"
        );
        for n in &garbled {
            assert!(dir.path().join(n).try_exists().unwrap(), "{n} stays");
        }
    }

    /// A hold of another pid namespace, or an old name without one, says nothing about this process table: a dead pid there is kept
    /// while the hold is young and counted apart, and removed once it is over a week old (the old age rule).
    #[test]
    fn a_hold_of_another_namespace_or_without_one_goes_only_by_age_and_is_counted_apart() {
        let dir = tempfile::tempdir().unwrap();
        let other = format!("{OWN}f");
        let pid = dead_pid();
        let young = [
            hold_name("paddock-dev", pid, 6 * DAY, Some(&other)),
            hold_name("a-tool", pid, 6 * DAY, None),
        ];
        let old = [
            hold_name("paddock-dev", pid, 8 * DAY, Some(&other)),
            hold_name("a-tool", pid, 8 * DAY, None),
        ];
        touch_all(dir.path(), &young.iter().chain(old.iter()).collect::<Vec<_>>());
        let r = sweep_as_own(dir.path());
        assert_eq!(
            r,
            SweepReport {
                removed: 2,
                live: 0,
                foreign: 2,
                unverified: 0,
                why: None
            },
            "{r:?}"
        );
        for n in &young {
            assert!(dir.path().join(n).try_exists().unwrap(), "{n}: young, kept whatever its pid");
        }
        for n in &old {
            assert!(!dir.path().join(n).try_exists().unwrap(), "{n}: over a week old, removed");
        }
    }

    /// P10 (ADR 0136, E17): a hold of this namespace whose recorded start says gone while the pid is alive (a Linux clock step
    /// moves the start of a live process) is kept for a week and counted live, removed over a week; off Linux the recorded start stays
    /// the judge. Injected: the recorded look says gone, the plain look says running.
    #[test]
    fn a_recorded_start_that_says_gone_while_the_pid_runs_deletes_only_over_a_week_and_only_on_linux() {
        let gone = |_: u32, _: i64| paddock_proc::Presence::Gone;
        let running = |_: u32| paddock_proc::Presence::Running;
        let run = |age: Duration, linux: bool| {
            let dir = tempfile::tempdir().unwrap();
            let name = hold_name("paddock-dev", 4242, age, Some(OWN));
            std::fs::write(dir.path().join(&name), "").unwrap();
            let r = sweep_tree(dir.path(), OWN, &gone, &running, linux, SystemTime::now());
            (r, dir.path().join(&name).try_exists().unwrap())
        };
        let (r, kept) = run(6 * DAY, true);
        assert!(kept && r.removed == 0 && r.live == 1, "Linux, under a week: kept and live: {r:?}");
        let (r, kept) = run(8 * DAY, true);
        assert!(!kept && r.removed == 1, "Linux, over a week: removed: {r:?}");
        let (r, kept) = run(6 * DAY, false);
        assert!(!kept && r.removed == 1, "off Linux: the recorded start judges as before: {r:?}");
        // The pid really gone: removed at once on Linux too.
        let dir = tempfile::tempdir().unwrap();
        let name = hold_name("paddock-dev", 4242, DAY, Some(OWN));
        std::fs::write(dir.path().join(&name), "").unwrap();
        let r = sweep_tree(dir.path(), OWN, &gone, &|_| paddock_proc::Presence::Gone, true, SystemTime::now());
        assert!(r.removed == 1 && !dir.path().join(&name).try_exists().unwrap(), "{r:?}");
    }

    /// A process table that cannot be read says `Unknown`: the hold stays and is counted, never removed.
    #[test]
    fn a_hold_whose_run_cannot_be_checked_stays_and_is_counted() {
        let dir = tempfile::tempdir().unwrap();
        let name = hold_name("paddock-dev", dead_pid(), Duration::from_secs(60), Some(OWN));
        std::fs::write(dir.path().join(&name), "").unwrap();
        let r = sweep_tree(
            dir.path(),
            OWN,
            &|_, _| paddock_proc::Presence::Unknown,
            &|_| paddock_proc::Presence::Unknown,
            true,
            SystemTime::now(),
        );
        assert_eq!(
            r,
            SweepReport {
                removed: 0,
                live: 0,
                foreign: 0,
                unverified: 1,
                why: None
            }
        );
        assert!(dir.path().join(&name).try_exists().unwrap());
    }

    /// The first pid namespace has the same inode on every Linux kernel (`PROC_PID_INIT_INO`, 0xEFFFFFFC), so two hosts or VMs that
    /// share a tools folder have the same inode: only the boot id tells them apart. Same inode, other boot id, dead local pid: the
    /// hold is another machine's, so it is kept while young.
    #[test]
    fn the_same_pid_namespace_inode_on_another_boot_is_another_namespace_and_its_young_hold_stays() {
        const INIT_PID_NS: u64 = 0xEFFF_FFFC;
        let here = compose_namespace(Some("11111111-1111-1111-1111-111111111111"), Some(INIT_PID_NS));
        let there = compose_namespace(Some("22222222-2222-2222-2222-222222222222"), Some(INIT_PID_NS));
        assert_ne!(here, there, "the boot id is part of the namespace");
        assert_eq!(
            here,
            compose_namespace(Some("11111111111111111111111111111111"), Some(INIT_PID_NS)),
            "dashes do not matter"
        );
        // A part that cannot be read: not an id at all (age only), never a value that could equal another machine's.
        assert_eq!(compose_namespace(None, Some(INIT_PID_NS)), "0");
        assert_eq!(compose_namespace(Some("11111111-1111-1111-1111-111111111111"), None), "0");
        let dir = tempfile::tempdir().unwrap();
        let name = hold_name("paddock-dev", dead_pid(), 2 * DAY, Some(&there));
        std::fs::write(dir.path().join(&name), "").unwrap();
        let r = sweep_tree(
            dir.path(),
            &here,
            &|_, _| paddock_proc::Presence::Gone,
            &|_| paddock_proc::Presence::Gone,
            true,
            SystemTime::now(),
        );
        assert_eq!(
            r,
            SweepReport {
                removed: 0,
                live: 0,
                foreign: 1,
                unverified: 0,
                why: None
            }
        );
        assert!(
            dir.path().join(&name).try_exists().unwrap(),
            "another machine's young hold is kept though its pid is dead here"
        );
    }

    /// On Linux and macOS the boot id and pid namespace can be read, so this machine's id is a real one (not the `0` of "cannot say"),
    /// longer than a bare inode, and the same on every read.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn this_machines_namespace_is_read_with_its_boot_id() {
        let ns = own_namespace();
        assert!(ns.len() > 32 && ns.bytes().all(|b| b.is_ascii_hexdigit()), "{ns}");
        assert_eq!(ns, own_namespace());
    }

    /// Where no id can be read (always on Windows) this machine's id is `0`, and a hold named `0` carries the same unreadable id: it
    /// says nothing about this process table, so it is never judged by pid (the pid may be a live, unrelated process), only by age.
    #[test]
    fn an_unreadable_own_id_never_judges_a_hold_by_pid_even_when_the_hold_names_the_same_zero() {
        let dir = tempfile::tempdir().unwrap();
        let young = hold_name("paddock-dev", dead_pid(), 2 * DAY, Some("0"));
        let old = hold_name("a-tool", dead_pid(), 8 * DAY, Some("0"));
        touch_all(dir.path(), &[&young, &old]);
        // A presence that calls every pid gone: any judgement by pid would remove the young hold.
        let r = sweep_tree(
            dir.path(),
            "0",
            &|_, _| paddock_proc::Presence::Gone,
            &|_| paddock_proc::Presence::Gone,
            true,
            SystemTime::now(),
        );
        assert_eq!(
            r,
            SweepReport {
                removed: 1,
                live: 0,
                foreign: 1,
                unverified: 0,
                why: None
            }
        );
        assert!(
            dir.path().join(&young).try_exists().unwrap(),
            "a young hold stays: its pid was never checked"
        );
        assert!(!dir.path().join(&old).try_exists().unwrap(), "over a week old, it goes by age");
    }

    /// `hold` writes the namespace the sweep reads, so a run's own hold is judged by identity, never by age alone.
    #[test]
    fn a_hold_names_its_own_namespace() {
        let home = tempfile::tempdir().unwrap();
        let cached = fake_tool(home.path(), "a-tool-abc", "a-tool");
        let held = hold("a-tool", &cached, &env_for(home.path())).unwrap();
        let name = held.path().file_name().unwrap().to_string_lossy().into_owned();
        let (pid, _, ns) = parse_hold(&name).unwrap();
        let own = own_namespace();
        assert_eq!((pid, ns), (std::process::id(), Some(own.as_str())), "{name}");
    }

    #[test]
    fn a_missing_cached_binary_cannot_be_held_and_says_why() {
        let home = tempfile::tempdir().unwrap();
        let why = hold("a-tool", &home.path().join("bin/a-tool-x/a-tool"), &env_for(home.path()))
            .err()
            .unwrap();
        assert!(why.contains("cannot hold a-tool") && why.contains("Next:"), "{why}");
    }

    /// A program started from a hold (a detached run, user decision 323) is in the cache for [`hold_self`]: it holds itself again, in the
    /// same entry's folder, so the parent releasing its hold does not take the binary away (the first real detached run died with exit 127).
    #[test]
    fn a_program_started_from_a_hold_is_in_the_cache_and_names_its_entry() {
        let home = Path::new("home");
        let held = home.join("held").join("e1").join("paddock-dev-1-a.0");
        assert_eq!(entry_of(home, &held), Some("e1".into()));
        assert_eq!(entry_of(home, &home.join("bin").join("e2").join("paddock-dev")), Some("e2".into()));
        assert_eq!(entry_of(home, &home.join("elsewhere").join("e3").join("paddock-dev")), None);
    }

    #[test]
    fn the_hold_of_a_pid_is_found_by_its_name_and_a_missing_one_is_none() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("held").join("e1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("paddock-dev-77-abc.0"), b"x").unwrap();
        let env = env_for(home.path());
        assert_eq!(hold_of_pid(&env, 77), Ok(Some(dir.join("paddock-dev-77-abc.0"))));
        assert_eq!(
            hold_of_pid(&env, 7),
            Ok(None),
            "a pid that only starts with the same digits is another run"
        );
        assert_eq!(hold_of_pid(&env, 78), Ok(None));
    }

    /// A folder of holds that can't be read (a file in its place, for root too) is neither an empty one nor one without the hold.
    #[test]
    fn a_folder_of_holds_that_cannot_be_read_is_said() {
        let home = tempfile::tempdir().unwrap();
        let held = home.path().join("held");
        let env = env_for(home.path());
        let empty = sweep_as_own(&held);
        assert_eq!(
            (hold_of_pid(&env, 7), empty),
            (Ok(None), SweepReport::default()),
            "nobody has held anything yet"
        );
        std::fs::write(&held, "x").unwrap();
        assert!(std::fs::read_dir(&held).is_err(), "the look fails here");
        assert!(hold_of_pid(&env, 7).unwrap_err().contains("cannot be listed"));
        let r = sweep_as_own(&held);
        assert!(
            r.unverified == 1 && r.why.is_some_and(|w| w.contains("held")),
            "it reads as if nothing were there"
        );
    }

    /// A hold of a run that is gone and can't be removed stays, and the report has the reason.
    #[cfg(unix)]
    #[test]
    fn a_hold_that_cannot_be_removed_is_said_with_the_reason() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let dir = tempfile::tempdir().unwrap();
        let name = hold_name("paddock-dev", dead_pid(), Duration::from_secs(60), Some(OWN));
        touch_all(dir.path(), &[&name]);
        let shut = paddock_testkit::shut_folder(dir.path(), 0o500);
        let r = sweep_as_own(dir.path());
        drop(shut);
        assert!(
            (r.removed, r.unverified) == (0, 1) && r.why.is_some_and(|w| w.contains(&name)),
            "the reason is lost"
        );
        assert!(dir.path().join(&name).try_exists().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_program_outside_the_cache_holds_nothing_and_names_its_own_path() {
        // The test binary runs from cargo's target folder, never from a cache: no hold.
        let home = tempfile::tempdir().unwrap();
        assert_eq!(hold_self(&env_for(home.path())), None);
        assert!(!home.path().join("held").try_exists().unwrap());
    }

    /// A paddock-dev outside the cache (`target/debug/paddock-dev`, a hook's copy, a cache entry) is started by its own path.
    #[test]
    fn a_paddock_dev_binary_is_started_again_by_its_own_path() {
        for exe in [
            "/w/target/debug/paddock-dev",
            "/w/.git/paddock-hooks/paddock-dev",
            "/h/.paddock-dev/bin/x/paddock-dev-host",
        ] {
            assert_eq!(self_exe_of(Path::new(exe)).unwrap(), PathBuf::from(exe), "{exe}");
        }
    }

    /// Every source file names this program through [`self_exe`], so no other place can start a test program as paddock-dev (the
    /// class of train 14's nested test runs). The files below read `current_exe()` for another reason, each named.
    #[test]
    fn no_source_file_reads_its_own_path_except_through_self_exe() {
        const OTHER_USES: &[(&str, &str)] = &[
            (
                "tool_cache.rs",
                "self_exe itself, and hold_self, which links the binary it runs from",
            ),
            ("cli.rs", "`--print-binary` prints the path, it starts nothing"),
            ("hook/install.rs", "copies the binary into the hook folder, it starts nothing"),
            (
                "test_sleeper.rs",
                "a test helper that starts its own test harness on purpose, with `--exact` and one test name",
            ),
            (
                "pre_push/exec.rs",
                "`harness_as_gate` compares a gate's program with the test binary to refuse it, it starts nothing",
            ),
            ("check/c120.rs", "C120's own samples and messages, text only"),
        ];
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let found = files_reading_own_path(&src);
        assert!(found.len() >= OTHER_USES.len(), "the scan found {found:?}: wrong folder?");
        let mut allowed: Vec<PathBuf> = OTHER_USES.iter().map(|(f, _)| PathBuf::from(f)).collect();
        allowed.sort();
        assert_eq!(
            found, allowed,
            "name this program with crate::tool_cache::self_exe() (a test program is never started as paddock-dev); a new other use \
             is added to OTHER_USES with its reason, and one that is gone is removed"
        );
    }

    /// The `.rs` files under `src` that read their own path (`current_exe()`), as paths relative to `src`, sorted.
    fn files_reading_own_path(src: &Path) -> Vec<PathBuf> {
        fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if paddock_testkit::path::is_dir(&p) {
                    rust_files(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let mut files = Vec::new();
        rust_files(src, &mut files);
        let needle = ["current", "_exe()"].concat();
        let mut found: Vec<PathBuf> = files
            .iter()
            .filter(|f| std::fs::read_to_string(f).unwrap().contains(&needle))
            .map(|f| f.strip_prefix(src).unwrap().to_path_buf())
            .collect();
        found.sort();
        found
    }

    /// Positive control of the scan: a sample tree with one use in a nested file and one file without.
    #[test]
    fn the_scan_finds_a_file_that_reads_its_own_path() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("a")).unwrap();
        std::fs::write(
            d.path().join("a/b.rs"),
            ["let me = std::env::current", "_exe().unwrap();\n"].concat(),
        )
        .unwrap();
        std::fs::write(d.path().join("c.rs"), "fn main() {}\n").unwrap();
        std::fs::write(d.path().join("d.txt"), ["current", "_exe()"].concat()).unwrap();
        assert_eq!(files_reading_own_path(d.path()), [Path::new("a").join("b.rs")]);
    }

    /// A test program is never "this program" to start again: started with `gates check` (the push gate's C100 row), the test
    /// harness takes the words as test-name filters and runs every matching test again, at full parallelism, inside the test that
    /// started it (train 14, 2026-11-18: `known_commit::a_delete_only_push...` 0.4 s on main, 14 to 17 s on the Mac and 56 s to a
    /// timeout on the Windows runner, runs 8245 and 8248, slowing every test beside it).
    #[test]
    fn a_test_program_is_never_started_again_as_this_program() {
        let e = self_exe().expect_err("this unit-test process is the test harness, not paddock-dev");
        assert!(e.to_string().contains("test program"), "{e}");
        // Both of cargo's test layouts.
        for exe in [
            // conformance: layout-guess — a sample of cargo's old test layout for the guard's own test, not a computed layout
            "/w/target/debug/deps/paddock_dev-0123456789abcdef",
            "/w/target/debug/build/paddock-dev/0123456789abcdef/out/paddock_dev-0123456789abcdef",
            "/w/target/debug/build/paddock-dev-0123/out/it-0123",
        ] {
            let e = self_exe_of(Path::new(exe)).expect_err(exe);
            assert!(e.to_string().contains(exe) && e.to_string().contains("next step"), "{e}");
        }
    }
}

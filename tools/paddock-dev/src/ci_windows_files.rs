//! `dev ci windows-files <folder>...`: Microsoft's SDK and C library, for the jobs that check our Windows code on CI's Linux machine
//! (roadmap 2062, the amendment of 2027-01-01 to ADR 0021).
//!
//! They lie in one folder of the machine, [`SHARED`]`/<versions>/xwin`, and each given folder gets a link `xwin` to them: two starts of
//! `cargo xwin` in one folder clash over their links. The first job that needs a version fetches it from Microsoft.
//!
//!  - lock: one job at a time makes a version, in a folder beside its place, and renames it there when it is whole. A job that was stopped
//!    leaves only that other folder, and the next maker removes it. Who finds the version whole waits for nobody;
//!  - limit: about 631 MB a version. Who makes a version deletes those that nobody took for [`UNUSED`]. Taking one renews the time of its `DONE`,
//!    and both happen under one short lock, so a job never takes what is just being deleted. No job lasts that long, so none loses its files;
//!  - no shared folder: the job fetches its own files and says so. Without files it is red.
//!
//! **The files never go into an image, an artifact, a store or a log:** others can fetch those, and Microsoft's licence doesn't allow it. And no
//! program that we ship is built with them, because every Linux job may write to this folder.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::ci_tool::{NETWORK_ENV, ToolCall};
use crate::kept_names::{For, Kept};
use crate::safe_remove;
use paddock_ci_config::settings::PADDOCK_SCCACHE_MOUNT;
use paddock_cli::note;
use paddock_env::{There, there};
use paddock_proc::waiting_lock::{LockWait, NamedLock};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// The folder below the machine's shared `/sccache`.
pub const SHARED: &str = "xwin";
/// What makes the files: the version in the CI image (`XWIN_VERSION` of ci-image/Dockerfile; a test compares them).
pub const CARGO_XWIN: &str = "0.23.1";
/// Microsoft's SDK.
pub const SDK: &str = "10.0.26100";
/// Microsoft's C library.
pub const CRT: &str = "14.44.17.14";
/// The one architecture we build for.
pub const ARCH: &str = "x86_64";
/// A version that nobody took for this long is deleted by the next maker.
pub const UNUSED: Duration = Duration::from_secs(7 * 24 * 3600);

/// A folder in the making: this, then the version.
const MAKING: &str = ".new-";
const AGAIN: &str = "Next step: fetch it again: rerun the job";

/// `dev ci windows-files`.
#[derive(clap::Args)]
pub struct FilesArgs {
    /// The folders that get a link to the files: one for each `cargo xwin` that runs at the same time (its `XWIN_CACHE_DIR`).
    #[arg(required = true, value_name = "FOLDER")]
    folders: Vec<PathBuf>,
}

/// The name of the version's folder.
pub fn version() -> String {
    format!("{CARGO_XWIN}-{SDK}-{CRT}-{ARCH}")
}

/// What every start of `cargo xwin` needs: without them it also wants the files for ARM, and would fetch them through the link into the shared folder.
fn settings() -> [(&'static str, &'static str); 3] {
    [("XWIN_ARCH", ARCH), ("XWIN_SDK_VERSION", SDK), ("XWIN_CRT_VERSION", CRT)]
}

/// Why there are no files yet.
#[derive(Debug, PartialEq, Eq)]
enum Lacks {
    /// The shared folder can't be used; the job can still fetch its own.
    Place(String),
    /// Microsoft's server gave nothing whole.
    Files(String),
}

/// Fetches the files into a folder, which then holds `xwin`.
type Fetch<'a> = &'a dyn Fn(&Path) -> Result<(), String>;

/// The shared folder below the machine's `mount`.
fn shared(mount: &Path, _asked: For) -> PathBuf {
    mount.join(SHARED)
}

/// Whether `dir` holds the whole files: `cargo xwin` writes `DONE` last, and its first line names the architectures.
fn whole(dir: &Path) -> Result<bool, String> {
    let (xwin, done) = (dir.join("xwin"), done_of(dir));
    let text = match there(fs::read_to_string(&done)) {
        There::Yes(text) => text,
        There::No => return Ok(false),
        There::NotKnown(e) => return Err(format!("{} can't be read: {e}", done.display())),
    };
    let named = text.lines().next().is_some_and(|l| l.split_whitespace().any(|a| a == ARCH));
    for part in ["crt", "sdk"] {
        let part = xwin.join(part);
        match there(part.metadata()) {
            There::Yes(m) if m.is_dir() => {}
            There::Yes(_) | There::No => return Ok(false),
            There::NotKnown(e) => return Err(format!("whether {} is there is not known: {e}", part.display())),
        }
    }
    Ok(named)
}

fn done_of(dir: &Path) -> PathBuf {
    dir.join("xwin").join("DONE")
}

/// The shared folder of one job's call.
struct Store<'a> {
    root: PathBuf,
    /// Who asks, for the others that wait.
    owner: &'a str,
    say: &'a dyn Fn(String),
}

impl Store<'_> {
    fn lock(&self, name: &str) -> Result<NamedLock, Lacks> {
        LockWait::new(&self.root.join(name), self.owner)
            .take(&mut |line| (self.say)(format!("windows-files: {line}")))
            .map_err(|e| Lacks::Place(e.to_string()))
    }

    /// Takes the version when it is whole, and renews its time.
    fn take(&self, version: &Path) -> Result<bool, Lacks> {
        let _short = self.lock(".lock")?;
        if !whole(version).map_err(Lacks::Place)? {
            return Ok(false);
        }
        paddock_env::file_time::set_modified(&done_of(version), SystemTime::now())
            .map_err(|e| Lacks::Place(format!("{} can't be marked as used: {e}", version.display())))?;
        Ok(true)
    }

    /// The folder of the files, fetched when nobody did it before.
    fn get(&self, fetch: Fetch<'_>) -> Result<PathBuf, Lacks> {
        let place = |what: &str, e: std::io::Error| Lacks::Place(format!("{} {what}: {e}", self.root.display()));
        fs::create_dir_all(&self.root).map_err(|e| place("can't be made", e))?;
        let name = version();
        let version = self.root.join(&name);
        if self.take(&version)? {
            return Ok(version);
        }
        let _maker = self.lock(&format!(".lock-{name}"))?;
        // Another job may have made it while this one waited.
        if self.take(&version)? {
            return Ok(version);
        }
        // The lock is held, so nobody works in them: what a stopped maker left, and a version that is not whole.
        let new = self.root.join(format!("{MAKING}{name}"));
        for rest in [&new, &version] {
            self.remove(rest).map_err(Lacks::Place)?;
        }
        fs::create_dir(&new).map_err(|e| place("can't be written", e))?;
        let fetched = fetch(&new).and_then(|()| match whole(&new)? {
            true => Ok(()),
            false => Err("cargo xwin ended well, but its files are not whole".into()),
        });
        if let Err(why) = fetched {
            if let Err(stays) = self.remove(&new) {
                (self.say)(format!("::warning::windows-files: {stays}"));
            }
            return Err(Lacks::Files(why));
        }
        let _short = self.lock(".lock")?;
        // conformance: write-atomic — a whole folder is published by renaming it into place, not a file written in one piece
        fs::rename(&new, &version).map_err(|e| place("can't take the new files", e))?;
        self.delete_unused(&name);
        Ok(version)
    }

    fn remove(&self, folder: &Path) -> Result<(), String> {
        let home = crate::process_env::var("HOME").map(PathBuf::from);
        safe_remove::remove_in_mount(&self.root, folder, home.as_deref())
            .map(drop)
            .map_err(|why| format!("{} stays: {why}. Next step: delete it by hand", folder.display()))
    }

    /// Deletes what nobody took for [`UNUSED`], except `keep`. What can't be read stays and is named. The short lock is held.
    fn delete_unused(&self, keep: &str) {
        let now = SystemTime::now();
        let stays = |what: &Path, why: String| (self.say)(format!("::warning::windows-files: {} stays: {why}", what.display()));
        let all = match fs::read_dir(&self.root) {
            Ok(all) => all,
            Err(e) => return stays(&self.root, format!("it can't be listed: {e}")),
        };
        for entry in all {
            let path = match entry {
                Ok(entry) => entry.path(),
                Err(e) => {
                    stays(&self.root, format!("something in it can't be read: {e}"));
                    continue;
                }
            };
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            // A version tells by its `DONE` when it was last taken; what a stopped maker or a stopped delete left, by itself.
            let dated = if name.starts_with(MAKING) || name.ends_with(safe_remove::GOING) {
                path.clone()
            } else if name.ends_with(&format!("-{ARCH}")) && !name.starts_with('.') && name != keep {
                done_of(&path)
            } else {
                continue;
            };
            match dated.metadata().and_then(|m| m.modified()) {
                Ok(last) if now.duration_since(last).is_ok_and(|unused| unused >= UNUSED) => match self.remove(&path) {
                    Ok(()) => (self.say)(format!("windows-files: deleted {name}, because nobody took it for 7 days")),
                    Err(why) => (self.say)(format!("::warning::windows-files: {why}")),
                },
                Ok(_) => (self.say)(format!("windows-files: {name} stays, because it was used in the last 7 days")),
                Err(e) => stays(&path, format!("when it was last used is not known: {e}")),
            }
        }
    }
}

/// The files for a job: the shared ones, else its own in `own`.
fn files(mount: &Path, own: &Path, owner: &str, fetch: Fetch<'_>, say: &dyn Fn(String)) -> Result<PathBuf, String> {
    let not_shared = match there(mount.metadata()) {
        There::Yes(m) if m.is_dir() => {
            let store = Store {
                root: shared(mount, For::Kept(Kept::WindowsFiles)),
                owner,
                say,
            };
            match store.get(fetch) {
                Ok(version) => return Ok(version),
                Err(Lacks::Files(why)) => return Err(why),
                Err(Lacks::Place(why)) => why,
            }
        }
        There::Yes(_) | There::No => format!("{} isn't there", mount.display()),
        There::NotKnown(e) => format!("whether {} is there is not known: {e}", mount.display()),
    };
    say(format!(
        "::notice::windows-files: the shared folder can't be used, so this job fetches files of its own (about a minute). {not_shared}"
    ));
    if !whole(own)? {
        fs::create_dir_all(own).map_err(|e| format!("{} can't be made: {e}", own.display()))?;
        fetch(own)?;
        if !whole(own)? {
            return Err("cargo xwin ended well, but its files are not whole".into());
        }
    }
    Ok(own.to_path_buf())
}

/// Starts `cargo xwin`, which tries again by itself: 6 tries, with pauses of 1, 2, 4, 8 and 16 seconds.
fn fetch(program: &str, env: &HashMap<String, String>, into: &Path, log: &mut dyn Write) -> Result<(), String> {
    let mut call = ToolCall::new(program)
        .args(["xwin", "cache", "xwin"])
        .pass(NETWORK_ENV.iter().copied())
        .env("XWIN_CACHE_DIR", into.to_string_lossy())
        .env("XWIN_HTTP_RETRIES", "5");
    for (name, value) in settings() {
        call = call.env(name, value);
    }
    let ran = call.run(env, log)?;
    if ran.success {
        return Ok(());
    }
    let last: Vec<&str> = ran.stderr.lines().rev().take(5).collect();
    Err(format!(
        "cargo xwin fetched nothing whole ({}): {}",
        ran.how,
        last.into_iter().rev().collect::<Vec<_>>().join(" | ")
    ))
}

/// Gives `folder` a link `xwin` to the files.
fn link(files: &Path, folder: &Path) -> Result<(), String> {
    let (to, at) = (files.join("xwin"), folder.join("xwin"));
    fs::create_dir_all(folder).map_err(|e| format!("{} can't be made: {e}", folder.display()))?;
    match there(fs::read_link(&at)) {
        There::Yes(now) if now == to => return Ok(()),
        There::No => {}
        There::Yes(_) | There::NotKnown(_) => {
            return Err(format!("{} is something else already. Next step: name a new folder", at.display()));
        }
    }
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&to, &at);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(&to, &at);
    made.map_err(|e| format!("{} can't be made: {e}", at.display()))
}

/// The command with its surroundings given (tests).
fn run_with(folders: &[PathBuf], program: &str, env: &HashMap<String, String>, err: &mut dyn Write) -> Result<(), String> {
    let get = |name: &str| env.get(name).filter(|v| !v.is_empty());
    // Before anything is fetched: a later step that doesn't know the architecture would fetch more through the link.
    let later = get("GITHUB_ENV")
        .ok_or("GITHUB_ENV isn't set, so the later steps can't be told which files to use. Next step: run it in a CI job")?;
    let first = folders.first().ok_or("no folder is given")?;
    let own = first.with_file_name("xwin-files");
    let mount = get(PADDOCK_SCCACHE_MOUNT.name).map_or_else(|| PathBuf::from("/sccache"), PathBuf::from);
    let owner = format!(
        "`./dev ci windows-files` of run {}, job {}",
        get("GITHUB_RUN_ID").map_or("?", String::as_str),
        get("GITHUB_JOB").map_or("?", String::as_str)
    );
    let (started, fetched) = (Instant::now(), std::cell::Cell::new(false));
    let err = std::cell::RefCell::new(err);
    let fetch = |into: &Path| {
        fetched.set(true);
        fetch(program, env, into, &mut **err.borrow_mut())
    };
    let say = |line: String| note(&mut **err.borrow_mut(), &line);
    let files = files(&mount, &own, &owner, &fetch, &say).map_err(|why| format!("{why}. {AGAIN}"))?;
    for folder in folders {
        link(&files, folder)?;
    }
    for (name, value) in settings() {
        paddock_env::append_line(Path::new(later), format!("{name}={value}")).map_err(|e| format!("the later steps can't be told: {e}"))?;
    }
    say(format!(
        "windows-files: {} {} ({:.1} s), linked from {} folder(s)",
        if fetched.get() { "fetched into" } else { "taken from" },
        files.display(),
        started.elapsed().as_secs_f64(),
        folders.len()
    ));
    Ok(())
}

/// `dev ci windows-files`: 0 when every folder has its link, else 1.
pub fn run(a: &FilesArgs, err: &mut dyn Write) -> i32 {
    let done = if cfg!(target_os = "linux") {
        run_with(&a.folders, "cargo", &crate::process_env::vars().collect(), err)
    } else {
        Err("it is for CI's Linux machine only. Next step: here `cargo xwin` fetches its files by itself".into())
    };
    match done {
        Ok(()) => 0,
        Err(why) => {
            note(err, &format!("::error::windows-files: {why}"));
            1
        }
    }
}

#[cfg(test)]
mod tests;

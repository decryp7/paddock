//! RustSec's list of known holes, fetched once for a whole audit (roadmap 1815).
//!
//! cargo-deny fetches the list itself at every start, from GitHub, with one try. Nine lockfiles were nine fetches, and one failed connection
//! turned a landing red (runs 12482 and 8654). [`fetch`] makes one copy, with up to three tries, and every `cargo deny` of the audit reads
//! that copy: git rewrites the address for this child alone ([`List::child_env`]). The address comes from the repository variable
//! `PADDOCK_ADVISORY_DB_URL`; without it the copy is made from [`SOURCE`], and each run says which address it read.
//!
//! No list is NOT MEASURED for every Cargo.lock, never an older copy and never a second address behind the reader's back (ER-33).

use super::{Ran, Unmeasured};
use jiff::{SignedDuration, Timestamp};
use paddock_ci_config::settings::{PADDOCK_ADVISORY_DB_URL, Settings};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The address cargo-deny asks when a deny.toml names none (`db-urls`; ours may name none: a test in `tests/it/deny_flags.rs` refuses it).
pub const SOURCE: &str = "https://github.com/RustSec/advisory-db";

/// The branch cargo-deny reads.
const BRANCH: &str = "main";

/// The pauses between the tries; one try more than pauses.
pub const PAUSES: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(10)];

/// A list whose newest entry is older is not used. In the year before 28 December 2026 the list had 1,080 commits and its longest pause was 6.2 days, so
/// eight days without one mean that the mirror stands still.
pub const OLDEST: SignedDuration = SignedDuration::from_hours(8 * 24);

/// How far the date of the newest entry may lie ahead of this machine's clock.
const AHEAD: SignedDuration = SignedDuration::from_hours(24);

/// Starts one git and says what it answered, or why it did not start; the real one, or a test's that counts and fails.
pub type Git<'a> = dyn Fn(&[&str]) -> Result<Ran, String> + 'a;

/// The one copy of the list. Its folder goes when this value goes.
pub struct List {
    pub(super) copy: PathBuf,
    pub(super) address: String,
    pub(super) entries: usize,
    /// When its newest commit was made: the list is at least that new.
    pub(super) newest: Timestamp,
    pub(super) tries: usize,
    pub(super) _folder: tempfile::TempDir,
}

impl List {
    /// What makes the git that `cargo deny` starts read this copy: `url.<copy>.insteadOf`, after the `taken` settings that the caller's own
    /// environment holds already ([`settings_taken`]).
    pub fn child_env(&self, taken: usize) -> Result<Vec<(String, String)>, String> {
        let copy = self
            .copy
            .to_str()
            .ok_or_else(|| {
                format!(
                    "the path {} is not UTF-8, so git's configuration can't name it",
                    self.copy.display()
                )
            })?
            .replace('\\', "/");
        Ok(crate::git_env::config_env(
            taken,
            [(format!("url.{copy}.insteadOf"), SOURCE.to_string())],
        ))
    }

    /// The line a run prints about its list.
    pub fn line(&self) -> String {
        format!(
            "audit: advisory list with {} entries from {} (newest of {}, try {})",
            self.entries, self.address, self.newest, self.tries
        )
    }

    /// Refuses a list that is older than [`OLDEST`] at `now`, and one whose date lies more than a day ahead: then the date or this machine's clock is wrong,
    /// and the age is not known.
    fn fresh(self, now: Timestamp) -> Result<Self, String> {
        let age = now.duration_since(self.newest);
        if age < -AHEAD {
            return Err(format!(
                "the newest commit of the advisory list from {} is dated {}, more than a day after this machine's time {now}, so its age is not known",
                self.address, self.newest
            ));
        }
        if age <= OLDEST {
            return Ok(self);
        }
        Err(format!(
            "the advisory list from {} is {} days old (newest commit {}), more than {}. If it is a mirror, look whether it still updates; {SOURCE} is the original",
            self.address,
            age.as_hours() / 24,
            self.newest,
            OLDEST.as_hours() / 24
        ))
    }
}

/// The address of the list: the repository variable, else [`SOURCE`].
pub fn address(settings: &Settings<'_>) -> Result<String, String> {
    let Some(address) = settings.get(PADDOCK_ADVISORY_DB_URL) else {
        return Ok(SOURCE.to_string());
    };
    let name = PADDOCK_ADVISORY_DB_URL.name;
    let Some((scheme, rest)) = address.split_once("://").filter(|(s, _)| ["https", "http", "file"].contains(s)) else {
        return Err(format!("{name} is no address that starts with https://, http:// or file://"));
    };
    // A second line in the value would stand in the log as a line of its own, which the runner may read as a command.
    if address.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(format!("{name} holds a space or a control character; name one address"));
    }
    // The address is printed in every run. Its value is not repeated here: what stands before the `@` may be a password.
    if scheme != "file" && rest.split('/').next().is_some_and(|host| host.contains('@')) {
        return Err(format!(
            "{name} holds a user or a password; name a list that can be read without one"
        ));
    }
    Ok(address)
}

/// How many settings the environment gives git already (`GIT_CONFIG_COUNT`), so that ours come after them.
pub fn settings_taken(count: Option<OsString>) -> Result<usize, String> {
    let Some(count) = count.filter(|c| !c.is_empty()) else {
        return Ok(0);
    };
    let number = count.to_str().and_then(|n| n.parse().ok());
    number.ok_or_else(|| format!("GIT_CONFIG_COUNT is {count:?}, which is no number, so git's settings can't be extended"))
}

/// Copies the list from `address` into a folder of its own below `under`. A list that is too old at `now` is refused.
pub fn fetch(git: &Git<'_>, under: &Path, address: &str, now: Timestamp, pause: &dyn Fn(Duration)) -> Result<List, Unmeasured> {
    let made = std::fs::create_dir_all(under).and_then(|()| tempfile::Builder::new().prefix("advisory-list-").tempdir_in(under));
    let folder = made.map_err(|e| format!("no folder for the advisory list can be made in {}: {e}", under.display()))?;
    let mut failed = String::new();
    for tries in 1..=PAUSES.len() + 1 {
        // A folder for each try: a clone that was cut short may leave a part behind.
        let copy = folder.path().join(format!("{tries}.git"));
        let to = copy
            .to_str()
            .ok_or_else(|| format!("the path {} is not UTF-8, so git can't be given it", copy.display()))?;
        let ran = git(&["clone", "--quiet", "--bare", "--depth", "1", "--branch", BRANCH, "--", address, to])?;
        if ran.code == Some(0) {
            let entries = entries(git, to)?;
            if entries == 0 {
                return Err(format!("the advisory list from {address} holds no entry (crates/*/*.md)").into());
            }
            let newest = newest(git, to)?;
            return List {
                copy,
                address: address.to_string(),
                entries,
                newest,
                tries,
                _folder: folder,
            }
            .fresh(now)
            .map_err(Unmeasured::from);
        }
        failed = super::parse::last_lines(&ran.stderr);
        if let Some(d) = PAUSES.get(tries - 1) {
            pause(*d);
        }
    }
    // git ends with 128 for a server that is away, and for a wrong address and a missing branch too: such a mistake costs a landing one rerun, then it is red.
    Err(Unmeasured::not_reached(format!(
        "the advisory list could not be fetched from {address} in {} tries; git said: {failed}",
        PAUSES.len() + 1
    )))
}

/// When the newest commit of the copy was made.
fn newest(git: &Git<'_>, copy: &str) -> Result<Timestamp, String> {
    let ran = git(&["--git-dir", copy, "show", "-s", "--format=%cI", "HEAD"])?;
    let date = ran.stdout.trim();
    date.parse()
        .map_err(|e| format!("the date of the fetched advisory list can't be read ({date:?}: {e})"))
}

/// The entries of the copy: the files cargo-deny reads.
fn entries(git: &Git<'_>, copy: &str) -> Result<usize, String> {
    let ran = git(&["--git-dir", copy, "ls-tree", "-r", "-z", "--name-only", "HEAD", "crates/"])?;
    if ran.code != Some(0) {
        return Err(format!(
            "the fetched advisory list can't be read; git said: {}",
            super::parse::last_lines(&ran.stderr)
        ));
    }
    Ok(ran.stdout.split('\0').filter(|f| f.ends_with(".md")).count())
}

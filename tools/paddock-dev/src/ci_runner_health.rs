//! `dev ci runner-health --once`: the probe of the runner health alert (user decision 412). It runs off the runners, as a LaunchAgent on
//! the developer's Mac (`templates/launchd/net.decryptology.paddock.runner-health.plist.template`, docs/dev-setup.md "Runner health
//! alert"), every 5 minutes: it reads each runner's status from the Gitea API and sends a macOS notification when a runner has been
//! offline for more than `--offline-minutes` (10). A runner that is gone is not looking at itself, so nothing on a runner can raise this.
//!
//! The decision is pure ([`step`]: the saved state, what the API said and the time in, the new state and the notices out); the API is
//! the [`Http`] port, the notice the [`Notifier`] port and the state file a plain file written through a rename, so each is driven by a
//! fake in a test (ER-14). The token is read from `PADDOCK_RUNNER_HEALTH_TOKEN` (its own, never the agents' `GITEA_TOKEN`: [`health_token`]) and travels in a header; no message, state file or notice holds it.
//! One notice per offline episode and one when the runner is back. When the API itself cannot be read for that long, the probe says so
//! the same way (the pseudo runner [`API`]): a probe that cannot look must not read as "all well" (ER-33).

pub mod storage;

use crate::http::Http;
use clap::Args;
use paddock_cli::{CliError, Exit, Report};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The name the probe uses for "the Gitea API cannot be read", tracked like a runner.
pub const API: &str = "(Gitea API)";

/// Most pages of the runner list read (50 a page): a bound, never a reason to stop silently (a longer list is reported).
const MAX_PAGES: usize = 10;

/// Runners a page asks for.
const PAGE: usize = 50;

/// Arguments of `ci runner-health`.
#[derive(Args)]
pub struct RunnerHealthArgs {
    /// Probe once and exit (the LaunchAgent's `StartInterval` is the schedule). Required: there is no other mode.
    #[arg(long, required = true)]
    once: bool,
    /// The Gitea server.
    #[arg(long, default_value = crate::ci_runs::SERVER)]
    server: String,
    /// Notify when a runner has been offline for more than this many minutes.
    #[arg(long, default_value_t = 10)]
    offline_minutes: u64,
    /// The state file (default: `~/Library/Application Support/paddock-runner-health/state.json`).
    #[arg(long)]
    state: Option<PathBuf>,
    /// The repository whose artifacts the storage watch reads.
    #[arg(long, default_value = crate::ci_server::REPO)]
    repo: String,
    /// Notify when one CI storage reading takes longer than this many seconds (a hang detector: docs/benchmarks.md, "CI storage watch").
    #[arg(long, default_value_t = storage::DEFAULT_LIMIT_SECS)]
    storage_limit_secs: u64,
}

/// What the API says of one runner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    /// The runner's name.
    pub name: String,
    /// Whether the server calls it offline (`idle`, `active` and `online` are not).
    pub offline: bool,
}

/// What the probe remembers between two runs: when each runner that is offline was first seen so, and whether it was announced.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct State {
    /// Runner name to its episode.
    pub offline: BTreeMap<String, Episode>,
    /// Whether the dev disk was lost at the last probe (the loss was announced; one notice when it is back).
    pub disk_lost: bool,
    /// Whether the CI storage was slow or failing at the last probe (announced; one notice when it is well again).
    pub storage_bad: bool,
}

/// One runner's offline episode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Episode {
    /// Seconds since the epoch when it was first seen offline.
    pub since: u64,
    /// Whether the notice for this episode was sent.
    pub announced: bool,
}

impl State {
    /// The file's JSON: `{"offline": {"<runner>": {"since": <secs>, "announced": <bool>}}}`.
    fn to_json(&self) -> Value {
        let map: serde_json::Map<String, Value> = self
            .offline
            .iter()
            .map(|(n, e)| (n.clone(), serde_json::json!({ "since": e.since, "announced": e.announced })))
            .collect();
        serde_json::json!({ "offline": map, "disk_lost": self.disk_lost, "storage_bad": self.storage_bad })
    }

    /// Parses the file's JSON; an episode without a `since` makes the whole file unreadable (never a guessed time).
    fn from_json(v: &Value) -> Result<State, String> {
        let mut offline = BTreeMap::new();
        for (name, e) in v["offline"].as_object().ok_or("no `offline` object")? {
            let since = e["since"].as_u64().ok_or_else(|| format!("runner {name} has no `since`"))?;
            offline.insert(
                name.clone(),
                Episode {
                    since,
                    announced: e["announced"].as_bool().unwrap_or(false),
                },
            );
        }
        Ok(State {
            offline,
            disk_lost: v["disk_lost"].as_bool().unwrap_or(false),
            storage_bad: v["storage_bad"].as_bool().unwrap_or(false),
        })
    }
}

/// A notice the probe sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// Offline for `minutes` (whole minutes, at least the threshold).
    Offline {
        /// The runner (or [`API`]).
        name: String,
        /// How long.
        minutes: u64,
    },
    /// The dev disk cannot be read or written from the login session (macOS Privacy & Security dropped the grant).
    DiskLost {
        /// The folder probed.
        dir: String,
        /// What the operating system said.
        cause: String,
    },
    /// The dev disk is readable and writable again, after a notified loss.
    DiskBack {
        /// The folder probed.
        dir: String,
    },
    /// A run failed only on `infra: server` faults and `ci rule54` is rerunning it as a whole (user decision 438): the same channel as the
    /// other watches, sent by the reader that found it.
    InfraServer {
        /// The run.
        run: u64,
        /// The failed jobs' names.
        jobs: Vec<String>,
    },
    /// The CI storage (artifact reads, the CI cache store) is slow or failing: what the readings said.
    StorageBad {
        /// The readings that were over the limit or failed, in words.
        detail: String,
    },
    /// The CI storage reads and writes well again, after a notified episode.
    StorageBack,
    /// Back, after a notified episode.
    Back {
        /// The runner (or [`API`]).
        name: String,
    },
}

impl Notice {
    /// The notification's title and text (macOS shows both).
    pub fn text(&self) -> (String, String) {
        match self {
            Notice::DiskLost { dir, cause } => (
                "Paddock: dev disk access lost".into(),
                format!("dev disk access lost: re-grant in Privacy & Security ({dir}: {cause})."),
            ),
            Notice::DiskBack { dir } => (
                "Paddock: dev disk access back".into(),
                format!("The dev disk is readable and writable again ({dir})."),
            ),
            Notice::InfraServer { run, jobs } => (
                "Paddock: CI server fault, run rerun".into(),
                format!(
                    "Run {run} failed only on infra faults ({}): rule 54 reruns its failed jobs once (the whole run for the plan's missing outputs). If it fails again, check Gitea and the NAS.",
                    jobs.join(", ")
                ),
            ),
            Notice::StorageBad { detail } => (
                "Paddock: CI storage slow or failing".into(),
                format!(
                    "{detail}. Artifact uploads may time out and outputs may be lost: check the NAS (a disk rebuild, load) before rerunning red CI runs."
                ),
            ),
            Notice::StorageBack => (
                "Paddock: CI storage well again".into(),
                "The artifact read and the CI cache store round trip are within their limits again.".into(),
            ),
            Notice::Offline { name, minutes } if name == API => (
                "Paddock: Gitea not readable".into(),
                format!(
                    "The runner health probe has not been able to read the Gitea API for {minutes} min: runners are not being watched."
                ),
            ),
            Notice::Offline { name, minutes } => (
                "Paddock: runner offline".into(),
                format!("Runner {name} has been offline for {minutes} min. Check the runner machine and its service."),
            ),
            Notice::Back { name } if name == API => (
                "Paddock: Gitea readable again".into(),
                "The runner health probe reads the Gitea API again.".into(),
            ),
            Notice::Back { name } => ("Paddock: runner back".into(), format!("Runner {name} is online again.")),
        }
    }
}

/// The pure decision: the new state and the notices to send. A runner seen online (or no longer listed) leaves the state; one seen
/// offline enters it at `now` and is announced once, when it has been so for more than `threshold_secs`.
pub fn step(state: &State, seen: &[Seen], now: u64, threshold_secs: u64) -> (State, Vec<Notice>) {
    let mut next = State::default();
    let mut notices = Vec::new();
    for s in seen.iter().filter(|s| s.offline) {
        let mut ep = state.offline.get(&s.name).cloned().unwrap_or(Episode {
            since: now,
            announced: false,
        });
        let age = now.saturating_sub(ep.since);
        if !ep.announced && age > threshold_secs {
            ep.announced = true;
            notices.push(Notice::Offline {
                name: s.name.clone(),
                minutes: age / 60,
            });
        }
        next.offline.insert(s.name.clone(), ep);
    }
    // A runner that was announced and is now online or unlisted is back (the API pseudo runner is online when it was read).
    for (name, ep) in &state.offline {
        if ep.announced && !next.offline.contains_key(name) {
            notices.push(Notice::Back { name: name.clone() });
        }
    }
    (next, notices)
}

/// The marker's file name, beside the state file: the LaunchAgent's shell touches it when it could not enter the checkout.
pub const DISK_MARKER: &str = "disk-lost";

/// The pseudo runner the dev disk is reported as in the findings.
pub const DISK: &str = "(dev disk)";

/// The file system the disk probe touches (a fake in a test): one small file written, read back and removed in `dir`, and the marker
/// the plist's shell writes when it could not start `./dev` at all (the disk was lost before this program could run).
pub trait DiskPort {
    /// Writes `body` to a probe file in `dir`, reads it back and compares, then removes it; an error is the operating system's words.
    fn probe(&mut self, dir: &Path, body: &str) -> Result<(), String>;
    /// Whether the shell's marker is there.
    fn marker_present(&mut self) -> bool;
    /// Removes the marker (a missing one is fine).
    fn clear_marker(&mut self);
}

/// The real file system.
pub struct RealDisk {
    /// The marker file the LaunchAgent's shell touches when the checkout was not reachable.
    pub marker: PathBuf,
}

impl DiskPort for RealDisk {
    fn probe(&mut self, dir: &Path, body: &str) -> Result<(), String> {
        let file = dir.join(".paddock-runner-health-probe");
        std::fs::write(&file, body).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
        let back = std::fs::read_to_string(&file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
        let _ = std::fs::remove_file(&file);
        if back == body {
            Ok(())
        } else {
            Err(format!("{} read back different bytes", file.display()))
        }
    }
    fn marker_present(&mut self) -> bool {
        self.marker.exists()
    }
    fn clear_marker(&mut self) {
        let _ = std::fs::remove_file(&self.marker);
    }
}

/// The pure decision of the disk watch: the new "lost" flag and the notice to send. One notice when it is lost, one when it is back;
/// `marker` (the shell could not start `./dev` and announced it itself) counts as lost, so its notice is followed by "back".
pub fn disk_step(was_lost: bool, marker: bool, probe: &Result<(), String>, dir: &str) -> (bool, Option<Notice>) {
    match (was_lost || marker, probe) {
        (false, Ok(())) => (false, None),
        (false, Err(cause)) => (
            true,
            Some(Notice::DiskLost {
                dir: dir.to_string(),
                cause: cause.clone(),
            }),
        ),
        (true, Ok(())) => (false, Some(Notice::DiskBack { dir: dir.to_string() })),
        (true, Err(_)) => (true, None),
    }
}

/// Reads the runners of `server` (`GET /api/v1/admin/actions/runners`: the repository endpoint lists only repository-scoped runners,
/// none of the instance's) (every page, at most [`MAX_PAGES`]). Foreign text is data: a runner without a name or
/// a status is an error, never a guess (ER-54, ER-33).
pub fn read_runners(http: &mut dyn Http, server: &str, token: &str) -> Result<Vec<Seen>, String> {
    let base = format!("{}/api/v1/admin/actions/runners", server.trim_end_matches('/'));
    let mut all = Vec::new();
    // per-item: one request per page of the runner list (50 runners a page, at most MAX_PAGES pages)
    for page in 1..=MAX_PAGES {
        let v = http
            .get_json(&format!("{base}?limit={PAGE}&page={page}"), token)
            .map_err(|e| format!("{e} (needs a Gitea with the runner API, 1.24 or later, and a token with the read:admin scope)"))?;
        let list = v["runners"].as_array().ok_or("the answer has no `runners` list")?;
        for r in list {
            let name = r["name"].as_str().filter(|n| !n.is_empty()).ok_or("a runner has no name")?;
            let status = r["status"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("runner {name} has no status"))?;
            all.push(Seen {
                name: name.to_string(),
                offline: status.eq_ignore_ascii_case("offline"),
            });
        }
        if all.is_empty() && list.is_empty() {
            return Err("the server lists no runners at all (the token needs the read:admin scope to see the instance's runners)".into());
        }
        let total = v["total_count"].as_u64().unwrap_or(0) as usize;
        if list.len() < PAGE || (total > 0 && all.len() >= total) {
            return Ok(all);
        }
    }
    Err(format!(
        "more than {} runners: the probe reads at most {MAX_PAGES} pages",
        MAX_PAGES * PAGE
    ))
}

/// Sends a notice to the person at the Mac.
pub trait Notifier {
    /// Shows `title` and `text`; an error is a text.
    fn notify(&mut self, title: &str, text: &str) -> Result<(), String>;
}

/// The macOS notification (`osascript`); the texts travel as arguments, never inside the script.
pub struct Osascript;

impl Notifier for Osascript {
    fn notify(&mut self, title: &str, text: &str) -> Result<(), String> {
        let mut cmd = paddock_proc::command("/usr/bin/osascript");
        cmd.args([
            "-e",
            "on run argv",
            "-e",
            "display notification (item 1 of argv) with title (item 2 of argv)",
            "-e",
            "end run",
            "--",
            text,
            title,
        ]);
        let out = paddock_proc::run_bounded(
            cmd,
            paddock_proc::Limits::new(std::time::Duration::from_secs(30)).max_output(1 << 16),
        )
        .map_err(|e| format!("osascript did not run: {e}"))?;
        if out.success() {
            Ok(())
        } else {
            Err(format!("osascript failed: {}", out.stderr_text().trim()))
        }
    }
}

/// The state file's default place.
pub fn default_state_path(home: &str) -> PathBuf {
    Path::new(home).join("Library/Application Support/paddock-runner-health/state.json")
}

/// Reads the state; a missing or corrupt file is the empty state (recoverable state), and says which.
pub fn load_state(path: &Path) -> (State, Option<String>) {
    match std::fs::read_to_string(path) {
        Ok(t) => match serde_json::from_str::<Value>(&t)
            .map_err(|e| e.to_string())
            .and_then(|v| State::from_json(&v))
        {
            Ok(s) => (s, None),
            Err(e) => (
                State::default(),
                Some(format!("the state file {} is unreadable ({e}); starting afresh", path.display())),
            ),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (State::default(), None),
        Err(e) => (
            State::default(),
            Some(format!("the state file {} cannot be read ({e}); starting afresh", path.display())),
        ),
    }
}

/// Writes the state atomically (its folder is made).
pub fn save_state(path: &Path, state: &State) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&state.to_json()).map_err(|e| e.to_string())?;
    paddock_env::write_atomic(path, text.as_bytes(), false).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// One probe: read, decide, notify, save. Returns the report lines and whether a runner (or the API) is offline past the threshold.
pub struct Probe<'a> {
    /// The Gitea API.
    pub http: &'a mut dyn Http,
    /// The notification channel.
    pub notifier: &'a mut dyn Notifier,
    /// The server.
    pub server: &'a str,
    /// The token (never printed).
    pub token: &'a str,
    /// The state file.
    pub state_path: &'a Path,
    /// Seconds since the epoch.
    pub now: u64,
    /// The threshold in seconds.
    pub threshold_secs: u64,
    /// The dev disk watch, when the disk root is known.
    pub disk: Option<DiskWatch<'a>>,
    /// The CI storage watch (user decision 412 follow-up, ER-21).
    pub storage: Option<storage::StorageWatch<'a>>,
}

/// The dev disk the probe looks at.
pub struct DiskWatch<'a> {
    /// The file system.
    pub port: &'a mut dyn DiskPort,
    /// The folder probed (the dev-targets folder: the volume's side of the worktree root).
    pub dir: &'a Path,
}

/// What a probe found.
#[derive(Debug, PartialEq, Eq)]
pub struct Outcome {
    /// One line per runner, then the notices sent.
    pub lines: Vec<String>,
    /// Runners (or the API) offline for more than the threshold now.
    pub down: Vec<String>,
}

impl Probe<'_> {
    /// Runs the probe once.
    pub fn run(&mut self) -> Result<Outcome, String> {
        let (state, warn) = load_state(self.state_path);
        let mut lines: Vec<String> = warn.into_iter().map(|w| format!("::warning::runner-health: {w}")).collect();
        let observed: Vec<Seen> = match read_runners(self.http, self.server, self.token) {
            Ok(mut r) => {
                lines.extend(
                    r.iter()
                        .map(|s| format!("runner {}: {}", s.name, if s.offline { "offline" } else { "online" })),
                );
                r.push(Seen {
                    name: API.into(),
                    offline: false,
                });
                r
            }
            Err(e) => {
                lines.push(format!("::warning::runner-health: the runners cannot be read: {e}"));
                // The runners are unknown now: each one that was offline stays so, with its episode as it was.
                let mut all: Vec<Seen> = state
                    .offline
                    .keys()
                    .filter(|n| *n != API)
                    .map(|n| Seen {
                        name: n.clone(),
                        offline: true,
                    })
                    .collect();
                all.push(Seen {
                    name: API.into(),
                    offline: true,
                });
                all
            }
        };
        let (mut next, mut notices) = step(&state, &observed, self.now, self.threshold_secs);
        next.disk_lost = state.disk_lost;
        let mut disk_cleared = false;
        if let Some(d) = self.disk.as_mut() {
            let body = format!("paddock runner-health probe {}\n", self.now);
            let result = d.port.probe(d.dir, &body);
            let (lost, notice) = disk_step(state.disk_lost, d.port.marker_present(), &result, &d.dir.display().to_string());
            if let Err(e) = &result {
                lines.push(format!("::warning::runner-health: the dev disk cannot be used: {e}"));
            } else {
                lines.push(format!("dev disk {}: readable and writable", d.dir.display()));
            }
            next.disk_lost = lost;
            disk_cleared = !lost;
            notices.extend(notice);
        }
        next.storage_bad = state.storage_bad;
        if let Some(w) = self.storage.as_mut() {
            // The object of the round trip is named by the time, so two probes never share a prefix.
            let readings = [
                (storage::Part::ArtifactRead, w.port.artifact_read()),
                (
                    storage::Part::S3RoundTrip,
                    w.port.s3_round_trip(&format!("storage-health-{}", self.now)),
                ),
            ];
            let verdict = storage::judge(&readings, w.limit);
            lines.extend(verdict.lines.iter().cloned());
            if let Some(path) = w.history
                && let Err(e) = storage::record(path, &storage::history_row(self.now, &readings, &verdict))
            {
                lines.push(format!("::warning::runner-health: the storage history is not kept: {e}"));
            }
            let (bad, notice) = storage::storage_step(state.storage_bad, &verdict);
            next.storage_bad = bad;
            notices.extend(notice);
        }
        let mut failed = Vec::new();
        for n in &notices {
            let (title, text) = n.text();
            // per-item: one notification per notice (at most one per runner and episode)
            match self.notifier.notify(&title, &text) {
                Ok(()) => lines.push(format!("notified: {title}: {text}")),
                Err(e) => {
                    failed.push(n.clone());
                    lines.push(format!("::warning::runner-health: the notice \"{title}\" was not delivered: {e}"));
                }
            }
        }
        // A notice that was not delivered is sent again next time.
        for n in &failed {
            match n {
                Notice::Offline { name, .. } => {
                    if let Some(ep) = next.offline.get_mut(name) {
                        ep.announced = false;
                    }
                }
                Notice::DiskLost { .. } => next.disk_lost = false,
                Notice::DiskBack { .. } => {
                    next.disk_lost = true;
                    disk_cleared = false;
                }
                Notice::StorageBad { .. } => next.storage_bad = false,
                Notice::StorageBack => next.storage_bad = true,
                Notice::InfraServer { .. } => {}
                Notice::Back { .. } => {}
            }
        }
        if disk_cleared && let Some(d) = self.disk.as_mut() {
            d.port.clear_marker();
        }
        save_state(self.state_path, &next).map_err(|e| format!("the state is not saved ({e}); every notice may repeat"))?;
        let mut down: Vec<String> = next
            .offline
            .iter()
            .filter(|(_, ep)| self.now.saturating_sub(ep.since) > self.threshold_secs)
            .map(|(n, _)| n.clone())
            .collect();
        if next.disk_lost {
            down.push(DISK.to_string());
        }
        if next.storage_bad {
            down.push(storage::STORAGE.to_string());
        }
        Ok(Outcome { lines, down })
    }
}

/// The variable the probe's token is read from: a token of its own (user decision of the review of feat/infra-server-family, P1-6).
pub const TOKEN_VARIABLE: &str = paddock_ci_config::settings::PADDOCK_RUNNER_HEALTH_TOKEN.name;

/// The probe's token: `PADDOCK_RUNNER_HEALTH_TOKEN`, never `GITEA_TOKEN`. The probe needs `read:admin` (the instance's runners) and
/// `read:repository` (the artifact read of the storage watch) and nothing that writes. Gitea has no endpoint that tells a token its own
/// scopes (a token's list needs the owner's password), so the scopes cannot be checked here: docs/dev-setup.md says how to make it. What can
/// be checked is refused: the same value as `GITEA_TOKEN` (an agent's token copied over, which an integrator holds with write scope).
pub fn health_token(env: &dyn Fn(&str) -> Option<String>) -> Result<String, CliError> {
    let token = env(TOKEN_VARIABLE).ok_or_else(|| {
        CliError::new(
            Exit::NotMeasured,
            format!(
                "::error::runner-health: {TOKEN_VARIABLE} is not set, so the runners cannot be read (GITEA_TOKEN is the agents' and is never used). Next step: docs/dev-setup.md, Mac CI runner, \"The token\"."
            ),
        )
    })?;
    if env("GITEA_TOKEN").is_some_and(|agent| agent == token) {
        return Err(CliError::new(
            Exit::NotMeasured,
            format!(
                "::error::runner-health: {TOKEN_VARIABLE} holds the same token as GITEA_TOKEN. Next step: make a token of its own that differs, with read:admin and read:repository only (docs/dev-setup.md)."
            ),
        ));
    }
    Ok(token)
}

/// `ci runner-health --once`. Exit 0 every runner is online or offline for less than the threshold, 5 a runner (or the API) is offline
/// past it, 6 not measured (no token, no state folder).
pub fn command(a: &RunnerHealthArgs) -> Result<Report, CliError> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let server = crate::ci_server::resolve(Some(a.server.clone()), &env).map_err(CliError::failure)?;
    let token = health_token(&env)?;
    let state_path = a
        .state
        .clone()
        .or_else(|| env("HOME").map(|h| default_state_path(&h)))
        .ok_or_else(|| {
            CliError::new(
                Exit::NotMeasured,
                "::error::runner-health: HOME is not set and no --state was given. Next step: pass --state <file>.",
            )
        })?;
    let now = u64::try_from(crate::ci_runs::time::now_secs()).unwrap_or(0);
    let mut http = crate::wait::CurlHttp;
    let mut notifier = Osascript;
    // The dev disk: the dev-targets folder the git config `paddock.worktreeRoot` (or the variables of `./dev places`) names, never a path
    // written here (ER-62). Not derivable: the disk is not watched, and the report says so (ER-33).
    let cwd = std::env::current_dir().unwrap_or_default();
    let disk_dir = crate::places::dev_targets(&cwd, &env);
    let mut real_disk = RealDisk {
        marker: state_path.with_file_name(DISK_MARKER),
    };
    let disk = disk_dir.as_ref().ok().map(|dir| DiskWatch {
        port: &mut real_disk,
        dir: dir.as_path(),
    });
    // The storage watch: Gitea through a transport that never retries (a retry hides slowness), the CI cache store from the machine's usual
    // settings (the key file outside the repository, `PADDOCK_SCCACHE_S3_ENDPOINT`), its scratch files beside the state file.
    let state_dir = state_path.parent().map(Path::to_path_buf).unwrap_or_default();
    let process_env = storage::store_env(crate::process_env::vars().collect());
    let mut once = crate::wait::CurlOnce;
    let mut real_storage = storage::RealStorage {
        http: &mut once,
        server: &server,
        repo: &a.repo,
        token: &token,
        s3: crate::test_cache::s3::S3Store::from_env(&process_env, state_dir.join("storage-scratch")),
    };
    let history = state_path.with_file_name(storage::HISTORY_FILE);
    let mut probe = Probe {
        http: &mut http,
        notifier: &mut notifier,
        server: &server,
        token: &token,
        state_path: &state_path,
        now,
        threshold_secs: a.offline_minutes * 60,
        disk,
        storage: Some(storage::StorageWatch {
            port: &mut real_storage,
            limit: std::time::Duration::from_secs(a.storage_limit_secs),
            history: Some(&history),
        }),
    };
    let out = probe.run().map_err(|e| {
        CliError::new(
            Exit::NotMeasured,
            format!("::error::runner-health: {e}. Next step: check the state folder is writable."),
        )
    })?;
    let mut lines = out.lines;
    if let Err(e) = &disk_dir {
        lines.push(format!("::warning::runner-health: the dev disk is not watched: {}", e.message));
    }
    let text = lines.join("\n");
    if out.down.is_empty() {
        Ok(Report::new(serde_json::json!({ "down": [] }), text))
    } else {
        Err(CliError::new(
            Exit::Findings,
            format!(
                "{text}\n::error::runner-health: needs attention (a runner or the API offline for more than {} min, the dev disk lost, or CI storage slow or failing): {}",
                a.offline_minutes,
                out.down.join(", ")
            ),
        ))
    }
}

#[cfg(test)]
mod tests;

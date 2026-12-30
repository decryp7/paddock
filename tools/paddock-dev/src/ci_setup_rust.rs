//! `dev ci setup-rust`: the compile cache and the Tauri Linux libraries of a CI job, the port of the shell steps "Install
//! sccache", "sccache" and "Linux dependencies for Tauri" of `.gitea/actions/setup-rust/action.yml` (docs/plans/ci-in-rust.md,
//! step 1). The action keeps two steps in YAML, on purpose: the host-load line (the build-jobs script) and the Rust toolchain.
//! `./dev` needs `rustc` to compute its input hash and to build itself, and every later `./dev` of the job must see the same
//! compiler, so the toolchain is installed and made the default before the first `./dev` of the action runs.
//!
//! The behaviour is the shell's, case for case (tests/it/setup_rust.rs runs both on the same inputs and compares what they
//! write to `$GITHUB_ENV` and how they call sccache):
//!
//! 1. **Install** the pinned sccache ([`SCCACHE_VERSION`], one per OS and architecture, checksum-verified) into
//!    `${RUNNER_TOOL_CACHE:-$HOME/.cache}/sccache/<version>` and add that folder to `$GITHUB_PATH`, unless the `sccache` on
//!    `PATH` is exactly that version. A failed download is a warning (the job builds without the cache); a checksum mismatch
//!    fails the step.
//! 2. **Configure** it: the backend (`local`, `auto` or `redis`), where the server listens (a unix socket in the job's own folder, the slot's
//!    port on Windows: [`crate::sccache_endpoint`], user decision 677), the local folder and size (the slot's kept folder on a host; in a container the job's lane folder
//!    `<mount>/sccache-<lane>`, never the mount itself: ADR 0111, a fixed [`LANE_SCCACHE_SIZE`]; on a host the budget divided between its slots), a fresh server for this job, and `RUSTC_WRAPPER=sccache` with the settings in
//!    `$GITHUB_ENV`. A server that does not start leaves the wrapper unset: the cache may slow a build, never fail it.
//! 3. **Tauri libraries** (`--tauri-linux-deps true`, Linux only): `apt-get update` and `apt-get install` of the libraries.
//!
//! Messages and `::warning::`/`::notice::` lines go to standard output, as the shell's `echo` did; a failure is one
//! `::error::` line with the next step, and exit 1. The Redis endpoint is read from `PADDOCK_SCCACHE_REDIS_ENDPOINT` (never
//! the command line: it may carry a password, which every printed line masks).
//!
//! Test hooks: `PADDOCK_SCCACHE_MOUNT` (the container mount, as in the shell) and `PADDOCK_SCCACHE_RELEASES` (the download
//! base, so a test never reaches the network; the pinned checksum still decides).

#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::ci_isolation::{self, Ctx, Sinks, home};
use crate::ci_tool::{NETWORK_ENV, Output, TAIL_LINES, ToolCall, tail};
use crate::local_sccache::{server_env, start_server};
use crate::log_text::error_line;
use crate::look::done_with;
use crate::sccache_answer::{self, Answer};
use crate::sccache_endpoint::{self, Endpoint};
use clap::Args;
use paddock_ci_config::settings::sccache::{IdleEnd, S3Ci, S3Off, release_run, survival_vars};
use paddock_ci_config::settings::{
    PADDOCK_ARCHIVE, PADDOCK_ARCHIVE_TO, PADDOCK_BUILD_FOLDER, PADDOCK_BUILD_FOLDER_KEPT, PADDOCK_CI_ASSUME_WINDOWS, PADDOCK_CI_SCCACHE_GB,
    PADDOCK_CI_SLOT, PADDOCK_S3_GUARD_LOG, PADDOCK_S3_GUARD_PORT, PADDOCK_SCCACHE_MOUNT, PADDOCK_SCCACHE_REDIS_ENDPOINT,
    PADDOCK_SCCACHE_RELEASES, PADDOCK_SCCACHE_STATE, PADDOCK_SOCKET_BASE, PADDOCK_WORKSPACE,
};
use paddock_env::Vars;
use paddock_env::{There, there};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The pinned sccache release, the same on every OS (one version, one cache format). The CI image pins the same
/// (`ci-image/Dockerfile`, checked by scripts/ci-image.test.mjs).
pub const SCCACHE_VERSION: &str = "0.22.0";
const RELEASES: &str = "https://github.com/mozilla/sccache/releases/download";
/// The size of one Linux lane's compile cache. Fixed: no count of lanes divides a budget, because no count exists (a lane is the first
/// free one by lock, else a new one). The mount holds as many lanes as jobs ever ran at once, so it holds at most that many times
/// this size, twice when the S3 level's sibling folder (`<mount>/sccache-<lane>-s3`) is on, so up to 20 GB a lane and never more than
/// [`LANE_BOUND`] times that. No sweep removes an idle lane yet.
pub const LANE_SCCACHE_SIZE: &str = "10G";
/// The most lanes one mount hands out: a safety bound against a runaway, not a capacity. A job that cannot get a lane runs without one
/// and says so in one log line; the CI server decides how many jobs run at once.
pub const LANE_BOUND: u32 = 64;
/// The folder of lane `lane` on the kept `mount`: the one place that names it (`<mount>/sccache-<lane>`). Never the mount itself.
/// Another tier of the compile cache that needs a folder of its own beside it (a local tier of an S3 cache) derives its folder from
/// this one (`<mount>/sccache-<lane>-s3`), so no two writers ever share a folder.
pub fn lane_sccache_dir(mount: &str, lane: &str) -> String {
    format!("{mount}/sccache-{lane}")
}

/// The children of the kept mount that older jobs used and this design does not: `paddock-dev/` (the tool), `npm/`, `angular/` and
/// sccache's own hex folders `0`..`f` (its cache used to be the mount's root). Never `lanes/` (the slot locks) or `sccache-*`.
pub fn legacy_mount_entries() -> Vec<String> {
    let mut v: Vec<String> = ["paddock-dev", "npm", "angular"].iter().map(|s| (*s).to_string()).collect();
    v.extend("0123456789abcdef".chars().map(|c| c.to_string()));
    v
}

/// How long a legacy folder must have been untouched (all folders below it, to a bounded depth) before it is removed: an older-style
/// job still running on this host keeps using them and touches them.
const LEGACY_IDLE: Duration = Duration::from_secs(24 * 3600);

/// The newest modification time of `dir` and of the folders below it, to `depth` levels and at most `budget` folders. `Err` when one of
/// them cannot be read: a job may be using it. One that went away meanwhile counts for nothing.
fn newest_folder_mtime(dir: &Path, depth: u32, budget: &mut u32) -> Result<std::time::SystemTime, String> {
    let told = |e: std::io::Error| format!("{} cannot be read: {e}", dir.display());
    let gone = std::time::SystemTime::UNIX_EPOCH;
    let mut newest = match there(std::fs::symlink_metadata(dir).and_then(|m| m.modified())) {
        There::Yes(at) => at,
        There::No => return Ok(gone),
        There::NotKnown(e) => return Err(told(e)),
    };
    if depth == 0 || *budget == 0 {
        return Ok(newest);
    }
    let entries = match there(std::fs::read_dir(dir).and_then(Iterator::collect::<std::io::Result<Vec<_>>>)) {
        There::Yes(entries) => entries,
        There::No => return Ok(gone),
        There::NotKnown(e) => return Err(told(e)),
    };
    for e in entries {
        if e.file_type().map_err(told)?.is_dir() {
            *budget = budget.saturating_sub(1);
            newest = newest.max(newest_folder_mtime(&e.path(), depth - 1, budget)?);
        }
    }
    Ok(newest)
}

/// Whether nothing touched the legacy folder `dir` for [`LEGACY_IDLE`]. A time in the future is no such proof.
fn legacy_is_idle(dir: &Path) -> Result<bool, String> {
    let newest = newest_folder_mtime(dir, 4, &mut 20_000)?;
    // conformance: dropped-error — the one error is a time in the future, which is no proof that nobody uses it
    Ok(newest.elapsed().is_ok_and(|age| age >= LEGACY_IDLE))
}

/// How long the sccache client waits for a server to start, in milliseconds (`server_startup_timeout_ms` of the config file named by
/// `SCCACHE_CONF`; sccache has no environment variable for it, its default is 10 s). Cause, measured: at its start the server runs a
/// storage check (a GET and a PUT of `.sccache_check`, sccache 0.20.1 src/server.rs `start_server`, src/cache/storage.rs `check`),
/// and a hung S3 store is cut by the stall guard only after its own 10 s (`paddock_net::stall_guard::Limits`), so the client gave up
/// at the same moment and the tolerant l0 policy never ran: in run 9274 (RustFS hung, 14:41 to 14:44Z) four starts took exactly
/// 10.0 s and those jobs built uncached. 30 s covers the check's GET and PUT each cut by the guard (ER-12: a limit raised with its
/// measured cause beside it). Twin: the shell step of `.gitea/actions/setup-rust/action.yml`; a test keeps both above the guard.
pub const SERVER_STARTUP_TIMEOUT_MS: u64 = 30_000;

/// The text of the job's sccache config file: only the client's start wait; every other setting stays in the environment, which
/// outranks the file.
pub fn server_conf_text() -> String {
    format!("server_startup_timeout_ms = {SERVER_STARTUP_TIMEOUT_MS}\n")
}

/// The `$GITHUB_ENV` variable that says the job's server did not start (`off:<cause>`); `dev ci sccache-stats` reads it.
pub const STATE_VAR: &str = PADDOCK_SCCACHE_STATE.name;

/// What an sccache child gets from the job's environment besides the base list (paddock_proc::KEPT_ENV): its own settings,
/// cargo's and rustup's, and the runner's mark. By that one the runner ends at the end of a job what the job left (on the Mac it has no
/// other way, ADR 0112). None of our own marks: the server has to outlive its step.
const SCCACHE_PASS: [&str; 4] = ["SCCACHE_*", "CARGO_*", "RUSTUP_*", "RUNNER_TRACKING_ID"];

/// The net under it, for a runner that dies with its job: without work for longer than any job lasts, a job's server ends by itself.
const JOBS_SERVER: IdleEnd = IdleEnd::AfterSecs(crate::slots::DEFAULT_MAX_HOLD_SECS);

/// `call` with [`SCCACHE_PASS`] from `env`, less cargo's credentials (`CARGO_REGISTRIES_<name>_TOKEN`), which the patterns would pass: the
/// server lives until the job ends and downloads no crate.
fn pass_sccache(call: ToolCall, env: &HashMap<String, String>) -> ToolCall {
    env.keys()
        .filter(|k| !k.starts_with("SCCACHE_") && crate::child_env::is_secret(k))
        .fold(call.pass(SCCACHE_PASS), |c, k| c.without(k))
}
/// The packages Tauri needs on Linux.
const TAURI_LINUX_PACKAGES: [&str; 6] = [
    "libwebkit2gtk-4.1-dev",
    "libgtk-3-dev",
    "librsvg2-dev",
    "libayatana-appindicator3-dev",
    "patchelf",
    "cmake",
];

/// `dev ci setup-rust`.
#[derive(Args, Debug)]
pub struct SetupRustArgs {
    /// s3 (the default: the local disk first and the shared S3 store behind it, falling back to the local disk alone, with a notice
    /// naming the cause, when S3 cannot be used or the run is a release or tag run), local (sccache's disk cache), auto (Redis when
    /// PADDOCK_SCCACHE_REDIS_ENDPOINT is set, else local) or redis.
    #[arg(long, default_value = "s3")]
    pub sccache_backend: String,
    /// The Redis database number for sccache (empty: 5, the shared server's database for sccache).
    #[arg(long, default_value = "")]
    pub sccache_redis_db: String,
    /// "true": install the Linux libraries Tauri needs (ignored on other systems).
    #[arg(long, default_value = "false")]
    pub tauri_linux_deps: String,
}

/// A release asset of the pinned version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pin {
    /// The release's target triple.
    pub target: &'static str,
    /// `tar.gz` or `zip`.
    pub ext: &'static str,
    /// The SHA-256 of the archive.
    pub sha256: &'static str,
}

/// The pinned asset for a runner: `os` is `RUNNER_OS`, `arch` is what `uname -m` or Rust's `ARCH` says.
pub fn pin_for(os: &str, arch: &str) -> Option<Pin> {
    let pin = |target, ext, sha256| Some(Pin { target, ext, sha256 });
    match (os, arch) {
        ("Linux", "x86_64") => pin(
            "x86_64-unknown-linux-musl",
            "tar.gz",
            "4b3f16ecc0fb2062961848ec79443fe1a925be80b9d1f9a6985a4fbd839e357c",
        ),
        ("Linux", "aarch64" | "arm64") => pin(
            "aarch64-unknown-linux-musl",
            "tar.gz",
            "cacd62d3ca19167f6ab9a0aeb571bef7b1da368ef008817f3f40074ffa5aceb0",
        ),
        ("macOS", "arm64" | "aarch64") => pin(
            "aarch64-apple-darwin",
            "tar.gz",
            "6dc66b4708994e0fae454f290ec010cb54eb3e1d409580c1c4bd5e99aad0d2ab",
        ),
        ("Windows", "x86_64") => pin(
            "x86_64-pc-windows-msvc",
            "zip",
            "4a66f4175d9492f1b8912113713a4656521f90b9b3cd0189e2ce0f5ccd16ce7d",
        ),
        _ => None,
    }
}

/// Where the compile cache lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Backend {
    /// The shared Redis server.
    Redis {
        /// `redis://host:port`.
        endpoint: String,
        /// The database number.
        db: String,
    },
    /// sccache's disk cache.
    Local,
    /// The job's local disk cache first, the shared S3 store behind it ([`s3_server_settings`]); resolved when the step runs, and
    /// the local disk alone when S3 cannot be used ([`S3Ci::from_vars`]).
    S3,
}

/// This host's `RUNNER_OS` spelling (`macOS`, `Linux`, `Windows`), for the prefix of a local server.
pub(crate) fn host_runner_os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macOS",
        "linux" => "Linux",
        "windows" => "Windows",
        other => other,
    }
}

/// The suffix of the S3 level's local disk: a SIBLING of the job's plain sccache folder (`<folder>-s3`), never a folder inside it
/// (sccache's LRU evicts any file below its folder) and never one a second lane can reach (ADR 0111). Jobs without the S3 level and
/// release builds use the plain folder and never see what S3 backfilled.
const S3_TIER_SUFFIX: &str = "-s3";

/// The S3 level's local disk of lane `lane` on the kept `mount` (`<mount>/sccache-<lane>-s3`), derived from [`lane_sccache_dir`], the
/// one function that names lane folders.
pub fn lane_s3_dir(mount: &str, lane: &str) -> String {
    s3_tier_of(&lane_sccache_dir(mount, lane))
}

/// The S3 tier beside any job-private sccache folder.
pub(crate) fn s3_tier_of(plain: &str) -> String {
    format!("{plain}{S3_TIER_SUFFIX}")
}

/// The folder that `dir` is the S3 tier of ([`s3_tier_of`]); any other `dir` itself.
pub(crate) fn plain_of(dir: &str) -> &str {
    dir.strip_suffix(S3_TIER_SUFFIX).unwrap_or(dir)
}

/// The longest the timeout guard may take to report its port.
// clock: matter — without its port the job goes on with its local cache alone, and only takes longer
const GUARD_START: Duration = Duration::from_secs(5);

/// The timeout guard that was started.
struct GuardStarted {
    port: u16,
    log: String,
}

/// Starts the timeout guard `exe` detached and without this step's handles: the runner ends every process that keeps a pipe of the
/// step (run 8019).
fn spawn_s3_guard(exe: &Path, endpoint: &str, log: &str) -> Result<std::process::Child, paddock_proc::DetachError> {
    let mut cmd = paddock_proc::command(exe);
    cmd.args(["ci", "s3-guard", "serve", "--upstream", endpoint, "--log", log])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let names = crate::child_env::of_step_helper();
    paddock_proc::spawn_detached_clearing_handles(&mut cmd, paddock_proc::DetachedEnv::Only(&names))
}

/// The health check of the S3 store before a job uses it: an HTTP GET of [`S3_HEALTH_PATH`] that must answer 2xx. A TCP connect proved
/// only that something listens (a store that accepts connections and then hangs passed it). curl's own limits end a dead or slow
/// store at [`S3_HEALTH_CONNECT`] / [`S3_HEALTH_MAX`] seconds, the DNS lookup included. On the LAN the health check took 1 to 119 ms
/// (measured 2026-11-19 from the Mac, Linux and Windows runners, docs/benchmarks.md).
pub const S3_HEALTH_PATH: &str = "/minio/health/live";
/// curl `--connect-timeout`, in seconds.
pub const S3_HEALTH_CONNECT: u64 = 3;
/// curl `--max-time`, in seconds: the whole check.
pub const S3_HEALTH_MAX: u64 = 5;

/// The one health check of the S3 store, CI's step and the developer's `./dev sccache env` alike (ER-22): curl with a connect limit of
/// [`S3_HEALTH_CONNECT`] seconds (the DNS lookup included) and a total limit of [`S3_HEALTH_MAX`], proxies off, a non-2xx answer a failure.
// clock: matter — a store that is slow at once would slow every compile; it is left out, and the job goes on with its local disk
pub fn s3_health_call(url: &str) -> ToolCall {
    ToolCall::new("curl").args(["-fsS", "--noproxy", "*", "--connect-timeout"]).args([
        S3_HEALTH_CONNECT.to_string(),
        "--max-time".to_string(),
        S3_HEALTH_MAX.to_string(),
        url.to_string(),
    ])
}

/// What [`s3_health_call`] says: `Ok` for a 2xx answer, else one sentence with the cause (never a key).
pub fn s3_health_verdict(url: &str, ran: Result<crate::ci_tool::Ran, String>) -> Result<(), String> {
    match ran {
        Ok(r) if r.success => Ok(()),
        Ok(r) => Err(format!(
            "the S3 health check {url} failed ({}): {}",
            r.how,
            r.stderr.trim().lines().last().unwrap_or("no message")
        )),
        Err(e) => Err(format!("the S3 health check could not run curl: {e}")),
    }
}

/// The size of the object the startup write probe puts: sccache's own startup check puts 13 bytes, which a store over its quota still takes
/// (runs 9381 and 9388), so a refusal of real writes showed only as "writes 0" at the end of the job.
pub const S3_WRITE_PROBE_BYTES: usize = 256 * 1024;

/// The curl config (read from curl's standard input, never an argument: it holds the key) of the startup write probe: a signed PUT of
/// `body` to `object_url`, or a DELETE of it when `body` is `None`. The answer's body, then its status on a last line.
pub fn s3_write_probe_config(object_url: &str, key: (&str, &str), body: Option<&Path>) -> String {
    use crate::curl_config::line;
    let mut c = line("url", object_url);
    c.push_str("aws-sigv4 = \"aws:amz:auto:s3\"\n");
    c.push_str(&line("user", &format!("{}:{}", key.0, key.1)));
    // clock: matter — it ends the probe only; what the store does then is "not known", and the job goes on
    c.push_str("silent\nshow-error\nconnect-timeout = 3\nmax-time = 20\nwrite-out = \"\\n%{http_code}\"\n");
    match body {
        Some(f) => c.push_str(&line("upload-file", &f.display().to_string())),
        None => c.push_str("request = \"DELETE\"\n"),
    }
    c
}

/// What the probe of the store's writes found, each with one sentence.
#[derive(Debug, PartialEq, Eq)]
pub enum WriteProbe {
    /// The store took it.
    Took,
    /// The store said no, with its own reason (its S3 `Code` and `Message`, never the key).
    Refused(String),
    /// The store gave no answer, or nobody could ask: it may take the next write.
    NotKnown(String),
}

/// The log's line about the probe: what the PUT to `url` in `bucket` said and, when the store took it, what the DELETE of it said.
fn write_probe_line(put: &WriteProbe, removed: Option<&WriteProbe>, url: &str, bucket: &str) -> String {
    let size = S3_WRITE_PROBE_BYTES / 1024;
    match (put, removed) {
        (WriteProbe::Took, Some(WriteProbe::Refused(why) | WriteProbe::NotKnown(why))) => {
            format!("::notice::sccache: S3 write probe ok ({size} KiB put), and it may stay in the store as {url}: {why}")
        }
        (WriteProbe::Took, _) => format!("sccache: S3 write probe ok ({size} KiB put and removed)"),
        (WriteProbe::NotKnown(why), _) => format!(
            "::warning::sccache: whether the S3 store takes writes is not known: {why}; the job goes on, and `sccache-stats` says at its end what was refused."
        ),
        (WriteProbe::Refused(why), _) => format!(
            "::warning::sccache: S3 writes refused: {why}; this job reads from S3 but its writes will fail. Free space or raise the quota on the bucket {bucket}."
        ),
    }
}

/// What the store answered to `asked`, one of the probe's two requests.
fn s3_write_probe_verdict(asked: &str, curl_stdout: &str) -> WriteProbe {
    let (body, status) = curl_stdout.trim_end().rsplit_once('\n').unwrap_or(("", curl_stdout.trim()));
    match status.trim().parse::<u16>() {
        Ok(200..=299) => WriteProbe::Took,
        // curl's status when no answer came.
        Ok(0) => WriteProbe::NotKnown(format!("the store gave no answer to {asked}")),
        Ok(code) => WriteProbe::Refused(format!(
            "the store answered {code} to {asked}{}",
            crate::local_sccache::s3_error(body)
        )),
        // What is no number is no answer, and that is what the text says
        Err(_) => WriteProbe::NotKnown(format!("the store gave no status to {asked}")),
    }
}

/// The store's health URL for `host:port` and the scheme.
pub fn s3_health_url(ssl: bool, endpoint: &str) -> String {
    format!("{}://{endpoint}{S3_HEALTH_PATH}", if ssl { "https" } else { "http" })
}

/// The settings the sccache SERVER starts with (never a build's environment): the multi-level chain `disk,s3` behind the local disk
/// (`dir`, `size`) and the S3 store. Only the start call gets these; `$GITHUB_ENV` gets [`s3_build_settings`].
pub fn s3_server_settings(s3: &S3Ci, dir: &str, size: &str) -> Vec<(String, String)> {
    paddock_ci_config::settings::sccache::multilevel_settings(dir, size, &s3.bucket, &s3.endpoint, s3.ssl, &s3.prefix)
}

/// The settings every later step of the job gets in `$GITHUB_ENV` when the S3 level is on: the local disk only, the two that keep
/// a server a build starts itself alive as long as the job and off the metadata lookup, and where the server writes its errors. No chain, no bucket, no
/// key: a server started by a later rustc (ours ended) then serves from the local disk instead of failing 10 s into the build for
/// lack of keys (measured in review of 534918839: exit 2 in 2 of 2 runs).
pub fn s3_build_settings(dir: &str, size: &str, error_log: &str) -> Vec<(String, String)> {
    let mut v = vec![
        ("SCCACHE_DIR".to_string(), dir.to_string()),
        ("SCCACHE_CACHE_SIZE".to_string(), size.to_string()),
        ("SCCACHE_ERROR_LOG".to_string(), error_log.to_string()),
    ];
    v.extend(survival_vars(true, JOBS_SERVER));
    v
}

/// The backend the inputs ask for, or the `::error::` text when they are wrong.
pub fn choose_backend(backend: &str, endpoint: &str, db: &str) -> Result<Backend, String> {
    if backend == "s3" {
        return Ok(Backend::S3);
    }
    if !matches!(backend, "auto" | "redis" | "local") {
        return Err(error_line(
            &format!("sccache-backend must be auto, redis, local or s3 (got '{backend}')."),
            "fix the input of the setup-rust action.",
        ));
    }
    if backend == "redis" && endpoint.is_empty() {
        return Err(error_line(
            "sccache-backend is redis but sccache-redis-endpoint is empty (set the Gitea variable SCCACHE_REDIS_ENDPOINT).",
            "set the variable, or use sccache-backend: auto or local.",
        ));
    }
    if backend == "redis" || (backend == "auto" && !endpoint.is_empty()) {
        let db = if db.is_empty() { "5" } else { db };
        return Ok(Backend::Redis {
            endpoint: endpoint.to_string(),
            db: db.to_string(),
        });
    }
    Ok(Backend::Local)
}

/// The host's sccache budget in GB when `PADDOCK_CI_SCCACHE_GB` names none.
const HOST_SCCACHE_GB: u64 = 40;

/// A host slot's share of the host's sccache budget `total_gb`: divided by the slots, at least 2 GB.
pub fn slot_cache_size(total_gb: u64, slots: u64) -> String {
    let per = (total_gb / slots.max(1)).max(2);
    format!("{per}G")
}

/// What a job sees of its machine when it starts its cache, for the one log line per job (ER-27). The cores it may use, and its memory
/// as far as it can be read: with a numeric cgroup `memory.max` that limit, else (`max`, or no cgroup v2) the memory of the OUTER
/// machine from /proc/meminfo, said so and never called free memory of the job, because a container inside an LXC does not see the
/// runner's own limit. `memory.current` is the job's own use. `unknown` and the reason for what cannot be read: said, never guessed. The
/// shell twin of this text is the `SEEN` variable of setup-rust's action.yml.
pub fn seen_by_the_job() -> String {
    seen_below(Path::new("/"))
}

/// [`seen_by_the_job`] of the machine whose files stand below `root`.
fn seen_below(root: &Path) -> String {
    let cores = std::thread::available_parallelism().map_or_else(|e| format!("unknown ({e})"), |n| n.get().to_string());
    // The megabytes of a cgroup file. No file is no cgroup v2, and `max` is no limit.
    let cgroup = |file: &str| match there(std::fs::read_to_string(root.join("sys/fs/cgroup").join(file))) {
        There::Yes(t) if t.trim() == "max" => Ok(None),
        There::Yes(t) => t.trim().parse::<u64>().map(|b| Some(b / 1_048_576)).map_err(|e| e.to_string()),
        There::No => Ok(None),
        There::NotKnown(e) => Err(e.to_string()),
    };
    let memory = match cgroup("memory.max") {
        Ok(Some(limit)) => format!("cgroup memory.max {limit} MB"),
        Err(why) => format!("cgroup memory.max unknown ({why})"),
        Ok(None) => {
            let outer = std::fs::read_to_string(root.join("proc/meminfo"))
                .map_err(|e| e.to_string())
                .and_then(|t| {
                    let kb = t.lines().find_map(|l| l.strip_prefix("MemAvailable:")).unwrap_or_default();
                    let kb = kb.split_whitespace().next().unwrap_or_default();
                    kb.parse::<u64>().map_err(|e| format!("MemAvailable {kb:?}: {e}"))
                })
                .map_or_else(|why| format!("unknown ({why})"), |kb| format!("{} MB", kb / 1024));
            format!("memory of the outer machine (/proc/meminfo) {outer} (this job cannot see the limit of the runner itself)")
        }
    };
    let used = match cgroup("memory.current") {
        Ok(None) => String::new(),
        Ok(Some(m)) => format!(", memory.current of this job {m} MB"),
        Err(why) => format!(", memory.current of this job unknown ({why})"),
    };
    format!("cores {cores}, {memory}{used}")
}

/// Cargo's switch back to its legacy build-dir layout (one `-L dependency=<deps>` instead of one per indirect dependency), read
/// in cargo 1.100's `is_new_build_dir_layout_opt_out` (src/workspace/features.rs). Windows needs it under sccache: cargo falls
/// back to an `@argfile` for a command line over CreateProcessW's 32,767 characters, and sccache 0.19 expands that file and starts
/// rustc with the whole command line again, which fails with os error 206 (run 8027, job 37099: 313 `-L` for spotter_app_lib;
/// mozilla/sccache#2787, open fixes #2789 and #3026). sccache hashes `CARGO_*` variables only, so this one leaves its keys alone.
/// Remove it once the pinned sccache passes a response file to rustc; cargo may drop the variable in a later release.
pub const LEGACY_BUILD_DIR_LAYOUT: &str = "__CARGO_TEMPORARY_BUILD_DIR_NEW_LAYOUT_OPT_OUT=1";

/// Lets sccache pass incremental crates through and keep caching the rest (see [`env_lines`]); sccache hashes only `CARGO_*` variables.
pub const ALLOW_INCREMENTAL: &str = "SCCACHE_ALLOW_INCREMENTAL=1";

/// Whether this job builds incrementally: its build folder is kept between runs (`ci build-folder` says so) and it is no release or
/// rule 54 run, whose builds are never incremental (the profile's own release setting and a build the installers are made from).
pub fn wants_incremental(kept_folder: Option<&str>, release_run: bool) -> bool {
    kept_folder == Some("1") && !release_run
}

/// The lines for `$GITHUB_ENV`, in the shell's order: on Windows [`LEGACY_BUILD_DIR_LAYOUT`] follows the wrapper settings.
///
/// `incremental`: the build folder survives to the next run and the run is no release (see [`wants_incremental`]), so cargo builds
/// incrementally: `CARGO_INCREMENTAL=1` instead of the pin to 0 that a fresh folder keeps (sccache serves its crates there), with
/// `SCCACHE_ALLOW_INCREMENTAL=1` so sccache keeps caching the non-incremental crates and passes the incremental ones through (without
/// it sccache 0.20 refuses the compile, trial run 9830). cargo turns incremental builds off when `CI` is set and only `CARGO_INCREMENTAL`
/// or `build.incremental` brings them back, so merely not pinning 0 gives nothing (trial run 11016: the kept folder's incremental
/// cache stayed empty). One rule for every OS and every leg (`docs/benchmarks.md`, "Incremental builds on kept build folders").
pub fn env_lines(endpoint: &Endpoint, settings: &[(String, String)], windows: bool, incremental: bool) -> Vec<String> {
    let mut lines = vec!["RUSTC_WRAPPER=sccache".to_string()];
    lines.extend(
        paddock_ci_config::settings::sccache::CLIENT_ENV
            .iter()
            .map(|(k, v)| format!("{k}={v}")),
    );
    lines.push(endpoint.env_line());
    // After the wrapper: the `CARGO_*` variables sccache hashes into every key, one definition with the agents' shim.
    lines.splice(
        1..1,
        paddock_ci_config::settings::sccache::CI_KEY_ENV
            .iter()
            .map(|(k, v)| match (incremental, *k) {
                (true, "CARGO_INCREMENTAL") => format!("{k}=1"),
                _ => format!("{k}={v}"),
            }),
    );
    if incremental {
        lines.push(ALLOW_INCREMENTAL.to_string());
    }
    if windows {
        lines.push(LEGACY_BUILD_DIR_LAYOUT.to_string());
    }
    lines.extend(settings.iter().map(|(k, v)| format!("{k}={v}")));
    lines
}

/// An endpoint for the log: a password in it (`redis://:pw@host`) is masked.
pub fn shown_endpoint(endpoint: &str) -> String {
    let from = endpoint.find("://").map_or(0, |s| s + 3);
    match paddock_env::login_of(&endpoint[from..]) {
        paddock_env::Login::None => endpoint.to_string(),
        paddock_env::Login::Until(at) | paddock_env::Login::Unclear(at) => {
            format!("{}***{}", &endpoint[..from], &endpoint[from + at..])
        }
    }
}

/// The password of a `redis://[user]:password@host` endpoint (or the user part when there is no colon), for masking.
pub fn endpoint_password(endpoint: &str) -> Option<String> {
    let rest = &endpoint[endpoint.find("://").map_or(0, |s| s + 3)..];
    let (userinfo, _) = rest.rsplit_once('@')?;
    let password = userinfo.split_once(':').map_or(userinfo, |(_, p)| p);
    (!password.is_empty()).then(|| password.to_string())
}

/// The step's environment as [`Vars`], so the settings read it like any other.
struct CtxVars<'a>(&'a Ctx);

impl Vars for CtxVars<'_> {
    fn get(&self, key: &str) -> Option<std::ffi::OsString> {
        self.0.get(key).map(std::ffi::OsString::from)
    }
}

/// The step's environment and streams.
struct Step<'a> {
    ctx: Ctx,
    io: Sinks<'a>,
}

/// A phase's result: go on, or stop the step with this exit code.
type Phase = Result<(), i32>;

impl Step<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.ctx.get(key)
    }

    fn os(&self) -> &str {
        self.get("RUNNER_OS").unwrap_or("")
    }

    fn say(&mut self, text: impl AsRef<str>) {
        paddock_cli::note(self.io.out, text.as_ref());
    }

    /// The answer of a look, or `None` after a warning that says what is not known now, and why. The cache must slow a build down, never
    /// fail it, so the step goes on.
    fn or_say<T>(&mut self, said: Result<T, impl std::fmt::Display>, not_known: &str) -> Option<T> {
        match said {
            Ok(answer) => Some(answer),
            Err(why) => {
                self.say(format!("::warning::{not_known}: {why}"));
                None
            }
        }
    }

    fn fail(&mut self, line: String) -> i32 {
        self.say(line);
        1
    }

    /// A path from the environment as this process takes it (Git bash hands `/c/x` on Windows).
    fn path_var(&self, key: &str) -> Option<String> {
        self.get(key)
            .map(|v| paddock_env::winpath::from_git_bash(v, home::os_of(self.ctx.windows)))
    }

    /// `${RUNNER_TOOL_CACHE:-$HOME/.cache}/sccache/<version>`.
    fn pinned_dir(&self) -> PathBuf {
        let base = self
            .path_var("RUNNER_TOOL_CACHE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(self.path_var("HOME").unwrap_or_default()).join(".cache"));
        base.join("sccache").join(SCCACHE_VERSION)
    }

    fn exe_name(&self, name: &str) -> String {
        if self.os() == "Windows" {
            format!("{name}.exe")
        } else {
            name.to_string()
        }
    }

    /// The first `name` in `dirs`, then on `PATH` (`command -v`).
    fn find(&self, name: &str, first: &[PathBuf]) -> Option<PathBuf> {
        let file = self.exe_name(name);
        let sep = if cfg!(windows) { ';' } else { ':' };
        let path = self.get("PATH").unwrap_or("").to_string();
        first
            .iter()
            .cloned()
            .chain(path.split(sep).filter(|d| !d.is_empty()).map(PathBuf::from))
            .map(|d| d.join(&file))
            .find(|p| is_executable(p))
    }

    /// The job's temp folder for a download (mktemp's choice: TMPDIR, else the runner's, else the system's).
    fn temp_base(&self) -> PathBuf {
        ["TMPDIR", "RUNNER_TEMP", "TEMP"]
            .iter()
            .find_map(|k| self.path_var(k))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"))
    }

    /// Where this job's sccache server listens ([`crate::sccache_endpoint::choose`]), or why it has no address.
    fn endpoint(&mut self) -> Result<Endpoint, String> {
        let base = self.path_var(PADDOCK_SOCKET_BASE.name).map(PathBuf::from);
        let temp = self.temp_base();
        let unix = self.os() != "Windows";
        sccache_endpoint::choose(unix, base.as_deref(), &temp, || {
            self.isolation(&["port", "sccache"])
                .map_err(|code| format!("the slot's sccache port cannot be read (ci isolation port ended {code})"))
                .and_then(|p| {
                    p.trim()
                        .parse()
                        .map_err(|e| format!("the slot's sccache port {p:?} is not a number ({e})"))
                })
        })
    }

    /// `dev ci isolation <args>`, in this process: its value, or its message and exit code.
    fn isolation(&mut self, args: &[&str]) -> Result<String, i32> {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let argv: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let code = ci_isolation::dispatch(
            &self.ctx,
            &argv,
            &mut Sinks {
                out: &mut out,
                err: &mut err,
            },
        );
        if !err.is_empty() {
            paddock_cli::note(self.io.err, String::from_utf8_lossy(&err).trim_end());
        }
        if code != 0 {
            return Err(code);
        }
        Ok(String::from_utf8_lossy(&out).trim_end().to_string())
    }

    fn append(&mut self, key: &str, lines: &[String]) -> Phase {
        let Some(file) = self.path_var(key) else {
            let code = self.fail(error_line(
                &format!("{key} is not set."),
                "run this command in a CI step (or set it for a test).",
            ));
            return Err(code);
        };
        let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
        let written = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file)
            .and_then(|mut f| f.write_all(body.as_bytes()));
        written.map_err(|e| {
            self.fail(error_line(
                &format!("cannot append to {key} ({file}): {e}."),
                "check the runner's job folder.",
            ))
        })
    }

    /// Runs a call, logging it to standard output.
    fn run(&mut self, call: &ToolCall) -> Result<crate::ci_tool::Ran, String> {
        let parent = self.ctx.env_snapshot();
        call.run(&parent, &mut *self.io.out)
    }

    fn phase(&mut self, name: &str, f: impl FnOnce(&mut Self) -> Phase) -> Phase {
        let started = Instant::now();
        let r = f(self);
        let took = started.elapsed().as_secs_f64();
        match r {
            Ok(()) => self.say(format!("setup-rust: {name}: done in {took:.1} s")),
            // conformance: dropped-error — the phase has said why, and its code is the answer below
            Err(_) => self.say(format!("setup-rust: {name}: failed after {took:.1} s")),
        }
        r
    }

    // ---- 1. install --------------------------------------------------------------------------------------------------

    fn install(&mut self) -> Phase {
        // A runner that already has exactly the pinned version keeps it.
        if let Some(found) = self.find("sccache", &[])
            && self.sccache_version(&found).as_deref() == Some(SCCACHE_VERSION)
        {
            return Ok(());
        }
        let arch = std::env::consts::ARCH;
        let Some(pin) = pin_for(self.os(), arch) else {
            let os = self.os().to_string();
            self.say(format!(
                "::warning::no pinned sccache release for {os} {arch}; building without the shared compile cache."
            ));
            return Ok(());
        };
        let dest = self.pinned_dir();
        let bin = dest.join(self.exe_name("sccache"));
        // A copy in the tool cache is used only when it answers with the pinned version (a half-written or foreign file is
        // replaced). A failed download ends the phase without touching PATH, as the shell's `exit 0` did.
        let cached = is_executable(&bin) && self.sccache_version(&bin).as_deref() == Some(SCCACHE_VERSION);
        if !cached && !self.download(pin, &dest, &bin)? {
            return Ok(());
        }
        let line = home::native(&dest.to_string_lossy());
        self.append("GITHUB_PATH", &[line])
    }

    fn sccache_version(&mut self, exe: &Path) -> Option<String> {
        let call = ToolCall::new(exe.to_string_lossy()).args(["--version"]);
        let call = pass_sccache(call, &self.ctx.env_snapshot());
        let said = self.run(&call).and_then(answer);
        // `sccache 0.19.0`: the second field, as `awk '{print $2}'`.
        self.or_say(said, &format!("the version of {} is not known", exe.display()))?
            .split_whitespace()
            .nth(1)
            .map(str::to_string)
    }

    /// Downloads, checks and places the pinned release: `Ok(false)` when the download failed (a warning, the job goes on).
    fn download(&mut self, pin: Pin, dest: &Path, bin: &Path) -> Result<bool, i32> {
        let dl = self.temp_base().join(format!("paddock-sccache-{}-{}", std::process::id(), nanos()));
        if let Err(e) = std::fs::create_dir_all(&dl) {
            return Err(self.fail(error_line(
                &format!("cannot make the download folder {}: {e}.", dl.display()),
                "check the job's temp folder.",
            )));
        }
        let r = self.fetch_and_place(pin, &dl, dest, bin);
        let deleted = crate::safe_remove::delete_folder(&dl);
        self.or_say(deleted, &format!("the download folder {} may stay", dl.display()));
        r
    }

    fn fetch_and_place(&mut self, pin: Pin, dl: &Path, dest: &Path, bin: &Path) -> Result<bool, i32> {
        let name = format!("sccache-v{SCCACHE_VERSION}-{}", pin.target);
        let archive = dl.join(format!("{name}.{}", pin.ext));
        let base = self.get(PADDOCK_SCCACHE_RELEASES.name).unwrap_or(RELEASES).to_string();
        let url = format!("{base}/v{SCCACHE_VERSION}/{name}.{}", pin.ext);
        let curl = ToolCall::new("curl").args(["-fsSL"]).pass(NETWORK_ENV.iter().copied());
        let parent = self.ctx.env_snapshot();
        match crate::download::fetch(
            &parent,
            &curl,
            &url,
            &archive,
            &mut crate::wait::SystemClock::new(),
            &mut *self.io.out,
        ) {
            Ok(()) => {}
            Err(failed) => {
                // A failed download must not fail the job: the build runs without the cache.
                let why = match failed {
                    crate::download::Failed::Tries { how, stderr, tries } => {
                        format!("curl {how} after {tries} try(ies); {}", stderr.trim())
                    }
                    crate::download::Failed::Start(e) => e,
                };
                self.say(format!(
                    "::warning::could not download sccache {SCCACHE_VERSION}; building without the compile cache ({why})."
                ));
                return Ok(false);
            }
        }
        let got = match sha256_file(&archive) {
            Ok(h) => h,
            Err(e) => return Err(self.fail(error_line(&format!("cannot read the sccache download: {e}."), "rerun the job."))),
        };
        if got != pin.sha256 {
            let target = pin.target;
            return Err(self.fail(error_line(
                &format!("sccache {SCCACHE_VERSION} checksum mismatch for {target} (got {got})."),
                "do not use this download; check the release on GitHub and the pin in tools/paddock-dev/src/ci_setup_rust.rs.",
            )));
        }
        self.extract(pin, &archive, dl)?;
        let exe = self.exe_name("sccache");
        let from = dl.join(&name).join(&exe);
        // Renamed into place whole: a runner with a shared tool cache may run two jobs that install it at once. The part file's
        // name is this attempt's own (pid and time).
        let part = dest.join(format!("{exe}.part.{}.{}", std::process::id(), nanos()));
        let placed = std::fs::create_dir_all(dest)
            .and_then(|()| std::fs::copy(&from, &part).map(|_| ()))
            .and_then(|()| make_executable(&part))
            .and_then(|()| std::fs::rename(&part, bin));
        let Err(e) = placed else { return Ok(true) };
        done_with(&part);
        // Windows cannot replace a program that a concurrent job is running: that job put the same release there, which is
        // as good when it answers with the pinned version.
        if is_executable(bin) && self.sccache_version(bin).as_deref() == Some(SCCACHE_VERSION) {
            self.say(format!(
                "::notice::sccache {SCCACHE_VERSION} was put in place by another job meanwhile ({e}); using it."
            ));
            return Ok(true);
        }
        Err(self.fail(error_line(
            &format!("cannot put sccache into {}: {e}.", dest.display()),
            "check the runner's tool cache folder (RUNNER_TOOL_CACHE) is writable.",
        )))
    }

    fn extract(&mut self, pin: Pin, archive: &Path, into: &Path) -> Phase {
        let a = archive.to_string_lossy().into_owned();
        let d = into.to_string_lossy().into_owned();
        let call = if pin.ext == "zip" {
            if self.find("unzip", &[]).is_some() {
                ToolCall::new("unzip").args(["-q", a.as_str(), "-d", d.as_str()])
            } else {
                // Paths go to PowerShell as data (an environment variable), never spliced into its script.
                ToolCall::new("powershell")
                    .args([
                        "-NoProfile",
                        "-Command",
                        "Expand-Archive -Path $env:PADDOCK_ARCHIVE -DestinationPath $env:PADDOCK_ARCHIVE_TO",
                    ])
                    .env(PADDOCK_ARCHIVE.name, home::native(&a))
                    .env(PADDOCK_ARCHIVE_TO.name, home::native(&d))
            }
        } else {
            ToolCall::new("tar").args(["-xzf", a.as_str(), "-C", d.as_str()])
        };
        match self.run(&call) {
            Ok(r) if r.success => Ok(()),
            Ok(r) => {
                let t = tail(&r.stderr, TAIL_LINES);
                self.say(t);
                Err(self.fail(error_line(
                    &format!("cannot unpack the sccache download ({}).", r.how),
                    "rerun the job; if it repeats, check the archive tool on the runner.",
                )))
            }
            Err(e) => Err(self.fail(error_line(
                &format!("cannot unpack the sccache download: {e}"),
                "install the archive tool on the runner.",
            ))),
        }
    }

    // ---- 2. configure ------------------------------------------------------------------------------------------------

    fn configure(&mut self, args: &SetupRustArgs) -> Phase {
        // The pinned copy first (the install added it to PATH for later steps only), then PATH.
        let Some(sccache) = self.find("sccache", &[self.pinned_dir()]) else {
            self.say("::warning::sccache is not available on this runner; building without the compile cache.");
            return Ok(());
        };
        let endpoint = self.get(PADDOCK_SCCACHE_REDIS_ENDPOINT.name).unwrap_or("").to_string();
        // The runner masks it in every later line of the job too (the variable reaches $GITHUB_ENV).
        if let Some(pw) = endpoint_password(&endpoint)
            && self.get("GITHUB_ACTIONS") == Some("true")
        {
            self.say(format!("::add-mask::{pw}"));
        }
        let backend = match choose_backend(&args.sccache_backend, &endpoint, &args.sccache_redis_db) {
            Ok(b) => b,
            Err(line) => return Err(self.fail(line)),
        };
        // CI's own server: a host may run a developer's sccache on the default port 4226 with its own backend, so the job's own server
        // listens where only this job looks (a socket in the job's folder, or a free port): a concurrent job's start or stats never
        // takes this job's server away, and two jobs on one network never share a number (run 10728).
        // The cache must slow a build down, never fail it: no address is the same plain uncached job as a server that did not start.
        let listen = match self.endpoint() {
            Ok(e) => e,
            Err(why) => {
                self.say(format!("::warning::{why}"));
                self.summary_line("- sccache: OFF (no-address); this job built without the compile cache");
                return self.append("GITHUB_ENV", &[format!("{STATE_VAR}=off:no-address")]);
            }
        };
        // `settings` go to $GITHUB_ENV (every later step); `server_settings` only to the server's own start. They differ for S3: the
        // chain, the bucket and the keys belong to the server alone.
        let mut settings: Vec<(String, String)> = Vec::new();
        let mut server_settings: Option<Vec<(String, String)>> = None;
        // The timeout guard's port and log (S3 only; `ci sccache-stats` stops it and prints its log).
        let mut guard_port: Option<u16> = None;
        // The S3 keys, for the server's start only: never in `settings`, which go to $GITHUB_ENV.
        let mut s3_keys: Vec<(String, String)> = Vec::new();
        match &backend {
            Backend::Redis { endpoint, db } => {
                settings.push(("SCCACHE_REDIS_ENDPOINT".into(), endpoint.clone()));
                settings.push(("SCCACHE_REDIS_DB".into(), db.clone()));
                self.say(format!("sccache: shared backend {} db {db}", shown_endpoint(endpoint)));
            }
            Backend::Local => {
                let (dir, size, _) = self.local_cache()?;
                settings.push(("SCCACHE_DIR".into(), dir.clone()));
                settings.push(("SCCACHE_CACHE_SIZE".into(), size));
                self.say(format!("sccache: local disk {dir}"));
            }
            Backend::S3 => {
                let (plain_dir, size, tier) = self.local_cache()?;
                // The S3 level's local disk is a sibling folder of the job's own: entries backfilled from S3 never reach the
                // plain folder that release builds and jobs without S3 read (review of 534918839, P2: cache poisoning), and no
                // other lane can reach it (ADR 0111).
                let dir = tier;
                if let Err(e) = std::fs::create_dir_all(&dir) {
                    return Err(self.fail(error_line(
                        &format!("cannot make the sccache folder {dir}: {e}."),
                        "check the disk of the runner.",
                    )));
                }
                let level = S3Ci::from_vars(&CtxVars(&self.ctx), self.os(), std::env::consts::ARCH)
                    .and_then(|s3| self.health(&s3).map(|()| s3))
                    .and_then(|s3| self.start_guard(&s3).map(|g| (s3, g)));
                match level {
                    Ok((real, guard)) => {
                        // sccache talks to the guard on 127.0.0.1, which cuts a request the store does not answer (ci_s3_guard.rs).
                        let s3 = S3Ci {
                            endpoint: format!("127.0.0.1:{}", guard.port),
                            ssl: false,
                            ..real.clone()
                        };
                        guard_port = Some(guard.port);
                        let guard_env = [
                            (PADDOCK_S3_GUARD_PORT.name.to_string(), guard.port.to_string()),
                            (PADDOCK_S3_GUARD_LOG.name.to_string(), guard.log),
                        ];
                        // Gitea masks secrets it passes itself; masking them again here also covers a value reaching the step another way.
                        if self.get("GITHUB_ACTIONS") == Some("true") {
                            self.say(format!("::add-mask::{}", s3.key.0.expose()));
                            self.say(format!("::add-mask::{}", s3.key.1.expose()));
                        }
                        s3_keys.push(("AWS_ACCESS_KEY_ID".into(), s3.key.0.expose().to_string()));
                        s3_keys.push(("AWS_SECRET_ACCESS_KEY".into(), s3.key.1.expose().to_string()));
                        self.say(format!(
                            "sccache: local disk {dir}, then S3 bucket {} at {} (through the timeout guard on {}) under {} (credentials configured)",
                            s3.bucket, real.endpoint, s3.endpoint, s3.prefix
                        ));
                        let error_log = self.temp_base().join("sccache-error.log").display().to_string();
                        let mut full = s3_server_settings(&s3, &dir, &size);
                        // The server writes its errors into the job's temp folder, so `sccache-stats` can show them (ER-27).
                        full.push(("SCCACHE_ERROR_LOG".into(), error_log.clone()));
                        server_settings = Some(full);
                        settings.extend(s3_build_settings(&dir, &size, &error_log));
                        settings.extend(guard_env.iter().cloned());
                    }
                    Err(off) => {
                        self.say(format!(
                            "::{}::sccache: {}; this job uses its local disk cache only. Next: docs/research/2026-11-19-sccache.md, section 8.",
                            if off.warn { "warning" } else { "notice" },
                            off.why
                        ));
                        settings.push(("SCCACHE_DIR".into(), plain_dir.clone()));
                        settings.push(("SCCACHE_CACHE_SIZE".into(), size));
                    }
                }
            }
        }
        // The checkout and the build folder are per slot or per job (a random work folder in a container), so a workspace crate's key
        // changed with every slot flip and the hit rate was 0%: sccache 0.20 strips these bases from every path in a Rust key
        // (`SCCACHE_BASEDIRS`), and keeps the manifest paths verbatim for the crates that bake them in (local_sccache::basedir_vars).
        // The server reads them at its start and each compile reads the verbatim list, so they go to both.
        let roots: Vec<String> = [PADDOCK_WORKSPACE.name, "GITHUB_WORKSPACE", PADDOCK_BUILD_FOLDER.name]
            .iter()
            .filter_map(|k| self.path_var(k))
            .collect();
        let basedirs = paddock_ci_config::settings::sccache::basedir_vars(&roots, self.ctx.windows);
        if let Some((k, v)) = basedirs.first() {
            self.say(format!(
                "sccache: base directories {v} ({k}; the same source at another slot or work folder hits the same entry)"
            ));
        }
        settings.extend(basedirs.iter().cloned());
        if let Some(full) = server_settings.as_mut() {
            full.extend(basedirs);
        }
        // The client's start wait (SERVER_STARTUP_TIMEOUT_MS): the server's own start and every later client of the job read it.
        let conf = self.temp_base().join("paddock-sccache.toml");
        match std::fs::write(&conf, server_conf_text()) {
            Ok(()) => {
                let kv = ("SCCACHE_CONF".to_string(), conf.display().to_string());
                settings.push(kv.clone());
                if let Some(full) = server_settings.as_mut() {
                    full.push(kv);
                }
            }
            Err(e) => self.say(format!(
                "::warning::sccache: cannot write its config {} ({e}); the client keeps its 10 s start wait.",
                conf.display()
            )),
        }
        let secret = endpoint
            .rsplit_once('@')
            .map(|(userinfo, _)| userinfo.to_string())
            .unwrap_or_default();
        let password = endpoint_password(&endpoint).unwrap_or_default();
        let job_env = self.ctx.env_snapshot();
        let call = |a: &str| {
            let c = ToolCall::new(sccache.to_string_lossy())
                .args([a])
                .env(listen.env().0, listen.env().1)
                .secret(secret.clone())
                .secret(password.clone());
            let c = pass_sccache(c, &job_env);
            // One shared way to start a server that may serve S3 (local_sccache.rs, also the agents' server).
            let s3 = !s3_keys.is_empty();
            server_env(c, server_settings.as_deref().unwrap_or(&settings), s3, JOBS_SERVER, &s3_keys)
        };
        let version = self.run(&call("--version")).and_then(answer);
        if let Some(v) = self.or_say(version, "sccache's version is not known") {
            self.say(v.trim());
        }
        // A server left on this port by an earlier job would keep that job's backend: start it fresh with this job's settings. With no
        // server there the call fails, which is as good and is shown; one that could not run or did not end says nothing about a server.
        let stop = |step: &mut Self| {
            let stopped = sccache_answer::stopped(step.run(&call("--stop-server")));
            if let Some(said) = stopped.said {
                step.say(said);
            }
            step.or_say(
                stopped.not_known.map_or(Ok(()), Err),
                "whether an sccache server is left on this job's address is not known",
            );
        };
        stop(self);
        // Two tries: a slow storage check at the start (run 9274) is not a reason to build uncached.
        let mut cause = "start-failed-twice";
        let mut answers = false;
        for attempt in 0..2 {
            if attempt == 1 {
                self.say("sccache: the server did not start; stopping it and starting it once more.");
                stop(self);
            }
            let log = self
                .temp_base()
                .join(format!("paddock-sccache-start-{}-{}.log", std::process::id(), nanos()));
            let started = start_server(call, &log, |c| self.run(c));
            let up = matches!(&started, Ok(r) if r.success);
            // `--start-server` can end well and its server be gone a moment later: only numbers of a server are an answer.
            let answer = up.then(|| sccache_answer::ask(|more| self.run(&call(sccache_answer::QUESTION).args(more))));
            answers = matches!(answer, Some(Answer::Numbers(_)));
            if answers {
                break;
            }
            cause = match answer {
                None => "start-failed-twice",
                Some(Answer::NotKnown(_)) => "answer-not-known",
                Some(_) => "no-answer-after-start",
            };
            match started {
                Ok(r) if r.success => {}
                Ok(r) => self.say(tail(&r.stderr, TAIL_LINES)),
                Err(why) => self.say(format!("sccache: the server could not be started: {why}")),
            }
            match answer {
                Some(Answer::NoServer) => self.say("sccache: the server started, and now nobody answers."),
                Some(Answer::NotKnown(why)) => self.say(format!("sccache: whether the server answers is not known: {why}")),
                _ => {}
            }
        }
        if !answers {
            // The cache must slow a build down, never fail it: RUSTC_WRAPPER and the port stay unset (plainly uncached, never half
            // wired) and the state says why, so the stats step reports "not measured" instead of asking some other server.
            stop(self);
            if let Some(port) = guard_port {
                crate::ci_s3_guard::stop(port);
            }
            self.say(format!(
                "::warning::the sccache server did not start ({cause}); the build runs without the compile cache."
            ));
            self.summary_line(&format!("- sccache: OFF ({cause}); this job built without the compile cache"));
            return self.append("GITHUB_ENV", &[format!("{STATE_VAR}=off:{cause}")]);
        }
        // sccache itself is the wrapper, never a script around it (Windows starts a .cmd through cmd.exe, whose 8191-character
        // command line rustc's arguments for a large crate exceed). Cached builds are not incremental.
        let windows = self.os() == "Windows";
        let incremental = wants_incremental(self.get(PADDOCK_BUILD_FOLDER_KEPT.name), release_run(&CtxVars(&self.ctx)).is_some());
        if incremental {
            self.say("setup-rust: the build folder is kept between runs, so cargo builds incrementally (CARGO_INCREMENTAL=1, sccache lets it through).");
        }
        // The start call has them too ([`server_env`]); with the store the settings hold them already ([`s3_build_settings`]).
        if server_settings.is_none() {
            settings.extend(survival_vars(false, JOBS_SERVER));
        }
        self.append("GITHUB_ENV", &env_lines(&listen, &settings, windows, incremental))
    }

    /// The S3 store's health check: an HTTP GET that answers 2xx within curl's own limits ([`S3_HEALTH_CONNECT`], [`S3_HEALTH_MAX`]).
    /// A store that accepts a connection and then hangs (or answers an error) is not used: this job runs on its local disk alone.
    fn health(&mut self, s3: &S3Ci) -> Result<(), S3Off> {
        let url = s3_health_url(s3.ssl, &s3.endpoint);
        let ran = self.run(&s3_health_call(&url));
        s3_health_verdict(&url, ran).map_err(|why| S3Off { warn: true, why })?;
        self.write_probe(s3);
        Ok(())
    }

    /// A signed PUT of [`S3_WRITE_PROBE_BYTES`] under the job's prefix, then its DELETE: sccache's own startup check puts 13 bytes, which a
    /// store over its quota still accepts, so this is where a refusal of real writes shows at the start (ER-27). A refusal is a warning,
    /// never a stop: reads still help, and `sccache-stats` says the same at the end. The key goes to curl's standard input only.
    fn write_probe(&mut self, s3: &S3Ci) {
        use paddock_proc::{Limits, run_bounded_with_input};
        let scheme = if s3.ssl { "https" } else { "http" };
        let url = format!(
            "{scheme}://{}/{}/{}/.paddock-write-probe-{}",
            s3.endpoint,
            s3.bucket,
            s3.prefix,
            std::process::id()
        );
        let body = self.temp_base().join(format!("s3-write-probe-{}", std::process::id()));
        let made = std::fs::write(&body, vec![0u8; S3_WRITE_PROBE_BYTES]);
        if self
            .or_say(
                made,
                "sccache: whether the S3 store takes writes is not known, its probe could not be made",
            )
            .is_none()
        {
            return;
        }
        let key = (s3.key.0.expose(), s3.key.1.expose());
        let curl = |config: String| {
            let mut cmd = paddock_proc::command("curl");
            cmd.args(["-q", "-K", "-"]);
            run_bounded_with_input(cmd, config.into_bytes(), Limits::hang_guarded())
        };
        let write = format!("a write of {} KiB", S3_WRITE_PROBE_BYTES / 1024);
        let asked = |body: Option<&Path>| {
            let what = if body.is_some() { &write } else { "its removal" };
            match curl(s3_write_probe_config(&url, key, body)) {
                Ok(out) => match out.stdout().text() {
                    Ok(text) => s3_write_probe_verdict(what, &text),
                    Err(cut) => WriteProbe::NotKnown(cut.to_string()),
                },
                Err(e) => WriteProbe::NotKnown(format!("curl could not be run for {what}: {e}")),
            }
        };
        let verdict = asked(Some(&body));
        done_with(&body);
        let removed = matches!(verdict, WriteProbe::Took).then(|| asked(None));
        self.say(write_probe_line(&verdict, removed.as_ref(), &url, &s3.bucket));
    }

    /// Starts the timeout guard in front of the store ([`crate::ci_s3_guard`]): detached, so it outlives this step; its port comes on
    /// its standard output. No guard, no S3: the job runs on its local disk alone (a store that hangs would hold its compiles).
    fn start_guard(&mut self, s3: &S3Ci) -> Result<GuardStarted, S3Off> {
        let off = |why: String| S3Off { warn: true, why };
        if s3.ssl {
            return Err(off(
                "the timeout guard in front of the S3 store speaks http only, and the endpoint is https".to_string(),
            ));
        }
        let exe = crate::tool_cache::self_exe().map_err(|e| off(format!("the timeout guard cannot find this program to start it: {e}")))?;
        let log = self.temp_base().join("s3-guard.log").display().to_string();
        let mut child =
            spawn_s3_guard(&exe, &s3.endpoint, &log).map_err(|e| off(format!("the timeout guard could not be started: {e}")))?;
        let line = crate::slots::first_line(child.stdout.take(), GUARD_START);
        let port = line.and_then(|l| match l.trim().strip_prefix("PORT ").map(|p| p.trim().parse::<u16>()) {
            Some(Ok(port)) => Ok(port),
            _ if l.is_empty() => Err("ended without naming its port".to_string()),
            _ => Err(format!("named no port but said {:?}", l.trim())),
        });
        match port {
            Ok(port) => {
                // The guard lives on by itself; reap nothing, wait for nothing.
                drop(child);
                Ok(GuardStarted { port, log })
            }
            Err(why) => {
                let left = crate::slots::stop(&mut child).map_or_else(|e| format!(", and {e}"), |()| String::new());
                Err(off(format!("the timeout guard {why}{left}")))
            }
        }
    }

    /// The local disk cache: a job slot's own folder with its share of the budget, on every OS (ADR 0111). On Linux the slot is
    /// a lane of the host's kept mount: the folder is `<mount>/sccache-<lane>`, never the mount itself, because sccache's LRU
    /// evicts any file below its folder, whoever put it there, and two sccache servers on one folder race ("The local storage only
    /// supports a single sccache server at a time", sccache docs/Local.md). A container without the mount keeps the cache in the
    /// job (with a notice), never in a folder another job can see.
    fn local_cache(&mut self) -> Result<(String, String, String), i32> {
        let (dir, size, tier) = if self.os() == "Linux" {
            let mount = self.path_var(PADDOCK_SCCACHE_MOUNT.name).unwrap_or_else(|| "/sccache".to_string());
            let own = |s: &mut Self, why: &str| {
                let temp = s.path_var("RUNNER_TEMP").unwrap_or_else(|| "/tmp".to_string());
                s.say(format!("::warning::{why}; the compile cache lives and dies with the job."));
                s.say(format!("sccache: this job has no lane ({})", seen_by_the_job()));
                let plain = format!("{temp}/sccache");
                let tier = s3_tier_of(&plain);
                (plain, "20G".to_string(), tier)
            };
            if release_run(&CtxVars(&self.ctx)).is_some() {
                // ADR 0085: a release or tag run reads and writes nothing kept that a branch job can write: no lane, no cargo downloads
                // linked from the mount, a folder of the job (what the shell step did, review of 90480eafdc P1-1).
                own(
                    self,
                    "a release or tag build keeps no compile cache a branch job can write (ADR 0085)",
                )
            } else {
                match there(write_try(Path::new(&mount))) {
                    There::No => own(self, "no /sccache mount in this container"),
                    There::NotKnown(why) => own(self, &format!("this job cannot write to {mount} ({why})")),
                    There::Yes(()) => match self.lane(&mount) {
                        Ok(lane) => {
                            self.keep_cargo_downloads(&mount, &lane);
                            (
                                lane_sccache_dir(&mount, &lane),
                                LANE_SCCACHE_SIZE.to_string(),
                                lane_s3_dir(&mount, &lane),
                            )
                        }
                        Err(why) => {
                            self.summary_line(&format!("- sccache lane: NOT taken ({why}); job-private folder"));
                            own(self, &format!("no lane of {mount} could be taken ({why})"))
                        }
                    },
                }
            }
        } else {
            // sccache's local storage "only supports a single sccache server at a time" (docs/Local.md): one folder per slot.
            let dir = self.isolation(&["path", "sccache"])?;
            let slots = self.isolation(&["slots"])?;
            let slots = self.or_say(
                slots.parse(),
                &format!("the number of slots {slots:?} is no number, so it counts as 1"),
            );
            let asked = self
                .get(PADDOCK_CI_SCCACHE_GB.name)
                .filter(|t| !t.is_empty())
                .map(|t| (t.to_string(), t.parse()));
            let total = asked.map_or(Some(HOST_SCCACHE_GB), |(text, gb)| {
                self.or_say(
                    gb,
                    &format!("{} is {text:?}, so {HOST_SCCACHE_GB} GB hold", PADDOCK_CI_SCCACHE_GB.name),
                )
            });
            let size = slot_cache_size(total.unwrap_or(HOST_SCCACHE_GB), slots.unwrap_or(1));
            let dir = paddock_env::winpath::from_git_bash(&dir, home::os_of(self.ctx.windows));
            let tier = s3_tier_of(&dir);
            (dir, size, tier)
        };
        if let Err(e) = std::fs::create_dir_all(&dir) {
            return Err(self.fail(error_line(
                &format!("cannot make the sccache folder {dir}: {e}."),
                "check the disk of the runner.",
            )));
        }
        let (dir, tier) = if self.os() == "Windows" {
            (home::native(&dir), home::native(&tier))
        } else {
            (dir, tier)
        };
        Ok((dir, size, tier))
    }

    /// Keeps Cargo's downloaded crates and index in the lane's folder `<mount>/cargo-<lane>` and links the job's `$CARGO_HOME/registry`
    /// folders to it ([`crate::ci_cargo_downloads`]), then logs the one `cargo-downloads:` line and the summary line. A failure is a
    /// warning: the job downloads as it did, it never fails for a cache (ER-33: the line says `not measured`).
    fn keep_cargo_downloads(&mut self, mount: &str, lane: &str) {
        let Some(cargo_home) = self
            .path_var("CARGO_HOME")
            .or_else(|| self.path_var("HOME").map(|h| format!("{h}/.cargo")))
        else {
            self.say("cargo-downloads: not measured (neither CARGO_HOME nor HOME is set); this job downloads into the container.");
            return;
        };
        let dir = crate::ci_cargo_downloads::lane_cargo_dir(mount, lane);
        let home = self.path_var("HOME").map(PathBuf::from);
        // The hashes every lockfile of the checkout names: a kept crate is used only when it matches one (ER-51).
        let workspace = self
            .path_var("GITHUB_WORKSPACE")
            .map(PathBuf::from)
            .map_or_else(std::env::current_dir, Ok);
        let read = workspace
            .map_err(|why| format!("GITHUB_WORKSPACE is not set and the current folder is not known: {why}"))
            .and_then(|w| crate::ci_cargo_downloads::lock_checksums(&w).map(|found| (w, found)));
        let (workspace, (expected, lockfiles)) = match read {
            Ok(found) => found,
            Err(why) => return self.downloads_not_kept(lane, &format!("which crates the lockfiles name is not known: {why}")),
        };
        self.say(format!(
            "cargo-downloads: {} crate hashes from {lockfiles} Cargo.lock file(s) below {}",
            expected.len(),
            workspace.display()
        ));
        if lockfiles == 0 {
            // Nothing can be verified, so nothing is linked and the lane's folder is left as it is (never wiped for want of a lockfile).
            self.say(format!(
                "::warning::cargo-downloads: no Cargo.lock below {} (GITHUB_WORKSPACE, else the current folder): the kept crates cannot be checked, so none is used and the folder is not linked; this job downloads into the container.",
                workspace.display()
            ));
            self.summary_line(&format!(
                "- cargo downloads (lane {lane}): NOT kept (no Cargo.lock below {})",
                workspace.display()
            ));
            return;
        }
        match crate::ci_cargo_downloads::keep(
            Path::new(mount),
            Path::new(&dir),
            Path::new(&cargo_home),
            crate::ci_cargo_downloads::CAP_BYTES,
            home.as_deref(),
            &expected,
        ) {
            Ok(report) => {
                self.say(report.line(lane, &dir));
                self.summary_line(&report.summary(lane));
            }
            Err(why) => self.downloads_not_kept(lane, &why),
        }
    }

    /// Says why this job uses no kept crates.
    fn downloads_not_kept(&mut self, lane: &str, why: &str) {
        self.say(format!(
            "::warning::cargo-downloads: not measured ({why}); this job downloads into the container."
        ));
        self.summary_line(&format!("- cargo downloads (lane {lane}): NOT kept ({why})"));
    }

    /// One line for the job summary (`$GITHUB_STEP_SUMMARY`), where a notice alone would scroll away; a missing file is not an error.
    fn summary_line(&mut self, text: &str) {
        if self.get("GITHUB_STEP_SUMMARY").is_some() {
            // `append` has said it; the page is for reading, and nothing is decided by it
            if self.append("GITHUB_STEP_SUMMARY", &[text.to_string()]).is_err() {}
        }
    }

    /// Removes what older-style jobs left at the mount's root (see [`legacy_mount_entries`]), once a lane is held, and says what it
    /// removed. Only a folder untouched for [`LEGACY_IDLE`] goes (a job of the old design still running keeps its folders young), and
    /// never `lanes/` or `sccache-*`, which are not in the list. A refusal or failure is a warning: the cache must slow a build
    /// down, never fail it.
    fn clean_legacy_mount(&mut self, mount: &str) {
        let root = Path::new(mount);
        let home_dir = self.path_var("HOME").map(PathBuf::from);
        let mut removed = Vec::new();
        for name in legacy_mount_entries() {
            let path = root.join(&name);
            // conformance: dropped-error — `legacy_is_idle` looks at it again in the next step, and says what it can't see
            if std::fs::symlink_metadata(&path).is_ok_and(|m| !m.is_dir()) {
                continue;
            }
            // One that is gone counts as idle: it can have left a rest, which the removal takes.
            match legacy_is_idle(&path) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(why) => {
                    self.say(format!(
                        "::warning::sccache: the old {} stays, because it is not known whether a job uses it: {why}. Next: make it readable, or delete it when no job runs.",
                        path.display()
                    ));
                    continue;
                }
            }
            match crate::safe_remove::remove_in_mount(root, &path, home_dir.as_deref()) {
                Ok(true) => removed.push(name),
                Ok(false) => {}
                Err(e) => self.say(format!(
                    "::warning::sccache: could not remove the old {} ({e}); it stays.",
                    path.display()
                )),
            }
        }
        if !removed.is_empty() {
            self.say(format!(
                "sccache: removed what older jobs left at the root of {mount} (idle for a day or more): {}",
                removed.join(", ")
            ));
        }
    }

    /// The job's lane on a Linux host: the slot an earlier step took (`PADDOCK_CI_SLOT`), else one taken now from the mount's
    /// `lanes/` folder with the same slot holder the host runners use (`dev ci slot`), and recorded in `$GITHUB_ENV` so every later
    /// step of the job keeps it. The holder lives until the job's folder (`RUNNER_TEMP`) is gone.
    fn lane(&mut self, mount: &str) -> Result<String, String> {
        if let Some(s) = self.get(PADDOCK_CI_SLOT.name).filter(|s| home::valid_slot(s)) {
            return Ok(s.to_string());
        }
        let owner = self.path_var("RUNNER_TEMP").ok_or("RUNNER_TEMP is not set")?;
        let args = crate::slots::AcquireArgs::new(LANE_BOUND, PathBuf::from(&owner), Path::new(mount).join("lanes"));
        let report = crate::slots::acquire(&args).map_err(|e| format!("{e}"))?;
        let slot = report.json()["slot"]
            .as_str()
            .map(str::to_string)
            .ok_or("the slot tool named no slot")?;
        let token = report.json()["token"].as_str().ok_or("the slot tool named no token")?.to_string();
        // A failed write is not dropped: the later steps would not know the lane, so this job does not use it.
        let mut env_lines = vec![
            format!("PADDOCK_CI_SLOT={slot}"),
            format!("PADDOCK_CI_LANE_ROOT={mount}/lanes"),
            format!("PADDOCK_CI_LANE_TOKEN={token}"),
        ];
        if let Some(lock) = report.json()["lock"].as_str() {
            env_lines.push(format!("PADDOCK_CI_LANE_LOCK={lock}"));
        }
        self.append("GITHUB_ENV", &env_lines)
            .map_err(|_| format!("the lane {slot} could not be recorded in GITHUB_ENV (the error is above)"))?;
        self.say(format!("sccache: this job holds lane {slot} on {mount} ({})", seen_by_the_job()));
        self.clean_legacy_mount(mount);
        Ok(slot)
    }

    // ---- 3. Tauri libraries ------------------------------------------------------------------------------------------

    fn tauri_linux_deps(&mut self) -> Phase {
        let sudo = self.find("sudo", &[]);
        let apt = |args: &[&str]| {
            let c = match &sudo {
                Some(s) => ToolCall::new(s.to_string_lossy()).args(["apt-get"]),
                None => ToolCall::new("apt-get"),
            };
            c.args(args.iter().copied())
                .pass(NETWORK_ENV.iter().copied())
                .pass(["DEBIAN_FRONTEND"])
                .output(Output::Stream)
                .builds()
        };
        let mut install = vec!["install", "-y"];
        install.extend(TAURI_LINUX_PACKAGES);
        for call in [apt(&["update"]), apt(&install)] {
            match self.run(&call) {
                Ok(r) if r.success => {}
                Ok(r) => {
                    return Err(self.fail(error_line(
                        &format!("`{}` failed ({}); its output is above.", call.display(), r.how),
                        "rerun the job; if it repeats, check the container image's package sources.",
                    )));
                }
                Err(e) => return Err(self.fail(error_line(&e, "use the Paddock CI image, which has apt-get."))),
            }
        }
        Ok(())
    }
}

/// `dev ci setup-rust` for the real process. Returns the exit code.
pub fn run(args: &SetupRustArgs, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let mut ctx = match Ctx::here(env, None) {
        Ok(ctx) => ctx,
        Err(stop) => return ci_isolation::said(stop, &mut Sinks { out, err }),
    };
    ctx.windows |= ctx.get(PADDOCK_CI_ASSUME_WINDOWS.name) == Some("1");
    run_with(ctx, args, out, err)
}

/// The command over an explicit context (tests).
pub fn run_with(ctx: Ctx, args: &SetupRustArgs, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let mut step = Step {
        ctx,
        io: Sinks { out, err },
    };
    let result = step
        .phase("install sccache", Step::install)
        .and_then(|()| step.phase("configure sccache", |s| s.configure(args)))
        .and_then(|()| {
            if step.os() == "Linux" && args.tauri_linux_deps == "true" {
                step.phase("Linux libraries for Tauri", Step::tauri_linux_deps)
            } else {
                Ok(())
            }
        });
    match result {
        Ok(()) => 0,
        Err(code) => code,
    }
}

/// What a program printed when it ended well, or why there is no answer.
fn answer(ran: crate::ci_tool::Ran) -> Result<String, String> {
    if ran.success {
        return ran.stdout;
    }
    let said = tail(&ran.stderr, TAIL_LINES);
    Err(format!("it ended with {}. {}", ran.how, said.trim()).trim_end().to_string())
}

/// Makes a file's name this attempt's own.
fn nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        // With a clock before 1970 the process number in the name is enough
        .unwrap_or(0)
}

pub(crate) fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// `[ -x path ]` for a file: it exists and (Unix) has an execute bit.
fn is_executable(p: &Path) -> bool {
    // conformance: dropped-error — like the shell's `-x`: one that can't be looked at can't be started either, and the caller says what is missing
    let Ok(m) = std::fs::metadata(p) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        m.is_file() && m.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        m.is_file()
    }
}

fn make_executable(p: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755))
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        Ok(())
    }
}

/// Makes a file in `dir` and removes it at once.
///
/// # Errors
/// This process can't make one: there is no such folder, or it is read-only or full.
fn write_try(dir: &Path) -> std::io::Result<()> {
    let probe = dir.join(format!(".paddock-write-probe-{}-{}", std::process::id(), nanos()));
    drop(std::fs::OpenOptions::new().write(true).create_new(true).open(&probe)?);
    done_with(&probe);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A job without work for its whole life keeps its server, and with it the numbers that its last step reads.
    #[test]
    fn a_jobs_server_ends_by_itself_and_not_before_its_job_can() {
        let IdleEnd::AfterSecs(secs) = JOBS_SERVER else {
            panic!("it never ends");
        };
        assert!(secs > crate::slots::RUNNER_JOB_TIMEOUT_SECS, "{secs}");
    }

    /// Without the lockfiles every kept crate would look like one that nothing names, and those are removed.
    #[test]
    fn the_kept_crates_stay_when_the_lockfiles_cannot_be_read() {
        let d = tempfile::tempdir().unwrap();
        let at = |p: &str| d.path().join(p).display().to_string();
        let mount = at("sccache");
        let lane = crate::ci_cargo_downloads::lane_cargo_dir(&mount, "l1");
        let kept = Path::new(&lane).join("registry/cache/index.crates.io-x/a-1.0.0.crate");
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        std::fs::write(&kept, "a").unwrap();
        // A file is no checkout.
        std::fs::write(at("checkout"), "").unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        Step {
            ctx: crate::ci_isolation::testkit::ctx(&[("CARGO_HOME", &at("cargo")), ("GITHUB_WORKSPACE", &at("checkout"))]),
            io: Sinks {
                out: &mut out,
                err: &mut err,
            },
        }
        .keep_cargo_downloads(&mount, "l1");
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains("which crates the lockfiles name is not known: cannot read"), "{out}");
        assert!(paddock_testkit::path::is_file(&kept));
    }

    /// The guard serves until the job ends, so it must not hold what the step that started it was given (review N1): the step has the
    /// download token, the runner's token and the store's keys, and any process of the same user can read a live one's environment.
    #[test]
    fn the_s3_guard_never_holds_a_credential_of_the_step_that_started_it() {
        let d = tempfile::tempdir().unwrap();
        let guard = paddock_testkit::StandIn::new(d.path(), "guard")
            .records_env(&crate::child_env::planted::names())
            .stdout("PORT 1")
            .install()
            .unwrap();
        let mut env = paddock_testkit::env_lock();
        crate::child_env::planted::plant(&mut env, d.path());
        let mut child = spawn_s3_guard(guard.program(), "store.invalid:1", "guard.log").unwrap();
        assert!(child.wait().unwrap().success());
        crate::child_env::planted::assert_seen(&guard, &[], d.path());
    }

    /// The job's sccache server gets its settings and cargo's, and no registry token: it lives until the job ends.
    #[test]
    fn the_sccache_server_gets_its_settings_and_no_registry_token() {
        let env: HashMap<String, String> = [
            "CARGO_HOME",
            "CARGO_REGISTRIES_DECRYP7_TOKEN",
            "RUSTUP_HOME",
            "SCCACHE_DIR",
            "PADDOCK_DEV_TOKEN",
        ]
        .map(|k| (k.to_string(), "planted-dummy".to_string()))
        .into();
        let got: Vec<String> = pass_sccache(ToolCall::new("sccache"), &env)
            .child_env(&env)
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        assert_eq!(got, ["CARGO_HOME", "RUSTUP_HOME", "SCCACHE_DIR"]);
    }

    #[test]
    fn every_runner_class_has_its_pin_and_others_have_none() {
        assert_eq!(pin_for("Linux", "x86_64").unwrap().target, "x86_64-unknown-linux-musl");
        assert_eq!(pin_for("Linux", "arm64"), pin_for("Linux", "aarch64"));
        assert_eq!(pin_for("macOS", "aarch64").unwrap().target, "aarch64-apple-darwin");
        assert_eq!(pin_for("macOS", "arm64"), pin_for("macOS", "aarch64"));
        assert_eq!(pin_for("Windows", "x86_64").unwrap().ext, "zip");
        for (os, arch) in [("macOS", "x86_64"), ("Windows", "aarch64"), ("FreeBSD", "x86_64"), ("", "")] {
            assert_eq!(pin_for(os, arch), None, "{os} {arch}");
        }
        for (os, arch) in [("Linux", "x86_64"), ("Linux", "aarch64"), ("macOS", "arm64"), ("Windows", "x86_64")] {
            let p = pin_for(os, arch).unwrap();
            assert!(p.sha256.len() == 64 && p.sha256.bytes().all(|b| b.is_ascii_hexdigit()), "{os}");
        }
    }

    #[test]
    fn the_backend_is_local_unless_redis_is_asked_for_or_auto_has_an_endpoint() {
        assert_eq!(choose_backend("local", "redis://h:6379", ""), Ok(Backend::Local));
        assert_eq!(choose_backend("auto", "", ""), Ok(Backend::Local));
        let redis = |db: &str| Backend::Redis {
            endpoint: "redis://h:6379".into(),
            db: db.into(),
        };
        assert_eq!(choose_backend("auto", "redis://h:6379", ""), Ok(redis("5")));
        assert_eq!(choose_backend("redis", "redis://h:6379", "7"), Ok(redis("7")));
        let bad = choose_backend("disk", "", "").unwrap_err();
        assert!(
            bad.starts_with("::error::sccache-backend must be auto, redis, local or s3 (got 'disk')"),
            "{bad}"
        );
        assert!(
            choose_backend("redis", "", "")
                .unwrap_err()
                .contains("sccache-backend is redis but sccache-redis-endpoint is empty")
        );
        assert!(choose_backend("", "", "").is_err(), "an empty input is refused, as in the shell");
    }

    fn vars(pairs: &[(&str, &str)]) -> paddock_env::MapVars {
        pairs.iter().fold(paddock_env::MapVars::new(), |m, (k, v)| m.with(k, *v))
    }

    #[test]
    fn the_write_probe_names_the_stores_reason_and_never_the_key() {
        let quota = "<?xml version=\"1.0\"?><Error><Code>InvalidRequest</Code><Message>Bucket quota exceeded. Current usage 5, limit 5</Message></Error>\n400";
        let WriteProbe::Refused(why) = s3_write_probe_verdict("a write of 256 KiB", quota) else {
            panic!("the store said no")
        };
        assert!(
            why.contains("answered 400") && why.contains("256 KiB") && why.contains("Bucket quota exceeded. Current usage 5, limit 5"),
            "{why}"
        );
        assert_eq!(s3_write_probe_verdict("a write", "\n200"), WriteProbe::Took);
        // A store that is only slow refused nothing.
        for (told, said) in [("", "no status"), ("\n000", "no answer")] {
            assert!(
                matches!(s3_write_probe_verdict("a write", told), WriteProbe::NotKnown(why) if why.contains(said)),
                "{told:?}"
            );
        }
        let put = s3_write_probe_config("http://192.0.2.10:15000/b/p/o", ("kid", "ksecret"), Some(Path::new("probe-body")));
        assert!(
            put.contains("upload-file = \"probe-body\"") && put.contains("user = \"kid:ksecret\"") && !put.contains("DELETE"),
            "{put}"
        );
        assert!(s3_write_probe_config("http://h/b/o", ("k", "s"), None).contains("request = \"DELETE\""));
    }

    #[test]
    fn a_probe_that_may_stay_in_the_store_is_not_called_removed() {
        let line = |put: WriteProbe, removed: Option<WriteProbe>| write_probe_line(&put, removed.as_ref(), "http://h/b/o", "b");
        assert!(line(WriteProbe::Took, Some(WriteProbe::Took)).ends_with("put and removed)"));
        for stays in [
            WriteProbe::Refused("AccessDenied".into()),
            WriteProbe::NotKnown("AccessDenied".into()),
        ] {
            let said = line(WriteProbe::Took, Some(stays));
            assert!(
                said.contains("may stay in the store as http://h/b/o: AccessDenied") && !said.contains("removed"),
                "{said}"
            );
        }
        assert!(line(WriteProbe::Refused("QuotaExceeded".into()), None).contains("writes refused: QuotaExceeded"));
        assert!(line(WriteProbe::NotKnown("no answer".into()), None).contains("not known: no answer"));
    }

    /// `unknown` has its reason, and a limit that can't be read is not "no limit".
    #[test]
    fn what_a_job_cannot_see_of_its_machine_is_said_with_the_reason() {
        let d = tempfile::tempdir().unwrap();
        let cgroup = d.path().join("sys/fs/cgroup");
        std::fs::create_dir_all(&cgroup).unwrap();
        std::fs::create_dir(d.path().join("proc")).unwrap();
        let none = seen_below(d.path());
        assert!(
            none.contains("(/proc/meminfo) unknown (") && !none.contains("memory.current"),
            "{none}"
        );
        std::fs::write(d.path().join("proc/meminfo"), "MemTotal: 9 kB\nMemAvailable:   2048 kB\n").unwrap();
        std::fs::write(cgroup.join("memory.max"), "max\n").unwrap();
        std::fs::write(cgroup.join("memory.current"), "3145728\n").unwrap();
        let outer = seen_below(d.path());
        assert!(
            outer.contains("(/proc/meminfo) 2 MB (") && outer.ends_with("memory.current of this job 3 MB"),
            "{outer}"
        );
        std::fs::write(cgroup.join("memory.max"), "4194304\n").unwrap();
        assert!(seen_below(d.path()).contains("cgroup memory.max 4 MB,"));
        for file in ["memory.max", "memory.current"] {
            std::fs::remove_file(cgroup.join(file)).unwrap();
            std::fs::create_dir(cgroup.join(file)).unwrap();
        }
        let said = seen_below(d.path());
        assert!(
            said.contains("cgroup memory.max unknown (")
                && said.contains("memory.current of this job unknown (")
                && !said.contains("meminfo"),
            "{said}"
        );
    }

    fn s3_health_url_of(s3: &S3Ci) -> String {
        s3_health_url(s3.ssl, &s3.endpoint)
    }

    const S3_VARS: [(&str, &str); 4] = [
        ("PADDOCK_SCCACHE_S3_BUCKET", "sccache-paddock"),
        ("PADDOCK_SCCACHE_S3_ENDPOINT", "http://192.0.2.10:15000"),
        ("PADDOCK_SCCACHE_S3_ACCESS_KEY_ID", "test-key-id"),
        ("PADDOCK_SCCACHE_S3_SECRET_ACCESS_KEY", "test-secret"),
    ];

    /// User decision 2026-11-21: s3 is the default of the command and of the action (no Gitea variable switches it).
    #[test]
    fn the_command_defaults_to_the_s3_backend() {
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            args: SetupRustArgs,
        }
        use clap::Parser;
        assert_eq!(Cli::parse_from(["x"]).args.sccache_backend, "s3");
        assert_eq!(Cli::parse_from(["x", "--sccache-backend", "local"]).args.sccache_backend, "local");
    }

    #[test]
    fn s3_is_its_own_backend_and_has_one_key_prefix_per_runner_class() {
        assert_eq!(choose_backend("s3", "", ""), Ok(Backend::S3));
        let s3 = S3Ci::from_vars(&vars(&S3_VARS), "Windows", "x86_64").unwrap();
        assert_eq!(s3.prefix, "paddock-ci/Windows-x86_64");
        let linux = S3Ci::from_vars(&vars(&S3_VARS), "Linux", "aarch64").unwrap();
        assert_ne!(s3.prefix, linux.prefix);
        assert_eq!((s3.endpoint.as_str(), s3.ssl), ("192.0.2.10:15000", false));
    }

    #[test]
    fn the_endpoint_is_a_url_or_host_and_port_with_no_path() {
        let with = |e: &'static str| {
            let mut v = S3_VARS.to_vec();
            v[1] = ("PADDOCK_SCCACHE_S3_ENDPOINT", e);
            S3Ci::from_vars(&vars(&v), "Linux", "x86_64")
        };
        let tls = with("https://s3.example.test:443/").unwrap();
        assert_eq!((tls.endpoint.as_str(), tls.ssl), ("s3.example.test:443", true));
        assert_eq!(with("192.0.2.10:15000").unwrap().endpoint, "192.0.2.10:15000");
        for bad in ["http://192.0.2.10:15000/bucket", "192.0.2.10", "ftp://192.0.2.10:21"] {
            let off = with(bad).unwrap_err();
            assert!(off.warn && off.why.contains("http://host:port"), "{bad}: {off:?}");
        }
    }

    #[test]
    fn without_its_key_or_variables_s3_is_not_used_and_the_reason_names_no_value() {
        let without =
            |ks: &[&str]| -> Vec<(&'static str, &'static str)> { S3_VARS.iter().copied().filter(|(n, _)| !ks.contains(n)).collect() };
        // No key passed at all: a workflow not wired yet, a notice only.
        let off = S3Ci::from_vars(
            &vars(&without(&[
                "PADDOCK_SCCACHE_S3_ACCESS_KEY_ID",
                "PADDOCK_SCCACHE_S3_SECRET_ACCESS_KEY",
            ])),
            "macOS",
            "aarch64",
        )
        .unwrap_err();
        assert!(!off.warn && off.why.contains("passes no S3 key"), "{off:?}");
        for missing in [
            "PADDOCK_SCCACHE_S3_ACCESS_KEY_ID",
            "PADDOCK_SCCACHE_S3_SECRET_ACCESS_KEY",
            "PADDOCK_SCCACHE_S3_BUCKET",
            "PADDOCK_SCCACHE_S3_ENDPOINT",
        ] {
            let off = S3Ci::from_vars(&vars(&without(&[missing])), "macOS", "aarch64").unwrap_err();
            assert!(off.warn && off.why.contains(missing), "{off:?}");
            assert!(!off.why.contains("test-secret") && !off.why.contains("test-key-id"), "{off:?}");
        }
        let s3 = S3Ci::from_vars(&vars(&S3_VARS), "macOS", "aarch64").unwrap();
        assert_eq!((s3.key.0.expose(), s3.key.1.expose()), ("test-key-id", "test-secret"));
        let shown = format!("{s3:?}");
        assert!(!shown.contains("test-secret") && !shown.contains("test-key-id"), "{shown}");
    }

    #[test]
    fn the_server_gets_the_chain_and_the_job_only_the_disk() {
        let s3 = S3Ci::from_vars(&vars(&S3_VARS), "Linux", "x86_64").unwrap();
        let server = s3_server_settings(&s3, "/sccache", "20G");
        let get = |s: &[(String, String)], k: &str| s.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(
            get(&server, "SCCACHE_MULTILEVEL_CHAIN").as_deref(),
            Some("disk,s3"),
            "the local disk is level 0"
        );
        assert_eq!(
            get(&server, "SCCACHE_MULTILEVEL_WRITE_ERROR_POLICY").as_deref(),
            Some("l0"),
            "an S3 failure never fails a compile"
        );
        assert_eq!(get(&server, "SCCACHE_S3_KEY_PREFIX").as_deref(), Some("paddock-ci/Linux-x86_64"));
        // What every later step gets: no chain, no bucket, no key; the survival settings and the error log.
        let build = s3_build_settings("/sccache", "20G", "/tmp/sccache-error.log");
        let lines = env_lines(&Endpoint::Port(4227), &build, false, false).join("\n");
        for gone in [
            "MULTILEVEL",
            "SCCACHE_BUCKET",
            "SCCACHE_ENDPOINT",
            "SCCACHE_S3",
            "AWS_ACCESS",
            "AWS_SECRET",
            "test-secret",
            "test-key-id",
        ] {
            assert!(!lines.contains(gone), "`{gone}` in {lines}");
        }
        for want in [
            "SCCACHE_DIR=/sccache",
            "SCCACHE_IDLE_TIMEOUT=12600",
            "AWS_EC2_METADATA_DISABLED=true",
            "SCCACHE_ERROR_LOG=/tmp/sccache-error.log",
        ] {
            assert!(lines.contains(want), "`{want}` missing in {lines}");
        }
    }

    #[test]
    fn a_release_or_tag_run_never_reads_the_shared_cache_even_with_a_key() {
        let with = |extra: &[(&'static str, &'static str)]| {
            let mut v = S3_VARS.to_vec();
            v.extend_from_slice(extra);
            S3Ci::from_vars(&vars(&v), "macOS", "aarch64")
        };
        assert!(with(&[]).is_ok(), "the control: the same inputs on a branch run are accepted");
        // The log names the real trigger (ER-27).
        for (extra, named) in [
            (("GITHUB_REF", "refs/tags/dyno-v1.2.0"), "GITHUB_REF is refs/tags/dyno-v1.2.0"),
            (("PADDOCK_TAG_REHEARSAL", "1"), "PADDOCK_TAG_REHEARSAL=1"),
            (("PADDOCK_DEV_DOWNLOAD", "0"), "PADDOCK_DEV_DOWNLOAD=0"),
            (("PADDOCK_DEV_DOWNLOAD", "x"), "unknown value counts as 0"),
        ] {
            let off = with(&[extra]).unwrap_err();
            assert!(
                !off.warn && off.why.contains("release or tag") && off.why.contains(named),
                "{extra:?}: {off:?}"
            );
        }
        // `local` and `1` are no release (ADR 0022 amendment "local"); a job with no read token sets nothing: ./dev decides that for itself.
        for v in ["local", "1", ""] {
            assert!(
                with(&[("PADDOCK_DEV_DOWNLOAD", v)]).is_ok(),
                "PADDOCK_DEV_DOWNLOAD={v:?} is a branch run"
            );
        }
        assert!(with(&[("GITHUB_REF", "refs/heads/main")]).is_ok(), "main is not a tag");
    }

    #[test]
    fn the_health_check_is_an_http_get_of_the_stores_own_endpoint() {
        let s3 = S3Ci::from_vars(&vars(&S3_VARS), "Linux", "x86_64").unwrap();
        assert_eq!(s3_health_url(s3.ssl, &s3.endpoint), "http://192.0.2.10:15000/minio/health/live");
        let mut v = S3_VARS.to_vec();
        v[1] = ("PADDOCK_SCCACHE_S3_ENDPOINT", "https://s3.example.test:443");
        assert_eq!(
            s3_health_url_of(&S3Ci::from_vars(&vars(&v), "Linux", "x86_64").unwrap()),
            "https://s3.example.test:443/minio/health/live"
        );
    }

    #[test]
    fn an_endpoint_with_a_user_or_password_is_refused() {
        let mut v = S3_VARS.to_vec();
        v[1] = ("PADDOCK_SCCACHE_S3_ENDPOINT", "http://user:pw@192.0.2.10:15000");
        let off = S3Ci::from_vars(&vars(&v), "Linux", "x86_64").unwrap_err();
        assert!(off.warn && off.why.contains('@') && !off.why.contains("pw"), "{off:?}");
    }

    #[test]
    fn a_slot_gets_its_share_of_the_budget_and_at_least_two_gigabytes() {
        assert_eq!(slot_cache_size(HOST_SCCACHE_GB, 4), "10G");
        assert_eq!(slot_cache_size(60, 3), "20G");
        assert_eq!(slot_cache_size(3, 4), "2G");
    }

    #[test]
    fn the_clients_start_wait_is_above_the_s3_guards_stall_so_the_servers_storage_check_can_finish() {
        // The server's start runs a storage check (a GET and a PUT of `.sccache_check`); a store that hangs is cut by the guard only
        // after its stall. The client's 10 s default gave up at the same moment (run 9274), so the tolerant l0 policy never ran.
        let stall = paddock_net::stall_guard::Limits::default().stall;
        assert!(
            Duration::from_millis(SERVER_STARTUP_TIMEOUT_MS) > stall,
            "{SERVER_STARTUP_TIMEOUT_MS} ms must exceed the guard's {stall:?}"
        );
        assert_eq!(server_conf_text(), "server_startup_timeout_ms = 30000\n");
        let parsed: toml::Table = server_conf_text().parse().expect("sccache reads its config file as TOML");
        assert_eq!(
            parsed["server_startup_timeout_ms"].as_integer(),
            Some(SERVER_STARTUP_TIMEOUT_MS as i64)
        );
    }

    #[test]
    fn the_environment_lines_are_the_wrapper_then_the_settings() {
        let lines = env_lines(
            &Endpoint::Socket(Path::new("s/pd-1").join("paddock-sccache.sock")),
            &[("SCCACHE_DIR".into(), "/d".into()), ("SCCACHE_CACHE_SIZE".into(), "10G".into())],
            false,
            false,
        );
        let socket = format!("SCCACHE_SERVER_UDS={}", Path::new("s/pd-1").join("paddock-sccache.sock").display());
        assert_eq!(
            lines,
            [
                "RUSTC_WRAPPER=sccache",
                "CARGO_INCREMENTAL=0",
                "CARGO_TERM_COLOR=always",
                "SCCACHE_IGNORE_SERVER_IO_ERROR=1",
                socket.as_str(),
                "SCCACHE_DIR=/d",
                "SCCACHE_CACHE_SIZE=10G"
            ]
        );
    }

    #[test]
    fn a_kept_build_folder_builds_incrementally_and_a_fresh_one_or_a_release_pins_it_off() {
        let fresh = env_lines(&Endpoint::Port(4227), &[], false, false);
        assert!(
            fresh.contains(&"CARGO_INCREMENTAL=0".to_string()),
            "a fresh folder: sccache serves the crates, {fresh:?}"
        );
        assert!(!fresh.iter().any(|l| l.starts_with("SCCACHE_ALLOW_INCREMENTAL")), "{fresh:?}");
        let kept = env_lines(&Endpoint::Port(4227), &[], false, true);
        assert!(kept.contains(&"CARGO_INCREMENTAL=1".to_string()), "{kept:?}");
        assert!(!kept.contains(&"CARGO_INCREMENTAL=0".to_string()), "{kept:?}");
        assert!(
            kept.contains(&ALLOW_INCREMENTAL.to_string()),
            "sccache refuses an incremental compile without it: {kept:?}"
        );
        assert!(
            kept.contains(&"CARGO_TERM_COLOR=always".to_string()),
            "the other key variable stays: {kept:?}"
        );
        assert_eq!(kept[0], "RUSTC_WRAPPER=sccache");
        assert_eq!(kept.iter().filter(|l| l.starts_with("CARGO_INCREMENTAL")).count(), 1, "{kept:?}");
    }

    #[test]
    fn only_a_kept_folder_of_a_run_that_is_no_release_builds_incrementally() {
        assert!(wants_incremental(Some("1"), false));
        assert!(!wants_incremental(Some("1"), true), "a release run");
        assert!(!wants_incremental(None, false), "a fresh folder (a Linux container)");
        assert!(!wants_incremental(Some("0"), false));
    }

    // Run 8027 (job 37099): under cargo 1.100's build-dir layout, rustc for spotter_app_lib had 313 `-L dependency=` arguments, about
    // 38,000 characters; cargo fell back to an @argfile, sccache 0.19 expanded it and could not start rustc (os error 206).
    #[test]
    fn on_windows_the_wrapper_comes_with_cargos_legacy_build_dir_layout() {
        let windows = env_lines(&Endpoint::Port(4227), &[], true, false);
        assert!(
            windows.contains(&"__CARGO_TEMPORARY_BUILD_DIR_NEW_LAYOUT_OPT_OUT=1".to_string()),
            "{windows:?}"
        );
        assert_eq!(windows[0], "RUSTC_WRAPPER=sccache");
        let unix = env_lines(&Endpoint::Port(4227), &[], false, false);
        assert!(!unix.iter().any(|l| l.starts_with("__CARGO")), "{unix:?}");
    }

    #[test]
    fn the_password_of_an_endpoint_is_found_for_masking() {
        assert_eq!(endpoint_password("redis://:pw@h:6379").as_deref(), Some("pw"));
        assert_eq!(endpoint_password("redis://user:p:w@h").as_deref(), Some("p:w"));
        assert_eq!(endpoint_password("redis://token@h").as_deref(), Some("token"));
        assert_eq!(endpoint_password("redis://h:6379"), None);
        assert_eq!(endpoint_password("redis://:@h"), None);
        assert_eq!(endpoint_password(""), None);
    }

    #[test]
    fn a_password_in_the_endpoint_is_never_shown() {
        assert_eq!(shown_endpoint("redis://h:6379"), "redis://h:6379");
        assert_eq!(shown_endpoint("redis://:pw@h:6379"), "redis://***@h:6379");
        assert_eq!(shown_endpoint("redis://u:p@w@h"), "redis://***@h");
        assert_eq!(shown_endpoint(":pw@h:6379"), "***@h:6379");
    }

    /// The success path of the download, which the shell's step cannot be pointed at: a release folder (`file://`) with an
    /// archive whose checksum is the test's own pin. On a Unix runner and (by its program name) on a Windows one.
    #[cfg(unix)]
    #[test]
    fn a_download_that_matches_its_pin_is_unpacked_and_put_in_place_whole() {
        use std::os::unix::fs::PermissionsExt;
        for os in ["macOS", "Windows"] {
            let dir = tempfile::tempdir().unwrap();
            let root = paddock_env::winpath::real(dir.path()).unwrap();
            let exe = if os == "Windows" { "sccache.exe" } else { "sccache" };
            let name = format!("sccache-v{SCCACHE_VERSION}-test-target");
            let stage = root.join("stage").join(&name);
            std::fs::create_dir_all(&stage).unwrap();
            std::fs::write(stage.join(exe), "sccache 0.22.0 stand-in bytes\n").unwrap();
            let rel = root.join("rel").join(format!("v{SCCACHE_VERSION}"));
            std::fs::create_dir_all(&rel).unwrap();
            let archive = rel.join(format!("{name}.tar.gz"));
            let packed = paddock_proc::command("tar")
                .arg("-czf")
                .arg(&archive)
                .arg("-C")
                .arg(root.join("stage"))
                .arg(&name)
                .status()
                .unwrap();
            assert!(packed.success());
            let pin = Pin {
                target: "test-target",
                ext: "tar.gz",
                sha256: Box::leak(sha256_file(&archive).unwrap().into_boxed_str()),
            };
            let temp = root.join("temp");
            std::fs::create_dir_all(&temp).unwrap();
            let releases = format!("file://{}", paddock_testkit::path::text(root.join("rel")));
            let ctx = crate::ci_isolation::testkit::ctx(&[
                ("PATH", "/usr/bin:/bin"),
                ("RUNNER_OS", os),
                ("TMPDIR", temp.to_str().unwrap()),
                ("PADDOCK_SCCACHE_RELEASES", releases.as_str()),
            ]);
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let mut step = Step {
                ctx,
                io: Sinks {
                    out: &mut out,
                    err: &mut err,
                },
            };
            let dest = root.join("tools/sccache").join(SCCACHE_VERSION);
            let bin = dest.join(exe);
            assert_eq!(step.download(pin, &dest, &bin), Ok(true), "{os}: {}", String::from_utf8_lossy(&out));
            assert_eq!(std::fs::metadata(&bin).unwrap().permissions().mode() & 0o777, 0o755, "{os}");
            assert_eq!(std::fs::read_to_string(&bin).unwrap(), "sccache 0.22.0 stand-in bytes\n");
            let left: Vec<_> = std::fs::read_dir(&dest).unwrap().map(|e| e.unwrap().file_name()).collect();
            assert_eq!(left.len(), 1, "{os}: no part file is left: {left:?}");
            assert_eq!(std::fs::read_dir(&temp).unwrap().count(), 0, "{os}: the download folder is removed");
            // A wrong pin for the same archive is a mismatch, and nothing is replaced.
            let wrong = Pin {
                sha256: "0".repeat(64).leak(),
                ..pin
            };
            assert_eq!(step.download(wrong, &dest, &bin), Err(1));
            assert!(String::from_utf8_lossy(&out).contains("checksum mismatch for test-target"));
        }
    }

    #[test]
    fn the_pins_are_the_ci_images() {
        // The image installs the same release (ci-image/Dockerfile). A member audit: a move of either file shows on the merged tree.
        let dockerfile = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ci-image/Dockerfile")).unwrap();
        assert!(dockerfile.contains(&format!("SCCACHE_VERSION={SCCACHE_VERSION}")));
        assert!(dockerfile.contains(pin_for("Linux", "x86_64").unwrap().sha256));
        assert!(dockerfile.contains(pin_for("Linux", "aarch64").unwrap().sha256));
    }

    /// Nobody makes such a folder again, so what a stopped removal left of one goes when the next job looks.
    #[test]
    fn the_rest_of_a_legacy_folder_goes_also_when_the_folder_is_gone() {
        let d = crate::ci_host::canonical_tempdir();
        let mount = d.path().join("ci/mount");
        let (rest, lanes) = (mount.join("npm.going"), mount.join("lanes"));
        std::fs::create_dir_all(rest.join("half")).unwrap();
        std::fs::create_dir_all(&lanes).unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut step = Step {
            ctx: crate::ci_isolation::testkit::ctx(&[]),
            io: Sinks {
                out: &mut out,
                err: &mut err,
            },
        };
        step.clean_legacy_mount(&mount.display().to_string());
        assert!(!rest.try_exists().unwrap() && lanes.try_exists().unwrap());
        assert!(out.is_empty() && err.is_empty());
    }

    /// An old folder goes only when it is known that no job touched it for a day.
    #[cfg(unix)]
    #[test]
    fn a_legacy_folder_that_cannot_be_read_is_not_idle() {
        let d = tempfile::tempdir().unwrap();
        let old = d.path().join("npm");
        let below = old.join("a");
        std::fs::create_dir_all(&below).unwrap();
        let set = |dir: &Path, at: std::time::SystemTime| std::fs::File::open(dir).unwrap().set_modified(at).unwrap();
        let now = std::time::SystemTime::now();
        let long_ago = now - LEGACY_IDLE * 2;
        set(&below, long_ago);
        set(&old, long_ago);
        assert_eq!(legacy_is_idle(&old), Ok(true));
        assert_eq!(
            legacy_is_idle(&d.path().join("gone")),
            Ok(true),
            "nothing is there that a job could use"
        );
        set(&below, now);
        assert_eq!(legacy_is_idle(&old), Ok(false));
        set(&below, now + LEGACY_IDLE);
        assert_eq!(legacy_is_idle(&old), Ok(false), "a time in the future");
        set(&below, long_ago);
        let _shut = paddock_testkit::shut_folder(&below, 0o000);
        if std::fs::read_dir(&below).is_ok() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file or folder", "run it as another user");
        }
        assert!(legacy_is_idle(&old).unwrap_err().contains("cannot be read"));
    }
}
